//! 並べる・合わせるコマンドの見た目（Issue #129、ADR-0088）。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Line, Point2};
use cad_core::text::Text;
use cad_core::{AciColor, Entity, Geometry, LayerId};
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

/// 主ボタンを押すか、離す。
fn button(h: &mut Harness<'_, CadApp>, pos: egui::Pos2, pressed: bool) {
    hover(h, pos);
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(super::STEPS);
}

/// 縦横に並べる: 次の 1 個の位置・端の位置・多いときの枠。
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

/// 見た目を写す: 元を指す・相手に乗せる・囲む・写した後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_matchprop() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    let (doc, _) = h.state_mut().parts_mut();
    let add = AddLayer::new("A-壁", AciColor::RED);
    doc.apply(Box::new(add)).expect("レイヤ");
    let wall = doc.layers().by_name("A-壁").expect("ある");
    let line = |y: f64| Geometry::Line(Line::new(Point2::new(40.0, y), Point2::new(160.0, y)));
    let text =
        |y: f64, height| Geometry::Text(Text::new(Point2::new(200.0, y), height, "居間 12 帖"));
    let mut entities = vec![Entity::new(text(180.0, 16.0), wall)];
    entities.extend([50.0, 75.0, 100.0].map(|y| Entity::new(line(y), LayerId::ZERO)));
    entities.push(Entity::new(text(90.0, 6.0), LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("図形");
    all(&mut h, &["MA"]);
    point(&mut h, 205.0, 182.0);
    shot(&mut h, "match_a_source");
    pick(&mut h, 205.0, 182.0);
    point(&mut h, 202.0, 93.0);
    shot(&mut h, "match_b_target");
    let (from, to) = (at(&h, 110.0, 110.0), at(&h, 60.0, 65.0));
    button(&mut h, from, true);
    hover(&mut h, to);
    shot(&mut h, "match_c_window");
    button(&mut h, to, false);
    shot(&mut h, "match_d_done");
}

/// 相手に合わせる: 1 組目・2 組目・大きさも。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_align() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    all(&mut h, &["L", "150,60", "260,170", ""]);
    all(&mut h, &["REC", "30,60", "90,90"]);
    pick(&mut h, 60.0, 90.0);
    all(&mut h, &["AL", "30,60"]);
    point(&mut h, 170.0, 80.0);
    shot(&mut h, "align_a_first");
    pick(&mut h, 170.0, 80.0);
    all(&mut h, &["90,60"]);
    point(&mut h, 250.0, 160.0);
    shot(&mut h, "align_b_second");
    all(&mut h, &["S"]);
    shot(&mut h, "align_c_size");
}

/// 今の向き・長さから決める: 2 点目・新しい角度・新しい長さ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_reference() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    all(&mut h, &["PL", "60,60", "160,110", "145,140", "45,90", "C"]);
    all(&mut h, &["RO", "ALL", "", "60,60"]);
    shot(&mut h, "reference_a_rotate");
    all(&mut h, &["R", "60,60"]);
    point(&mut h, 160.0, 110.0);
    shot(&mut h, "reference_b_second_point");
    pick(&mut h, 160.0, 110.0);
    type_text(&mut h, "0");
    shot(&mut h, "reference_c_new_angle");
    press(&mut h, egui::Key::Enter);
    all(&mut h, &["SC", "60,60", "R", "60,60", "160,60"]);
    point(&mut h, 230.0, 60.0);
    shot(&mut h, "reference_d_new_length");
}
