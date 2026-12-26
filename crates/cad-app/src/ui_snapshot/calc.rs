//! 数値を打つ所での計算（Issue #135）の見た目。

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
