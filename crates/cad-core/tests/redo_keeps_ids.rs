//! やり直し（Redo）で作り直した物の ID が、初回と同じであること（Issue #92）。
//!
//! 作るコマンドがやり直しのたびに新しい ID を振ると、
//!
//! - その ID を指す後のコマンドのやり直しが失敗する。失敗したコマンドは履歴から消えるので、
//!   **二度と戻せない**
//! - レイヤなら、図形が**存在しないレイヤに付いたまま**戻る（描かれず、選べない。失敗も返らない）
//!
//! ここではアプリや MCP と同じ入口（`Document::apply` / `undo` / `redo`）だけで確かめる。

use std::collections::BTreeMap;

use cad_core::command::{
    AddEntities, AddLayer, CopyEntities, CornerEntities, CornerKind, CreateGroup, DefineComponent,
    DeleteDefinition, DeleteEntities, DeleteLayer, EnterDefinitionEdit, ExitDefinitionEdit,
    ExplodeEntities, InsertInstance, MacroCommand, MirrorCopyEntities, MoveEntities,
    MoveEntitiesToLayer, RenameLayer, RotateCopyEntities, ScaleCopyEntities, SetCurrentLayer,
    SetLayerProperties, TrimEntity, Ungroup,
};
use cad_core::geom::{Circle, Line, Point2, Polyline, Vec2};
use cad_core::{
    AciColor, Command, Definition, DefinitionId, Document, Entity, EntityId, Geometry, Group,
    GroupId, Layer, LayerId, Placement,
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
    current_layer: LayerId,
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
            current_layer: doc.layers().current(),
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

/// (B) の、間で現在レイヤを切り替える手順（アプリのレイヤパネルでの操作）。
#[test]
fn redo_of_set_current_layer_finds_the_recreated_layer() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddLayer::new("W", AciColor::RED)))
        .unwrap();
    let wall = doc.layers().by_name("W").unwrap();
    doc.apply(Box::new(SetCurrentLayer::new(wall))).unwrap();
    doc.apply(Box::new(AddEntities::one("CIRCLE", circle_on(wall))))
        .unwrap();

    undo_then_redo(&mut doc, 3);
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

/// 操作の列の本数（種の数）と、1 本の手数。
const SEEDS: u64 = 200;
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
    /// まだ使っていない番号。**名前は使い回さない**（同名のレイヤの追加は、いまは既存の ID を返す）。
    fresh: usize,
    /// 最後に入った編集。
    editing: Option<&'a Editing>,
}

/// `EnterDefinitionEdit` で入った編集。取り消された後も残るが、図形の ID は使い回されないので紛れない。
struct Editing {
    definition: DefinitionId,
    placement: Placement,
    members: Vec<EntityId>,
}

