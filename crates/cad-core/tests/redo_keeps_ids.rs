//! やり直し（Redo）で作り直した物の ID が、初回と同じであること（Issue #92）。
//!
//! 作るコマンドがやり直しのたびに新しい ID を振ると、
//!
//! - その ID を指す後のコマンドのやり直しが失敗する。失敗したコマンドは履歴から消えるので、
//!   **二度と戻せない**
//! - レイヤなら、図形が**存在しないレイヤに付いたまま**戻る（描かれず、選べない。失敗も返らない）
//!
//! ここではアプリや MCP と同じ入口（`Document::apply` / `undo` / `redo`）だけで確かめる。
//!
//! 後半の「でたらめな操作の列」は、同じ列の 1 手ごとに、図面が成り立っていること
//! （参照の指す先があり、保存して開き直しても同じ）も見る（Issue #131、ADR-0067）。

use std::collections::{BTreeMap, BTreeSet};

use cad_core::command::{
    AddEntities, AddLayer, ArrayEntities, CopyEntities, CornerEntities, CornerKind, CreateGroup,
    DefineComponent, DeleteDefinition, DeleteEntities, DeleteLayer, EnterDefinitionEdit,
    ExitDefinitionEdit, ExplodeEntities, ExtendEntities, InsertInstance, JoinEntities,
    MacroCommand, MirrorCopyEntities, MirrorEntities, Motion, MoveEntities, MoveEntitiesToLayer,
    OffsetEntities, RenameLayer, ReplaceGeometries, ReplaceWithParts, RotateCopyEntities,
    RotateEntities, ScaleCopyEntities, ScaleEntities, SetBinding, SetDefinitionContents,
    SetDefinitionParams, SetInstanceOverride, SetLayerProperties, StretchEntities, TrimEntities,
    Ungroup,
};
use cad_core::component::{Binding, ParamDecl, Slot};
use cad_core::expr::{parse, ParamType, Value};
use cad_core::geom::join::{can_join, Allowance};
use cad_core::geom::trim::split::split_at;
use cad_core::geom::{Aabb, Circle, Line, OffsetCorner, Point2, Polyline, Side, Vec2, Xline};
use cad_core::native::read::read_with_warnings;
use cad_core::native::write::{write_to_bytes, write_to_file};
use cad_core::{
    dxf, AciColor, CadError, Command, Definition, DefinitionId, Document, Entity, EntityId,
    Geometry, Group, GroupId, Layer, LayerId, Placement,
};

// ---- 足場 -----------------------------------------------------------------

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(x: f64) -> Entity {
    Entity::new(
        Geometry::Line(Line::new(p(x, 0.0), p(x, 10.0))),
        LayerId::ZERO,
    )
}

fn circle_on(layer: LayerId) -> Entity {
    Entity::new(Geometry::Circle(Circle::new(p(5.0, 5.0), 2.0)), layer)
}

/// 図面の中身を **ID ごと**写し取ったもの。
#[derive(Debug, PartialEq)]
struct Snapshot {
    entities: Vec<(EntityId, Entity)>,
    layers: Vec<(LayerId, Layer)>,
    groups: Vec<(GroupId, Group)>,
    definitions: Vec<(DefinitionId, Definition)>,
}

impl Snapshot {
    fn of(doc: &Document) -> Self {
        Self {
            entities: doc
                .entities()
                .iter()
                .map(|(id, e)| (id, e.clone()))
                .collect(),
            layers: doc.layers().iter().map(|(id, l)| (id, l.clone())).collect(),
            groups: doc.groups().iter().map(|(id, g)| (id, g.clone())).collect(),
            definitions: doc
                .definitions()
                .iter()
                .map(|(id, d)| (id, d.clone()))
                .collect(),
        }
    }
}

/// 最後に作られた図形の ID。
fn last_entity(doc: &Document) -> EntityId {
    doc.entities().ids().last().expect("図形があるはず")
}

/// `steps` 回取り消してから `steps` 回やり直し、図面が **ID まで**元どおりになることを確かめる。
fn undo_then_redo(doc: &mut Document, steps: usize) {
    let after = Snapshot::of(doc);
    for i in 1..=steps {
        let undone = doc.undo();
        assert!(
            matches!(undone, Ok(Some(_))),
            "{i} 回目の取り消し: {undone:?}"
        );
    }
    for i in 1..=steps {
        let redone = doc.redo();
        assert!(
            matches!(redone, Ok(Some(_))),
            "{i} 回目のやり直しが失敗: {redone:?}"
        );
    }
    assert_eq!(Snapshot::of(doc), after, "図面が ID まで元どおりになること");
}

// ---- Issue #92 の手順 -------------------------------------------------------

/// (A) 描く → 動かす → 取り消し 2 回 → やり直し 2 回。
#[test]
fn redo_of_move_finds_the_redrawn_line() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::one("LINE", line(0.0))))
        .unwrap();
    let id = last_entity(&doc);
    doc.apply(Box::new(MoveEntities::new(
        "MOVE",
        vec![id],
        Vec2::new(10.0, 0.0),
    )))
    .unwrap();

    undo_then_redo(&mut doc, 2);
}

