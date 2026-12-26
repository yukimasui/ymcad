//! どの操作をしても、図面が成り立たない形にならないこと（Issue #131、ADR-0067）。
//!
//! - 自分自身を含むコンポーネント（保存したファイルが開けなくなる）
//! - 名前の重なったレイヤ・グループ（取り消すと、先にあったほうが消える）
//! - 存在しないレイヤに付いた図形（描かれず、選べない）
//!
//! 後半は最後の砦と後始末: 成り立たない図面は保存を断り、前の版が書いた壊れたファイルは直して開くこと。
//!
//! アプリや MCP と同じ入口（`Document::apply` / `undo`、`native` の読み書き）だけで確かめる。
//! 操作の並びを変えた確認は `redo_keeps_ids.rs`（乱数）。

use std::path::{Path, PathBuf};

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteLayer, EditCtx, EnterDefinitionEdit,
    ExitDefinitionEdit, InsertInstance, MoveEntities, MoveEntitiesToLayer, ScaleEntities,
    SetBinding, SetDefinitionContents, SetDefinitionParams,
};
use cad_core::component::{Binding, Instance, ParamDecl, Slot};
use cad_core::expr::{parse, Expr, ParamType, UnOp};
use cad_core::geom::{Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};
use cad_core::native::read::{read_from_bytes, read_with_warnings};
use cad_core::native::write::write_to_bytes;
use cad_core::{
    dxf, native, AciColor, CadError, Command, Definition, DefinitionId, Document, Entity, EntityId,
    Geometry, Group, Layer, LayerId, Placement,
};

fn line_on(layer: LayerId) -> Entity {
    let l = Line::new(Point2::ORIGIN, Point2::new(10.0, 0.0));
    Entity::new(Geometry::Line(l), layer)
}

/// 図面の中身。`Err` の前後で何も変わっていないことを見るのに使う。
#[derive(Debug, PartialEq)]
struct Contents {
    entities: Vec<(EntityId, Entity)>,
    layers: Vec<(LayerId, Layer)>,
    groups: Vec<Group>,
    definitions: Vec<(DefinitionId, Definition)>,
}

fn contents(doc: &Document) -> Contents {
    let definitions = doc.definitions().iter();
    Contents {
        entities: doc.entities().iter().map(|(i, e)| (i, e.clone())).collect(),
        layers: doc.layers().iter().map(|(i, l)| (i, l.clone())).collect(),
        groups: doc.groups().iter().map(|(_, g)| g.clone()).collect(),
        definitions: definitions.map(|(i, d)| (i, d.clone())).collect(),
    }
}

fn define(doc: &mut Document, name: &str, entities: Vec<Entity>) -> DefinitionId {
    let cmd = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, entities);
    doc.apply(Box::new(cmd)).unwrap();
    doc.definitions().by_name(name).unwrap()
}

/// 原点に置き、できた図形の ID を返す。
fn insert(doc: &mut Document, def: DefinitionId) -> EntityId {
    let at = Placement::at(Point2::ORIGIN);
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        at,
        LayerId::ZERO,
    )))
    .unwrap();
    doc.entities().ids().last().unwrap()
}

/// 原点に置いたインスタンス。図面にはまだ入れていない。
fn instance_of(def: DefinitionId) -> Entity {
    let geom = Geometry::Instance(Instance::new(def, Placement::at(Point2::ORIGIN)));
    Entity::new(geom, LayerId::ZERO)
}

/// `on` から編集に入る。入口だったインスタンスと、置かれた図形を返す。
fn enter(doc: &mut Document, on: EntityId) -> ((EntityId, Entity), Vec<EntityId>) {
    let entrance = (on, doc.entities().get(on).unwrap().clone());
    let before: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(EnterDefinitionEdit::new("EDITCOMP", on)))
        .unwrap();
    let placed = doc.entities().ids().filter(|id| !before.contains(id));
    let members = placed.collect();
    (entrance, members)
}

