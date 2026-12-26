//! 基本の操作のキー（Issue #116、ADR-0052）: `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` / `Delete` / `Ctrl+Q`。
//!
//! 何もしていないときの動きと、キーを図面が受け取ってはいけない場面（打ちかけの文字・パネルの入力欄・
//! 変換中・モーダル）を、アプリ全体を動かして確かめる。キーを奪う規則そのもの（修飾キー・押した順・
//! 押し続け）の細かい場合分けは `cmdline/keys.rs` の単体テスト、コマンドの途中は `step_back.rs`。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::grips::{grab_end, selected_line};
use super::rename::{double_click_layer_name, name_of, with_layer};
use super::{
    app, app_with_dynamic, app_with_unsaved_modal, click, focus_layer_name_field, frame, hover,
    input_lines, key, key_with, layer_name_field_value, lines, preedit, press, settle, type_text,
    CadApp, LineKind, P1, P2,
};

/// Ctrl。egui-winit は Linux で `ctrl` と `command` の両方を立てるので、実機と同じにする。
pub(super) const CTRL: egui::Modifiers = egui::Modifiers::CTRL.plus(egui::Modifiers::COMMAND);
pub(super) const CTRL_SHIFT: egui::Modifiers = CTRL.plus(egui::Modifiers::SHIFT);
const PLAIN: egui::Modifiers = egui::Modifiers::NONE;

pub(super) fn press_with(h: &mut Harness<'_, CadApp>, k: egui::Key, m: egui::Modifiers) {
    frame(h, key_with(k, m));
    settle(h);
}

pub(super) fn ctrl_z(h: &mut Harness<'_, CadApp>) {
    press_with(h, egui::Key::Z, CTRL);
}

/// キーを押したままにする。1 フレームに 1 回ずつ `times` 回届き、2 回目からは繰り返しになる
/// （`repeat` は、離していないキーを見て egui が付ける）。離すのは [`release`]。
pub(super) fn hold(h: &mut Harness<'_, CadApp>, k: egui::Key, m: egui::Modifiers, times: usize) {
    let [down, _] = key_with(k, m);
    for _ in 0..times {
        frame(h, [down.clone()]);
    }
}

pub(super) fn release(h: &mut Harness<'_, CadApp>, k: egui::Key) {
    let [_, up] = key(k);
    frame(h, [up]);
    settle(h);
}

/// 横の線分を 1 本ずつ別のコマンドで `n` 本足す（1 本ずつ取り消せる）。
fn add_lines(h: &mut Harness<'_, CadApp>, n: usize) -> Vec<EntityId> {
    let app = h.state_mut();
    for i in 0..n {
        let y = f64::from(u32::try_from(i).expect("本数")) * 20.0;
        let line = Line::new(Point2::new(0.0, y), Point2::new(100.0, y));
        app.session.apply_external(
            Box::new(AddEntities::one(
                "LINE",
                Entity::new(Geometry::Line(line), LayerId::ZERO),
            )),
            &mut app.doc,
        );
    }
    settle(h);
    h.state().doc.entities().ids().collect()
}

fn count(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.entities().len()
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

fn history(h: &Harness<'_, CadApp>) -> Vec<String> {
    h.state()
        .session
        .cmdline
        .history()
        .map(|l| l.text.clone())
        .collect()
}

fn select_all(h: &mut Harness<'_, CadApp>) {
    press_with(h, egui::Key::A, CTRL);
}

// ---- 何もしていないとき ------------------------------------------------------------

/// Ctrl+Z で 1 つ戻り、Ctrl+Y と Ctrl+Shift+Z でやり直す。打った扱いにはせず、何を戻したかは案内する。
#[test]
fn ctrl_z_undoes_and_ctrl_y_redoes_when_idle() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        add_lines(&mut h, 3);
        ctrl_z(&mut h);
        assert_eq!(count(&h), 2, "動的入力 {on}");
        assert_eq!(history(&h).last().map(String::as_str), Some("UNDO: LINE"));
        ctrl_z(&mut h);
        assert_eq!(count(&h), 1);
        press_with(&mut h, egui::Key::Y, CTRL);
        assert_eq!(count(&h), 2, "Ctrl+Y");
        press_with(&mut h, egui::Key::Z, CTRL_SHIFT);
        assert_eq!(count(&h), 3, "Ctrl+Shift+Z");
        assert!(
            input_lines(&h).is_empty(),
            "打った扱いにしない: {:?}",
            input_lines(&h)
        );
        assert_eq!(h.state().session.cmdline.last_command(), None);
    }
}

