//! ボタンを押している間にモーダルが出たら、離しても作図領域の操作にしない（Issue #139）。
//!
//! egui は、離した知らせを**押した側**（作図領域）へ届ける。上に確認の窓が出ていても同じなので、
//! 直す前は、窓の裏で線が 1 本足されたり、選択が変わったりした。

use cad_core::geom::Point2;
use egui::PointerButton::{Middle, Primary, Secondary};
use egui_kittest::Harness;

use super::context_menu::button;
use super::file_dialog::{app_with_fake_dialogs, ctrl, draw_a_line};
use super::redo_ids::run;
use super::{click, frame, hover, lines, model, press, settle, CadApp, P1, P2};
use crate::file_dialog::DialogReply;

/// `P2` で押したまま、図面を開くキーを打つ。
fn hold_and_open(h: &mut Harness<'_, CadApp>, held: egui::PointerButton, at: egui::Pos2) {
    frame(h, [egui::Event::PointerMoved(at), button(at, held, true)]);
    ctrl(h, egui::Key::O);
    assert!(h.state().files.is_modal(), "前提: 窓が出た");
}

fn release(h: &mut Harness<'_, CadApp>, held: egui::PointerButton, at: egui::Pos2) {
    frame(h, [button(at, held, false)]);
    settle(h);
}

/// 線が 1 本ある図面で、LINE の 1 点目を `P1` に置いたところ。
fn line_waiting_for_its_end() -> Harness<'static, CadApp> {
    let (mut h, _) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    run(&mut h, "L");
    click(&mut h, P1);
    h
}

/// 左を押したまま `Ctrl+O` → 離しても、線は増えない。窓が出ている間に離しても、閉じてから離しても。
/// どちらでも LINE は続いていて、次のクリックは効く。
#[test]
fn releasing_over_the_unsaved_question_adds_no_line() {
    for closes_first in [false, true] {
        let mut h = line_waiting_for_its_end();
        hold_and_open(&mut h, Primary, P2);
        if closes_first {
            press(&mut h, egui::Key::Escape);
            assert!(!h.state().files.is_modal(), "前提: 窓を閉じた");
        }
        release(&mut h, Primary, P2);
        assert_eq!(lines(&h).len(), 1, "閉じてから離す: {closes_first}");

        if !closes_first {
            press(&mut h, egui::Key::Escape);
        }
        assert!(h.state().session.has_active_tool(), "LINE は続く");
        click(&mut h, P2);
        assert_eq!(lines(&h).len(), 2, "次のクリックは効く: {closes_first}");
    }
}

/// OS のファイルダイアログを待っている間も同じ。離した知らせが ymcad に届かなかったときも、
/// ダイアログを閉じた後の最初のクリックが効く。
#[test]
fn releasing_over_the_file_dialog_adds_no_line() {
    for told in [true, false] {
        let (mut h, dialogs) = app_with_fake_dialogs();
        hover(&mut h, P1);
        run(&mut h, "L");
        click(&mut h, P1);
        hold_and_open(&mut h, Primary, P2);
        assert!(h.state().files.is_choosing_file(), "前提: ダイアログ");
        if told {
            release(&mut h, Primary, P2);
        }
        dialogs.reply(DialogReply::Cancelled);
        settle(&mut h);
        assert!(!h.state().files.is_modal(), "前提: 閉じた");
        assert!(lines(&h).is_empty(), "離したのが届いた: {told}");

        click(&mut h, P2);
        assert_eq!(lines(&h).len(), 1, "次のクリックは効く: {told}");
    }
}

/// 引きかけの選択の矩形も、離して選択にしない。
#[test]
fn a_selection_window_is_dropped() {
    let (mut h, _) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let from = P1 - egui::vec2(40.0, 40.0);
    let to = P2 + egui::vec2(40.0, 40.0);
    frame(
        &mut h,
        [egui::Event::PointerMoved(from), button(from, Primary, true)],
    );
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    assert!(h.state().rect_drag.is_some(), "前提: 矩形を引いている");
    ctrl(&mut h, egui::Key::O);
    assert!(h.state().files.is_modal(), "前提: 窓が出た");
    release(&mut h, Primary, to);
    press(&mut h, egui::Key::Escape);
    assert!(h.state().session.selection.is_empty(), "選択は変わらない");

    // 直した後も、引き直せば選べる。
    super::context_menu::drag(&mut h, Primary, from, to);
    assert_eq!(h.state().session.selection.len(), 1);
}