impl Material<'_> {
    fn name(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.fresh)
    }

    /// 条件に合う図形の ID。
    fn ids(&self, wanted: impl Fn(&Geometry) -> bool) -> Vec<EntityId> {
        let entities = self.doc.entities().iter();
        entities
            .filter(|(_, e)| wanted(&e.geom))
            .map(|(id, _)| id)
            .collect()
    }

    /// どれでも 1〜3 個。
    fn targets(&mut self) -> Option<Vec<EntityId>> {
        let all = self.ids(|_| true);
        self.rng.some_of(&all)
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
        self.rng.pick(&all)
    }

    fn definition(&mut self) -> Option<DefinitionId> {
        let all: Vec<DefinitionId> = self.doc.definitions().iter().map(|(id, _)| id).collect();
        self.rng.pick(&all)
    }

    fn new_entity(&mut self) -> Option<Entity> {
        let (a, b) = (self.rng.point(), self.rng.point());
        let geom = match self.rng.below(4) {
            0 => Geometry::Circle(Circle::new(a, 3.0)),
            1 => Geometry::Polyline(Polyline::rectangle(a, b)),
            _ => Geometry::Line(Line::new(a, b)),
        };
        Some(Entity::new(geom, self.layer()?))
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
    ("TrimEntity", 4, |m| {
        let (id, at) = m.point_on_a_line()?;
        Some(Box::new(TrimEntity::new("TRIM", id, at)))
    }),
    ("CornerEntities", 4, |m| {
        let ((first, at1), (second, at2)) = (m.point_on_a_line()?, m.point_on_a_line()?);
        let kind = match m.rng.below(2) {
            0 => CornerKind::Fillet { radius: 0.5 },
            _ => CornerKind::Chamfer { d1: 0.5, d2: 0.5 },
        };
        Some(Box::new(CornerEntities::new(
            "CORNER", first, second, at1, at2, kind,
        )))
    }),
    ("MoveEntities", 4, |m| {
        let by = Vec2::new(1.0, -2.0);
        Some(Box::new(MoveEntities::new("MOVE", m.targets()?, by)))
    }),
    ("DeleteEntities", 2, |m| {
        Some(Box::new(DeleteEntities::new("ERASE", m.targets()?)))
    }),
    ("AddLayer", 2, |m| {
        Some(Box::new(AddLayer::new(m.name("L"), AciColor::RED)))
    }),
    ("SetCurrentLayer", 2, |m| {
        Some(Box::new(SetCurrentLayer::new(m.layer()?)))
    }),
    ("RenameLayer", 1, |m| {
        Some(Box::new(RenameLayer::new(m.layer()?, m.name("R"))))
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
    ("DeleteLayer", 1, |m| {
        Some(Box::new(DeleteLayer::new(m.layer()?)))
    }),
    ("CreateGroup", 2, |m| {
        let (name, ids) = (m.name("G"), m.targets()?);
        Some(Box::new(CreateGroup::new("GROUP", name, ids)))
    }),
    ("Ungroup", 1, |m| {
        let all: Vec<GroupId> = m.doc.groups().iter().map(|(id, _)| id).collect();
        Some(Box::new(Ungroup::new("UNGROUP", m.rng.pick(&all)?)))
    }),
    // アプリの COMPONENT、MCP の define_component{from_ids} と同じ束ね方。
    ("MacroCommand", 2, |m| {
        let (name, ids, origin) = (m.name("C"), m.targets()?, m.rng.point());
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
    ("InsertInstance", 4, |m| {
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
    ("EnterDefinitionEdit", 4, |m| {
        let instances = m.ids(|g| matches!(g, Geometry::Instance(_)));
        let id = m.rng.pick(&instances)?;
        Some(Box::new(EnterDefinitionEdit::new("EDITCOMP", id)))
    }),
    ("ExitDefinitionEdit", 10, |m| {
        let editing = m.editing?;
        let alive = editing.members.iter().copied().enumerate();
        let (origins, members): (Vec<_>, Vec<_>) = alive
            .filter(|(_, id)| m.doc.entities().contains(*id))
            .map(|(i, id)| (Some(i), id))
            .unzip();
        (!members.is_empty()).then(|| -> Box<dyn Command> {
            Box::new(ExitDefinitionEdit::new(
                "ENDCOMP",
                editing.definition,
                editing.placement,
                members,
                origins,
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
    editing: Option<Editing>,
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
            editing: None,
        }
    }

    /// 図面が「いまの手」を初めて適用した直後と同じであること。
    fn check(&self, what: &str) {
        assert_eq!(
            Snapshot::of(&self.doc),
            self.history[self.at],
            "種 {}、{what}の後の図面が、{} 手目の図面と違う",
            self.seed,
            self.at
        );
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
            });
            let Some(cmd) = made else {
                continue;
            };
            if self.doc.apply(cmd).is_err() {
                // 履歴に積まれず、やり直しの列も残る（続きの手で確かめられる）。
                self.check(&format!("{kind} の失敗"));
                continue;
            }
            let after = Snapshot::of(&self.doc);
            if *kind == "EnterDefinitionEdit" {
                self.editing = Some(entered(&self.history[self.at], &after));
            }
            self.at += 1;
            self.history.truncate(self.at);
            self.history.push(after);
            return kind;
        }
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

/// 編集に入る前後の図面から、どの定義の編集で、どの図形が置かれたかを求める。
fn entered(before: &Snapshot, after: &Snapshot) -> Editing {
    let has = |s: &Snapshot, id: EntityId| s.entities.iter().any(|(other, _)| *other == id);
    let (_, replaced) = before
        .entities
        .iter()
        .find(|(id, _)| !has(after, *id))
        .expect("インスタンスが 1 つ消えたはず");
    let Geometry::Instance(instance) = &replaced.geom else {
        panic!("インスタンスのはず: {replaced:?}");
    };
    let placed = after.entities.iter().map(|(id, _)| *id);
    Editing {
        definition: instance.definition,
        placement: instance.placement,
        members: placed.filter(|id| !has(before, *id)).collect(),
    }
}

/// どんな順で適用・取り消し・やり直しをしても、どのやり直しも成功し、図面が ID まで元に戻ること。
#[test]
fn any_mix_of_edits_undo_and_redo_restores_the_same_ids() {
    let mut applied: BTreeMap<&str, usize> = BTreeMap::new();
    let mut lengths = 0;
    for seed in 0..SEEDS {
        let mut walk = Walk::new(seed);
        for step in 0..STEPS {
            match walk.rng.below(20) {
                0..=13 => *applied.entry(walk.apply(step)).or_default() += 1,
                14..=16 => (0..=walk.rng.below(4)).for_each(|_| walk.undo()),
                _ => (0..=walk.rng.below(4)).for_each(|_| walk.redo()),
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
    }
    // どの種類も実際に使われていること（材料が足りずに一度も出ていなければ、何も確かめていない）。
    println!("適用できた回数: {applied:?} / 履歴の長さの合計: {lengths}");
    for (kind, _, _) in KINDS {
        let count = applied.get(kind).copied().unwrap_or(0);
        assert!(count >= 20, "{kind} が {count} 回しか使われていない");
    }
}