/// 押し続けると続けて効く。端まで行っても、同じ案内で履歴を埋めない。
#[test]
fn holding_the_key_keeps_undoing_and_redoing() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 6);
    hold(&mut h, egui::Key::Z, CTRL, 4);
    assert_eq!(count(&h), 2, "4 回ぶん戻る");
    hold(&mut h, egui::Key::Z, CTRL, 8);
    release(&mut h, egui::Key::Z);
    assert_eq!(count(&h), 0);
    let ends = history(&h)
        .iter()
        .filter(|t| t.as_str() == "これ以上取り消せません")
        .count();
    assert_eq!(ends, 1, "端まで来た案内は 1 行だけ: {:?}", history(&h));

    hold(&mut h, egui::Key::Y, CTRL, 5);
    release(&mut h, egui::Key::Y);
    assert_eq!(count(&h), 5, "Ctrl+Y も続けて効く");
}

/// 1 フレームに続けて届いたぶんも全部効く（描画が重くてフレームが遅いとき）。
#[test]
fn several_presses_in_one_frame_all_count() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 5);
    let mut events = Vec::new();
    for _ in 0..3 {
        events.extend(key_with(egui::Key::Z, CTRL));
    }
    events.extend(key_with(egui::Key::Y, CTRL));
    frame(&mut h, events);
    settle(&mut h);
    assert_eq!(count(&h), 3, "3 つ戻して 1 つやり直した");
}

/// 余分な修飾キーつき・似たキーでは何も起きない。
#[test]
fn other_combinations_do_nothing() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 2);
    ctrl_z(&mut h);
    select_all(&mut h);
    let (n, sel, log) = (count(&h), selected(&h), history(&h));
    let alt = CTRL.plus(egui::Modifiers::ALT);
    for (k, m) in [
        (egui::Key::Z, alt),
        (egui::Key::Y, alt),
        (egui::Key::Y, CTRL_SHIFT),
        (egui::Key::Delete, CTRL),
        (egui::Key::Delete, egui::Modifiers::SHIFT),
        (egui::Key::Backspace, PLAIN),
    ] {
        press_with(&mut h, k, m);
        assert_eq!(count(&h), n, "{m:?} {k:?}");
        assert_eq!(selected(&h), sel, "{m:?} {k:?}");
        assert_eq!(history(&h), log, "{m:?} {k:?}");
    }
}

// ---- Delete ----------------------------------------------------------------------

/// 選んで Delete で消え、Ctrl+Z で戻る（Issue #116 の受け入れ基準）。消した数を案内する。
/// 空の Enter / Space での再実行の対象は変えないので、続けて線を引ける。
#[test]
fn delete_erases_the_selection_and_ctrl_z_restores_it() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        type_text(&mut h, "L");
        press(&mut h, egui::Key::Enter);
        click(&mut h, P1);
        click(&mut h, P2);
        press(&mut h, egui::Key::Enter);
        add_lines(&mut h, 2);
        select_all(&mut h);
        assert_eq!(selected(&h).len(), 3, "前提");

        press(&mut h, egui::Key::Delete);
        assert_eq!(count(&h), 0, "動的入力 {on}");
        assert!(selected(&h).is_empty(), "消えた図形は選択から外れる");
        assert_eq!(
            history(&h).last().map(String::as_str),
            Some("3 個のオブジェクトを消しました")
        );
        assert_eq!(
            h.state().session.cmdline.last_command(),
            Some("LINE"),
            "再実行の対象は変えない"
        );
        assert_eq!(input_lines(&h), vec!["> LINE"], "打った扱いにしない");

        ctrl_z(&mut h);
        assert_eq!(count(&h), 3, "1 回で全部戻る（動的入力 {on}）");

        press(&mut h, egui::Key::Space);
        assert_eq!(h.state().session.active_command(), Some("LINE"));
    }
}

/// 選択が無ければ、案内も出さずに何もしない。
#[test]
fn delete_without_a_selection_is_silent() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 2);
    let log = history(&h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(count(&h), 2);
    assert_eq!(history(&h), log);
}