/// (B) レイヤを作る → そこに描く → 取り消し 2 回 → やり直し 2 回。
///
/// 直す前は失敗も返らず、円が存在しないレイヤに付いたまま戻った（描かれず、選べない）。
#[test]
fn redo_puts_the_circle_back_on_the_same_layer() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddLayer::new("W", AciColor::RED)))
        .unwrap();
    let wall = doc.layers().by_name("W").unwrap();
    doc.apply(Box::new(AddEntities::one("CIRCLE", circle_on(wall))))
        .unwrap();

    undo_then_redo(&mut doc, 2);

    let circle = doc.entities().get(last_entity(&doc)).unwrap();
    assert!(
        doc.layers().is_entity_visible(circle),
        "円が描かれること: {circle:?}"
    );
}

/// (B) の、間で現在レイヤを切り替える手順（アプリのレイヤパネルでの操作）。切り替えは 1 手に数えないが、
/// 足したレイヤが取り消しで消えて、やり直しで戻れば、また現在レイヤになる。
#[test]
fn redo_makes_the_recreated_layer_current_again() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddLayer::new("W", AciColor::RED)))
        .unwrap();
    let wall = doc.layers().by_name("W").unwrap();
    doc.set_current_layer(wall).unwrap();
    doc.apply(Box::new(AddEntities::one("CIRCLE", circle_on(wall))))
        .unwrap();

    undo_then_redo(&mut doc, 2);
    assert_eq!(doc.layers().current(), wall);
}

/// (C) 描く → 選択をコンポーネントに置き換える → 置いたインスタンスを動かす → 全部取り消してやり直す。
///
/// 置き換えは定義と削除を 1 手に束ねる（アプリの `COMPONENT`、MCP の `define_component{from_ids}`）。
/// 直す前は、束ねた削除が描き直した線を見つけられず、束ごと失われた。
#[test]
fn redo_of_component_replacement_finds_the_redrawn_line() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::one("LINE", line(0.0))))
        .unwrap();
    let id = last_entity(&doc);
    doc.apply(Box::new(MacroCommand::new(
        "COMPONENT",
        vec![
            Box::new(DefineComponent::new(
                "COMPONENT",
                "窓",
                Point2::ORIGIN,
                vec![line(0.0)],
            )),
            Box::new(DeleteEntities::new("COMPONENT", vec![id])),
        ],
    )))
    .unwrap();
    let window = doc.definitions().by_name("窓").unwrap();
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        window,
        Placement::at(Point2::ORIGIN),
        LayerId::ZERO,
    )))
    .unwrap();
    let placed = last_entity(&doc);
    doc.apply(Box::new(MoveEntities::new(
        "MOVE",
        vec![placed],
        Vec2::new(0.0, 5.0),
    )))
    .unwrap();

    undo_then_redo(&mut doc, 4);
}

// ---- でたらめな操作の列 -------------------------------------------------------
//
// 手順を人が選ぶと、思いつかなかった組み合わせが抜ける。種を決めた乱数で「適用・取り消し・やり直し」を
// 混ぜた列を作り、履歴のどの位置でも、図面がその手を初めて適用した直後と ID まで同じであることを見る。
//
// 失敗する呼び出しも混ぜる。消えた物の ID・同じ ID の繰り返し・使われている名前・自分を含むコンポーネントなど。
// 失敗したら何も変わっていないこと、成功したら図面が成り立っていること（`assert_sound`）を見る。

/// 操作の列の本数（種の数）と、1 本の手数。
const SEEDS: u64 = 400;
const STEPS: usize = 60;

/// xorshift64。種が同じなら同じ列になる（依存を増やさないため手で書く）。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // 隣り合う種が似た列にならないように、大きな奇数を掛けて散らす。0 からは抜けられないので避ける。
        Self((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    /// `0..n` のどれか。
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as u32 % n
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        let n = u32::try_from(from.len()).ok().filter(|n| *n > 0)?;
        Some(from[self.below(n) as usize])
    }

    /// `n` 回に 1 回だけ `true`。
    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }

    /// 重なりの無い 1〜3 個。1 つも無ければ `None`。
    fn some_of(&mut self, from: &[EntityId]) -> Option<Vec<EntityId>> {
        let mut picked = Vec::new();
        for _ in 0..=self.below(3) {
            let id = self.pick(from)?;
            if !picked.contains(&id) {
                picked.push(id);
            }
        }
        Some(picked)
    }

    /// 狭い範囲の点。線どうしがよく交わる（TRIM・FILLET が成り立つ）。
    fn point(&mut self) -> Point2 {
        let mut at = || f64::from(self.below(41)) - 20.0;
        p(at(), at())
    }
}

/// 次の 1 手を作る材料。
struct Material<'a> {
    doc: &'a Document,
    rng: &'a mut Rng,
    /// まだ使っていない番号。
    fresh: usize,
    /// 最後に入った編集。
    editing: Option<&'a Editing>,
    seen: &'a Seen,
}

