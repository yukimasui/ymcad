//! OFFSET（Issue #122）の見た目。

use super::{click, harness, hover, press, shot, type_text, CadApp};
use egui_kittest::Harness;

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// L 字の部屋と円弧の付いた形で、置く前の形・距離の欄・形が残らない理由・リボンのボタンを見る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_offset() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    run(&mut h, "PL");
    for (x, y) in [(300.0, 200.0), (760.0, 200.0), (760.0, 480.0)] {
        click(&mut h, egui::pos2(x, y));
    }
    for (x, y) in [(560.0, 480.0), (560.0, 340.0)] {
        click(&mut h, egui::pos2(x, y));
    }
    click(&mut h, egui::pos2(300.0, 340.0));
    run(&mut h, "C");
    run(&mut h, "O");
    hover(&mut h, egui::pos2(300.0, 270.0));
    shot(&mut h, "offset_a_pick");
    click(&mut h, egui::pos2(300.0, 270.0));
    hover(&mut h, egui::pos2(330.0, 270.0));
    shot(&mut h, "offset_b_first_passes_the_cursor");
    click(&mut h, egui::pos2(330.0, 270.0));
    run(&mut h, "G");
    click(&mut h, egui::pos2(300.0, 270.0));
    hover(&mut h, egui::pos2(280.0, 270.0));
    type_text(&mut h, "60");
    shot(&mut h, "offset_c_typed_outside_round");
    press(&mut h, egui::Key::Escape);
    hover(&mut h, egui::pos2(400.0, 270.0));
    type_text(&mut h, "400");
    shot(&mut h, "offset_d_nothing_remains");
}
