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
        let beside = h.get_by_label("現在に").rect();
        assert!(
            beside.max.x < button.min.x,
            "{size:?}: {beside:?} {button:?}"
        );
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

fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// 変換中のまま行を押しても、押した行のコマンドが始まる。変換が打ち切られて欄が空になっても、行は動かない。
/// 残りの知らせは、コマンドラインに入らない。
#[test]
fn a_row_pressed_while_composing_starts_that_command() {
    for ends_after in 0..4 {
        let mut h = app();
        hover(&mut h, P1);
        // 途中なら、言葉が空のときだけ「いま使っているコマンド」が上に増える。
        run(&mut h, "L");
        press(&mut h, egui::Key::F1);
        frame(&mut h, [preedit("まる")]);
        settle(&mut h);
        let at = h.get_by_label_contains("CIRCLE: ").rect().center();
        // 押したのと同じフレーム・次のフレーム・離した後・決めた知らせで届く。
        let ends = |now| (ends_after == now).then(|| preedit(""));
        let press = [egui::Event::PointerMoved(at), button(at, true)];
        frame(&mut h, press.into_iter().chain(ends(0)));
        frame(&mut h, ends(1));
        frame(&mut h, [button(at, false)]);
        frame(&mut h, ends(2));
        if ends_after == 3 {
            frame(&mut h, [preedit(""), commit("まる")]);
        }
        settle(&mut h);
        assert!(!is_open(&h), "{ends_after}");
        assert_eq!(active(&h), Some("CIRCLE"), "{ends_after}");
        assert_eq!(h.state().session.cmdline.input(), "", "{ends_after}");
        // コマンドラインの日本語入力は、いつもどおり。
        frame(&mut h, [preedit("さ")]);
        frame(&mut h, [preedit(""), commit("3")]);
        settle(&mut h);
        assert_eq!(h.state().session.cmdline.input(), "3", "{ends_after}");
    }
}

/// 変換中のまま図面を押したときも、残りの知らせはコマンドラインに入らない。
#[test]
fn composing_ends_when_the_drawing_is_pressed() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    press(&mut h, egui::Key::F1);
    frame(&mut h, [preedit("まる")]);
    let window = h.state().help.rect().expect("出ている");
    let at = egui::pos2(window.left() - 60.0, window.center().y);
    frame(&mut h, [egui::Event::PointerMoved(at), button(at, true)]);
    frame(&mut h, [preedit(""), commit("まる")]);
    frame(&mut h, [button(at, false)]);
    settle(&mut h);
    assert!(is_open(&h));
    assert_eq!(h.state().session.cmdline.input(), "");
    assert!(h.state().session.last_point().is_some(), "点は入る");
    run(&mut h, "@50,0");
    assert_eq!(lines(&h).len(), 1);
}

/// 行のダブルクリックの 2 回目で、図面に点が入らない。その後のクリックは、ふつうに効く。
#[test]
fn a_double_click_on_a_row_does_not_reach_the_drawing() {
    let mut h = app();
    hover(&mut h, P1);
    open_and_type(&mut h, "丸");
    let at = h.get_by_label_contains("CIRCLE: ").rect().center();
    frame(&mut h, [egui::Event::PointerMoved(at), button(at, true)]);
    frame(&mut h, [button(at, false)]);
    for _ in 0..2 {
        frame(&mut h, [button(at, true), button(at, false)]);
    }
    settle(&mut h);
    assert_eq!(active(&h), Some("CIRCLE"));
    assert_eq!(h.state().session.last_point(), None, "中心は入らない");
    click(&mut h, at);
    assert!(h.state().session.last_point().is_some());
}