/// 今までに作られた物すべて。消えた物も含む（消えた ID を渡す失敗を混ぜるため）。
#[derive(Default)]
struct Seen {
    entities: BTreeSet<EntityId>,
    layers: BTreeSet<LayerId>,
    groups: BTreeSet<GroupId>,
    definitions: BTreeSet<DefinitionId>,
}

impl Seen {
    fn add(&mut self, now: &Snapshot) {
        self.entities.extend(now.entities.iter().map(|(id, _)| *id));
        self.layers.extend(now.layers.iter().map(|(id, _)| *id));
        self.groups.extend(now.groups.iter().map(|(id, _)| *id));
        let definitions = now.definitions.iter().map(|(id, _)| *id);
        self.definitions.extend(definitions);
    }
}

/// `EnterDefinitionEdit` で入った編集。取り消された後も残るが、図形の ID は使い回されないので紛れない。
struct Editing {
    /// 入口だったインスタンスの ID と、入る前の中身。
    entrance: (EntityId, Entity),
    /// 入ったときに置かれた中身。
    members: Vec<EntityId>,
}

/// 式の材料。宣言は `w` と `h` だけなので、`v` は宣言されていない。
const EXPRS: [&str; 5] = ["w", "w * 2", "h + 1", "3", "v"];

impl Material<'_> {
    /// ふつうは新しい名前。ときどき、もう使われている名前（`taken` のどれか）。
    fn name<'d>(&mut self, prefix: &str, taken: impl Iterator<Item = &'d str>) -> String {
        let taken: Vec<&str> = taken.collect();
        let reused = self.rng.one_in(8).then(|| self.rng.pick(&taken)).flatten();
        reused.map_or_else(|| format!("{prefix}{}", self.fresh), str::to_owned)
    }

    fn layer_name(&mut self, prefix: &str) -> String {
        let doc = self.doc;
        self.name(prefix, doc.layers().iter().map(|(_, l)| l.name.as_str()))
    }

    /// `alive` のどれか。ときどき、`seen` のうち消えた物。
    fn any_of<T: Copy + Ord>(&mut self, alive: &[T], seen: &BTreeSet<T>) -> Option<T> {
        if self.rng.one_in(8) {
            let gone: Vec<T> = seen
                .iter()
                .filter(|x| !alive.contains(x))
                .copied()
                .collect();
            if let Some(id) = self.rng.pick(&gone) {
                return Some(id);
            }
        }
        self.rng.pick(alive)
    }

    /// 条件に合う図形の ID。
    fn ids(&self, wanted: impl Fn(&Geometry) -> bool) -> Vec<EntityId> {
        let entities = self.doc.entities().iter();
        entities
            .filter(|(_, e)| wanted(&e.geom))
            .map(|(id, _)| id)
            .collect()
    }

    /// どれでも 1〜3 個。ときどき、消えた図形や、同じ図形の 2 回目が混ざる。
    fn targets(&mut self) -> Option<Vec<EntityId>> {
        let all = self.ids(|_| true);
        let mut picked = self.rng.some_of(&all)?;
        let seen = self.seen;
        picked.extend(match self.rng.below(16) {
            0 => self.any_of(&[], &seen.entities),
            1 => Some(picked[0]),
            _ => None,
        });
        Some(picked)
    }

    /// 図形 1〜3 個の複製。コンポーネントの中身にする。
    fn contents(&mut self) -> Option<Vec<Entity>> {
        let ids = self.targets()?;
        let entities = self.doc.entities();
        Some(
            ids.iter()
                .filter_map(|i| entities.get(*i).cloned())
                .collect(),
        )
    }

    fn instance(&mut self) -> Option<EntityId> {
        let instances = self.ids(|g| matches!(g, Geometry::Instance(_)));
        self.rng.pick(&instances)
    }

    /// 線分を 1 本と、その上の点。
    fn point_on_a_line(&mut self) -> Option<(EntityId, Point2)> {
        let lines = self.ids(|g| matches!(g, Geometry::Line(_)));
        let id = self.rng.pick(&lines)?;
        let Geometry::Line(l) = &self.doc.entities().get(id)?.geom else {
            return None;
        };
        Some((id, l.point_at(f64::from(self.rng.below(11)) / 10.0)))
    }

    fn layer(&mut self) -> Option<LayerId> {
        let all: Vec<LayerId> = self.doc.layers().iter().map(|(id, _)| id).collect();
        let seen = self.seen;
        self.any_of(&all, &seen.layers)
    }

    fn group(&mut self) -> Option<GroupId> {
        let all: Vec<GroupId> = self.doc.groups().iter().map(|(id, _)| id).collect();
        let seen = self.seen;
        self.any_of(&all, &seen.groups)
    }

    fn definition(&mut self) -> Option<DefinitionId> {
        let all: Vec<DefinitionId> = self.doc.definitions().iter().map(|(id, _)| id).collect();
        let seen = self.seen;
        self.any_of(&all, &seen.definitions)
    }

    fn new_entity(&mut self) -> Option<Entity> {
        let (a, b) = (self.rng.point(), self.rng.point());
        let geom = match self.rng.below(5) {
            0 => Geometry::Circle(Circle::new(a, 3.0)),
            1 => Geometry::Polyline(Polyline::rectangle(a, b)),
            2 => Geometry::Xline(Xline::new(a, b - a)?),
            _ => Geometry::Line(Line::new(a, b)),
        };
        let mut entity = Entity::new(geom, self.layer()?);
        // 貼り付けた図形は、グループに属していることもある。
        entity.group = self.rng.one_in(4).then(|| self.group()).flatten();
        Some(entity)
    }
}

