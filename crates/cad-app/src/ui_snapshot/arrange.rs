//! 並べる・合わせるコマンドの見た目（Issue #129、ADR-0088）。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp};

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn all(h: &mut Harness<'_, CadApp>, texts: &[&str]) {
    for text in texts {
        run(h, text);
    }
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

/// 縦横に並べる: 隣の位置・端の位置・多いときの枠。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_array_grid() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    all(&mut h, &["REC", "20,60", "40,75", "C", "30,67.5", "5"]);
    all(&mut h, &["AR", "ALL", "", "20,60"]);
    point(&mut h, 55.0, 90.0);
    shot(&mut h, "array_a_spacing");
    pick(&mut h, 55.0, 90.0);
    point(&mut h, 200.0, 150.0);
    shot(&mut h, "array_b_grid");
    pick(&mut h, 200.0, 150.0);
    shot(&mut h, "array_c_done");
    all(&mut h, &["UNDO", "AR", "20,60", "@0.5,0.5"]);
    point(&mut h, 220.0, 200.0);
    shot(&mut h, "array_d_many");
}

/// 円形に並べる: 1 周・角度を決めて・回さない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_array_ring() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    all(&mut h, &["REC", "200,125", "230,135"]);
    all(&mut h, &["AR", "ALL", "", "P", "150,130"]);
    point(&mut h, 190.0, 165.0);
    shot(&mut h, "array_e_ring");
    all(&mut h, &["A"]);
    point(&mut h, 90.0, 140.0);
    shot(&mut h, "array_f_sweep");
    all(&mut h, &["180", "T"]);
    type_text(&mut h, "5");
    shot(&mut h, "array_g_typed_upright");
}

/// COPY の等間隔: 次の 1 個の位置から・最後の 1 個の位置までを等分。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_copy_row() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    all(&mut h, &["REC", "20,60", "40,75"]);
    all(&mut h, &["CO", "ALL", "", "20,60"]);
    shot(&mut h, "copy_a_target");
    all(&mut h, &["A", "@35,0"]);
    point(&mut h, 200.0, 70.0);
    shot(&mut h, "copy_b_next");
    all(&mut h, &["F"]);
    type_text(&mut h, "4");
    shot(&mut h, "copy_c_last_typed");
}