/// `on` から編集に入り、`inserted` を置いて、置かれた図形すべてを中身として書き戻す。
fn edit_and_insert(
    doc: &mut Document,
    on: EntityId,
    inserted: DefinitionId,
) -> cad_core::Result<()> {
    let (entrance, mut members) = enter(doc, on);
    let mut origins: Vec<Option<usize>> = (0..members.len()).map(Some).collect();
    members.push(insert(doc, inserted));
    origins.push(None);
    doc.apply(Box::new(ExitDefinitionEdit::new(
        "ENDCOMP", entrance, members, origins,
    )))
}

// ---- 自分自身を含むコンポーネント ---------------------------------------------

/// 編集中に自分を置いて編集を終えると断られ、図面はそのままで、保存したファイルも開けること。
#[test]
fn a_component_cannot_contain_itself() {
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    let on = insert(&mut doc, frame);

    let ended = edit_and_insert(&mut doc, on, frame);
    assert!(ended.is_err(), "自分を含む中身は書き戻せないこと");
    assert_eq!(
        doc.definitions().get(frame).unwrap().entities,
        [line_on(LayerId::ZERO)],
        "定義はそのままであること"
    );
    let reopened = read_from_bytes(&write_to_bytes(&doc));
    assert!(reopened.is_ok(), "保存したファイルが開けること");
}

/// 間接に自分へ戻る中身（枠 → 扉 → 枠）も断ること。
#[test]
fn a_component_cannot_contain_itself_through_another() {
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    let on = insert(&mut doc, frame);
    let instance = doc.entities().get(on).unwrap().clone();
    let door = define(&mut doc, "扉", vec![instance]);

    assert!(edit_and_insert(&mut doc, on, door).is_err());
    assert!(read_from_bytes(&write_to_bytes(&doc)).is_ok());
}

// ---- 名前の重なったレイヤ・グループ -------------------------------------------

/// 同じ名前のレイヤは足せず、先にあったレイヤが残ること。
///
/// 直す前は `Ok` が返り、取り消すと先にあったほうのレイヤが消えた。
#[test]
fn adding_a_layer_with_a_taken_name_is_refused() {
    let mut doc = Document::new();
    let add = || Box::new(AddLayer::new("壁", AciColor::RED));
    doc.apply(add()).unwrap();
    let before = contents(&doc);

    assert!(doc.apply(add()).is_err());
    assert_eq!(contents(&doc), before);
}

/// 同じ名前のグループは作れず、先にあったグループが残ること。
///
/// 直す前は、消えた図形が混ざっていると `Err` なのに先にあったグループが消えた。
#[test]
fn grouping_under_a_taken_name_is_refused() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many(
        "LINE",
        vec![line_on(LayerId::ZERO), line_on(LayerId::ZERO)],
    )))
    .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    let group = |members: &[EntityId]| Box::new(CreateGroup::new("GROUP", "壁", members.to_vec()));
    doc.apply(group(&ids[..1])).unwrap();
    let before = contents(&doc);

    assert!(doc.apply(group(&ids[1..])).is_err());
    assert_eq!(contents(&doc), before);

    let mut gone = Document::new();
    gone.apply(Box::new(AddEntities::many(
        "LINE",
        vec![line_on(LayerId::ZERO); 9],
    )))
    .unwrap();
    let missing = gone.entities().ids().last().unwrap();
    assert!(doc.apply(group(&[missing])).is_err());
    assert_eq!(contents(&doc), before);
}

// ---- 存在しないレイヤ -----------------------------------------------------------

/// コンポーネントの中身だけが使っているレイヤは消せないこと。
///
/// 直す前は消せて、分解した図形が存在しないレイヤに付いた（描かれず、選べない）。
#[test]
fn a_layer_used_only_inside_a_component_cannot_be_deleted() {
    let mut doc = Document::new();
    doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
        .unwrap();
    let wall = doc.layers().by_name("壁").unwrap();
    let frame = define(&mut doc, "枠", vec![line_on(wall)]);
    let before = contents(&doc);

    assert!(doc.apply(Box::new(DeleteLayer::new(wall))).is_err());
    assert_eq!(contents(&doc), before);

    // 使われなくなれば消せる。
    doc.apply(Box::new(SetDefinitionContents::new(
        "REDEFINE",
        frame,
        Point2::ORIGIN,
        vec![line_on(LayerId::ZERO)],
    )))
    .unwrap();
    doc.apply(Box::new(DeleteLayer::new(wall))).unwrap();
}