/// 1 手の種類。材料が足りなければ `None`。
type Make = fn(&mut Material<'_>) -> Option<Box<dyn Command>>;

/// 使うコマンドと出やすさ。作るコマンドはすべて入れ、作った物を ID で指すコマンドを混ぜる。
const KINDS: &[(&str, u32, Make)] = &[
    ("AddEntities", 6, |m| {
        let entities = vec![m.new_entity()?, m.new_entity()?];
        Some(Box::new(AddEntities::many("ADD", entities)))
    }),
    ("CopyEntities", 1, |m| {
        let by = Vec2::new(3.0, 1.0);
        Some(Box::new(CopyEntities::new("COPY", m.targets()?, by)))
    }),
    ("ArrayEntities", 1, |m| {
        let places = vec![
            Motion::shift(Vec2::new(2.0, 1.0)),
            Motion::turn(m.rng.point(), 0.5),
        ];
        Some(Box::new(ArrayEntities::new("ARRAY", m.targets()?, places)))
    }),
    ("RotateCopyEntities", 1, |m| {
        let (ids, center) = (m.targets()?, m.rng.point());
        Some(Box::new(RotateCopyEntities::new(
            "ROTATE", ids, center, 0.5,
        )))
    }),
    ("ScaleCopyEntities", 1, |m| {
        let (ids, center) = (m.targets()?, m.rng.point());
        Some(Box::new(ScaleCopyEntities::new("SCALE", ids, center, 0.5)))
    }),
    ("MirrorCopyEntities", 1, |m| {
        let (ids, a) = (m.targets()?, m.rng.point());
        let axis = Line::new(a, a + Vec2::new(1.0, 2.0));
        Some(Box::new(MirrorCopyEntities::new("MIRROR", ids, axis)))
    }),
    ("ExplodeEntities", 2, |m| {
        let made_of_parts = m.ids(|g| matches!(g, Geometry::Polyline(_) | Geometry::Instance(_)));
        let ids = m.rng.some_of(&made_of_parts)?;
        Some(Box::new(ExplodeEntities::new("EXPLODE", ids)))
    }),
    ("OffsetEntities", 2, |m| {
        let side = if m.rng.one_in(2) {
            Side::Left
        } else {
            Side::Right
        };
        let sources = m.targets()?.into_iter().map(|id| (id, side)).collect();
        let corner = OffsetCorner::Sharp;
        Some(Box::new(OffsetEntities::new(
            "OFFSET", sources, 0.5, corner,
        )))
    }),
    ("TrimEntities", 4, |m| {
        let (id, at) = m.point_on_a_line()?;
        Some(Box::new(TrimEntities::one("TRIM", id, at)))
    }),
    ("ReplaceWithParts", 3, |m| {
        let (id, at) = m.point_on_a_line()?;
        let parts = split_at(&m.doc.entities().get(id)?.geom, at).ok()?;
        Some(Box::new(ReplaceWithParts::new("BREAK", id, parts.to_vec())))
    }),
    ("CornerEntities", 4, |m| {
        let ((first, at1), (second, at2)) = (m.point_on_a_line()?, m.point_on_a_line()?);
        let kind = match m.rng.below(3) {
            0 => CornerKind::Fillet { radius: 0.5 },
            1 => CornerKind::Fillet { radius: 0.0 },
            _ => CornerKind::Chamfer { d1: 0.5, d2: 0.5 },
        };
        Some(Box::new(CornerEntities::new(
            "CORNER", first, second, at1, at2, kind,
        )))
    }),
    ("ExtendEntities", 6, |m| {
        let (id, at) = m.point_on_a_line()?;
        Some(Box::new(ExtendEntities::one("EXTEND", id, at)))
    }),
    ("JoinEntities", 4, |m| {
        let lines = m.ids(|g| can_join(g).is_ok());
        let ids = m.rng.some_of(&lines)?;
        Some(Box::new(JoinEntities::new(
            "JOIN",
            ids,
            Allowance::any(30.0),
        )))
    }),
    ("MoveEntities", 4, |m| {
        let by = Vec2::new(1.0, -2.0);
        Some(Box::new(MoveEntities::new("MOVE", m.targets()?, by)))
    }),
    ("RotateEntities", 1, |m| {
        let (ids, center) = (m.targets()?, m.rng.point());
        Some(Box::new(RotateEntities::new("ROTATE", ids, center, 0.5)))
    }),
    // 繰り返し縮めると、インスタンスの倍率が 0 とみなされるところで失敗する。
    ("ScaleEntities", 4, |m| {
        let (ids, center) = (m.targets()?, m.rng.point());
        let factor = if m.rng.one_in(4) { 2.0 } else { 0.001 };
        Some(Box::new(ScaleEntities::new("SCALE", ids, center, factor)))
    }),
    ("MirrorEntities", 1, |m| {
        let (ids, a) = (m.targets()?, m.rng.point());
        let axis = Line::new(a, a + Vec2::new(1.0, 2.0));
        Some(Box::new(MirrorEntities::new("MIRROR", ids, axis)))
    }),
    ("StretchEntities", 1, |m| {
        let window = Aabb::new(m.rng.point(), m.rng.point());
        let (ids, by) = (m.targets()?, Vec2::new(2.0, 3.0));
        Some(Box::new(StretchEntities::new(
            "STRETCH",
            ids,
            vec![window],
            by,
        )))
    }),
    ("ReplaceGeometries", 2, |m| {
        let ids = m.targets()?;
        let entities = m.doc.entities();
        let moved = ids.iter().filter_map(|id| {
            let geom = &entities.get(*id)?.geom;
            Some((*id, geom.translated(Vec2::new(0.0, 4.0))))
        });
        Some(Box::new(ReplaceGeometries::new("GRIP", moved.collect())))
    }),
    ("DeleteEntities", 2, |m| {
        Some(Box::new(DeleteEntities::new("ERASE", m.targets()?)))
    }),
    ("AddLayer", 3, |m| {
        Some(Box::new(AddLayer::new(m.layer_name("L"), AciColor::RED)))
    }),
    ("RenameLayer", 1, |m| {
        Some(Box::new(RenameLayer::new(m.layer()?, m.layer_name("R"))))
    }),
    ("SetLayerProperties", 1, |m| {
        let visible = m.rng.below(2) == 0;
        Some(Box::new(
            SetLayerProperties::new(m.layer()?).visible(visible),
        ))
    }),
    ("MoveEntitiesToLayer", 2, |m| {
        let (ids, layer) = (m.targets()?, m.layer()?);
        Some(Box::new(MoveEntitiesToLayer::new(ids, layer)))
    }),
    ("DeleteLayer", 5, |m| {
        Some(Box::new(DeleteLayer::new(m.layer()?)))
    }),
    ("CreateGroup", 2, |m| {
        let doc = m.doc;
        let name = m.name("G", doc.groups().iter().map(|(_, g)| g.name.as_str()));
        let ids = m.targets()?;
        Some(Box::new(CreateGroup::new("GROUP", name, ids)))
    }),
    ("Ungroup", 1, |m| {
        Some(Box::new(Ungroup::new("UNGROUP", m.group()?)))
    }),
    // アプリの COMPONENT、MCP の define_component{from_ids} と同じ束ね方。
    ("MacroCommand", 4, |m| {
        let doc = m.doc;
        let taken = doc.definitions().iter().map(|(_, d)| d.name.as_str());
        let (name, ids, origin) = (m.name("C", taken), m.targets()?, m.rng.point());
        let entities = m.doc.entities();
        let contents = ids.iter().filter_map(|id| entities.get(*id).cloned());
        let define = DefineComponent::new("COMPONENT", name, origin, contents.collect());
        Some(Box::new(MacroCommand::new(
            "COMPONENT",
            vec![
                Box::new(define),
                Box::new(DeleteEntities::new("COMPONENT", ids)),
            ],
        )))
    }),
    ("InsertInstance", 10, |m| {
        let (def, at, layer) = (m.definition()?, m.rng.point(), m.layer()?);
        Some(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(at),
            layer,
        )))
    }),
    ("DeleteDefinition", 1, |m| {
        Some(Box::new(DeleteDefinition::new("PURGE", m.definition()?)))
    }),
    // 中身を差し替える。図面にある自分のインスタンスを選べば、自分を含むことになる。
    ("SetDefinitionContents", 4, |m| {
        let (def, origin, contents) = (m.definition()?, m.rng.point(), m.contents()?);
        Some(Box::new(SetDefinitionContents::new(
            "REDEFINE", def, origin, contents,
        )))
    }),
    // 宣言は無し・`w`・`w` と `h` のどれか。`h` の既定値が自分や無い名前を指すこともある。
    ("SetDefinitionParams", 4, |m| {
        let def = m.definition()?;
        let h = ParamDecl {
            name: "h".to_owned(),
            ty: ParamType::Number,
            default: parse(m.rng.pick(&EXPRS)?).expect("正しい式"),
            range: None,
        };
        let mut params = vec![ParamDecl::number("w", 5.0), h];
        params.truncate(m.rng.below(4) as usize);
        Some(Box::new(SetDefinitionParams::new("PARAM", def, params)))
    }),
    // 中身の最後の次の番号や、線分でない図形の終点を指すこともある。
    ("SetBinding", 16, |m| {
        let (def, expr) = (m.definition()?, m.rng.pick(&EXPRS)?);
        let contents = &m.doc.definitions().get(def)?.entities;
        let at = m.rng.below(u32::try_from(contents.len()).ok()? + 1) as usize;
        let slot = match contents.get(at).map(|e| &e.geom) {
            Some(Geometry::Circle(_)) => Slot::CircleR,
            Some(Geometry::Instance(_)) => Slot::InstanceX,
            _ => Slot::LineBx,
        };
        let binding = Binding::new(at, slot, parse(expr).expect("正しい式"));
        Some(Box::new(SetBinding::new("BIND", def, binding)))
    }),
    ("SetInstanceOverride", 6, |m| {
        let (id, param) = (m.instance()?, m.rng.pick(&["w", "h"])?);
        Some(Box::new(match m.rng.below(6) {
            0 => SetInstanceOverride::reset("PSET", id, param),
            1 => SetInstanceOverride::set("PSET", id, param, Value::Bool(true)),
            _ => SetInstanceOverride::set("PSET", id, param, Value::Number(7.0)),
        }))
    }),
    ("EnterDefinitionEdit", 8, |m| {
        Some(Box::new(EnterDefinitionEdit::new(
            "EDITCOMP",
            m.instance()?,
        )))
    }),
    // アプリの ENDCOMP と同じく、編集に入った後で作られた図形もすべて中身にする。
    ("ExitDefinitionEdit", 20, |m| {
        let editing = m.editing?;
        let entered_until = editing.members.iter().max()?;
        let alive = editing.members.iter().copied().enumerate();
        let alive = alive.filter(|(_, id)| m.doc.entities().contains(*id));
        let later = m.doc.entities().ids().filter(|id| id > entered_until);
        let (origins, members): (Vec<_>, Vec<_>) = alive
            .map(|(i, id)| (Some(i), id))
            .chain(later.map(|id| (None, id)))
            .unzip();
        (!members.is_empty()).then(|| -> Box<dyn Command> {
            let entrance = editing.entrance.clone();
            Box::new(ExitDefinitionEdit::new(
                "ENDCOMP", entrance, members, origins,
            ))
        })
    }),
];

