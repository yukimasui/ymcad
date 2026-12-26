//! リボンのボタンのメニュー（Issue #159、ADR-0091）。

use egui_kittest::kittest::Queryable as _;

use super::redo_ids::run;
use super::*;
use crate::ribbon::layout::{MenuItem, MENUS, TABS};
use crate::ribbon::menu_label;
use crate::session::step_back_tests::state;

/// ホームが全部見えるアプリ。
fn wide() -> Harness<'static, CadApp> {
    let mut h = app();
    h.set_size(egui::vec2(1280.0, SCREEN.y));
    settle(&mut h);
    h
}

fn is_open(h: &Harness<'_, CadApp>) -> bool {
    egui::Popup::is_any_open(&h.ctx)
}

/// `name` のボタンのメニューを ▾ で開く。
fn open_menu(h: &mut Harness<'_, CadApp>, name: &str) {
    let at = h
        .get_by_role_and_label(egui::accesskit::Role::Button, &menu_label(name))
        .rect();
    click(h, at.center());
    settle(h);
    assert!(is_open(h), "{name}");
}

fn pick(h: &mut Harness<'_, CadApp>, label: &str) {
    let at = h.get_by_label_contains(label).rect().center();
    click(h, at);
    settle(h);
}

fn right_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    hover(h, pos);
    for pressed in [true, false] {
        frame(
            h,
            [egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    settle(h);
}

fn button_center(h: &Harness<'_, CadApp>, name: &str) -> egui::Pos2 {
    let button = ribbon_buttons(h).into_iter().find(|b| b.name == name);
    button.expect(name).rect.center()
}

/// 状態と、履歴に残った入力。
fn after(h: &Harness<'_, CadApp>) -> (Vec<String>, Vec<String>) {
    let app = h.state();
    (state(&app.session, &app.doc), input_lines(h))
}

/// **メニューのどの行も、同じ字を打つのと同じになる。** 1280 px では、横に送らずにどれも開ける。
#[test]
fn every_menu_item_is_the_same_as_typing_it() {
    for menu in MENUS {
        for item in menu.items {
            let (label, typed) = match *item {
                MenuItem::Command { name, label } => (label, vec![name]),
                MenuItem::Way { label, key } => (label, vec![menu.button, key]),
            };
            // 続ける円弧のために、線を 1 本引いておく。
            let start = || {
                let mut h = wide();
                run(&mut h, "LINE");
                click(&mut h, P1);
                click(&mut h, P2);
                press(&mut h, egui::Key::Enter);
                h
            };
            let mut by_menu = start();
            open_menu(&mut by_menu, menu.button);
            pick(&mut by_menu, label);
            assert!(!is_open(&by_menu), "{label}: 選んだら閉じる");

            let mut by_keys = start();
            for text in typed {
                type_text(&mut by_keys, text);
                press(&mut by_keys, egui::Key::Enter);
            }
            settle(&mut by_keys);
            assert_eq!(after(&by_menu), after(&by_keys), "{} {label}", menu.button);
            assert!(by_menu.state().session.has_active_tool(), "{label}: 始まる");
        }
    }
}

/// ▾ はボタンの中にあり、ボタンのまん中を押せば、今までどおりそのコマンドが始まる。
#[test]
fn the_button_itself_still_starts_its_command() {
    let mut h = wide();
    let menus = h.state().ribbon.probe().menus.clone();
    assert_eq!(menus.len(), MENUS.len());
    for (name, arrow) in menus {
        let button = ribbon_buttons(&h).into_iter().find(|b| b.name == name);
        let button = button.expect(name).rect;
        assert!(button.contains_rect(arrow), "{name}");
        assert!(!arrow.contains(button.center()), "{name}");
        press_ribbon(&mut h, name);
        assert!(!is_open(&h), "{name}");
        assert_eq!(input_lines(&h).last(), Some(&format!("> {name}")));
        press(&mut h, egui::Key::Escape);
    }
}

/// ボタンの右クリックでも開く。`Esc` は閉じるだけで、描きかけのコマンドは続く。
#[test]
fn a_right_click_opens_the_menu_and_escape_only_closes_it() {
    let mut h = wide();
    run(&mut h, "LINE");
    click(&mut h, P1);
    let at = button_center(&h, "CIRCLE");
    right_click(&mut h, at);
    assert!(is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    press(&mut h, egui::Key::Escape);
    settle(&mut h);
    assert!(!is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    // メニューの無いボタンでは、何も起きない。
    let at = button_center(&h, "XLINE");
    right_click(&mut h, at);
    assert!(!is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

/// 変換中は、選んでも何も始まらず、変換も続く。
#[test]
fn nothing_starts_while_composing() {
    let mut h = wide();
    run(&mut h, "LINE");
    click(&mut h, P1);
    frame(&mut h, [preedit("あ")]);
    settle(&mut h);
    let before = after(&h);
    open_menu(&mut h, "CIRCLE");
    pick(&mut h, "3 点");
    assert_eq!(after(&h), before);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

/// 幅 800 px でも、送れば全部のメニューが開ける。
#[test]
fn every_menu_can_be_opened_on_a_narrow_screen() {
    let mut h = app();
    h.set_size(egui::vec2(800.0, 600.0));
    settle(&mut h);
    let mut opened = std::collections::BTreeSet::new();
    for _ in 0..4 {
        let probe = h.state().ribbon.probe().clone();
        let hints = probe.hints.map(|r| r.expect("送れる"));
        for (name, arrow) in probe.menus {
            let is_free = hints[0].right() <= arrow.left() && arrow.right() <= hints[1].left();
            if is_free {
                open_menu(&mut h, name);
                opened.insert(name);
                press(&mut h, egui::Key::Escape);
                settle(&mut h);
            }
        }
        click(&mut h, hints[1].center());
        settle(&mut h);
    }
    assert_eq!(opened.len(), MENUS.len(), "{opened:?}");
}

/// メニューの中のコマンドを実行している間、別のタブでは、そのボタンのタブに印が付く。
#[test]
fn a_command_from_a_menu_marks_its_tab() {
    let mut h = wide();
    run(&mut h, "POLYGON");
    press_tab(&mut h, TABS[1].title);
    assert_eq!(marked_tabs(&h), [TABS[0].title]);
}
