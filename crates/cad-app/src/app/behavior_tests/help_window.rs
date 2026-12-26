//! コマンドとキーの一覧（`F1`・`HELP`・`?`）。Issue #134、ADR-0072。

use cad_core::geom::{Line, Point2};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::basic_keys::{ctrl_z, press_with, CTRL};
use super::redo_ids::run;
use super::{
    app, app_with_width, click, frame, hover, input_lines, key, lines, preedit, press, settle,
    type_text, CadApp, P1, P2,
};
use crate::cmdline::command_help;
use crate::{shortcuts, tools};

fn is_open(h: &Harness<'_, CadApp>) -> bool {
    h.state().help.rect().is_some()
}

fn active<'a>(h: &'a Harness<'_, CadApp>) -> Option<&'a str> {
    h.state().session.active_command()
}

fn commit(text: &str) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Commit(text.to_owned()))
}

/// `F1` を押し、欄をクリックせずに打てる。
fn open_and_type(h: &mut Harness<'_, CadApp>, text: &str) {
    press(h, egui::Key::F1);
    assert!(is_open(h));
    type_text(h, text);
    assert_eq!(h.state().help.query(), text);
}

fn click_row(h: &mut Harness<'_, CadApp>, name: &str) {
    let at = h.get_by_label_contains(name).rect().center();
    click(h, at);
}

/// 「丸」と打って `CIRCLE` の行を押すと、円の作図が始まる。`Enter` でも同じ。
#[test]
fn searching_for_a_round_thing_starts_circle() {
    for by_key in [false, true] {
        let mut h = app();
        hover(&mut h, P1);
        open_and_type(&mut h, "丸");
        if by_key {
            press(&mut h, egui::Key::Enter);
        } else {
            click_row(&mut h, "CIRCLE: ");
        }
        assert!(!is_open(&h), "始まったら閉じる");
        assert_eq!(active(&h), Some("CIRCLE"));
        assert_eq!(input_lines(&h), ["> CIRCLE"]);
        // キーはコマンドラインに戻る。
        run(&mut h, "0,0");
        run(&mut h, "25");
        assert_eq!(h.state().doc.entities().len(), 1);
    }
}

/// 上下キーで選ぶ。何も打たずに `Enter` を押しても、何も始まらない。
#[test]
fn the_arrows_move_the_choice() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F1);
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h));
    assert_eq!(active(&h), None);
    for k in [
        egui::Key::ArrowDown,
        egui::Key::ArrowDown,
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::Enter,
    ] {
        press(&mut h, k);
    }
    assert_eq!(active(&h), Some(tools::COMMANDS[1].name));
}

/// 表にあるコマンドとキーが、窓に全部描かれる。
#[test]
fn the_window_lists_everything_in_the_tables() {
    let mut h = app();
    press(&mut h, egui::Key::F1);
    for spec in tools::COMMANDS {
        let help = command_help::description(spec.name).expect("説明がある");
        let lead = help.lines().next().unwrap_or_default();
        let label = format!("{}: {lead}", spec.name);
        assert!(h.query_by_label(&label).is_some(), "{label}");
    }
    for (key, what) in shortcuts::SWITCHES {
        let label = format!("{}: {what}", shortcuts::label(key));
        assert!(h.query_by_label(&label).is_some(), "{label}");
    }
}

/// 描いている途中で開いても、中断しない。`Esc` は窓だけを閉じ、続きが描ける。
#[test]
fn opening_midway_keeps_the_command() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    click(&mut h, P1);
    // キー・`?`・全角のどれでも開く。
    for how in ["F1", "?", "？"] {
        if how == "F1" {
            press(&mut h, egui::Key::F1);
        } else {
            run(&mut h, how);
        }
        assert!(is_open(&h), "{how}");
        assert_eq!(active(&h), Some("LINE"), "{how}");
        assert!(h.query_by_label("いま使っているコマンド").is_some());
        press(&mut h, egui::Key::Escape);
        assert!(!is_open(&h), "{how}");
        assert_eq!(active(&h), Some("LINE"), "{how}: Esc は窓だけ");
    }
    click(&mut h, P2);
    assert_eq!(lines(&h).len(), 1);
}