/// 操作の列 1 本。
struct Walk {
    seed: u64,
    rng: Rng,
    doc: Document,
    /// `history[i]` は、i 手目を**初めて**適用した直後の図面。0 は空の図面。
    history: Vec<Snapshot>,
    /// いま何手目にいるか。
    at: usize,
    /// 最後に保存したのは何手目か。別の枝へ進んで、もう戻れなくなったら `None`。
    saved: Option<usize>,
    editing: Option<Editing>,
    seen: Seen,
    /// 断られた理由（[`CadError`] の種類）と回数。
    refused: BTreeMap<String, usize>,
}

impl Walk {
    fn new(seed: u64) -> Self {
        let doc = Document::new();
        Self {
            seed,
            rng: Rng::new(seed),
            history: vec![Snapshot::of(&doc)],
            doc,
            at: 0,
            saved: Some(0),
            editing: None,
            seen: Seen::default(),
            refused: BTreeMap::new(),
        }
    }

    /// 図面が「いまの手」を初めて適用した直後と同じであること。未保存でないのは、保存した手にいるときだけ
    /// （ADR-0079）。
    fn check(&self, what: &str) {
        assert_eq!(
            Snapshot::of(&self.doc),
            self.history[self.at],
            "種 {}、{what}の後の図面が、{} 手目の図面と違う",
            self.seed,
            self.at
        );
        let dirty = self.saved != Some(self.at);
        assert_eq!(self.doc.is_dirty(), dirty, "種 {}、{what}", self.seed);
    }

