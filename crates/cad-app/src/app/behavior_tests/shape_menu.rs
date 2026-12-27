//! 右クリックのメニューからの、ポリラインの頂点の増減と開閉（Issue #129、ADR-0087）。

use cad_core::command::{
    AddEntities, DefineComponent, InsertInstance, SetBinding, SetDefinitionParams,
    SetLayerProperties,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::geom::{Line, Point2, Polyline};
use cad_core::{Command, Entity, EntityId, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::context_menu::{choose, right_click};
use super::{app, hover, settle, CadApp, P1};
use crate::session::shape_menu::Doomed;

const ADD: &str = "ここに頂点を足す";
const REMOVE: &str = "この頂点を消す";
const CLOSE: &str = "閉じる";
const OPEN: &str = "この辺を消して開く";

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn path(points: &[(f64, f64)], closed: bool) -> Geometry {
    let vertices = points.iter().map(|(x, y)| p(*x, *y)).collect();
    Geometry::Polyline(Polyline::new(vertices, closed))
}

fn apply(h: &mut Harness<'_, CadApp>, cmd: impl Command + 'static) {
    let app = h.state_mut();
    app.session.apply_external(Box::new(cmd), &mut app.doc);
    settle(h);
}

fn drawing(geoms: impl IntoIterator<Item = Geometry>) -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    apply(&mut h, AddEntities::many("PLINE", entities.collect()));
    h
}

fn right_click_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = h.state().viewport.model_to_screen(p(x, y));
    right_click(h, pos);
}

fn shapes(h: &Harness<'_, CadApp>) -> Vec<(EntityId, Geometry)> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(id, e)| (id, e.geom.clone())).collect()
}

fn only(h: &Harness<'_, CadApp>) -> Polyline {
    match &shapes(h)[0].1 {
        Geometry::Polyline(p) => p.clone(),
        other => panic!("ポリライン: {other:?}"),
    }
}

/// 辺の上で足し、頂点の上で消す。ID と選択はそのまま、1 手ずつ戻る。
#[test]
fn vertices_are_added_on_an_edge_and_removed_on_a_vertex() {
    let start = [(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)];
    let mut h = drawing([path(&start, false)]);
    let id = shapes(&h)[0].0;
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, ADD);
    let made = only(&h);
    assert_eq!(made.vertices.len(), 4);
    let added = made.vertices[1].point;
    // 画面の 1 点ぶんの丸めがあるので、辺の上に乗っていることと、指した近くであることを見る。
    assert!(added.eq_tol(p(added.x, 100.0)) && (added.x - 130.0).abs() < 1.0);
    assert_eq!(h.state().session.selection.to_vec(), [id], "選んだまま");

    right_click_at(&mut h, 200.0, 100.0);
    choose(&mut h, REMOVE);
    assert_eq!(only(&h).vertices.len(), 3);
    assert_eq!(shapes(&h)[0].0, id);
    ctrl_z(&mut h);
    ctrl_z(&mut h);
    assert_eq!(shapes(&h)[0].1, path(&start, false));
}

/// 閉じると始点へ結び、開くと指した辺が消える。
#[test]
fn a_path_is_closed_and_opened_at_the_pointed_edge() {
    let start = [(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)];
    let mut h = drawing([path(&start, false)]);
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, CLOSE);
    assert_eq!(shapes(&h)[0].1, path(&start, true));
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, OPEN);
    let opened = [(200.0, 100.0), (200.0, 180.0), (100.0, 100.0)];
    assert_eq!(shapes(&h)[0].1, path(&opened, false));
}

/// ポリラインでない図形・何も無い所・ロックしたレイヤの上では、項目を出さない。
#[test]
fn the_rows_appear_only_on_an_editable_polyline() {
    let line = Geometry::Line(Line::new(p(100.0, 60.0), p(200.0, 60.0)));
    let mut h = drawing([path(&[(100.0, 100.0), (200.0, 100.0)], false), line]);
    let shown = |h: &mut Harness<'_, CadApp>, x, y| {
        right_click_at(h, x, y);
        let there = h.query_by_label(ADD).is_some();
        super::press(h, egui::Key::Escape);
        there
    };
    assert!(shown(&mut h, 130.0, 100.0));
    assert!(!shown(&mut h, 130.0, 60.0), "線分");
    assert!(!shown(&mut h, 150.0, 200.0), "何も無い所");
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    apply(&mut h, lock);
    assert!(!shown(&mut h, 130.0, 100.0), "ロックしたレイヤ");
}

