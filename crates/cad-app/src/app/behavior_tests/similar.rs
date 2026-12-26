//! 同じものを選ぶ・種類で絞る（Issue #119、ADR-0083）。

use cad_core::command::{AddEntities, AddLayer, SetLayerProperties};
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{AciColor, ColorSpec, Entity, EntityId, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::{choose, right_click};
use super::{app, click, hover, press, settle, type_text, CadApp, P1};

fn circle(x: f64, layer: LayerId) -> Entity {
    let circle = Circle::new(Point2::new(x, 100.0), 10.0);
    Entity::new(Geometry::Circle(circle), layer)
}

fn line(x: f64) -> Entity {
    let (a, b) = (Point2::new(x, 150.0), Point2::new(x + 20.0, 150.0));
    Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO)
}

fn add(h: &mut Harness<'_, CadApp>, entities: Vec<Entity>) -> Vec<EntityId> {
    let app = h.state_mut();
    let old: Vec<EntityId> = app.doc.entities().ids().collect();
    let cmd = AddEntities::many("TEST", entities);
    app.session.apply_external(Box::new(cmd), &mut app.doc);
    settle(h);
    let ids = h.state().doc.entities().ids();
    ids.filter(|id| !old.contains(id)).collect()
}

fn layer(h: &mut Harness<'_, CadApp>, name: &str) -> LayerId {
    let app = h.state_mut();
    let cmd = AddLayer::new(name, AciColor(2));
    app.session.apply_external(Box::new(cmd), &mut app.doc);
    app.doc.layers().by_name(name).expect("足したレイヤ")
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

fn screen(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport.model_to_screen(Point2::new(x, y))
}

fn enter_text(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
    settle(h);
}

fn last_info(h: &Harness<'_, CadApp>) -> String {
    let history = h.state().session.cmdline.history();
    history.last().map(|l| l.text.clone()).unwrap_or_default()
}

/// 円を 1 つ右クリックして「同じものを選ぶ」で、同じレイヤ・同じ色の円が全部選ばれる。
/// 線分、別のレイヤの円、色だけ違う円は入らない。
#[test]
fn the_menu_selects_every_circle_like_the_one_under_the_cursor() {
    let mut h = app();
    hover(&mut h, P1);
    let other = layer(&mut h, "別");
    let mut red = circle(180.0, LayerId::ZERO);
    red.color = ColorSpec::Aci(AciColor(1));
    let ids = add(
        &mut h,
        vec![
            circle(100.0, LayerId::ZERO),
            circle(140.0, LayerId::ZERO),
            red,
            circle(220.0, other),
            line(100.0),
            circle(260.0, LayerId::ZERO),
        ],
    );
    let at = screen(&h, 110.0, 100.0);
    right_click(&mut h, at);
    assert_eq!(selected(&h), vec![ids[0]], "前提: 指した円");
    choose(&mut h, "同じものを選ぶ");
    assert_eq!(selected(&h), vec![ids[0], ids[1], ids[5]]);
    assert_eq!(
        last_info(&h),
        "同じもの: 2 個を選び足しました（合わせて 3 個）"
    );
    assert_eq!(h.state().session.active_command(), None);
}

/// 2 種類を選んでいれば、それぞれと同じものを足し合わせる。何も選んでいなければ、見本を聞く。
#[test]
fn several_samples_add_up_and_the_command_asks_when_nothing_is_selected() {
    let mut h = app();
    hover(&mut h, P1);
    let other = layer(&mut h, "別");
    let ids = add(
        &mut h,
        vec![
            circle(100.0, LayerId::ZERO),
            circle(140.0, LayerId::ZERO),
            line(100.0),
            line(140.0),
            circle(220.0, other),
        ],
    );
    enter_text(&mut h, "SS");
    for (x, y) in [(110.0, 100.0), (110.0, 150.0)] {
        let at = screen(&h, x, y);
        click(&mut h, at);
    }
    press(&mut h, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(selected(&h), ids[..4]);

    // もう全部選んであれば、そう知らせて選択は変えない。
    enter_text(&mut h, "SELECTSIMILAR");
    assert_eq!(selected(&h), ids[..4]);
    assert_eq!(
        last_info(&h),
        "同じもの: ほかにありません（選択は 4 個のまま）"
    );
}

/// ロックしたレイヤの図形は選ばれない。レイヤの色と同じ色を直に付けた円は、見た目が同じなので選ばれる。
#[test]
fn what_looks_the_same_counts_as_the_same() {
    let mut h = app();
    hover(&mut h, P1);
    let other = layer(&mut h, "別");
    let mut painted = circle(140.0, other);
    painted.color = ColorSpec::Aci(AciColor(2));
    let ids = add(&mut h, vec![circle(100.0, other), painted]);
    let at = screen(&h, 110.0, 100.0);
    click(&mut h, at);
    enter_text(&mut h, "SS");
    assert_eq!(selected(&h), ids);

    let app = h.state_mut();
    let lock = SetLayerProperties::new(other).locked(true);
    app.session.apply_external(Box::new(lock), &mut app.doc);
    enter_text(&mut h, "SS");
    assert!(selected(&h).is_empty(), "選べる見本が無い");
}

/// コンポーネントの配置は、同じ定義のものだけ。
#[test]
fn instances_match_by_their_definition() {
    let mut h = app();
    hover(&mut h, P1);
    for (x, name) in [(100.0, "甲"), (160.0, "乙")] {
        add(&mut h, vec![circle(x, LayerId::ZERO)]);
        let at = screen(&h, x + 10.0, 100.0);
        click(&mut h, at);
        for text in ["COMPONENT", &format!("{x},100"), name] {
            enter_text(&mut h, text);
        }
        press(&mut h, egui::Key::Escape);
    }
    let first = h.state().doc.entities().iter().find_map(|(id, e)| {
        let Geometry::Instance(i) = &e.geom else {
            return None;
        };
        let name = &h.state().doc.definitions().get(i.definition)?.name;
        (name == "甲").then(|| (id, e.clone()))
    });
    let (first, mut copy) = first.expect("前提: 甲の配置");
    if let Geometry::Instance(i) = &mut copy.geom {
        i.placement.origin = Point2::new(220.0, 100.0);
    }
    let copied = add(&mut h, vec![copy]);
    let at = screen(&h, 110.0, 100.0);
    click(&mut h, at);
    assert_eq!(selected(&h), vec![first], "前提");
    enter_text(&mut h, "SS");
    assert_eq!(selected(&h), vec![first, copied[0]]);
}

/// パネルの「円だけ」で、選択に円だけが残る。コマンドの途中では押せない。
#[test]
fn the_panel_narrows_the_selection_to_one_kind() {
    let mut h = app();
    hover(&mut h, P1);
    let ids = add(
        &mut h,
        vec![
            circle(100.0, LayerId::ZERO),
            line(100.0),
            circle(140.0, LayerId::ZERO),
        ],
    );
    enter_text(&mut h, "PROPERTIES");
    enter_text(&mut h, "SELECTALL");
    let at = h.get_by_label("円だけ").rect().center();
    click(&mut h, at);
    settle(&mut h);
    assert_eq!(selected(&h), vec![ids[0], ids[2]]);
    assert_eq!(last_info(&h), "円だけを残しました（2 個）");
    assert!(h.query_by_label("円だけ").is_none(), "1 種類なら出ない");

    enter_text(&mut h, "SELECTALL");
    enter_text(&mut h, "MOVE");
    let at = h.get_by_label("線分だけ").rect().center();
    click(&mut h, at);
    settle(&mut h);
    assert_eq!(selected(&h), ids, "MOVE の対象は変わらない");
}