    /// でたらめな 1 手を適用し、その種類の名前を返す。材料が足りない・適用できないものは選び直す。
    fn apply(&mut self, fresh: usize) -> &'static str {
        loop {
            let (kind, _, make) = self.kind();
            let made = make(&mut Material {
                doc: &self.doc,
                rng: &mut self.rng,
                fresh,
                editing: self.editing.as_ref(),
                seen: &self.seen,
            });
            let Some(cmd) = made else {
                continue;
            };
            if let Err(reason) = self.doc.apply(cmd) {
                // 履歴に積まれず、やり直しの列も残る（続きの手で確かめられる）。
                self.check(&format!("{kind} の失敗"));
                *self.refused.entry(variant(&reason)).or_default() += 1;
                continue;
            }
            let after = Snapshot::of(&self.doc);
            match *kind {
                "EnterDefinitionEdit" => {
                    self.editing = Some(entered(&self.history[self.at], &after));
                }
                "ExitDefinitionEdit" => self.assert_entrance_is_back(),
                _ => {}
            }
            self.at += 1;
            assert_sound(
                &self.doc,
                &format!("種 {}、{} 手目 {kind}", self.seed, self.at),
            );
            self.seen.add(&after);
            self.history.truncate(self.at);
            self.history.push(after);
            self.saved = self.saved.filter(|saved| *saved < self.at);
            self.check(kind);
            return kind;
        }
    }

    /// 編集を終えたら、入口のインスタンスが元の ID・持ち物のまま図面に戻っていること（Issue #131）。
    /// 編集の間に無くなったレイヤとグループだけは、現在レイヤと所属なしに変わる。
    fn assert_entrance_is_back(&self) {
        let (id, before) = &self.editing.as_ref().expect("入った編集").entrance;
        let (layers, groups) = (self.doc.layers(), self.doc.groups());
        let mut expected = before.clone();
        if layers.get(before.layer).is_none() {
            expected.layer = layers.current();
        }
        expected.group = before.group.filter(|g| groups.get(*g).is_some());
        let back = self.doc.entities().get(*id);
        assert_eq!(back, Some(&expected), "種 {}", self.seed);
    }

    /// 出やすさに従って種類を選ぶ。
    fn kind(&mut self) -> &'static (&'static str, u32, Make) {
        let total: u32 = KINDS.iter().map(|(_, weight, _)| weight).sum();
        let mut roll = self.rng.below(total);
        KINDS
            .iter()
            .find(|(_, weight, _)| {
                let hit = roll < *weight;
                roll = roll.saturating_sub(*weight);
                hit
            })
            .expect("total 未満なので必ずどれかに当たる")
    }

    /// 現在レイヤを切り替える。1 手に数えず、図面のほかの所も、未保存かどうかも変わらない。
    fn switch_current_layer(&mut self) {
        let layers: Vec<LayerId> = self.doc.layers().iter().map(|(id, _)| id).collect();
        let layer = layers[self.rng.below(u32::try_from(layers.len()).expect("少ない")) as usize];
        self.doc.set_current_layer(layer).expect("ある");
        assert_eq!(self.doc.layers().current(), layer);
        self.check("現在レイヤの切り替え");
    }

    /// 1 手取り消す。最初まで戻っていれば何も起きない。
    fn undo(&mut self) {
        let done = self.doc.undo();
        match self.at.checked_sub(1) {
            Some(back) => {
                self.at = back;
                assert!(
                    matches!(done, Ok(Some(_))),
                    "種 {}、{} 手目へ取り消せない: {done:?}",
                    self.seed,
                    self.at
                );
            }
            None => assert_eq!(done, Ok(None), "種 {}", self.seed),
        }
        self.check("取り消し");
    }

    /// 1 手やり直す。最後まで進んでいれば何も起きない。
    fn redo(&mut self) {
        let done = self.doc.redo();
        if self.at + 1 < self.history.len() {
            self.at += 1;
            assert!(
                matches!(done, Ok(Some(_))),
                "種 {}、{} 手目をやり直せない: {done:?}",
                self.seed,
                self.at
            );
        } else {
            assert_eq!(done, Ok(None), "種 {}", self.seed);
        }
        self.check("やり直し");
    }
}

