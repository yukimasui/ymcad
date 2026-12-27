//! 2 回のクリックで囲む（Issue #143、ADR-0094）と、囲みをやめる `Esc`。

use super::hint::hint_actions;
use super::redo_ids::run;
use super::window_select::{around, button, flick, middle, selected, three_lines, window_is_shown};
use super::{
    app, click, focus_layer_name_field, frame, hover, press, settle, type_text, CadApp, P2,
};
use crate::session::CORNER_PROMPT;
use cad_core::command::AddEntities;
use cad_core::{AciColor, ColorSpec, Entity};
use egui_kittest::Harness;

fn is_waiting(h: &Harness<'_, CadApp>) -> bool {
    h.state().session.prompt() == CORNER_PROMPT
}

fn with_shift(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    let modifiers = |m| egui::Event::ModifiersChanged(m);
    frame(h, [modifiers(egui::Modifiers::SHIFT)]);
    click(h, pos);
    frame(h, [modifiers(egui::Modifiers::NONE)]);
}

/// 左から右は囲んだもの、右から左は触れたもの。間のカーソルには、ドラッグと同じ矩形が付いてくる。
#[test]
fn two_clicks_select_like_a_drag() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    click(&mut h, from);
    assert!(is_waiting(&h));
    hover(&mut h, to);
    assert!(window_is_shown(&h, from, to));
    click(&mut h, to);
    assert_eq!(selected(&h), ids);
    assert!(!is_waiting(&h));

    // 選んであるときのクリックは、外すだけ。
    click(&mut h, to);
    assert!(selected(&h).is_empty());
    assert!(!is_waiting(&h), "外しただけのクリックでは始めない");

    // 真ん中の線の途中まで、右から左へ。触れたものだけ。
    let on = middle(&h, ids[1]);
    click(&mut h, to);
    assert!(is_waiting(&h));
    click(&mut h, on - egui::vec2(0.0, 10.0));
    assert_eq!(selected(&h), ids[1..]);
}

/// コマンドの「図形を選ぶ」段階でも同じ。続けて囲めて、`Shift` では外す。何も無い所でも選択は外れない。
#[test]
fn a_command_picks_with_two_clicks() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    run(&mut h, "E");
    let selecting = h.state().session.prompt();
    click(&mut h, from);
    let hints = hint_actions(&h).expect("ヒントが出ている").items;
    let keys: Vec<&str> = hints.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(
        keys,
        ["クリック", "Esc"],
        "ドラッグや Shift は、もう始めた囲みには効かない"
    );
    let first = middle(&h, ids[0]);
    click(&mut h, first + egui::vec2(75.0, 10.0));
    assert_eq!(selected(&h), ids[..1]);
    assert_eq!(h.state().session.prompt(), selecting);
    click(&mut h, from);
    click(&mut h, to);
    assert_eq!(selected(&h), ids);
    let above = middle(&h, ids[2]) - egui::vec2(75.0, 10.0);
    with_shift(&mut h, above);
    click(&mut h, to);
    assert_eq!(selected(&h), ids[..2], "Shift で始めた囲みは、外す");
    // 待っている間の右クリックや Enter は、いつもどおり確定。
    click(&mut h, from);
    press(&mut h, egui::Key::Enter);
    assert_eq!(h.state().doc.entities().len(), 1);
    assert!(!is_waiting(&h));
}

/// 相手を囲んで指すコマンド（MATCHPROP）でも同じ。
#[test]
fn matchprop_takes_two_clicks() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    let app = h.state_mut();
    let mut red = app.doc.entities().get(ids[0]).expect("ある").clone();
    red.color = ColorSpec::Aci(AciColor::RED);
    let add = AddEntities::one("TEST", red);
    app.session.apply_external(Box::new(add), &mut app.doc);
    run(&mut h, "MA");
    let first = middle(&h, ids[0]);
    click(&mut h, first);
    click(&mut h, from);
    assert!(is_waiting(&h));
    click(&mut h, to);
    let is_red = |(_, e): (_, &Entity)| e.color == ColorSpec::Aci(AciColor::RED);
    assert!(h.state().doc.entities().iter().all(is_red));
    assert!(!is_waiting(&h));
    assert_eq!(h.state().session.active_command(), Some("MATCHPROP"));
}

