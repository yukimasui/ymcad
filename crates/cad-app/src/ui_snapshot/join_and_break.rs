//! 線をつなぐ・切るコマンドの見た目（Issue #129、ADR-0087）。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp};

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
    for text in ["U", "SELECTALL", "J"] {
        run(&mut h, text);
    }
    shot(&mut h, "join_d_remembered");
}

fn pick(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    click(h, pos);
}

/// 切る: 線の途中を消す・円の反対側・1 点で分ける所・切れない図形。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_break() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in ["L", "20,220", "270,220", "", "C", "90,150", "40"] {
        run(&mut h, text);
    }
    for text in [
        "PL", "180,110", "260,110", "260,190", "", "XL", "H", "240,70",
    ] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    run(&mut h, "BR");
    pick(&mut h, 90.0, 220.0);
    point(&mut h, 170.0, 205.0);
    shot(&mut h, "break_a_line");
    pick(&mut h, 170.0, 220.0);
    pick(&mut h, 130.0, 150.0);
    point(&mut h, 92.0, 196.0);
    shot(&mut h, "break_b_circle");
    run(&mut h, "R");
    shot(&mut h, "break_c_other_side");
    pick(&mut h, 90.0, 190.0);
    run(&mut h, "S");
    point(&mut h, 260.0, 140.0);
    shot(&mut h, "break_d_split");
    point(&mut h, 200.0, 70.0);
    shot(&mut h, "break_e_refused");
}

/// T 字のそばを指す: 吸い付いていても、指した壁が光って切れる。切れないときは理由が出る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_break_at_a_joint() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in [
        "L", "40,180", "240,180", "", "L", "140,180", "140,60", "", "BR",
    ] {
        run(&mut h, text);
    }
    let beside = at(&h, 140.0, 180.0) + egui::vec2(8.0, 0.0);
    hover(&mut h, beside);
    shot(&mut h, "break_f_joint");
    click(&mut h, beside);
    point(&mut h, 200.0, 140.0);
    shot(&mut h, "break_g_held");
    type_text(&mut h, "900");
    shot(&mut h, "break_h_too_long");
}

/// 長さを変える: カーソルで伸ばす・手前の辺まで縮める・足す長さを決めて指す・寸法が付いてくる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_lengthen() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    for text in [
        "L", "20,220", "160,220", "", "DIM", "20,220", "160,220", "90,240",
    ] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    for text in ["PL", "20,100", "140,100", "140,160", "", "LEN"] {
        run(&mut h, text);
    }
    pick(&mut h, 150.0, 220.0);
    point(&mut h, 200.0, 205.0);
    shot(&mut h, "lengthen_a_grow");
    pick(&mut h, 200.0, 205.0);
    pick(&mut h, 140.0, 150.0);
    point(&mut h, 90.0, 102.0);
    shot(&mut h, "lengthen_b_back_along");
    press(&mut h, egui::Key::Escape);
    for text in ["LEN", "D", "-30"] {
        run(&mut h, text);
    }
    point(&mut h, 40.0, 100.0);
    shot(&mut h, "lengthen_c_by_value");
}
