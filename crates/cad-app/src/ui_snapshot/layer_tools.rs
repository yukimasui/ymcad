//! レイヤを図形から操作するところ（Issue #133、ADR-0071）の見た目。
//!
//! `target/ui-snapshots/layer_tools_*.png` に撮る。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, Geometry};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::{harness, hover, shot, type_text, CANVAS_CENTER, STEPS};
use crate::app::CadApp;

/// 色の違うレイヤ 12 枚と、レイヤごとに横の線 1 本。
fn plan() -> Harness<'static, CadApp> {
    let mut h = harness();
    let names = [
        "A-壁",
        "A-柱",
        "A-建具",
        "A-家具",
        "E-ｺﾝｾﾝﾄ",
        "E-照明",
        "P-給水",
        "P-排水",
        "S-梁",
        "寸法",
        "文字",
    ];
    let (doc, _) = h.state_mut().parts_mut();
    for (name, color) in names.into_iter().zip(1..) {
        let add = AddLayer::new(name, AciColor(color % 7 + 1));
        doc.apply(Box::new(add)).expect("レイヤ");
    }
    let layers: Vec<_> = doc.layers().iter().map(|(id, _)| id).collect();
    let mut y = 60.0;
    for layer in layers {
        let line = Line::new(Point2::new(60.0, y), Point2::new(220.0, y));
        let line = Entity::new(Geometry::Line(line), layer);
        doc.apply(Box::new(AddEntities::one("LINE", line)))
            .expect("線");
        y += 14.0;
    }
    hover(&mut h, CANVAS_CENTER);
    h
}

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
}

fn on(h: &Harness<'_, CadApp>, nth: u32) -> egui::Pos2 {
    let y = 60.0 + 14.0 * f64::from(nth);
    h.state().viewport().model_to_screen(Point2::new(100.0, y))
}

fn click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    h.hover_at(pos);
    h.drag_at(pos);
    h.drop_at(pos);
    h.run_steps(STEPS);
}

/// 図形の上の右クリックのメニューと、絞った後（下に隠れている枚数、押したメニュー）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_tools_menu_and_status() {
    let mut h = plan();
    let at = on(&h, 4);
    right_click(&mut h, at);
    shot(&mut h, "layer_tools_menu");
    let at = h.get_by_label("このレイヤだけ表示").rect().center();
    click(&mut h, at);
    hover(&mut h, CANVAS_CENTER);
    shot(&mut h, "layer_tools_isolated");
    let at = h.get_by_label_contains("枚を非表示）").rect().center();
    click(&mut h, at);
    shot(&mut h, "layer_tools_status_menu");
}

/// LAYOFF で図形に乗せたところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_tools_layoff() {
    let mut h = plan();
    run(&mut h, "LO");
    let at = on(&h, 5);
    hover(&mut h, at);
    shot(&mut h, "layer_tools_layoff");
}

/// レイヤの欄の一覧の下のボタン。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_tools_list() {
    let mut h = plan();
    let at = h.get_by_label("現在レイヤ: 0").rect().center();
    click(&mut h, at);
    shot(&mut h, "layer_tools_list");
}

/// レイヤパネルの絞り込みと、行の右クリック。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_tools_panel() {
    let mut h = plan();
    run(&mut h, "LA");
    let row = h.get_by_label("絞り込み:").rect();
    click(&mut h, egui::pos2(row.right() + 40.0, row.center().y));
    type_text(&mut h, "こんせんと");
    shot(&mut h, "layer_tools_filter");
    let at = h.get_by_label("E-ｺﾝｾﾝﾄ").rect().center();
    right_click(&mut h, at);
    shot(&mut h, "layer_tools_row_menu");
}

/// レイヤの多い図面。パネルの上下の行は動かず、下の端まで送っても見えている。隠れているレイヤの一覧も送れる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_tools_many_layers() {
    let mut h = plan();
    let (doc, _) = h.state_mut().parts_mut();
    for n in 1..60 {
        let add = AddLayer::new(format!("設備-{n:02}"), AciColor(3));
        doc.apply(Box::new(add)).expect("レイヤ");
    }
    let at = on(&h, 4);
    click(&mut h, at);
    run(&mut h, "LA");
    shot(&mut h, "layer_tools_many_panel");
    let row = h.get_by_label("絞り込み:").rect();
    h.hover_at(row.center_bottom() + egui::vec2(0.0, 40.0));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    shot(&mut h, "layer_tools_many_panel_end");
    run(&mut h, "LAYISO");
    let at = h.get_by_label_contains("枚を非表示）").rect().center();
    click(&mut h, at);
    shot(&mut h, "layer_tools_many_status_menu");
}