/// 図面に入れる口は、参照先の無い図形を受け取らないこと。
#[test]
fn an_entity_pointing_at_something_missing_is_refused() {
    // 別の図面の ID。こちらの図面には無い。
    let mut other = Document::new();
    other
        .apply(Box::new(AddLayer::new("壁", AciColor::RED)))
        .unwrap();
    let missing_layer = other.layers().by_name("壁").unwrap();
    let missing_component = define(&mut other, "枠", Vec::new());

    for (entity, why) in [
        (line_on(missing_layer), CadError::LayerNotFound),
        (instance_of(missing_component), CadError::DefinitionNotFound),
    ] {
        let mut doc = Document::new();
        let good = line_on(LayerId::ZERO);
        let many = AddEntities::many("PASTE", vec![good.clone(), entity.clone()]);
        assert_eq!(doc.apply(Box::new(many)), Err(why.clone()));
        let inside = DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, vec![good, entity]);
        assert_eq!(doc.apply(Box::new(inside)), Err(why));
        assert_eq!(contents(&doc), contents(&Document::new()));
    }
}

/// コンポーネントの中身は、グループに属さないこと。
///
/// 残すと、分解した図形が元のグループに紛れ込み、グループを解除した後は無いグループを指す。
/// 保存して開き直すと所属が消えるので、開き直す前後で動きも変わっていた。
#[test]
fn component_contents_do_not_belong_to_a_group() {
    let mut doc = Document::new();
    let lines = vec![line_on(LayerId::ZERO); 2];
    doc.apply(Box::new(AddEntities::many("LINE", lines)))
        .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "柱", ids.clone())))
        .unwrap();
    let grouped: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
    assert!(grouped.iter().all(|e| e.group.is_some()), "前提");

    // 作るとき。
    let def = define(&mut doc, "枠", grouped.clone());
    let ungrouped = |doc: &Document| {
        let contents = &doc.definitions().get(def).unwrap().entities;
        contents.len() == 2 && contents.iter().all(|e| e.group.is_none())
    };
    assert!(ungrouped(&doc));

    // 差し替えるとき。
    let redefine = SetDefinitionContents::new("REDEFINE", def, Point2::ORIGIN, grouped);
    doc.apply(Box::new(redefine)).unwrap();
    assert!(ungrouped(&doc));

    // 編集を終えるとき。置かれた中身を組にしても、定義には入らない。取り消せば戻る。
    let on = insert(&mut doc, def);
    let (entrance, members) = enter(&mut doc, on);
    let group = CreateGroup::new("GROUP", "梁", members.clone());
    doc.apply(Box::new(group)).unwrap();
    let before = contents(&doc);
    let exit = ExitDefinitionEdit::new("ENDCOMP", entrance, members, vec![None, None]);
    doc.apply(Box::new(exit)).unwrap();
    assert!(ungrouped(&doc));
    doc.undo().unwrap();
    assert_eq!(contents(&doc), before);
}

// ---- 範囲外の値 -----------------------------------------------------------------