/// 式で動くポリラインは、頂点の番号がずれるので断り、理由を言う。
#[test]
fn a_path_driven_by_an_expression_keeps_its_vertices() {
    let mut h = app();
    hover(&mut h, P1);
    let start = path(&[(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)], false);
    let part = Entity::new(start.clone(), LayerId::ZERO);
    let define = DefineComponent::new("B", "BOX", Point2::ORIGIN, vec![part]);
    apply(&mut h, define);
    let def = h.state().doc.definitions().by_name("BOX").expect("ある");
    let width = ParamDecl::number("幅", 200.0);
    apply(&mut h, SetDefinitionParams::new("PA", def, vec![width]));
    let expr = cad_core::expr::parse("幅").expect("読める");
    let bound = Binding::new(0, Slot::PolylineVx(1), expr);
    apply(&mut h, SetBinding::new("BIND", def, bound));
    let place = Placement::at(Point2::ORIGIN);
    apply(&mut h, InsertInstance::new("I", def, place, LayerId::ZERO));
    let instance = shapes(&h)[0].0;
    let app = h.state_mut();
    app.session.selection.clear();
    app.session.selection.insert(instance);
    app.session.start_command_from_ui("BEDIT", &mut app.doc);
    settle(&mut h);
    assert!(h.state().session.editing().is_some(), "前提: 編集中");
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, ADD);
    assert_eq!(shapes(&h)[0].1, start);
    let mut told = h.state().session.cmdline.history();
    assert!(told.any(|l| l.text.contains("式で動くポリライン")));
}

/// 乗せている項目で無くなる辺・頂点が分かる。無くならない項目と、使えない項目では何も出さない。
#[test]
fn what_would_be_lost_is_shown_while_hovering() {
    let start = [(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)];
    let mut h = drawing([path(&start, true)]);
    let doomed = |h: &mut Harness<'_, CadApp>, label: &str| {
        let (rect, _) = super::context_menu::item(h, label);
        hover(h, rect.center());
        let app = h.state();
        match app.context_menu.hovered() {
            Some(crate::context_menu::Item::Shape(act)) => app.session.doomed(act, &app.doc),
            _ => None,
        }
    };
    right_click_at(&mut h, 130.0, 100.0);
    let edge = Geometry::Line(Line::new(p(100.0, 100.0), p(200.0, 100.0)));
    assert_eq!(doomed(&mut h, OPEN), Some(Doomed::Edge(edge)));
    assert_eq!(doomed(&mut h, ADD), None);
    assert_eq!(doomed(&mut h, "全体表示"), None);
    super::press(&mut h, egui::Key::Escape);

    super::press(&mut h, egui::Key::Escape);
    let four = [
        (250.0, 100.0),
        (300.0, 100.0),
        (300.0, 150.0),
        (250.0, 150.0),
    ];
    let mut h = drawing([path(&four, true)]);
    right_click_at(&mut h, 300.0, 100.0);
    let corner = Doomed::Vertex(p(300.0, 100.0));
    assert_eq!(doomed(&mut h, REMOVE), Some(corner));
    super::press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().context_menu.hovered(), None);
}

/// 取り消しの行は、利用者向けの名前で出る。
#[test]
fn undoing_a_menu_edit_is_told_in_plain_words() {
    let start = [(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)];
    let mut h = drawing([path(&start, false)]);
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, CLOSE);
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, OPEN);
    ctrl_z(&mut h);
    ctrl_z(&mut h);
    let history = h.state().session.cmdline.history();
    let told: Vec<_> = history.map(|l| l.text.clone()).collect();
    for line in ["UNDO: ポリラインを開く", "UNDO: ポリラインを閉じる"] {
        assert!(told.iter().any(|t| t == line), "{told:?}");
    }
}

/// つなげる図形を 2 つ以上選んでいれば、メニューから 1 本につなげる。1 つだけなら出さない。
#[test]
fn chosen_lines_are_joined_from_the_menu() {
    const JOIN: &str = "1 本につなぐ";
    let lines = [
        Geometry::Line(Line::new(p(100.0, 100.0), p(200.0, 100.0))),
        Geometry::Line(Line::new(p(200.0, 100.0), p(200.0, 180.0))),
    ];
    let mut h = drawing(lines);
    right_click_at(&mut h, 130.0, 100.0);
    assert!(h.query_by_label(JOIN).is_none(), "1 つだけ");
    super::press(&mut h, egui::Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    right_click_at(&mut h, 130.0, 100.0);
    choose(&mut h, JOIN);
    assert_eq!(shapes(&h).len(), 1);
    assert_eq!(only(&h).vertices.len(), 3);
}

/// 低い画面でも、いちばん下の項目まで送って押せる。
#[test]
fn the_menu_scrolls_on_a_low_screen() {
    let start = [(100.0, 100.0), (200.0, 100.0), (200.0, 180.0)];
    let mut h = drawing([path(&start, false)]);
    h.set_size(egui::vec2(1280.0, 560.0));
    settle(&mut h);
    right_click_at(&mut h, 200.0, 150.0);
    let screen = h.ctx.content_rect();
    let (top, _) = super::context_menu::item(&h, "元に戻す Ctrl+Z");
    assert!(screen.contains_rect(top), "{top:?}");
    let before = h.state().viewport.scale();
    hover(&mut h, top.center());
    for _ in 0..12 {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -80.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        super::frame(&mut h, [wheel]);
    }
    settle(&mut h);
    let (last, _) = super::context_menu::item(&h, CLOSE);
    assert!(screen.contains_rect(last), "{last:?} / {screen:?}");
    choose(&mut h, CLOSE);
    assert_eq!(shapes(&h)[0].1, path(&start, true));
    let after = h.state().viewport.scale();
    assert!(after.to_bits() == before.to_bits(), "図面は拡大縮小しない");
}
