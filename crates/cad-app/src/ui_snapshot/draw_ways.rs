//! 作図の描き方（Issue #129、ADR-0086）の見た目。途中の形がカーソルに付いて見えることを見る。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp};

fn at(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport().model_to_screen(Point2::new(x, y))
}

fn click_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    click(h, pos);
}

fn shot_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64, name: &str) {
    let pos = at(h, x, y);
    hover(h, pos);
    shot(h, name);
}

fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// 角（L 字）と円。接する相手にする。
fn with_corner() -> Harness<'static, CadApp> {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in ["L", "20,60", "220,60", ""] {
        enter(&mut h, text);
    }
    for text in ["L", "40,40", "40,240", ""] {
        enter(&mut h, text);
    }
    for text in ["C", "170,170", "30"] {
        enter(&mut h, text);
    }
    h
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_draw_ways_circle() {
    let mut h = with_corner();
    enter(&mut h, "C");
    shot_at(&mut h, 120.0, 120.0, "draw_ways_circle_options");
    enter(&mut h, "3P");
    enter(&mut h, "60,90");
    enter(&mut h, "100,140");
    shot_at(&mut h, 130.0, 100.0, "draw_ways_circle_3p");
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "C");
    enter(&mut h, "TTR");
    click_at(&mut h, 120.0, 60.0);
    shot_at(&mut h, 40.0, 130.0, "draw_ways_ttr_second");
    click_at(&mut h, 40.0, 130.0);
    shot_at(&mut h, 95.0, 105.0, "draw_ways_ttr_radius");
    type_text(&mut h, "25");
    shot(&mut h, "draw_ways_ttr_typed");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "C");
    enter(&mut h, "TTT");
    click_at(&mut h, 120.0, 60.0);
    click_at(&mut h, 40.0, 130.0);
    shot_at(&mut h, 149.0, 149.0, "draw_ways_ttt");
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_draw_ways_arc() {
    let mut h = with_corner();
    enter(&mut h, "A");
    shot_at(&mut h, 120.0, 120.0, "draw_ways_arc_options");
    enter(&mut h, "C");
    enter(&mut h, "120,120");
    shot_at(&mut h, 170.0, 110.0, "draw_ways_arc_start");
    click_at(&mut h, 170.0, 110.0);
    shot_at(&mut h, 90.0, 170.0, "draw_ways_arc_sweep");
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "A");
    enter(&mut h, "E");
    enter(&mut h, "80,100");
    enter(&mut h, "180,100");
    shot_at(&mut h, 130.0, 150.0, "draw_ways_arc_ends");
    press(&mut h, egui::Key::Escape);

    // 縦線をもう 1 本引いて、その終わりから続ける。
    for text in ["L", "80,80", "120,120", ""] {
        enter(&mut h, text);
    }
    enter(&mut h, "A");
    press(&mut h, egui::Key::Enter);
    shot_at(&mut h, 190.0, 100.0, "draw_ways_arc_continue");
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_draw_ways_rectangle() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    enter(&mut h, "REC");
    shot_at(&mut h, 60.0, 80.0, "draw_ways_rec_options");
    enter(&mut h, "60,80");
    shot_at(&mut h, 160.0, 160.0, "draw_ways_rec_fields");
    type_text(&mut h, "120");
    shot(&mut h, "draw_ways_rec_width_typed");
    press(&mut h, egui::Key::Tab);
    shot(&mut h, "draw_ways_rec_width_locked");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "REC");
    enter(&mut h, "C");
    enter(&mut h, "130,140");
    shot_at(&mut h, 190.0, 180.0, "draw_ways_rec_center");
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "REC");
    enter(&mut h, "R");
    enter(&mut h, "70,80");
    enter(&mut h, "170,120");
    shot_at(&mut h, 120.0, 170.0, "draw_ways_rec_tilted");
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_draw_ways_polygon() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    type_text(&mut h, "POL");
    shot(&mut h, "draw_ways_pol_suggest");
    press(&mut h, egui::Key::Enter);
    shot_at(&mut h, 130.0, 140.0, "draw_ways_pol_sides");
    click_at(&mut h, 130.0, 140.0);
    shot_at(&mut h, 180.0, 170.0, "draw_ways_pol_inside");
    enter(&mut h, "C");
    shot(&mut h, "draw_ways_pol_outside");
    type_text(&mut h, "50");
    shot(&mut h, "draw_ways_pol_typed");
    for _ in 0..3 {
        press(&mut h, egui::Key::Escape);
    }
    enter(&mut h, "POL");
    enter(&mut h, "5");
    enter(&mut h, "E");
    enter(&mut h, "100,90");
    shot_at(&mut h, 160.0, 100.0, "draw_ways_pol_edge");
}
