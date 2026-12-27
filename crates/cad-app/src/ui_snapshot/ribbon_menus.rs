//! リボンのボタンのメニュー（Issue #159、ADR-0091）の見た目。

use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{click, harness, hover, ribbon_tab, shot, CadApp, STEPS};
use crate::ribbon::{layout, menu_label};

fn open_menu(h: &mut Harness<'_, CadApp>, name: &str) {
    let label = menu_label(name);
    let arrow = h.get_by_role_and_label(egui::accesskit::Role::Button, &label);
    let at = arrow.rect().center();
    click(h, at);
    h.run_steps(STEPS);
}

/// 800・1280・1920 幅の、ふだんの並びと、開いたメニュー。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_ribbon_menus() {
    for width in [800.0, 1280.0, 1920.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 480.0));
        h.run_steps(STEPS);
        shot(&mut h, &format!("ribbon_menus_{width}"));
        for menu in layout::MENUS {
            let is_wanted = match menu.button {
                "CIRCLE" => true,
                "ARC" | "RECTANGLE" => width < 1000.0,
                _ => width > 1000.0,
            };
            if !is_wanted {
                continue;
            }
            open_menu(&mut h, menu.button);
            let label = menu_label(menu.button);
            let below = h.state().ribbon().probe().rect.expect("リボン").bottom();
            let arrow = h.get_by_role_and_label(egui::accesskit::Role::Button, &label);
            let row = egui::pos2(arrow.rect().left() - 40.0, below - 2.0);
            hover(&mut h, row);
            h.run_steps(40);
            shot(
                &mut h,
                &format!("ribbon_menu_{}_{width}", menu.button.to_lowercase()),
            );
            h.key_press(egui::Key::Escape);
            h.run_steps(STEPS);
        }
    }
}

/// メニューの中のコマンドを始めた後は、▾ に色が付く。「表示・ファイル」の書き出し。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_ribbon_menu_command_running() {
    let mut h = harness();
    open_menu(&mut h, "RECTANGLE");
    let at = h.get_by_label_contains("正多角形").rect().center();
    click(&mut h, at);
    hover(&mut h, egui::pos2(500.0, 300.0));
    shot(&mut h, "ribbon_menu_running");
    ribbon_tab(&mut h, "表示・ファイル");
    h.run_steps(STEPS);
    shot(&mut h, "ribbon_menu_view_file");
}

/// ボタンの説明に、メニューの中身が出る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_ribbon_menu_tooltip() {
    let mut h = harness();
    for name in ["CIRCLE", "TRIM"] {
        let at = super::ribbon_button_rect(&h, name).center();
        hover(&mut h, at);
        h.run_steps(60);
        shot(
            &mut h,
            &format!("ribbon_menu_tooltip_{}", name.to_lowercase()),
        );
    }
}
