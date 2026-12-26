//! FILLET の 2 本目に乗せたときの見た目（Issue #123、ADR-0081）。

use cad_core::geom::Point2;

use super::{click, harness, hover, press, shot, type_text, CadApp, STEPS};
use egui_kittest::Harness;

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// 図面の点の画面座標。履歴が増えると作図領域が縮むので、使う直前に取る。
fn at(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport().model_to_screen(Point2::new(x, y))
}

fn point(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    hover(h, pos);
}

fn pick(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    click(h, pos);
}

/// 矩形の角・別々の線・`Shift` で角をつなぐ・収まらない理由・1 本目の印・全部の角。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_corners() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in ["REC", "20,130", "170,240", "L", "210,235", "270,235", ""] {
        run(&mut h, text);
    }
    for text in ["L", "300,205", "300,125", "", "F", "R", "25"] {
        run(&mut h, text);
    }
    pick(&mut h, 90.0, 240.0);
    point(&mut h, 170.0, 190.0);
    shot(&mut h, "corners_a_rectangle");
    pick(&mut h, 170.0, 190.0);

    pick(&mut h, 240.0, 235.0);
    point(&mut h, 300.0, 160.0);
    shot(&mut h, "corners_b_two_lines");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    h.run_steps(STEPS);
    shot(&mut h, "corners_c_shift");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(STEPS);

    run(&mut h, "R");
    run(&mut h, "900");
    point(&mut h, 300.0, 160.0);
    shot(&mut h, "corners_d_too_large");
    // 断られた後、離れても 1 本目の印は残る。
    pick(&mut h, 300.0, 160.0);
    point(&mut h, 20.0, 180.0);
    shot(&mut h, "corners_e_first_stays_marked");
    for text in ["P", "R", "60"] {
        run(&mut h, text);
    }
    point(&mut h, 90.0, 130.0);
    shot(&mut h, "corners_f_some");
    for text in ["", "CHA", "D", "20", "15", "P"] {
        run(&mut h, text);
    }
    point(&mut h, 90.0, 130.0);
    shot(&mut h, "corners_g_chamfer_all");
}

/// 平行な 2 本の半円・選んでから始めた矩形・右の端に出る理由（Issue #153）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_corners_without_clicks() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in ["L", "60,60", "200,60", "", "L", "90,110", "170,110", ""] {
        run(&mut h, text);
    }
    for text in ["REC", "60,150", "200,240", "F"] {
        run(&mut h, text);
    }
    pick(&mut h, 180.0, 60.0);
    point(&mut h, 160.0, 110.0);
    shot(&mut h, "corners_h_half_circle");
    press(&mut h, egui::Key::Escape);

    pick(&mut h, 130.0, 240.0);
    for text in ["F", "R", "30"] {
        run(&mut h, text);
    }
    shot(&mut h, "corners_i_chosen");
    press(&mut h, egui::Key::Escape);

    let edge = h
        .state()
        .viewport()
        .screen_to_model(egui::pos2(960.0, 300.0));
    let x = format!("{},{}", edge.x, edge.y);
    for text in ["C", &x, "5", "TR"] {
        run(&mut h, text);
    }
    point(&mut h, edge.x + 5.0, edge.y);
    shot(&mut h, "corners_j_reason_at_the_right");
}
