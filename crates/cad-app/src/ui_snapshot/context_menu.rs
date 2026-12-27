//! 右クリックのメニューと、1 手戻るキーの案内（Issue #116、ADR-0052）の見た目。
//!
//! `target/ui-snapshots/menu_*.png` / `step_back_*.png` に撮る。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{harness, hover, shot, type_text, CANVAS_CENTER, STEPS};
use crate::app::CadApp;

/// 線分 1 本と円 1 つ。
fn draw(h: &mut Harness<'_, CadApp>) {
    let entities = [
        Geometry::Line(Line::new(
            Point2::new(60.0, 200.0),
            Point2::new(180.0, 230.0),
        )),
        Geometry::Circle(Circle::new(Point2::new(120.0, 110.0), 45.0)),
    ]
    .map(|g| Entity::new(g, LayerId::ZERO));
    let (doc, _) = h.state_mut().parts_mut();
    doc.apply(Box::new(AddEntities::many("TEST", entities.to_vec())))
        .expect("追加");
    h.run_steps(STEPS);
}

pub(super) fn right_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(STEPS);
}

/// 円を右クリックしたところ。円が選択色になり、選択に対する項目が全部使える。項目に乗せると
/// その行が明るくなる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_menu_on_an_entity() {
    let mut h = harness();
    draw(&mut h);
    hover(&mut h, CANVAS_CENTER);
    type_text(&mut h, "L");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
    let on = h
        .state()
        .viewport()
        .model_to_screen(Point2::new(165.0, 110.0));
    right_click(&mut h, on);
    shot(&mut h, "menu_a_on_a_circle");
    let item = h.get_by_label("回転").rect().center();
    hover(&mut h, item);
    shot(&mut h, "menu_b_hovering_an_item");
}

/// 起動直後に右下の隅で右クリックしたところ。使えない項目は薄く、メニューは画面からはみ出さない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_menu_in_the_corner_with_nothing_to_do() {
    let mut h = harness();
    right_click(&mut h, egui::pos2(1260.0, 700.0));
    shot(&mut h, "menu_c_corner_nothing_available");
}

/// LINE の 2 点目を打った後のヒント（`U・Ctrl+Z`）と、CIRCLE の半径待ちのヒント（`Ctrl+Z`）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_step_back_hints() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    for (command, points, name) in [
        ("L", ["50,50", "150,80"].as_slice(), "step_back_a_line"),
        ("C", ["200,150"].as_slice(), "step_back_b_circle"),
    ] {
        for text in std::iter::once(&command).chain(points) {
            type_text(&mut h, text);
            h.key_press(egui::Key::Enter);
            h.run_steps(STEPS);
        }
        hover(&mut h, egui::pos2(700.0, 380.0));
        shot(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(STEPS);
    }
    // 候補の一覧にもキーが出る。
    type_text(&mut h, "E");
    shot(&mut h, "step_back_c_suggestions_with_keys");
}

/// 選んだポリラインの、頂点の上と辺の上で右クリックしたところ。いちばん下に、頂点の増減と開閉が足される。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_menu_on_a_polyline() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    for text in ["PL", "40,60", "180,60", "180,180", "40,180", "C"] {
        type_text(&mut h, text);
        h.key_press(egui::Key::Enter);
        h.run_steps(STEPS);
    }
    for (x, y, name) in [
        (180.0, 60.0, "menu_f_on_a_vertex"),
        (100.0, 180.0, "menu_g_on_an_edge"),
    ] {
        let on = h.state().viewport().model_to_screen(Point2::new(x, y));
        right_click(&mut h, on);
        shot(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(STEPS);
    }
}

/// 頂点・辺が無くなる項目に乗せると、それが赤く見える。低い画面では送れて、2 つ選べば「1 本につなぐ」が出る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_menu_shows_what_is_lost() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    for text in ["PL", "40,60", "180,60", "180,180", "40,180", "C"] {
        type_text(&mut h, text);
        h.key_press(egui::Key::Enter);
        h.run_steps(STEPS);
    }
    for (x, y, label, name) in [
        (180.0, 60.0, "この頂点を消す", "menu_h_vertex_lost"),
        (100.0, 180.0, "この辺を消して開く", "menu_i_edge_lost"),
    ] {
        let on = h.state().viewport().model_to_screen(Point2::new(x, y));
        right_click(&mut h, on);
        let row = h.get_by_label(label).rect().center();
        hover(&mut h, row);
        shot(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(STEPS);
    }
    for text in ["L", "200,100", "260,100", "260,150", "", "SELECTALL"] {
        type_text(&mut h, text);
        h.key_press(egui::Key::Enter);
        h.run_steps(STEPS);
    }
    h.set_size(egui::vec2(1280.0, 560.0));
    h.run_steps(STEPS);
    let on = h
        .state()
        .viewport()
        .model_to_screen(Point2::new(230.0, 140.0));
    right_click(&mut h, on);
    shot(&mut h, "menu_j_low_screen_top");
    hover(&mut h, on + egui::vec2(40.0, 20.0));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -2000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(STEPS);
    h.run_steps(STEPS);
    shot(&mut h, "menu_k_low_screen_bottom");
}
