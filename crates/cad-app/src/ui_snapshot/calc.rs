//! 数値を打つ所での計算（Issue #135）の見た目。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;

use super::{click, harness, hover, shot, type_text, STEPS};

/// 長さの欄と座標に、打ちかけの式の答え。確定したときの断り。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_calc() {
    let mut h = harness();
    h.run_steps(STEPS);
    type_text(&mut h, "L");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    click(&mut h, egui::pos2(500.0, 400.0));
    hover(&mut h, egui::pos2(640.0, 340.0));
    type_text(&mut h, "1200-45*2");
    shot(&mut h, "calc_a_length");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    type_text(&mut h, "@100/3,50*2");
    shot(&mut h, "calc_b_coordinate");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    type_text(&mut h, "(1+2");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "calc_c_refused");
}

/// 右の列のプロパティの欄に、長い式を打っている所と、計算できない理由。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_calc_panel() {
    let mut h = harness();
    h.run_steps(STEPS);
    let line = Line::new(Point2::new(40.0, 40.0), Point2::new(160.0, 100.0));
    let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let (doc, session) = h.state_mut().parts_mut();
    doc.apply(Box::new(AddEntities::one("TEST", line)))
        .expect("線");
    session.select_all(doc);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Num1);
    h.run_steps(STEPS);
    let label = h.get_by_label("長さ").rect();
    click(&mut h, egui::pos2(label.left() + 110.0, label.center().y));
    type_text(&mut h, "(1200-45*2)/3");
    shot(&mut h, "calc_d_panel_typing");
    type_text(&mut h, "*foo");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "calc_e_panel_refused");
}

/// 動的入力がオフのときの、画面下の欄の答え。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_calc_without_dynamic_input() {
    let mut h = harness();
    h.key_press(egui::Key::F12);
    h.run_steps(STEPS);
    for text in ["L", "0,0", "1200-45*2"] {
        type_text(&mut h, text);
        if text != "1200-45*2" {
            h.key_press(egui::Key::Enter);
        }
        h.run_steps(STEPS);
    }
    shot(&mut h, "calc_f_bottom_field");
}