/// インスタンスを、倍率が 0 とみなされるまで縮められないこと。断ったら図面はそのまま。
///
/// 直す前は 0.001 倍を 4 回かけると、保存したファイルが「配置が妥当ではありません」で開けなくなった。
#[test]
fn scaling_an_instance_down_to_nothing_is_refused() {
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    doc.apply(Box::new(AddEntities::one("LINE", line_on(LayerId::ZERO))))
        .unwrap();
    insert(&mut doc, frame);
    let ids: Vec<EntityId> = doc.entities().ids().collect();

    let mut refused = 0;
    for _ in 0..6 {
        let before = contents(&doc);
        let shrink = ScaleEntities::new("SCALE", ids.clone(), Point2::ORIGIN, 0.001);
        if doc.apply(Box::new(shrink)).is_err() {
            refused += 1;
            assert_eq!(
                contents(&doc),
                before,
                "一緒に縮めた線分もそのままであること"
            );
        }
        let reopened = read_from_bytes(&write_to_bytes(&doc)).expect("いつでも開けること");
        assert_eq!(contents(&reopened), contents(&doc));
    }
    assert!((1..6).contains(&refused), "途中から断ること: {refused} 回");
}

/// `.ymc` の読み手が受け取れない深さの式は、宣言にも束縛にも入れられないこと。
///
/// 足し算が 64 個続くだけでこの深さになる。直す前は保存でき、そのファイルは開けなかった。
#[test]
fn an_expression_too_deep_to_read_back_is_refused() {
    let sum = |terms: usize| parse(&vec!["w"; terms].join("+")).unwrap();
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    let number = |name: &str, default: Expr| ParamDecl {
        name: name.to_owned(),
        ty: ParamType::Number,
        default,
        range: None,
    };
    let declare = |default: Expr| {
        let params = vec![number("w", Expr::number(1.0)), number("h", default)];
        Box::new(SetDefinitionParams::new("PARAM", frame, params))
    };
    let bind = |expr: Expr| {
        Box::new(SetBinding::new(
            "BIND",
            frame,
            Binding::new(0, Slot::LineBx, expr),
        ))
    };

    doc.apply(declare(sum(64))).unwrap();
    doc.apply(bind(sum(64))).unwrap();
    let before = contents(&doc);
    let reopened = read_from_bytes(&write_to_bytes(&doc)).expect("受け取った式は読み直せること");
    assert_eq!(contents(&reopened), before);

    assert!(doc.apply(declare(sum(65))).is_err());
    assert!(doc.apply(bind(sum(65))).is_err());
    assert_eq!(contents(&doc), before);
}

/// 同じ図形を 2 回指定した変更でも、取り消すと最初の形・最初のレイヤに戻ること。
#[test]
fn undoing_a_change_that_named_an_entity_twice_restores_it() {
    let mut doc = Document::new();
    for name in ["壁", "柱"] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .unwrap();
    }
    doc.apply(Box::new(AddEntities::one("LINE", line_on(LayerId::ZERO))))
        .unwrap();
    let id = doc.entities().ids().next().unwrap();
    let wall = doc.layers().by_name("壁").unwrap();
    let before = contents(&doc);

    let twice = vec![id, id];
    let commands: [Box<dyn Command>; 2] = [
        Box::new(MoveEntities::new(
            "MOVE",
            twice.clone(),
            Vec2::new(1.0, 0.0),
        )),
        Box::new(MoveEntitiesToLayer::new(twice, wall)),
    ];
    for command in commands {
        let name = command.name();
        doc.apply(command).unwrap();
        doc.undo().unwrap();
        assert_eq!(contents(&doc), before, "{name}");
    }
}

// ---- 最後の砦: 成り立たない図面は保存を断る ---------------------------------------

/// 取り消しのための口（確かめずに戻す）を使って、コマンドでは作れない図面を作る。
struct Force(Box<dyn Fn(&mut EditCtx<'_>)>);

impl std::fmt::Debug for Force {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Force")
    }
}

impl Command for Force {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> cad_core::Result<()> {
        (self.0)(ctx);
        Ok(())
    }

    fn undo(&mut self, _: &mut EditCtx<'_>) -> cad_core::Result<()> {
        unreachable!("この下ごしらえは取り消さない")
    }

    fn name(&self) -> &'static str {
        "TEST"
    }
}

