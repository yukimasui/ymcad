//! どの操作をしても、図面が成り立たない形にならないこと（Issue #131、ADR-0067）。
//!
//! - 自分自身を含むコンポーネント（保存したファイルが開けなくなる）
//! - 名前の重なったレイヤ・グループ（取り消すと、先にあったほうが消える）
//! - 存在しないレイヤに付いた図形（描かれず、選べない）
//!
//! アプリや MCP と同じ入口（`Document::apply` / `undo`、`native` の読み書き）だけで確かめる。
//! 操作の並びを変えた確認は `redo_keeps_ids.rs`（乱数）。

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteLayer, EnterDefinitionEdit,
    ExitDefinitionEdit, InsertInstance, MoveEntities, MoveEntitiesToLayer, ScaleEntities,
    SetBinding, SetDefinitionContents, SetDefinitionParams,
};
use cad_core::component::{Binding, Instance, ParamDecl, Slot};
use cad_core::expr::{parse, Expr, ParamType};
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::native::read::read_from_bytes;
use cad_core::native::write::write_to_bytes;
use cad_core::{
    AciColor, CadError, Command, Definition, DefinitionId, Document, Entity, EntityId, Geometry,
    Group, Layer, LayerId, Placement,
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

/// `on` から編集に入り、`inserted` を置いて、置かれた図形すべてを中身として書き戻す。
fn edit_and_insert(
    doc: &mut Document,
    on: EntityId,
    edited: DefinitionId,
    inserted: DefinitionId,
) -> cad_core::Result<()> {
    let before: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(EnterDefinitionEdit::new("EDITCOMP", on)))
        .unwrap();
    insert(doc, inserted);
    let members: Vec<EntityId> = doc
        .entities()
        .ids()
        .filter(|id| !before.contains(id))
        .collect();
    let mut origins = vec![None; members.len()];
    origins[0] = Some(0);
    doc.apply(Box::new(ExitDefinitionEdit::new(
        "ENDCOMP",
        edited,
        Placement::at(Point2::ORIGIN),
        members,
        origins,
    )))
}

// ---- 自分自身を含むコンポーネント ---------------------------------------------

/// 編集中に自分を置いて編集を終えると断られ、図面はそのままで、保存したファイルも開けること。
#[test]
fn a_component_cannot_contain_itself() {
    let mut doc = Document::new();
    let frame = define(&mut doc, "枠", vec![line_on(LayerId::ZERO)]);
    let on = insert(&mut doc, frame);

    let ended = edit_and_insert(&mut doc, on, frame, frame);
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

    assert!(edit_and_insert(&mut doc, on, frame, door).is_err());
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

    // 編集を終えるとき。図面の図形の所属は、取り消せば戻る。
    let before = contents(&doc);
    doc.apply(Box::new(ExitDefinitionEdit::new(
        "ENDCOMP",
        def,
        Placement::at(Point2::ORIGIN),
        ids,
        vec![None, None],
    )))
    .unwrap();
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
