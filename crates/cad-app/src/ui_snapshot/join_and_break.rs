//! 線をつなぐ・切るコマンドの見た目（Issue #129、ADR-0087）。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::{harness, hover, press, shot, type_text, CadApp};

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

/// つなぐ: 離れた角に印が付き、`F` でつながる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_join() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for (a, b) in [
        ("60,130", "214,130"),
        ("220,134", "220,220"),
        ("220,220", "60,220"),
        ("60,220", "60,130.5"),
    ] {
        for text in ["L", a, b, ""] {
            run(&mut h, text);
        }
    }
    for text in ["J", "ALL", ""] {
        run(&mut h, text);
    }
    point(&mut h, 280.0, 180.0);
    shot(&mut h, "join_a_gaps");
    run(&mut h, "F");
    shot(&mut h, "join_b_bridged");
    run(&mut h, "");
    shot(&mut h, "join_c_done");
}