/// エラーの種類の名前（`CadError::LayerInUse { .. }` なら `LayerInUse`）。
fn variant(e: &CadError) -> String {
    let shown = format!("{e:?}");
    let name = shown.split(|c: char| !c.is_alphanumeric()).next();
    name.unwrap_or_default().to_owned()
}

/// 図面が成り立っていること。検査する側（`integrity.rs`）の関数は使わず、ここで調べ直す。
///
/// - 図形・定義の中身の、レイヤ・グループ・コンポーネントの参照は、どれも指す先がある
/// - 自分を（直接・間接に）含むコンポーネントが無い
/// - 保存して開き直しても同じ。開くときに直すところも無い
fn assert_sound(doc: &Document, when: &str) {
    let now = saved(doc).unwrap_or_else(|missing| panic!("{when}: {missing}への参照がある"));
    let mut finished = BTreeSet::new();
    for (id, _) in doc.definitions().iter() {
        assert_no_loop(doc, id, &mut Vec::new(), &mut finished, when);
    }

    let (opened, warnings) =
        read_with_warnings(&write_to_bytes(doc)).unwrap_or_else(|e| panic!("{when}: {e}"));
    assert_eq!(warnings, Vec::<String>::new(), "{when}");
    assert_eq!(saved(&opened), Ok(now), "{when}: 開き直した図面が違う");
}

fn assert_no_loop(
    doc: &Document,
    id: DefinitionId,
    path: &mut Vec<DefinitionId>,
    finished: &mut BTreeSet<DefinitionId>,
    when: &str,
) {
    assert!(!path.contains(&id), "{when}: 自分を含む定義 {path:?}");
    if finished.contains(&id) {
        return;
    }
    path.push(id);
    for entity in &doc.definitions().get(id).expect("調べた参照").entities {
        if let Geometry::Instance(inner) = &entity.geom {
            assert_no_loop(doc, inner.definition, path, finished, when);
        }
    }
    path.pop();
    finished.insert(id);
}