/// 文字の欄が開いたら、窓は閉じる。打っている間は `F1` で開かない。リボンの「?」は、ほかのボタンと同じく、
/// 打った文字を置いてから開く。
#[test]
fn typing_a_text_closes_the_window() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "TEXT");
    press(&mut h, egui::Key::F1);
    let window = h.state().help.rect().expect("出ている");
    let outside = egui::pos2(window.left() - 60.0, window.center().y);
    click(&mut h, outside);
    assert!(h.state().session.text_entry().is_some(), "前提");
    assert!(!is_open(&h));
    type_text(&mut h, "abc");
    press(&mut h, egui::Key::F1);
    assert!(!is_open(&h));
    let entry = h.state().session.text_entry().expect("打ちかけが残る");
    assert_eq!(entry.text.content, "abc");
    let at = h.get_by_label("?").rect().center();
    click(&mut h, at);
    assert!(is_open(&h));
    assert_eq!(h.state().doc.entities().len(), 1, "文字は消えない");
}

/// 置けない形の文字を打っている間は、「?」を押しても欄が閉じない。一覧を開けない理由を言う。
#[test]
fn a_refused_window_says_why() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "TEXT");
    click(&mut h, P1);
    type_text(&mut h, "居間");
    let entry = h.state_mut().session.text_entry_mut();
    entry.expect("打っている").text.height = f64::MAX;
    settle(&mut h);
    let at = h.get_by_label("?").rect().center();
    click(&mut h, at);
    assert!(!is_open(&h));
    let mut told = h.state().session.cmdline.history();
    assert!(told.any(|l| l.text.contains("一覧を開けません")));
}

/// 空の `Enter` で繰り返すのは、一覧を開く前のコマンド。`?` でもリボンでも同じ。
#[test]
fn the_window_is_not_the_last_command() {
    for by_button in [false, true] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "L");
        press(&mut h, egui::Key::Escape);
        if by_button {
            let at = h.get_by_label("?").rect().center();
            click(&mut h, at);
        } else {
            run(&mut h, "?");
        }
        assert!(is_open(&h));
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Enter);
        assert_eq!(active(&h), Some("LINE"), "ボタン: {by_button}");
    }
}

/// `F1` を押し続けても、開いたまま（点滅しない）。
#[test]
fn holding_f1_opens_it_once() {
    let mut h = app();
    hover(&mut h, P1);
    let [down, up] = key(egui::Key::F1);
    for _ in 0..5 {
        frame(&mut h, [down.clone()]);
        assert!(is_open(&h));
    }
    frame(&mut h, [up]);
    press(&mut h, egui::Key::F1);
    assert!(!is_open(&h));
}

/// 切り替えのキーの行を押すと、キーを押したのと同じになる。
#[test]
fn pressing_a_switch_row_does_what_the_key_does() {
    let state = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        let cmdline = &app.session.cmdline;
        let drafting = app.drafting;
        format!(
            "{:?} {:?} {} {} {}",
            app.grid,
            drafting,
            app.snap.is_enabled(),
            cmdline.is_dynamic(),
            cmdline.full_history_rect().is_some()
        )
    };
    for (shortcut, what) in shortcuts::SWITCHES {
        if *shortcut == shortcuts::HELP {
            continue;
        }
        let label = shortcuts::label(shortcut);
        let mut by_key = app();
        hover(&mut by_key, P1);
        let before = state(&by_key);
        press(&mut by_key, shortcut.logical_key);
        let mut h = app();
        hover(&mut h, P1);
        open_and_type(&mut h, &label);
        click_row(&mut h, &format!("{label}: {what}"));
        assert!(!is_open(&h), "{label}");
        assert_eq!(state(&h), state(&by_key), "{label}");
        assert_ne!(state(&h), before, "{label}");
    }
}

/// 高さは中身に合わせ、右に寄せる。描いている図面を隠しにくい。
#[test]
fn the_window_is_as_tall_as_its_rows() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F1);
    settle(&mut h);
    let all = h.state().help.rect().expect("出ている");
    type_text(&mut h, "丸");
    let few = h.state().help.rect().expect("出ている");
    assert!(few.height() < all.height() * 0.6, "{few:?} {all:?}");
    let canvas = h.state().viewport.rect();
    assert!((canvas.right() - few.right()).abs() < 20.0, "{few:?}");
    press_with(&mut h, egui::Key::A, CTRL);
    press(&mut h, egui::Key::Delete);
    let again = h.state().help.rect().expect("出ている");
    assert!(
        (again.height() - all.height()).abs() < 1.0,
        "元の高さに戻る"
    );
}