fn force(doc: &mut Document, change: impl Fn(&mut EditCtx<'_>) + 'static) {
    doc.apply(Box::new(Force(Box::new(change)))).unwrap();
}

/// 定義を、確かめずに書き換える。
fn force_definition(
    doc: &mut Document,
    def: DefinitionId,
    change: impl Fn(&mut Definition) + 'static,
) {
    force(doc, move |ctx| {
        let mut d = ctx.remove_definition(def).unwrap();
        change(&mut d);
        ctx.restore_definition(def, d).unwrap();
    });
}

/// 図形 1 つを、確かめずに足す。
fn force_entity(doc: &mut Document, entity: Entity) {
    doc.apply(Box::new(AddEntities::one("LINE", line_on(LayerId::ZERO))))
        .unwrap();
    let id = doc.entities().ids().last().unwrap();
    force(doc, move |ctx| {
        // その場で書き換えると、座標が収まらないものは断られる。
        ctx.remove_entity(id).unwrap();
        ctx.restore_entity(id, entity.clone()).unwrap();
    });
}

/// `levels` 段の式。
fn nested(levels: usize) -> Expr {
    (1..levels).fold(Expr::number(1.0), |e, _| {
        Expr::Unary(UnOp::Neg, Box::new(e))
    })
}

/// 使い終わったら消える、テスト専用のディレクトリ。
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let name = format!("ymcad_integrity_{name}_{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn files(&self) -> usize {
        std::fs::read_dir(&self.0).unwrap().count()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 図面を確かめずに壊す方法。`(何をするか, そのままでは開けないか, 壊し方)`。
type Damage = (&'static str, bool, fn(&mut Document, DefinitionId));

/// どれも、直した後のコマンドでは作れない（最後の 4 つは壊れていない境目）。
const DAMAGES: &[Damage] = &[
    ("自分を含む定義", true, |doc, def| {
        force_definition(doc, def, move |d| d.entities.push(instance_of(def)));
    }),
    ("たがいに含む定義", true, |doc, def| {
        let outer = define(doc, "扉", vec![instance_of(def)]);
        force_definition(doc, def, move |d| d.entities.push(instance_of(outer)));
    }),
    ("倍率が 0 の配置", true, |doc, def| {
        let mut at = Placement::at(Point2::ORIGIN);
        at.scale = 0.0;
        let geom = Geometry::Instance(Instance::new(def, at));
        force_entity(doc, Entity::new(geom, LayerId::ZERO));
    }),
    (
        "単位ベクトルでない作図線の方向",
        true,
        |doc, _| {
            let mut x = Xline::new(Point2::ORIGIN, Vec2::new(1.0, 0.0)).unwrap();
            x.direction = Vec2::new(2.0, 0.0);
            force_entity(doc, Entity::new(Geometry::Xline(x), LayerId::ZERO));
        },
    ),
    ("有限でないふくらみ", true, |doc, _| {
        let arc = PolyVertex::new(Point2::ORIGIN, f64::NAN);
        let end = PolyVertex::from(Point2::new(100.0, 0.0));
        let geom = Geometry::Polyline(Polyline::with_bulges(vec![arc, end], false));
        force_entity(doc, Entity::new(geom, LayerId::ZERO));
    }),
    ("65 段の束縛の式", true, |doc, def| {
        force_definition(doc, def, |d| {
            d.bindings.push(Binding::new(0, Slot::LineBx, nested(65)));
        });
    }),
    ("指す先の無い束縛", true, |doc, def| {
        force_definition(doc, def, |d| {
            d.bindings.push(Binding::new(9, Slot::LineBx, nested(1)));
        });
    }),
    ("名前の無い定義", true, |doc, def| {
        force_definition(doc, def, |d| d.name = String::new());
    }),
    ("64 段の束縛の式", false, |doc, def| {
        force_definition(doc, def, |d| {
            d.bindings.push(Binding::new(0, Slot::LineBx, nested(64)));
        });
    }),
    ("長さ 0 の線分", false, |doc, _| {
        let dot = Geometry::Line(Line::new(Point2::ORIGIN, Point2::ORIGIN));
        force_entity(doc, Entity::new(dot, LayerId::ZERO));
    }),
    ("半径 0 の円", false, |doc, _| {
        let dot = Geometry::Circle(Circle::new(Point2::ORIGIN, 0.0));
        force_entity(doc, Entity::new(dot, LayerId::ZERO));
    }),
    // 書き手がレイヤ 0 として書くので開ける。止めると、見えず選べない図形のせいで何も保存できない。
    ("無いレイヤの図形", false, |doc, _| {
        let mut other = Document::new();
        other
            .apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .unwrap();
        force_entity(doc, line_on(other.layers().by_name("壁").unwrap()));
    }),
];

/// 開けないファイルになる図面だけを、書く前に断ること。
///
/// 検査が読み手とずれると、開けないファイルを書くか、開ける図面を保存できなくなる。
#[test]
fn saving_is_refused_exactly_when_the_file_would_not_open() {
    let dir = Dir::new("damages");
    for (index, (what, breaks, damage)) in DAMAGES.iter().enumerate() {
        let mut doc = Document::new();
        let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
        damage(&mut doc, frame);

        // 何も直さずに開けるか。
        let opens = read_with_warnings(&write_to_bytes(&doc)).is_ok_and(|(_, w)| w.is_empty());
        assert_eq!(opens, !breaks, "{what}: テストの前提");

        let path = dir.0.join(format!("{index}.ymc"));
        let saved = native::write::write_to_file(&doc, &path);
        assert_eq!(saved.is_ok(), opens, "{what}: {saved:?}");
        assert_eq!(path.exists(), opens, "{what}");
        assert_eq!(
            dxf::write::write_to_file(&doc, &dir.0.join(format!("{index}.dxf"))).is_ok(),
            opens,
            "{what}"
        );
    }
}

/// 無いコンポーネントの配置も断ること。書くと、開いたときに先頭のコンポーネントの配置に化ける。
#[test]
fn an_instance_of_a_missing_component_is_not_written() {
    let mut other = Document::new();
    define(&mut other, "窓", Vec::new());
    let missing = define(&mut other, "扉", Vec::new());
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    force_entity(&mut doc, instance_of(missing));

    let (opened, warnings) = read_with_warnings(&write_to_bytes(&doc)).expect("開けてしまう");
    let (_, turned) = opened.entities().iter().next().unwrap();
    assert_eq!((turned, &warnings[..]), (&instance_of(frame), &[][..]));

    let dir = Dir::new("missing");
    for refused in [
        native::write::write_to_file(&doc, &dir.0.join("図面.ymc")),
        dxf::write::write_to_file(&doc, &dir.0.join("図面.dxf")).map(drop),
    ] {
        assert!(
            matches!(refused, Err(CadError::Unsavable(_))),
            "{refused:?}"
        );
    }
    assert_eq!(dir.files(), 0);
}

/// 保存を断ったとき、前に保存したファイルが残り、どのコンポーネントのせいかが分かること。
#[test]
fn a_refused_save_keeps_the_previous_file_and_names_the_component() {
    let dir = Dir::new("keep");
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    let ymc = dir.0.join("図面.ymc");
    let r12 = dir.0.join("図面.dxf");
    native::write::write_to_file(&doc, &ymc).unwrap();
    dxf::write::write_to_file(&doc, &r12).unwrap();
    let read = |path: &Path| std::fs::read(path).unwrap();
    let before = (read(&ymc), read(&r12));

    force_definition(&mut doc, frame, move |d| {
        d.entities.push(instance_of(frame))
    });
    for refused in [
        native::write::write_to_file(&doc, &ymc).unwrap_err(),
        dxf::write::write_to_file(&doc, &r12).unwrap_err(),
    ] {
        assert!(matches!(refused, CadError::Unsavable(_)), "{refused:?}");
        assert!(refused.to_string().contains("「枠」"), "{refused}");
    }
    assert_eq!((read(&ymc), read(&r12)), before);
    assert_eq!(dir.files(), 2, "書きかけのファイルが残らないこと");
}

// ---- 後始末: 前の版が書いた壊れたファイルを直して開く -------------------------------

/// 直す前の版（39d28f4）の `cad-core` で、画面と同じ手順（EDITCOMP → INSERT → ENDCOMP → 保存）で作ったファイル。
/// 「枠」（線分と円）の中に「枠」と「扉」（枠を含む）を置いてある。その版では
/// 「コンポーネントの入れ子が循環します」と出て開けなかった。
const BROKEN_BY_AN_OLDER_VERSION: &[u8] = include_bytes!("fixtures/component_inside_itself_v3.ymc");

/// 実際に前の版で壊れたファイルが、輪になる配置だけを除いて開けること。
#[test]
fn a_file_broken_by_an_older_version_opens() {
    let (doc, warnings) = read_with_warnings(BROKEN_BY_AN_OLDER_VERSION).expect("開けること");
    // どのコンポーネントの中から、どのコンポーネントの配置を外したか。
    let told = "コンポーネント「枠」の中身が自分自身へ戻る入れ子になっていたので、\
                輪を作っていた「枠」「扉」の配置を 2 件外しました。形を確かめてから保存し直してください";
    assert_eq!(warnings, [told]);

    let kinds = |entities: &[Entity]| {
        let kind = |e: &Entity| match &e.geom {
            Geometry::Line(_) => "線分".to_owned(),
            Geometry::Circle(_) => "円".to_owned(),
            Geometry::Instance(i) => doc.definitions().get(i.definition).unwrap().name.clone(),
            other => panic!("このファイルには無いはず: {other:?}"),
        };
        entities.iter().map(kind).collect::<Vec<_>>()
    };
    let inside = |name: &str| {
        let def = doc.definitions().by_name(name).unwrap();
        kinds(&doc.definitions().get(def).unwrap().entities)
    };
    assert_eq!(inside("枠"), ["線分", "円"]);
    assert_eq!(inside("扉"), ["枠"]);
    let drawn: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
    assert_eq!(kinds(&drawn), ["線分", "枠", "扉", "枠"]);
}

/// 自分を含む定義のファイルは、その配置だけを外して開き、警告を 1 行返すこと。
///
/// 残る図形・束縛・図面の配置は 1 つも変わらず、保存し直したものは警告なしで開ける。
#[test]
fn a_file_with_a_component_inside_itself_opens_without_that_instance() {
    let circle = Geometry::Circle(Circle::new(Point2::ORIGIN, 3.0));
    let circle = Entity::new(circle, LayerId::ZERO);
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO), circle]);
    let door = define(&mut doc, "扉", vec![instance_of(frame)]);
    for (index, slot) in [(0, Slot::LineBx), (1, Slot::CircleR)] {
        let expr = Expr::number(if index == 0 { 20.0 } else { 5.0 });
        let bind = SetBinding::new("BIND", frame, Binding::new(index, slot, expr));
        doc.apply(Box::new(bind)).unwrap();
    }
    insert(&mut doc, frame);
    insert(&mut doc, door);
    let sound = contents(&doc);

    // 線分と円の間に、自分の配置を（束縛つきで）差し込む。円の番号は 1 つずれる。
    force_definition(&mut doc, frame, move |d| {
        d.entities.insert(1, instance_of(frame));
        d.bindings[1].entity = 2;
        d.bindings
            .push(Binding::new(1, Slot::InstanceX, Expr::number(1.0)));
    });

    let (opened, warnings) = read_with_warnings(&write_to_bytes(&doc)).expect("開けること");
    assert_eq!(contents(&opened), sound);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("「枠」"), "{warnings:?}");
    assert!(warnings[0].contains("1 件"), "{warnings:?}");

    let dir = Dir::new("resave");
    let path = dir.0.join("直した.ymc");
    native::write::write_to_file(&opened, &path).unwrap();
    let (again, warnings) = native::read::read_file_with_warnings(&path).unwrap();
    assert_eq!(contents(&again), sound);
    assert_eq!(warnings, Vec::<String>::new());
}
