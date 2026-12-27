//! 2 回のクリックで囲む途中（Issue #143）の見た目。

use super::{click, harness, hover, shot, type_text, STEPS};

/// 選択の窓・コマンドの「図形を選ぶ」段階の交差窓・始めた直後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_two_clicks() {
    let mut h = harness();
    let (doc, _) = h.state_mut().parts_mut();
    super::select_all::draw(doc);
    h.run_steps(STEPS);
    let (left, right) = (egui::pos2(420.0, 260.0), egui::pos2(820.0, 560.0));
    click(&mut h, left);
    shot(&mut h, "two_clicks_a_just_started");
    hover(&mut h, right);
    shot(&mut h, "two_clicks_b_window");
    // 右下の隅では、案内がカーソルの左上へ回る。
    hover(&mut h, egui::pos2(1000.0, 670.0));
    shot(&mut h, "two_clicks_d_guide_in_the_corner");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    type_text(&mut h, "MOVE");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    click(&mut h, right);
    hover(&mut h, left);
    shot(&mut h, "two_clicks_c_crossing_in_a_command");
}