/// 右ボタンも同じ。窓が閉じてから離しても、LINE は終わらず、メニューも出ない。
#[test]
fn a_right_click_released_after_the_question_does_nothing() {
    let mut h = line_waiting_for_its_end();
    hold_and_open(&mut h, Secondary, P2);
    press(&mut h, egui::Key::Escape);
    release(&mut h, Secondary, P2);
    assert!(h.state().session.has_active_tool(), "確定しない");
    assert!(!h.state().context_menu.is_open());
    super::context_menu::right_click(&mut h, P2);
    assert!(!h.state().session.has_active_tool(), "次は効く");
}

/// 中ドラッグのパンは、窓が出たら止まる。閉じた後も、押し直すまで動かない。
#[test]
fn panning_stops_at_the_question() {
    let (mut h, _) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let step = egui::vec2(60.0, 30.0);
    let shown = |h: &Harness<'_, CadApp>| h.state().viewport.model_to_screen(Point2::ORIGIN);
    let before = shown(&h);
    frame(
        &mut h,
        [egui::Event::PointerMoved(P1), button(P1, Middle, true)],
    );
    frame(&mut h, [egui::Event::PointerMoved(P1 + step)]);
    assert_ne!(shown(&h), before, "前提: 動いている");
    ctrl(&mut h, egui::Key::O);
    let stopped = shown(&h);
    frame(&mut h, [egui::Event::PointerMoved(P1 + step * 2.0)]);
    assert_eq!(shown(&h), stopped, "窓の裏で動かない");
    press(&mut h, egui::Key::Escape);
    // 窓を閉じると画面の並びが変わりうるので、ここから測る。
    let stopped = shown(&h);
    frame(&mut h, [egui::Event::PointerMoved(P1 + step * 3.0)]);
    assert_eq!(shown(&h), stopped, "閉じても、押し直すまで動かない");
    release(&mut h, Middle, P1 + step * 3.0);

    super::context_menu::drag(&mut h, Middle, P1, P1 + step);
    assert_ne!(shown(&h), stopped, "押し直せば動く");
}

/// 左を離した知らせが届かないまま OS のダイアログが閉じても、中ドラッグのパンはすぐ効く。左は、
/// 押し直すまで使わない。
#[test]
fn panning_works_after_a_lost_release() {
    let (mut h, dialogs) = app_with_fake_dialogs();
    hover(&mut h, P1);
    run(&mut h, "L");
    click(&mut h, P1);
    hold_and_open(&mut h, Primary, P2);
    dialogs.reply(DialogReply::Cancelled);
    settle(&mut h);
    let shown = |h: &Harness<'_, CadApp>| h.state().viewport.model_to_screen(Point2::ORIGIN);
    let before = shown(&h);
    super::context_menu::drag(&mut h, Middle, P1, P1 + egui::vec2(60.0, 30.0));
    assert_ne!(shown(&h), before, "動く");
    assert!(lines(&h).is_empty(), "線は増えない");
}

/// グリップを掴んだまま窓が出ても、離した所へは動かさない。
#[test]
fn a_held_grip_does_not_move_the_line() {
    let (mut h, id) = super::grips::selected_line();
    let before = h.state().doc.entities().get(id).cloned();
    super::grips::grab_end(&mut h);
    hold_and_open(&mut h, Primary, P2);
    release(&mut h, Primary, P2);
    assert_eq!(h.state().doc.entities().get(id).cloned(), before);
    press(&mut h, egui::Key::Escape);
    click(&mut h, P2);
    let moved = model(&h, P2);
    let ends = lines(&h);
    assert!(
        ends.iter()
            .any(|l| l.a.dist(moved) < 1.0 || l.b.dist(moved) < 1.0),
        "次のクリックで動く: {ends:?}"
    );
}
