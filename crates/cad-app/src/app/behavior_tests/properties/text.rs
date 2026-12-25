//! 文字の項目（中身・揃え・幅の倍率・行送り・折り返し。Issue #10、ADR-0058）。

use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::Text;
use egui::{Event, ImeEvent, Key, Modifiers};

use super::super::file_dialog::{app_with_fake_dialogs, request_close, shows};
use super::super::redo_ids::run;
use super::*;

/// 文字を足して全部選び、パネルを開いた所。
fn with_texts(h: &mut Harness<'static, CadApp>, texts: &[(&str, f64)]) {
    hover(h, P1);
    for (i, (content, height)) in (0_i32..).zip(texts) {
        let at = Point2::new(0.0, 100.0 * f64::from(i));
        let text = Geometry::Text(Text::new(at, *height, *content));
        let entity = Entity::new(text, LayerId::ZERO);
        external(h, Box::new(AddEntities::one("TEXT", entity)));
    }
    run(h, "SELECTALL");
    run(h, "PR");
    settle(h);
}

fn with(texts: &[(&str, f64)]) -> Harness<'static, CadApp> {
    let mut h = app();
    with_texts(&mut h, texts);
    h
}

fn texts(h: &Harness<'_, CadApp>) -> Vec<Text> {
    let entities = h.state().doc.entities().iter();
    entities
        .filter_map(|(_, e)| match &e.geom {
            Geometry::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

fn contents(h: &Harness<'_, CadApp>) -> Vec<String> {
    texts(h).into_iter().map(|t| t.content).collect()
}

/// 中身の欄をクリックして、カーソルを終わりに置く。
fn click_content(h: &mut Harness<'_, CadApp>) {
    let field = h.get_by_role(egui::accesskit::Role::MultilineTextInput);
    let at = field.rect().center();
    click(h, at);
    let end = Modifiers::CTRL.plus(Modifiers::COMMAND);
    frame(h, key_with(Key::End, end));
    settle(h);
}

/// 項目名の右の、数値の欄に打って `Enter`。
fn set_number(h: &mut Harness<'_, CadApp>, label: &str, value: &str) {
    let label = h.get_by_label(label).rect();
    click(h, egui::pos2(label.left() + 130.0, label.center().y));
    frame(h, [Event::Text(value.to_owned())]);
    press(h, Key::Enter);
    settle(h);
}

fn ime(event: ImeEvent) -> [Event; 1] {
    [Event::Ime(event)]
}

#[test]
fn content_is_edited_in_several_lines_and_undone_once() {
    let mut h = with(&[("居間", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [Event::Text("A".to_owned())]);
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    frame(&mut h, [Event::Text("B".to_owned())]);
    assert_eq!(contents(&h), ["居間"], "確定するまで図面は変わらない");
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(contents(&h), ["居間A\nB"]);
    run(&mut h, "U");
    assert_eq!(contents(&h), ["居間"]);
}

/// 打ったまま現在レイヤの丸を押しても、打った文字は捨てない。
#[test]
fn choosing_the_current_layer_keeps_the_unfinished_content() {
    let mut h = with(&[("居間", 5.0)]);
    external(&mut h, Box::new(AddLayer::new("壁", AciColor::RED)));
    let wall = h.state().doc.layers().by_name("壁").expect("ある");
    open_layer_panel(&mut h);
    click_content(&mut h);
    frame(&mut h, [Event::Text("A".to_owned())]);
    press_last_layer_radio(&mut h);
    assert_eq!(h.state().doc.layers().current(), wall);
    assert_eq!(contents(&h), ["居間A"]);
}

/// 変換を確定した `Enter` では確定しない。変換中の `Esc` も取り消しにならない。
#[test]
fn the_enter_that_ends_a_conversion_does_not_commit_the_content() {
    let mut h = with(&[("部屋", 5.0)]);
    click_content(&mut h);
    for text in ["し", "しつ"] {
        frame(&mut h, [preedit(text)]);
    }
    press(&mut h, Key::Escape);
    assert_eq!(contents(&h), ["部屋"]);
    frame(&mut h, [preedit("室")]);
    let mut events = ime(ImeEvent::Commit("室".to_owned())).to_vec();
    events.extend(key(Key::Enter));
    frame(&mut h, events);
    settle(&mut h);
    assert_eq!(contents(&h), ["部屋"], "まだ打っている");
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(contents(&h), ["部屋室"]);
}

#[test]
fn escape_and_blank_content_keep_the_old_content() {
    let mut h = with(&[("居間", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [Event::Text("X".to_owned())]);
    press(&mut h, Key::Escape);
    settle(&mut h);
    assert_eq!(contents(&h), ["居間"]);
    assert_eq!(h.state().session.selection.len(), 1, "選択は外れない");

    click_content(&mut h);
    let all = Modifiers::CTRL.plus(Modifiers::COMMAND);
    frame(&mut h, key_with(Key::A, all));
    press(&mut h, Key::Backspace);
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(contents(&h), ["居間"]);
    assert!(h
        .query_by_label_contains("文字の中身がありません")
        .is_some());
}

/// 欄から離れる・保存・✕ で、打った文字が黙って消えない。
#[test]
fn unfinished_content_is_not_lost() {
    let mut h = with(&[("居間", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [Event::Text("1".to_owned())]);
    click(&mut h, P1);
    assert_eq!(contents(&h), ["居間1"], "作図領域をクリックした");

    let (mut h, _answer) = app_with_fake_dialogs();
    with_texts(&mut h, &[("居間", 5.0)]);
    h.state_mut().doc.mark_saved(None);
    click_content(&mut h);
    frame(&mut h, [Event::Text("2".to_owned())]);
    request_close(&mut h);
    assert_eq!(contents(&h), ["居間2"], "✕ を押した");
    assert!(shows(&h, "保存"), "保存するかを聞く");
}

#[test]
fn numbers_of_one_text_are_edited() {
    let mut h = with(&[("居間", 5.0)]);
    set_number(&mut h, "幅の倍率", "0.8");
    set_number(&mut h, "行送り", "1.5");
    set_number(&mut h, "折り返し", "40");
    let text = texts(&h).remove(0);
    assert!(eq_len(text.width_factor, 0.8) && eq_len(text.line_spacing, 1.5));
    assert!(text.wrap_width.is_some_and(|w| eq_len(w, 40.0)));
    set_number(&mut h, "折り返し", "0");
    assert_eq!(texts(&h)[0].wrap_width, None);
    set_number(&mut h, "幅の倍率", "0");
    assert!(eq_len(texts(&h)[0].width_factor, 0.8), "0 は断る");
}

/// 文字だけを複数選ぶと、まとめて変わる。`U` 1 回で全部戻る。
#[test]
fn several_texts_are_changed_together() {
    let mut h = with(&[("居間", 5.0), ("台所", 7.0)]);
    set_number(&mut h, "高さ", "5");
    let heights = |h: &Harness<'_, CadApp>| texts(h).iter().map(|t| t.height).collect::<Vec<_>>();
    assert!(
        heights(&h).iter().all(|v| eq_len(*v, 5.0)),
        "片方と同じ値でも"
    );
    run(&mut h, "U");
    let before = heights(&h);
    assert!(eq_len(before[0], 5.0) && eq_len(before[1], 7.0));

    set_number(&mut h, "角度", "90");
    let quarter = std::f64::consts::FRAC_PI_2;
    assert!(texts(&h).iter().all(|t| eq_angle(t.rotation, quarter)));

    let cell = h.get_by_label("揃え 中央").rect().center();
    click(&mut h, cell);
    let center = TextAlign::new(HAlign::Center, VAlign::Middle);
    assert!(texts(&h).iter().all(|t| t.align == center));
    run(&mut h, "U");
    assert!(
        texts(&h).iter().all(|t| t.align != center),
        "1 回で両方戻る"
    );

    // 触っただけでは、混ざった中身をそろえない。
    click_content(&mut h);
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(contents(&h), ["居間", "台所"]);
}

#[test]
fn the_text_items_only_show_values_during_a_command() {
    let mut h = with(&[("居間", 5.0)]);
    run(&mut h, "L");
    let cell = h.get_by_label("揃え 中央").rect().center();
    let before = texts(&h);
    click(&mut h, cell);
    assert_eq!(texts(&h), before);
}

/// 変換を終えた後も空の `Preedit` が届き続ける環境でも、`Enter` で確定できる。
#[test]
fn empty_preedits_do_not_block_the_enter() {
    let mut h = with(&[("部屋", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [preedit("しつ")]);
    let done = ime(ImeEvent::Commit("室".to_owned()));
    frame(&mut h, [preedit("")].into_iter().chain(done));
    frame(&mut h, [preedit("")]);
    frame(&mut h, [preedit("")].into_iter().chain(key(Key::Enter)));
    settle(&mut h);
    assert_eq!(contents(&h), ["部屋室"]);
}

/// 確定した `Enter` を押し続けても、直前のコマンドは始まらない。
#[test]
fn holding_the_enter_does_not_start_a_command() {
    let mut h = with(&[("居間", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [Event::Text("1".to_owned())]);
    let started = |h: &Harness<'_, CadApp>| {
        let lines = h.state().session.cmdline.history();
        lines.filter(|l| l.kind == LineKind::Input).count()
    };
    let before = started(&h);
    let [down, up] = key(Key::Enter);
    for _ in 0..6 {
        frame(&mut h, [down.clone()]);
    }
    assert_eq!(contents(&h), ["居間1"]);
    assert_eq!(started(&h), before);
    frame(&mut h, [up]);
    press(&mut h, Key::Enter);
    assert_eq!(
        started(&h),
        before + 1,
        "押し直せば、直前のコマンドを繰り返す"
    );
}

/// 末尾に空白や改行を足しただけなら、変えない。
#[test]
fn trailing_blanks_are_not_a_change() {
    let mut h = with(&[("居間", 5.0)]);
    let before = h.state().doc.revision();
    click_content(&mut h);
    frame(&mut h, [Event::Text(" ".to_owned())]);
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(h.state().doc.revision(), before);
}

/// 図面の取り消しの後に欄を開き直しても、前に打った文字は出てこない。
#[test]
fn undo_in_a_reopened_field_does_not_bring_back_old_text() {
    let mut h = with(&[("居間", 5.0)]);
    click_content(&mut h);
    frame(&mut h, [Event::Text("1".to_owned())]);
    h.run_steps(10);
    press(&mut h, Key::Enter);
    settle(&mut h);
    let undo = || key_with(Key::Z, Modifiers::CTRL.plus(Modifiers::COMMAND));
    frame(&mut h, undo());
    settle(&mut h);
    assert_eq!(contents(&h), ["居間"], "前提: 図面を戻した");
    click_content(&mut h);
    frame(&mut h, undo());
    settle(&mut h);
    click(&mut h, P1);
    assert_eq!(contents(&h), ["居間"]);
}