/// 閉じた `Esc` を押し続けても、描いている途中のコマンドは終わらない。
#[test]
fn holding_escape_only_closes_the_window() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    press(&mut h, egui::Key::F1);
    let down = |repeat| egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut h, [down(false)]);
    for _ in 0..5 {
        frame(&mut h, [down(true)]);
    }
    assert!(!is_open(&h));
    assert_eq!(active(&h), Some("LINE"));
}

/// 窓の外を押すと図面の操作になり、窓は出たまま、キーはコマンドラインに戻る。`Esc` は窓から閉じる。
#[test]
fn drawing_goes_on_beside_the_window() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    press(&mut h, egui::Key::F1);
    let window = h.state().help.rect().expect("出ている");
    let outside = egui::pos2(window.left() - 60.0, window.center().y);
    click(&mut h, outside);
    assert!(is_open(&h));
    assert!(h.state().session.last_point().is_some(), "点が入った");
    run(&mut h, "@50,0");
    assert_eq!(lines(&h).len(), 1, "座標も打てる");
    press(&mut h, egui::Key::Escape);
    assert!(!is_open(&h));
    assert_eq!(active(&h), Some("LINE"));
}

/// 欄の `Ctrl+Z`・`Ctrl+A`・`Delete` は、図面に効かない。
#[test]
fn editing_keys_stay_in_the_field() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    run(&mut h, "0,0");
    run(&mut h, "10,0");
    press(&mut h, egui::Key::Escape);
    press_with(&mut h, egui::Key::A, CTRL);
    assert_eq!(h.state().session.selection.len(), 1, "前提");
    open_and_type(&mut h, "まる");
    press_with(&mut h, egui::Key::A, CTRL);
    press(&mut h, egui::Key::Delete);
    assert_eq!(h.state().help.query(), "");
    ctrl_z(&mut h);
    ctrl_z(&mut h);
    let line = Line::new(Point2::ORIGIN, Point2::new(10.0, 0.0));
    assert_eq!(lines(&h), [line]);
}

/// 変換を決める `Enter` では始まらず、変換をやめる `Esc` では閉じない。続けて打てる。
#[test]
fn the_ime_keeps_its_enter_and_escape() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F1);
    frame(&mut h, [preedit("まる")]);
    // 決めた知らせと同じフレームに届く `Enter`。
    let enter = key(egui::Key::Enter);
    frame(&mut h, [commit("丸")].into_iter().chain(enter));
    settle(&mut h);
    assert!(is_open(&h));
    assert_eq!(active(&h), None);
    assert_eq!(h.state().help.query(), "丸");

    // 変換中のまま届く `Enter` と `Esc`。
    frame(&mut h, [preedit("せん")]);
    for k in [egui::Key::Enter, egui::Key::Escape] {
        frame(&mut h, key(k));
        assert!(is_open(&h), "{k:?}");
        assert_eq!(active(&h), None, "{k:?}");
    }
    frame(&mut h, [preedit("")]);
    settle(&mut h);
    type_text(&mut h, "め");
    assert!(h.state().help.query().ends_with('め'), "フォーカスは残る");

    // 変換を終えた後も空の知らせが届き続ける環境でも、`Esc` は効く。
    frame(
        &mut h,
        [preedit("")].into_iter().chain(key(egui::Key::Escape)),
    );
    settle(&mut h);
    assert!(!is_open(&h));
}

/// 小さいウィンドウでも作図領域に収まる。リボンの「?」からも開き、押した後に続けて打てる。
#[test]
fn the_window_fits_and_opens_from_the_ribbon() {
    for size in [(1280.0, 800.0), (800.0, 600.0), (640.0, 480.0)] {
        let mut h = app_with_width(size.0);
        h.set_size(egui::vec2(size.0, size.1));
        settle(&mut h);
        let button = h.get_by_label("?").rect();
        assert!(button.max.x <= size.0, "{size:?}: {button:?}");
        click(&mut h, button.center());
        let window = h.state().help.rect().expect("出ている");
        let canvas = h.state().viewport.rect();
        assert!(canvas.contains_rect(window), "{size:?}: {window:?}");
        type_text(&mut h, "丸");
        assert_eq!(h.state().help.query(), "丸", "{size:?}");
        let row = h.get_by_label_contains("CIRCLE: ").rect();
        assert!(window.contains_rect(row), "{size:?}: {row:?}");
    }
}