/// `Esc` は、囲みだけをやめる。選んであるものもコマンドも残る。
#[test]
fn escape_only_drops_the_window() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    run(&mut h, "M");
    let first = middle(&h, ids[0]);
    click(&mut h, first);
    click(&mut h, from);
    press(&mut h, egui::Key::Escape);
    assert!(!is_waiting(&h));
    assert_eq!(h.state().session.active_command(), Some("MOVE"));
    assert_eq!(selected(&h), ids[..1]);

    // ドラッグの途中でも。離しても、選びも、選択を外しもしない。
    let moved = egui::Event::PointerMoved;
    frame(&mut h, [moved(from), button(from, true)]);
    frame(&mut h, [moved(to)]);
    assert!(window_is_shown(&h, from, to));
    press(&mut h, egui::Key::Escape);
    assert!(!window_is_shown(&h, from, to));
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    assert_eq!(selected(&h), ids[..1]);
    assert_eq!(h.state().session.active_command(), Some("MOVE"));
    assert!(!is_waiting(&h));
    // すぐ引き直せる。
    flick(&mut h, from, to);
    assert_eq!(selected(&h), ids);
}

/// うっかり始めても、次の操作はいつもどおりに効く。
#[test]
fn an_accidental_start_does_not_get_in_the_way() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    let on = middle(&h, ids[0]);

    // 図形に当て損ねて、押し直した。左から右へ離れていても、何も囲まなければ、押した図形。
    for missed in [on + egui::vec2(-3.0, -12.0), from] {
        click(&mut h, missed);
        assert!(is_waiting(&h));
        click(&mut h, on);
        assert_eq!(selected(&h), ids[..1]);
        press(&mut h, egui::Key::Escape);
    }

    // 同じ所をもう一度。続けて押しても、始まったままにならない。
    click(&mut h, from);
    click(&mut h, from);
    assert!(!is_waiting(&h) && selected(&h).is_empty());

    // 文字を打つ。
    click(&mut h, from);
    type_text(&mut h, "L");
    assert!(!is_waiting(&h));
    press(&mut h, egui::Key::Escape);
    assert!(!is_waiting(&h));

    // キーで全部を選ぶ・ドラッグで囲む。
    click(&mut h, from);
    h.state_mut().session.selection.insert(ids[2]);
    settle(&mut h);
    assert!(!is_waiting(&h));
    h.state_mut().session.selection.clear();
    settle(&mut h);
    assert!(!is_waiting(&h), "同じ中身に戻っても、また現れない");
    click(&mut h, to);
    flick(&mut h, from, on + egui::vec2(75.0, 10.0));
    assert_eq!(selected(&h), ids[..1], "ドラッグの囲みだけ");
}

/// もう一方の角を押す手が滑っても、始めた囲みになる。角は、見えている所。
#[test]
fn a_slipped_second_click_keeps_the_window() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    click(&mut h, from);
    flick(&mut h, to - egui::vec2(14.0, 14.0), to);
    assert_eq!(selected(&h), ids);
}

/// 拡大やパンをしても続き、角は図面の同じ所にある。作図領域の外をクリックしたらやめる。
#[test]
fn a_window_survives_panning_but_not_other_presses() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    click(&mut h, from);
    let shift = egui::vec2(40.0, 25.0);
    h.state_mut().viewport.pan_px(shift);
    hover(&mut h, to + shift);
    assert!(window_is_shown(&h, from + shift, to + shift));
    click(&mut h, to + shift);
    assert_eq!(selected(&h), ids);
    press(&mut h, egui::Key::Escape);

    click(&mut h, from);
    let below = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 30.0);
    click(&mut h, below);
    assert!(!is_waiting(&h));
}

/// パネルの入力欄を閉じるだけのクリックでは始めない。
#[test]
fn leaving_a_field_does_not_start_a_window() {
    let mut h = app();
    focus_layer_name_field(&mut h);
    click(&mut h, P2);
    assert!(!is_waiting(&h));
    click(&mut h, P2);
    assert!(is_waiting(&h), "欄を閉じた後のクリックでは始まる");
}