/// コマンドの途中（選択待ち・点待ち・グリップを掴んでいる間）は何もしない。
#[test]
fn delete_does_nothing_while_a_command_runs() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 2);
    type_text(&mut h, "M");
    press(&mut h, egui::Key::Enter);
    select_all(&mut h);
    let (sel, log) = (selected(&h), history(&h));
    assert_eq!(sel.len(), 2, "前提: 選択待ちで 2 本選んだ");
    press(&mut h, egui::Key::Delete);
    assert_eq!((count(&h), selected(&h)), (2, sel.clone()), "選択待ち");
    assert_eq!(history(&h), log, "案内も出さない");
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.wants_point(), "前提: 基点待ち");
    press(&mut h, egui::Key::Delete);
    assert_eq!((count(&h), selected(&h)), (2, sel), "点待ち");
    assert_eq!(h.state().session.active_command(), Some("MOVE"));

    let (mut h, id) = selected_line();
    grab_end(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(count(&h), 1, "グリップを掴んでいる間");
    assert_eq!(selected(&h), vec![id]);
    assert!(h.state().session.is_gripping(), "掴んだまま");
}

// ---- 図面が受け取ってはいけない場面 -------------------------------------------------

/// 入力欄に打ちかけがあるときは、Ctrl+Z・Delete は入力欄の文字に効く。図面も選択も変わらない。
#[test]
fn typed_text_keeps_the_keys() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 2);
        select_all(&mut h);
        type_text(&mut h, "LAY");
        press(&mut h, egui::Key::Home);
        press(&mut h, egui::Key::Delete);
        assert_eq!(h.state().session.cmdline.input(), "AY", "動的入力 {on}");
        ctrl_z(&mut h);
        assert_ne!(h.state().session.cmdline.input(), "AY", "文字が戻る");
        press_with(&mut h, egui::Key::Y, CTRL);
        assert_eq!(count(&h), 2, "図面は変わらない（動的入力 {on}）");
        assert_eq!(selected(&h), ids, "選択もそのまま（動的入力 {on}）");
    }
}

/// 打ちかけの文字を Delete・Ctrl+Z を押し続けて消しても、文字が無くなった後に図面へ続かない。
/// 離して押し直せば効く。
#[test]
fn a_key_held_to_clear_the_input_never_reaches_the_drawing() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 2);
        select_all(&mut h);
        type_text(&mut h, "AB");
        press(&mut h, egui::Key::Home);
        hold(&mut h, egui::Key::Delete, PLAIN, 6);
        assert_eq!(h.state().session.cmdline.input(), "", "前提: 文字は消えた");
        assert_eq!(count(&h), 2, "図形は消えない（動的入力 {on}）");
        release(&mut h, egui::Key::Delete);
        press(&mut h, egui::Key::Delete);
        assert_eq!(count(&h), 0, "押し直せば消える（動的入力 {on}）");
        ctrl_z(&mut h);
        assert_eq!(h.state().doc.entities().ids().collect::<Vec<_>>(), ids);

        type_text(&mut h, "AB");
        hold(&mut h, egui::Key::Z, CTRL, 6);
        assert_eq!(h.state().session.cmdline.input(), "", "前提: 文字は消えた");
        assert_eq!(count(&h), 2, "図面は戻らない（動的入力 {on}）");
        release(&mut h, egui::Key::Z);
        ctrl_z(&mut h);
        assert_eq!(count(&h), 1, "押し直せば戻る（動的入力 {on}）");
    }
}

/// 打ちかけの文字を Ctrl+Z で消すと空になるだけで、前に確定した文字（`50,0`）は出てこない。
/// 次の Ctrl+Z は図面のもの（ここではコマンドの 1 手）。
///
/// `TextEdit` が取り消しの区切りを作るのは、同じ文字のまま 1 秒たったとき（1 フレーム = 0.25 秒）。
/// 確定してすぐ次を打つと空の欄は区切りにならず、1 つ前の区切りは確定した文字になる。
#[test]
fn ctrl_z_in_the_input_does_not_bring_back_submitted_text() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        for text in ["L", "0,0", "50,0"] {
            type_text(&mut h, text);
            h.run_steps(8);
            frame(&mut h, key(egui::Key::Enter));
        }
        frame(&mut h, [egui::Event::Text("7".to_owned())]);
        assert_eq!(count(&h), 1, "前提: 線が 1 本");
        assert_eq!(h.state().session.cmdline.input(), "7", "前提");
        ctrl_z(&mut h);
        assert_eq!(h.state().session.cmdline.input(), "", "動的入力 {on}");
        assert_eq!(count(&h), 1, "まだ図面には触らない");
        ctrl_z(&mut h);
        assert_eq!(h.state().session.cmdline.input(), "");
        assert_eq!(count(&h), 0, "次は 1 手戻る（動的入力 {on}）");
        assert_eq!(h.state().session.active_command(), Some("LINE"));
    }
}

