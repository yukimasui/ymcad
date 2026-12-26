//! 測る（DIST。Issue #126）の見た目。

use super::{click, harness, hover, shot, type_text, STEPS};

/// 2 区間を測り終え、3 つ目を動かしている途中。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_measure() {
    let mut h = harness();
    let (doc, _) = h.state_mut().parts_mut();
    super::select_all::draw(doc);
    h.run_steps(STEPS);
    type_text(&mut h, "DI");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    click(&mut h, egui::pos2(300.0, 500.0));
    click(&mut h, egui::pos2(560.0, 440.0));
    click(&mut h, egui::pos2(600.0, 260.0));
    hover(&mut h, egui::pos2(840.0, 330.0));
    shot(&mut h, "measure_dist");
    // 右の端でも、合計まで読める。
    hover(&mut h, egui::pos2(1200.0, 330.0));
    shot(&mut h, "measure_dist_at_the_edge");
    // 小さい画面の下の端。入力欄は上へ回る。
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    for (y, name) in [(450.0, "bottom"), (478.0, "very_bottom"), (112.0, "top")] {
        hover(&mut h, egui::pos2(380.0, y));
        shot(&mut h, &format!("measure_dist_small_{name}"));
    }
}
