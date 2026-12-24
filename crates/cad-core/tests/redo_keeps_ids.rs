//! やり直し（Redo）で作り直した物の ID が、初回と同じであること（Issue #92）。
//!
//! 作るコマンドがやり直しのたびに新しい ID を振ると、
//!
//! - その ID を指す後のコマンドのやり直しが失敗する。失敗したコマンドは履歴から消えるので、
//!   **二度と戻せない**
//! - レイヤなら、図形が**存在しないレイヤに付いたまま**戻る（描かれず、選べない。失敗も返らない）
//!
//! ここではアプリや MCP と同じ入口（`Document::apply` / `undo` / `redo`）だけで確かめる。

use cad_core::command::{
    AddEntities, AddLayer, DefineComponent, DeleteEntities, InsertInstance, MacroCommand,
    MoveEntities, SetCurrentLayer,
};
use cad_core::geom::{Circle, Line, Point2, Vec2};
use cad_core::{
    AciColor, Definition, DefinitionId, Document, Entity, EntityId, Geometry, Group, GroupId,
    Layer, LayerId, Placement,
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