/// パネルの入力欄を編集している間は、その欄の文字に効く（新規レイヤ名・改名）。
#[test]
fn panel_fields_keep_the_keys() {
    let mut h = app();
    hover(&mut h, P1);
    let ids = add_lines(&mut h, 2);
    select_all(&mut h);
    focus_layer_name_field(&mut h);
    type_text(&mut h, "abc");
    press(&mut h, egui::Key::Home);
    press(&mut h, egui::Key::Delete);
    assert_eq!(layer_name_field_value(&h), "bc", "欄の文字が消える");
    ctrl_z(&mut h);
    ctrl_z(&mut h);
    press_with(&mut h, egui::Key::Y, CTRL);
    assert_eq!(count(&h), 2, "図面は変わらない");
    assert_eq!(selected(&h), ids);

    let (mut h, id) = with_layer(true);
    add_lines(&mut h, 2);
    double_click_layer_name(&mut h, "L1");
    type_text(&mut h, "AB");
    ctrl_z(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(count(&h), 2, "改名中も図面は変わらない");
    assert_eq!(h.state().layer_panel.renaming(), Some(id), "改名は続く");
    press(&mut h, egui::Key::Escape);
    assert_eq!(name_of(&h, id), "L1");
}

/// 日本語の変換中は何もしない。変換を取り消せば効く。
#[test]
fn nothing_happens_while_composing() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 2);
        select_all(&mut h);
        frame(&mut h, [preedit("に")]);
        settle(&mut h);
        assert!(h.state().session.cmdline.is_composing(), "前提: 変換中");
        ctrl_z(&mut h);
        press_with(&mut h, egui::Key::Y, CTRL);
        press(&mut h, egui::Key::Delete);
        assert_eq!(count(&h), 2, "動的入力 {on}");
        assert_eq!(selected(&h), ids);
        assert!(h.state().session.cmdline.is_composing(), "変換中のまま");

        frame(&mut h, [preedit("")]);
        settle(&mut h);
        ctrl_z(&mut h);
        assert_eq!(count(&h), 1, "取り消した後は効く（動的入力 {on}）");
    }
}

/// 未保存の確認が出ている間は何もしない。閉じれば効く。
#[test]
fn nothing_happens_while_a_modal_is_open() {
    for on in [false, true] {
        let (mut h, _dir) = app_with_unsaved_modal(on, "basic_keys");
        assert!(h.state().files.is_confirming(), "前提: モーダルが出ている");
        let log = history(&h);
        ctrl_z(&mut h);
        press_with(&mut h, egui::Key::Y, CTRL);
        press(&mut h, egui::Key::Delete);
        press_with(&mut h, egui::Key::Q, CTRL);
        assert_eq!(lines(&h).len(), 1, "動的入力 {on}");
        assert_eq!(history(&h), log, "動的入力 {on}");
        assert!(h.state().files.is_confirming(), "モーダルはそのまま");
        assert!(!h.state().quitting, "Ctrl+Q も効かない");

        press(&mut h, egui::Key::Escape);
        assert!(!h.state().files.is_confirming(), "前提: 閉じた");
        ctrl_z(&mut h);
        assert!(lines(&h).is_empty(), "閉じた後は効く（動的入力 {on}）");
    }
}

// ---- Ctrl+Q ----------------------------------------------------------------------

/// Ctrl+Q は QUIT と同じ。未保存なら確かめ、変更が無ければ終了する。
#[test]
fn ctrl_q_quits_like_the_quit_command() {
    let mut h = app();
    hover(&mut h, P1);
    add_lines(&mut h, 1);
    assert!(h.state().doc.is_dirty(), "前提: 未保存");
    press_with(&mut h, egui::Key::Q, CTRL);
    assert!(h.state().files.is_confirming(), "未保存なら確かめる");
    assert!(!h.state().quitting);
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().files.is_confirming(), "やめられる");
    assert!(!h.state().quitting);

    h.state_mut().doc.mark_saved(None);
    press_with(&mut h, egui::Key::Q, CTRL);
    assert!(h.state().quitting, "変更が無ければ終了する");
}

/// 案内の行の種類。効かなかったことはエラーにしない（赤く出すと失敗に見える）。
#[test]
fn notices_are_not_errors() {
    let mut h = app();
    hover(&mut h, P1);
    let before = history(&h).len();
    ctrl_z(&mut h);
    press_with(&mut h, egui::Key::Y, CTRL);
    let kinds: Vec<LineKind> = h
        .state()
        .session
        .cmdline
        .history()
        .skip(before)
        .map(|l| l.kind)
        .collect();
    assert_eq!(kinds, vec![LineKind::Info, LineKind::Info]);
}
