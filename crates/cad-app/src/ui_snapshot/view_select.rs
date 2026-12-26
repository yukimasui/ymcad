//! 見たい所へ寄る・同じものを選ぶ（Issue #119）の見た目。

use super::context_menu::right_click;
use super::{click, harness, hover, shot, type_text, STEPS};

/// ZOOM の窓を引いている途中と、選択待ちのヒント（`P`・`L`）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_view_select() {
    let mut h = harness();
    let (doc, _) = h.state_mut().parts_mut();
    super::select_all::draw(doc);
    h.run_steps(STEPS);
    type_text(&mut h, "Z");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    click(&mut h, egui::pos2(500.0, 300.0));
    hover(&mut h, egui::pos2(760.0, 480.0));
    shot(&mut h, "view_select_a_zoom_window");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    type_text(&mut h, "MOVE");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "view_select_b_waiting_for_a_selection");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Num1);
    h.run_steps(STEPS);
    let all = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    h.key_press_modifiers(all, egui::Key::A);
    h.run_steps(STEPS);
    right_click(&mut h, egui::pos2(640.0, 600.0));
    shot(&mut h, "view_select_c_menu_and_narrow_buttons");
}
