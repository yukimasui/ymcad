//! 何もしていない間は描き直さない（CPU と電池を使わない）。
//!
//! 入力欄のカーソルの点滅だけは、本物の画面では 1 秒に数回描き直す（テストでは点滅しない）。

use std::time::Duration;

use cad_core::command::AddLayer;
use cad_core::AciColor;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::{ctrl, draw_a_line};
use super::{app, app_with_dynamic, click, hover, press, settle, type_text, CadApp, P1, P2};

/// 最後のフレームで、ウィンドウに出した指示。
fn commands(h: &Harness<'_, CadApp>) -> Vec<egui::ViewportCommand> {
    h.output().viewport_output[&egui::ViewportId::ROOT]
        .commands
        .clone()
}

/// 操作が済んで落ち着いた後、次の描き直しを頼んでいないこと。
fn assert_rests(h: &mut Harness<'_, CadApp>, when: &str) {
    settle(h);
    for _ in 0..3 {
        h.step();
        let delay = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(delay, Duration::MAX, "{when}: {:?}", h.ctx.repaint_causes());
    }
}

#[test]
fn nothing_is_repainted_while_idle() {
    let mut h = app();
    assert_rests(&mut h, "起動した後");
    hover(&mut h, P1);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    click(&mut h, P1);
    hover(&mut h, P2);
    assert_rests(&mut h, "2 点目を待っている間");
    press(&mut h, egui::Key::Escape);

    draw_a_line(&mut h);
    for panel in ["LAYER", "PROPERTIES", "COMPONENTS"] {
        type_text(&mut h, panel);
        press(&mut h, egui::Key::Enter);
    }
    ctrl(&mut h, egui::Key::A);
    assert_rests(&mut h, "選んで、パネルを出した後");
}

/// 作図領域が縮んで、カーソルがその外になったら、ステータスバーの座標も消してから休む。
#[test]
fn the_shown_coordinates_follow_the_canvas_before_resting() {
    for dynamic in [false, true] {
        let mut h = app_with_dynamic(dynamic);
        let edge = h.state().viewport.rect().center_bottom() - egui::vec2(0.0, 5.0);
        hover(&mut h, edge);
        assert!(h.state().cursor_model.is_some(), "前提");
        h.state_mut().session.cmdline.set_history_rows(6);
        h.step();
        h.run(); // 本物の画面と同じく、頼まれている間だけ描く
        assert_eq!(h.state().cursor_model, None, "前提: 作図領域が縮んだ");
        let width = h.state().coord_width;
        let coords = format!("X {:>width$}  Y {:>width$}", "-", "-");
        assert!(
            h.query_by_label(&coords).is_some(),
            "動的入力 {dynamic}: {coords}"
        );
    }
}

/// タイトルは、変わったときに 1 回だけ付け替える（送るたびに egui が描き直しを頼む）。
#[test]
fn the_title_is_sent_only_when_it_changes() {
    let mut h = app();
    h.step();
    assert!(commands(&h).is_empty(), "{:?}", commands(&h));
    let layer = AddLayer::new("壁", AciColor::RED);
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(layer)).expect("足せる");
    h.step();
    let title = "*名称未設定 — ymcad".to_owned();
    assert_eq!(commands(&h), [egui::ViewportCommand::Title(title)]);
    h.step();
    assert!(commands(&h).is_empty(), "{:?}", commands(&h));
}
