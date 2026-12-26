//! コマンドとキーの一覧（Issue #134）の見た目。

use super::{harness, hover, press, shot, type_text, STEPS};

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_help_window() {
    let mut h = harness();
    hover(&mut h, egui::pos2(200.0, 300.0));
    press(&mut h, egui::Key::F1);
    type_text(&mut h, "丸");
    shot(&mut h, "help_search");
    press(&mut h, egui::Key::Escape);
    // 描いている途中に、小さい窓で。
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    press(&mut h, egui::Key::F1);
    shot(&mut h, "help_midway_800");
    // 明るい画面で、キーの一覧。
    h.set_size(egui::vec2(1280.0, 800.0));
    h.ctx.set_theme(egui::Theme::Light);
    h.run_steps(STEPS);
    let keys = {
        use egui_kittest::kittest::Queryable as _;
        h.get_by_label("キー ↓").rect().center()
    };
    super::click(&mut h, keys);
    shot(&mut h, "help_keys_light");
}
