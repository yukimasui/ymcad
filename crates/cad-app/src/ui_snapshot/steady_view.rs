//! 画面下の履歴と、長い知らせの札（ADR-0059）。

use super::{click, harness, hover, press, shot, type_text, CANVAS_CENTER, STEPS};
use crate::test_util::{write_dxf_with_shapes, TempDir};

/// 履歴が増えても 3 行のまま。境目に乗せたところ。1280×800 と 800×600。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_history_rows() {
    let mut h = harness();
    shot(&mut h, "history_a_start_1280");
    hover(&mut h, CANVAS_CENTER);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    for (x, y) in [
        (300.0, 250.0),
        (700.0, 250.0),
        (700.0, 500.0),
        (300.0, 500.0),
    ] {
        click(&mut h, egui::pos2(x, y));
    }
    press(&mut h, egui::Key::Escape);
    type_text(&mut h, "NANIKA");
    press(&mut h, egui::Key::Enter);
    shot(&mut h, "history_b_many_lines_1280");
    press(&mut h, egui::Key::F2);
    shot(&mut h, "history_f_whole_1280");
    press(&mut h, egui::Key::F2);
    let (rect, _) = h.state_mut().parts_mut().1.cmdline.history_drawn();
    hover(&mut h, rect.center_top() - egui::vec2(0.0, 2.0));
    shot(&mut h, "history_c_edge_hovered_1280");
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    shot(&mut h, "history_d_many_lines_800");
    press(&mut h, egui::Key::F12);
    shot(&mut h, "history_e_dynamic_off_800");
}

/// 何行もの注意が出る DXF を開いたところ。1280×800 と 800×600。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_long_notice() {
    let dir = TempDir::new("long_notice_shot");
    let path = dir.join("板.dxf");
    write_dxf_with_shapes(&path);
    for (size, name) in [
        (egui::vec2(1280.0, 800.0), "notice_a_opened_1280"),
        (egui::vec2(800.0, 600.0), "notice_b_opened_800"),
    ] {
        let mut h = harness();
        h.set_size(size);
        h.run_steps(STEPS);
        h.state_mut().open_path(&path);
        h.run_steps(40);
        shot(&mut h, name);
    }
}