/// 保存して開き直しても変わらないはずのもの。ID は振り直されるので、参照は名前で表す。
/// 指す先の無い参照があれば、その種類を返す。
fn saved(doc: &Document) -> Result<Vec<String>, &'static str> {
    let (layers, groups, defs) = (doc.layers(), doc.groups(), doc.definitions());
    let describe = |e: &Entity| {
        let layer = &layers.get(e.layer).ok_or("無いレイヤ")?.name;
        let group = match e.group {
            Some(id) => &groups.get(id).ok_or("無いグループ")?.name,
            None => "-",
        };
        let color = e.color;
        Ok(match &e.geom {
            Geometry::Instance(i) => {
                let def = &defs.get(i.definition).ok_or("無いコンポーネント")?.name;
                let (at, with) = (i.placement, &i.overrides);
                format!("{def} {at:?} {with:?} {color:?} {layer} {group}")
            }
            geom => format!("{geom:?} {color:?} {layer} {group}"),
        })
    };

    let current = &layers.get(layers.current()).ok_or("無い現在レイヤ")?.name;
    let mut lines = vec![format!("現在レイヤ {current}")];
    lines.extend(layers.iter().map(|(_, l)| format!("{l:?}")));
    for (_, def) in defs.iter() {
        let (origin, params, bindings) = (def.origin, &def.params, &def.bindings);
        lines.push(format!("{} {origin:?} {params:?} {bindings:?}", def.name));
        for entity in &def.entities {
            lines.push(describe(entity)?);
        }
    }
    for (_, entity) in doc.entities().iter() {
        lines.push(describe(entity)?);
    }
    Ok(lines)
}

/// 編集に入る前後の図面から、どのインスタンスの編集で、どの図形が置かれたかを求める。
fn entered(before: &Snapshot, after: &Snapshot) -> Editing {
    let has = |s: &Snapshot, id: EntityId| s.entities.iter().any(|(other, _)| *other == id);
    let entrance = before.entities.iter().find(|(id, _)| !has(after, *id));
    let placed = after.entities.iter().map(|(id, _)| *id);
    Editing {
        entrance: entrance.cloned().expect("インスタンスが 1 つ消えたはず"),
        members: placed.filter(|id| !has(before, *id)).collect(),
    }
}

/// 必ず混ぜたい失敗の理由。
const REFUSALS: [&str; 9] = [
    // 自分を含むコンポーネント。
    "DefinitionCycle",
    // コンポーネントの中身が使っているレイヤの削除。
    "LayerInUse",
    // 消えた物の ID。
    "EntityNotFound",
    "LayerNotFound",
    "GroupNotFound",
    "DefinitionNotFound",
    // 縮めすぎたインスタンス、種類の合わない束縛。
    "DegenerateGeometry",
    // 使われている名前、宣言されていないパラメータなど。
    "NotEditable",
    // 入口のインスタンスが図面にある（入っていない、または終えた後の）編集を終える。
    "SlotOccupied",
];

/// どんな順で適用・取り消し・やり直しをしても、どのやり直しも成功し、図面が ID まで元に戻ること。
///
/// 途中のどの図面も成り立っていて（[`assert_sound`]）、断られた操作は何も変えないこと。
#[test]
fn any_mix_of_edits_undo_and_redo_restores_the_same_ids() {
    let mut applied: BTreeMap<&str, usize> = BTreeMap::new();
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let mut lengths = 0;
    let file = std::env::temp_dir().join(format!("ymcad_walk_{}.ymc", std::process::id()));
    for seed in 0..SEEDS {
        let mut walk = Walk::new(seed);
        for step in 0..STEPS {
            if step % 5 == 2 {
                walk.doc.mark_saved(None);
                walk.saved = Some(walk.at);
            }
            match walk.rng.below(22) {
                0..=13 => *applied.entry(walk.apply(step)).or_default() += 1,
                14..=16 => (0..=walk.rng.below(4)).for_each(|_| walk.undo()),
                17..=19 => (0..=walk.rng.below(4)).for_each(|_| walk.redo()),
                _ => walk.switch_current_layer(),
            }
        }
        lengths += walk.history.len();
        // 最後に、残った履歴を端から端まで往復する。
        while walk.at > 0 {
            walk.undo();
        }
        while walk.at + 1 < walk.history.len() {
            walk.redo();
        }
        // 成り立っている図面の保存は、書く前の検査に断られない。
        write_to_file(&walk.doc, &file).unwrap_or_else(|e| panic!("種 {seed}: {e}"));
        let r12 = dxf::write::write_to_string(&walk.doc).text;
        let opened = dxf::read::read_from_str(&r12);
        assert!(opened.is_ok(), "種 {seed} の DXF が開けない: {opened:?}");
        for (reason, count) in walk.refused {
            *refused.entry(reason).or_default() += count;
        }
    }
    std::fs::remove_file(&file).expect("書いたファイル");
    // どの種類も実際に使われていること（材料が足りずに一度も出ていなければ、何も確かめていない）。
    println!("適用できた回数: {applied:?} / 履歴の長さの合計: {lengths}");
    println!("断られた回数: {refused:?}");
    for (kind, _, _) in KINDS {
        let count = applied.get(kind).copied().unwrap_or(0);
        assert!(count >= 20, "{kind} が {count} 回しか使われていない");
    }
    for reason in REFUSALS {
        let count = refused.get(reason).copied().unwrap_or(0);
        assert!(count >= 20, "{reason} が {count} 回しか起きていない");
    }
}
