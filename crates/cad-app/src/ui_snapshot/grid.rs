//! グリッドの表示と吸い付き（Issue #134）の見た目。

use super::{click, harness, hover, press, shot, type_text, STEPS};

/// 吸い付きながら線を引いている途中。印と、ステータスバーの間隔。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_grid_snap() {
    let mut h = harness();
    press(&mut h, egui::Key::F9);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    click(&mut h, egui::pos2(403.0, 402.0));
    hover(&mut h, egui::pos2(655.0, 338.0));
    shot(&mut h, "grid_snap");
    // グリッドを消し、狭い窓で。
    press(&mut h, egui::Key::F7);
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    hover(&mut h, egui::pos2(655.0, 338.0));
    shot(&mut h, "grid_snap_hidden_800");
}

/// 円の半径を、中心から斜めに指している途中。半径は間隔の倍数で、印は円の上に出る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_grid_radius() {
    let mut h = harness();
    press(&mut h, egui::Key::F9);
    type_text(&mut h, "C");
    press(&mut h, egui::Key::Enter);
    click(&mut h, egui::pos2(503.0, 402.0));
    hover(&mut h, egui::pos2(598.0, 331.0));
    shot(&mut h, "grid_radius");
}
