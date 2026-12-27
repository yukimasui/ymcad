//! 文字を打つ・直す（`TEXT`・`TEXTEDIT`、Issue #10、ADR-0058）。
//!
//! 日本語の変換は `egui::Event::Ime` の列で送る。変換の確定（`Commit`）と、それを決めた `Enter` は、
//! 同じフレームに届くことも、`Enter` が届かないこともある。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::Point2;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{Entity, EntityId, Geometry, LayerId, Text};
use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::{button, drag, right_click};
use super::file_dialog::{app_with_fake_dialogs, lines_of, request_close, shows};
use super::redo_ids::{enter_edit, errors, run, with_bound_component};
use super::{
    app, app_with_dynamic, click, frame, hover, key, key_with, lines, model, preedit, press,
    settle, type_text, CadApp, P1, P2,
};
use crate::cmdline::hint::Hint;
use crate::cmdline::LineKind;
use crate::file_dialog::DialogReply;

pub(super) fn commit(text: &str) -> Event {
    Event::Ime(egui::ImeEvent::Commit(text.to_owned()))
}

/// `Ctrl` つきのキー。`TextEdit` は `command`（Linux では `Ctrl` と一緒に立つ）を見る。
pub(super) fn command(h: &mut Harness<'_, CadApp>, k: Key) {
    frame(h, key_with(k, Modifiers::CTRL.plus(Modifiers::COMMAND)));
    settle(h);
}

/// 図面の文字。
pub(super) fn texts(h: &Harness<'_, CadApp>) -> Vec<Text> {
    let entities = h.state().doc.entities().iter();
    entities
        .filter_map(|(_, e)| match &e.geom {
            Geometry::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn contents(h: &Harness<'_, CadApp>) -> Vec<String> {
    texts(h).into_iter().map(|t| t.content).collect()
}

/// 打っている途中の文字。欄が閉じていれば `None`。
pub(super) fn typing(h: &Harness<'_, CadApp>) -> Option<String> {
    let entry = h.state().session.text_entry()?;
    Some(entry.text.content.clone())
}

pub(super) fn field(h: &Harness<'_, CadApp>) -> egui::Rect {
    h.state().text_editor.rect().expect("欄が開いている")
}

/// `T` を始めて `P1` をクリックした所。
pub(super) fn typing_at_p1(dynamic: bool) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    start_typing(&mut h);
    h
}

pub(super) fn start_typing(h: &mut Harness<'_, CadApp>) {
    hover(h, P1);
    run(h, "T");
    click(h, P1);
    assert_eq!(typing(h).as_deref(), Some(""), "前提: 欄が開いた");
}

/// `at` に文字を 1 つ足す。
pub(super) fn add_text(h: &mut Harness<'_, CadApp>, at: egui::Pos2, content: &str) -> EntityId {
    let text = Text::new(model(h, at), 20.0, content);
    let doc = &mut h.state_mut().doc;
    let entity = Entity::new(Geometry::Text(text), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("TEXT", entity)))
        .expect("足せる");
    let id = doc.entities().ids().last().expect("足した文字");
    settle(h);
    id
}

/// 図形 `id` の真ん中の、画面での場所。
pub(super) fn on_text(h: &Harness<'_, CadApp>, id: EntityId) -> egui::Pos2 {
    let doc = &h.state().doc;
    let bbox = doc
        .entities()
        .get(id)
        .expect("ある")
        .bbox(doc.definitions());
    h.state().viewport.model_to_screen(bbox.center())
}

pub(super) fn double_click_text(h: &mut Harness<'_, CadApp>, id: EntityId) {
    // 視点が変わると動くので、そのつど場所を取り直す。
    let at = on_text(h, id);
    double_click(h, at);
}

/// 1 回のクリックを 1 フレームに収める（`rename.rs` と同じ理由）。
pub(super) fn double_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    let press = |down| button(pos, PointerButton::Primary, down);
    frame(h, [Event::PointerMoved(pos), press(true), press(false)]);
    frame(h, [press(true), press(false)]);
    settle(h);
}

pub(super) fn click_label(h: &mut Harness<'_, CadApp>, label: &str) {
    let found = h.query_all_by_label(label).next();
    let at = found.unwrap_or_else(|| panic!("{label} がある")).rect();
    click(h, at.center());
}

// ---- 日本語入力 ----------------------------------------------------------------

/// 変換して確定し、もう一度の `Enter` で置く。続けてクリックすれば次が置ける。変換中の文字は、
/// 画面には出るが図面には入らない。
#[test]
fn japanese_is_converted_then_placed_by_another_enter() {
    for dynamic in [false, true] {
        let mut h = typing_at_p1(dynamic);
        for text in ["い", "いま", "居間"] {
            frame(&mut h, [preedit(text)]);
            assert_eq!(typing(&h).as_deref(), Some(text), "仮の形に出る");
            assert!(texts(&h).is_empty(), "図面には入らない");
        }
        // 変換を決めた Enter が、同じフレームに届く。
        frame(
            &mut h,
            [preedit(""), commit("居間")]
                .into_iter()
                .chain(key(Key::Enter)),
        );
        settle(&mut h);
        assert_eq!(typing(&h).as_deref(), Some("居間"), "まだ打っている");
        assert!(texts(&h).is_empty(), "変換の確定では置かれない");

        press(&mut h, Key::Enter);
        assert_eq!(contents(&h), ["居間"], "次の Enter で置かれる");
        assert_eq!(typing(&h), None);
        assert_eq!(h.state().session.active_command(), Some("TEXT"), "続く");
        let placed = &texts(&h)[0];
        assert!(placed.position.eq_tol(model(&h, P1)), "{placed:?}");

        click(&mut h, P2);
        type_text(&mut h, "台所");
        press(&mut h, Key::Enter);
        press(&mut h, Key::Enter);
        assert_eq!(contents(&h), ["居間", "台所"]);
        assert_eq!(
            h.state().session.active_command(),
            None,
            "空の Enter で終わる"
        );
        assert_eq!(errors(&h), Vec::<String>::new());
    }
}

/// 変換中の `Enter`・`Esc` は IME のもの。確定も取り消しもしない。
#[test]
fn keys_during_a_conversion_belong_to_the_ime() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "主");
    frame(&mut h, [preedit("しんしつ")]);
    for k in [Key::Enter, Key::Escape] {
        press(&mut h, k);
        assert_eq!(typing(&h).as_deref(), Some("主しんしつ"), "{k:?}");
    }
    // 変換の取り消し。`Esc` が一緒に届いても、欄は閉じない。
    frame(&mut h, [preedit("")].into_iter().chain(key(Key::Escape)));
    settle(&mut h);
    assert_eq!(typing(&h).as_deref(), Some("主"), "変換だけが消える");

    press(&mut h, Key::Escape);
    assert_eq!(typing(&h), None, "変換中でなければ閉じる");
    assert!(texts(&h).is_empty());
}

/// 変換中は、欄が動かない（IME の候補の窓が付いて出る）。中央揃えの文字が左右に伸びても。
#[test]
fn the_field_stays_put_during_a_conversion() {
    let mut h = app();
    hover(&mut h, P1);
    for typed in ["T", "J", "MC"] {
        run(&mut h, typed);
    }
    click(&mut h, P1);
    type_text(&mut h, "1 行目");
    let before = field(&h);
    for text in ["あ", "あい", "愛"] {
        frame(&mut h, [preedit(text)]);
        settle(&mut h);
        assert_eq!(field(&h), before, "{text}");
    }
    frame(&mut h, [commit("愛")]);
    settle(&mut h);
    assert!(field(&h).left() < before.left(), "確定したら追いつく");
}

/// 変換中にクリックしても、IME を 1 フレームも止めない（止めると、OS の側の変換が取り消される）。
#[test]
fn a_click_does_not_stop_the_ime() {
    let mut h = typing_at_p1(true);
    frame(&mut h, [preedit("しんしつ")]);
    settle(&mut h);
    let press = |down| button(P2, PointerButton::Primary, down);
    for events in [
        vec![Event::PointerMoved(P2), press(true)],
        vec![press(false)],
        vec![],
    ] {
        frame(&mut h, events);
        assert!(h.output().platform_output.ime.is_some());
    }
}

/// 変換中のクリック・右クリック・リボン・保存は断る。変換は途切れず、確定すれば続きが打てる。
#[test]
fn a_conversion_survives_clicks_and_file_keys() {
    let (mut h, _) = app_with_fake_dialogs();
    start_typing(&mut h);
    type_text(&mut h, "主");
    frame(&mut h, [preedit("しんしつ")]);
    settle(&mut h);

    click(&mut h, P2);
    right_click(&mut h, P2);
    click_label(&mut h, "LINE");
    for k in [Key::S, Key::N, Key::O] {
        command(&mut h, k);
    }
    assert_eq!(typing(&h).as_deref(), Some("主しんしつ"));
    assert!(texts(&h).is_empty(), "何も置かれない");
    assert!(!h.state().files.is_modal(), "窓は出ない");
    let refused = errors(&h);
    assert!(
        refused.iter().all(|e| e.starts_with("変換中です")),
        "{refused:?}"
    );
    assert!(!refused.is_empty());

    frame(&mut h, [preedit(""), commit("寝室")]);
    settle(&mut h);
    assert_eq!(typing(&h).as_deref(), Some("主寝室"), "変換の続きが届く");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["主寝室"]);
}

// ---- 打っている間のキー ----------------------------------------------------------

/// `Shift+Enter` で改行し、複数行の 1 つの文字になる。
#[test]
fn shift_enter_starts_a_new_line() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    type_text(&mut h, "12.5㎡");
    assert_eq!(typing(&h).as_deref(), Some("居間\n12.5㎡"));
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間\n12.5㎡"]);
}

/// 打っている間、図面やコマンドラインへキーが効かない。
#[test]
fn keys_do_not_reach_the_drawing_while_typing() {
    for dynamic in [false, true] {
        let mut h = app_with_dynamic(dynamic);
        hover(&mut h, P1);
        run(&mut h, "L");
        click(&mut h, P1);
        click(&mut h, P2);
        press(&mut h, Key::Escape);
        run(&mut h, "T");
        click(&mut h, egui::pos2(500.0, 500.0));
        let before = h.state().current_settings();

        type_text(&mut h, "LINE 1");
        press(&mut h, Key::ArrowLeft);
        for k in [Key::Delete, Key::F3, Key::F8, Key::F10, Key::F12, Key::Tab] {
            press(&mut h, k);
        }
        command(&mut h, Key::A);
        command(&mut h, Key::Num1);
        assert_eq!(h.state().current_settings(), before, "切り替えは効かない");
        assert_eq!(typing(&h).as_deref(), Some("LINE "), "欄の中には効く");
        assert_eq!(h.state().session.cmdline.input(), "");
        assert!(h.state().session.selection.is_empty());
        assert_eq!(lines(&h).len(), 1, "線は消えない");
    }
}

/// 打っている間の `Ctrl+Z` は、打った文字の取り消し。置いた後なら、置いた文字が 1 回で消える。
#[test]
fn undo_is_for_the_field_first_then_for_the_placed_text() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    // egui は、変化が落ち着いた所を取り消しの区切りにする。
    h.run_steps(10);
    type_text(&mut h, "と台所");
    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some("居間"));
    assert!(h.state().session.has_active_tool());

    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間"]);
    command(&mut h, Key::Z);
    assert!(texts(&h).is_empty(), "1 回で消える");
    assert_eq!(typing(&h), None, "欄は開かない");
    assert_eq!(h.state().session.active_command(), Some("TEXT"));
    // 次の文字の Ctrl+Z で、前に打った文字が出てこない。
    click(&mut h, P2);
    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some(""));
}

/// `Esc` は打った文字を捨てて、次の位置を待つ。捨てた文字は `Ctrl+Z` で欄ごと戻る。
#[test]
fn escape_discards_and_undo_brings_it_back() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "長い説明");
    press(&mut h, Key::Escape);
    assert_eq!(typing(&h), None);
    assert!(texts(&h).is_empty());
    assert_eq!(h.state().session.active_command(), Some("TEXT"));

    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some("長い説明"));
    type_text(&mut h, "書き");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["長い説明書き"], "続きから打てる");

    // 何も打っていなければ、戻すものも無い。
    click(&mut h, P2);
    press(&mut h, Key::Escape);
    command(&mut h, Key::Z);
    assert_eq!(typing(&h), None);
    assert!(texts(&h).is_empty(), "前に置いた文字が消える");
}

/// 確定した `Enter`・閉じた `Esc` を押し続けても、コマンドは終わらず、始め直しもしない。
#[test]
fn holding_the_key_does_nothing_more() {
    for k in [Key::Enter, Key::Escape] {
        let mut h = typing_at_p1(true);
        type_text(&mut h, "居間");
        let [down, up] = key(k);
        frame(&mut h, [down.clone()]);
        for _ in 0..6 {
            frame(&mut h, [down.clone()]);
        }
        assert_eq!(h.state().session.active_command(), Some("TEXT"), "{k:?}");
        assert_eq!(typing(&h), None);
        frame(&mut h, [up]);
        press(&mut h, k);
        assert_eq!(h.state().session.active_command(), None, "押し直せば終わる");
    }
}

/// 貼り付けた文字列のタブや改行の書き方で、置けない文字にならない。
#[test]
fn pasted_control_characters_are_cleaned() {
    let mut h = typing_at_p1(true);
    frame(&mut h, [Event::Paste("階段\t上\r\nUP\u{7}".to_owned())]);
    settle(&mut h);
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["階段 上\nUP"]);
}

/// 空・空白だけの確定は何も置かず、次の位置を待つ。
#[test]
fn an_empty_text_is_not_placed() {
    let mut h = typing_at_p1(true);
    press(&mut h, Key::Enter);
    assert_eq!(typing(&h), None);
    click(&mut h, P1);
    type_text(&mut h, "  ");
    press(&mut h, Key::Enter);
    assert!(texts(&h).is_empty());
    assert_eq!(errors(&h), Vec::<String>::new());
    assert_eq!(h.state().session.active_command(), Some("TEXT"));
}

// ---- マウス --------------------------------------------------------------------

/// 欄の外のクリック 1 回で、確定してそこに次の文字を始める。右クリックは確定だけ。
#[test]
fn a_click_outside_confirms_and_starts_the_next() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    click(&mut h, P2);
    assert_eq!(contents(&h), ["居間"]);
    assert_eq!(typing(&h).as_deref(), Some(""), "次が打てる");
    type_text(&mut h, "台所");
    right_click(&mut h, P1);
    assert_eq!(contents(&h), ["居間", "台所"]);
    assert_eq!(typing(&h), None);
    assert!(texts(&h)[1].position.eq_tol(model(&h, P2)));
    right_click(&mut h, P1);
    assert_eq!(h.state().session.active_command(), None, "もう一度で終わる");
}

/// リボンのボタンを押すと、確定してからそのコマンドが始まる。
#[test]
fn a_ribbon_button_confirms_first() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    click_label(&mut h, "LINE");
    assert_eq!(contents(&h), ["居間"]);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

/// 記号・揃えのボタンとパンの後も、欄に続けて打てる。欄は図面と一緒に動く。
#[test]
fn tools_and_panning_keep_the_field_focused() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "100");
    click_label(&mut h, "φ");
    type_text(&mut h, "x");
    click_label(&mut h, "揃え 中央");
    type_text(&mut h, "y");
    let before = field(&h);
    drag(
        &mut h,
        PointerButton::Middle,
        P2,
        P2 + egui::vec2(-60.0, -40.0),
    );
    let moved = field(&h).min - before.min;
    assert!(
        (moved - egui::vec2(-60.0, -40.0)).length() < 1.5,
        "{moved:?}"
    );
    type_text(&mut h, "z");
    press(&mut h, Key::Enter);
    let text = &texts(&h)[0];
    assert_eq!(text.content, "100φxyz");
    assert_eq!(text.align, TextAlign::new(HAlign::Center, VAlign::Middle));

    // 変えた揃えは、次の文字にも使う。
    click(&mut h, P2);
    type_text(&mut h, "次");
    press(&mut h, Key::Enter);
    assert_eq!(texts(&h)[1].align, text.align);
}

/// 高さの欄に打って `Enter` で決めても、文字は確定しない。`Esc` なら打つ前の高さに戻る。
#[test]
fn the_height_field_takes_its_own_enter_and_escape() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    let first = h
        .state()
        .session
        .text_entry()
        .expect("打っている")
        .text
        .height;
    let value = |h: &Harness<'_, CadApp>| h.state().session.text_entry().map(|e| e.text.height);
    for (typed, end, want) in [("7", Key::Enter, 7.0), ("9", Key::Escape, 7.0)] {
        let role = egui::accesskit::Role::SpinButton;
        let at = h.query_all_by_role(role).next().expect("高さの欄").rect();
        click(&mut h, at.center());
        command(&mut h, Key::A);
        type_text(&mut h, typed);
        press(&mut h, end);
        assert_eq!(typing(&h).as_deref(), Some("居間"), "{end:?}");
        assert!(
            value(&h).is_some_and(|v| eq_len(v, want)),
            "{first} → {:?}",
            value(&h)
        );
    }
    type_text(&mut h, "2");
    press(&mut h, Key::Enter);
    let text = &texts(&h)[0];
    assert_eq!(text.content, "居間2", "閉じずに続けて打てる");
    assert!(eq_len(text.height, 7.0));
}

/// 折り返しの幅は、枠をドラッグして決められる。離したらすぐ打てる。
#[test]
fn dragging_a_box_sets_the_wrap_width() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    run(&mut h, "W");
    drag(&mut h, PointerButton::Primary, P1, P2);
    assert_eq!(typing(&h).as_deref(), Some(""), "離したら打てる");
    type_text(&mut h, "あいうえおかきくけこ");
    press(&mut h, Key::Enter);
    let text = &texts(&h)[0];
    let (a, b) = (model(&h, P1), model(&h, P2));
    assert!(text.position.eq_tol(Point2::new(a.x, a.y)), "{text:?}");
    assert!(
        text.wrap_width.is_some_and(|w| eq_len(w, b.x - a.x)),
        "{text:?}"
    );
    assert_eq!(text.align.v, VAlign::Top);
}

/// 高さと角度は 2 点でも決められ、次の文字にも使う。
#[test]
fn height_and_angle_can_be_measured() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    run(&mut h, "H");
    click(&mut h, P1);
    click(&mut h, P1 + egui::vec2(0.0, -40.0));
    run(&mut h, "R");
    click(&mut h, P1);
    click(&mut h, P1 + egui::vec2(0.0, -40.0));
    click(&mut h, P1);
    type_text(&mut h, "縦");
    press(&mut h, Key::Enter);
    let text = &texts(&h)[0];
    let height = model(&h, P1).dist(model(&h, P1 + egui::vec2(0.0, -40.0)));
    assert!(eq_len(text.height, height), "{text:?}");
    assert!(
        eq_angle(text.rotation, std::f64::consts::FRAC_PI_2),
        "{text:?}"
    );
}

/// 欄は、作図領域の端の文字でも、狭い画面でも、作図領域に収まる。
#[test]
fn the_field_stays_inside_the_canvas() {
    for (size, at) in [
        (egui::vec2(1280.0, 800.0), egui::pos2(1270.0, 640.0)),
        (egui::vec2(800.0, 600.0), egui::pos2(790.0, 200.0)),
        (egui::vec2(800.0, 600.0), egui::pos2(5.0, 440.0)),
    ] {
        let mut h = app();
        h.set_size(size);
        settle(&mut h);
        hover(&mut h, at);
        run(&mut h, "T");
        click(&mut h, at);
        type_text(&mut h, "居間");
        let canvas = h.state().viewport.rect();
        assert!(
            canvas.expand(0.5).contains_rect(field(&h)),
            "{size:?} {at:?}"
        );
    }
}

// ---- 保存・閉じる・新規 ------------------------------------------------------------

/// 打っている途中の保存には、打った文字も入る。
#[test]
fn saving_includes_the_text_being_typed() {
    let dir = crate::test_util::TempDir::new("text_save");
    let path = dir.join("text.ymc");
    let (mut h, fake) = app_with_fake_dialogs();
    start_typing(&mut h);
    type_text(&mut h, "居間");
    command(&mut h, Key::S);
    fake.reply(DialogReply::Picked(path.clone()));
    settle(&mut h);
    assert_eq!(contents(&h), ["居間"]);
    assert!(!h.state().doc.is_dirty(), "保存した");
    let saved = cad_core::native::read::read_from_file(&path).expect("読める");
    assert_eq!(saved.entities().iter().count(), 1);
}

/// 打っている途中の新規・開く・✕ は、打った文字を図面に残してから、保存するかを聞く。
#[test]
fn leaving_midway_keeps_the_text_and_asks() {
    for leave in ["新規", "開く", "閉じる"] {
        let (mut h, _) = app_with_fake_dialogs();
        start_typing(&mut h);
        type_text(&mut h, "居間");
        match leave {
            "新規" => command(&mut h, Key::N),
            "開く" => command(&mut h, Key::O),
            _ => request_close(&mut h),
        }
        assert!(h.state().files.is_modal(), "{leave}: 確認が出る");
        assert_eq!(contents(&h), ["居間"], "{leave}");
        press(&mut h, Key::Escape);
        assert_eq!(contents(&h), ["居間"], "{leave}: やめても残る");
    }
}

/// 変換の途中で ✕ を押しても、打った文字は消えない（確認が出る）。
#[test]
fn closing_during_a_conversion_loses_nothing() {
    let (mut h, _) = app_with_fake_dialogs();
    start_typing(&mut h);
    frame(&mut h, [preedit("いま")]);
    settle(&mut h);
    request_close(&mut h);
    assert!(h.state().files.is_modal());
    assert_eq!(contents(&h), ["いま"]);
}

// ---- 直す ----------------------------------------------------------------------

/// ダブルクリックで直せる。確定して、`Ctrl+Z` 1 回で戻る。選んである文字でも同じ。
#[test]
fn double_clicking_a_text_edits_it() {
    for selected in [false, true] {
        let mut h = app();
        let id = add_text(&mut h, P1, "居間");
        let at = on_text(&h, id);
        if selected {
            click(&mut h, at);
            h.run_steps(10);
        }
        double_click(&mut h, at);
        assert_eq!(
            typing(&h).as_deref(),
            Some("居間"),
            "中身が入った欄（{selected}）"
        );
        type_text(&mut h, "と台所");
        press(&mut h, Key::Enter);
        assert_eq!(contents(&h), ["居間と台所"]);
        assert_eq!(h.state().session.active_command(), None, "直したら終わる");

        command(&mut h, Key::Z);
        assert_eq!(contents(&h), ["居間"]);
        // ダブルクリックは、空の Enter で繰り返す対象にしない。
        assert_eq!(h.state().session.cmdline.last_command(), None);
    }
}

/// 直すのをやめる・変えずに確定する・空にして確定する、のどれも図面を変えない。
#[test]
fn an_edit_that_changes_nothing_leaves_the_drawing_alone() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    let before = h.state().doc.revision();
    for (typed, end) in [(Some("X"), Key::Escape), (None, Key::Enter)] {
        double_click_text(&mut h, id);
        assert!(typing(&h).is_some());
        if let Some(t) = typed {
            type_text(&mut h, t);
        }
        press(&mut h, end);
        assert_eq!(typing(&h), None);
        h.run_steps(10);
    }
    double_click_text(&mut h, id);
    command(&mut h, Key::A);
    press(&mut h, Key::Backspace);
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間"]);
    assert_eq!(h.state().doc.revision(), before);
    let infos = lines_of(&h, LineKind::Info);
    assert!(
        infos.iter().any(|l| l.contains("元の文字のまま")),
        "{infos:?}"
    );
}

/// 直している間の外のクリックは、確定するだけ。次の文字は始めず、選択も変えない。
#[test]
fn a_click_outside_an_edit_only_confirms() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    let at = on_text(&h, id);
    double_click(&mut h, at);
    type_text(&mut h, "2");
    click(&mut h, P2);
    assert_eq!(contents(&h), ["居間2"]);
    assert!(!h.state().session.has_active_tool());
    assert!(h.state().session.selection.contains(id), "選んだまま");
}

/// `ED` でも直せる。選んであればすぐ、無ければクリックで。
#[test]
fn textedit_works_from_the_keyboard() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    run(&mut h, "ED");
    assert_eq!(typing(&h), None);
    let at = on_text(&h, id);
    click(&mut h, at);
    type_text(&mut h, "2");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間2"]);

    press(&mut h, Key::Escape);
    let at = on_text(&h, id);
    click(&mut h, at);
    run(&mut h, "ED");
    assert_eq!(typing(&h).as_deref(), Some("居間2"));
}

/// 配置のダブルクリックは、中身の編集に入る。線のダブルクリックは何もしない。コマンドの最後のクリックに
/// 続けて押したのは、ダブルクリックにしない。
#[test]
fn double_clicking_a_component_enters_it() {
    let mut h = app();
    let (_, at) = with_bound_component(&mut h);
    settle(&mut h);
    let pos = h.state().viewport.model_to_screen(at);
    double_click(&mut h, pos);
    assert!(h.state().session.editing().is_some());
    assert_eq!(errors(&h), Vec::<String>::new());

    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    click(&mut h, P1);
    click(&mut h, P2);
    press(&mut h, Key::Escape);
    double_click(&mut h, P1 + (P2 - P1) * 0.3);
    assert!(!h.state().session.has_active_tool());

    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    run(&mut h, "C");
    click(&mut h, P2);
    double_click_text(&mut h, id);
    assert_eq!(typing(&h), None, "円の最後のクリックは 1 回目に数えない");
}

/// 編集の中でも文字を置け、`enter_edit` した先の配置のダブルクリックは理由を言って断る。
#[test]
fn a_component_inside_an_edit_is_refused() {
    let mut h = app();
    let (_, at) = with_bound_component(&mut h);
    settle(&mut h);
    enter_edit(&mut h, at);
    start_typing(&mut h);
    type_text(&mut h, "窓");
    press(&mut h, Key::Enter);
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["窓"]);
    assert!(h.state().session.editing().is_some());
    assert!(!shows(&h, "文字を入力"));
}

/// コマンドを終わらせたクリックに続けてもう 1 回押しても、打ち直しにならない。
#[test]
fn the_click_that_ends_a_command_does_not_start_an_edit() {
    let mut h = app();
    hover(&mut h, P1);
    let id = add_text(&mut h, P2, "居間");
    // 履歴が何行あっても、クリックの間に文字の場所は動かない。
    for _ in 0..5 {
        run(&mut h, "L");
        press(&mut h, Key::Escape);
    }
    // 文字に重ならない線を動かし、目的点に文字の上を指す。
    run(&mut h, "L");
    for x in [500.0, 550.0] {
        click(&mut h, egui::pos2(x, 450.0));
    }
    press(&mut h, Key::Escape);
    run(&mut h, "M");
    click(&mut h, egui::pos2(525.0, 450.0));
    press(&mut h, Key::Enter);
    click(&mut h, egui::pos2(300.0, 450.0));
    let before = lines(&h);
    double_click_text(&mut h, id);
    assert_ne!(lines(&h), before, "前提: 線が動いて終わった");
    assert_eq!(h.state().session.active_command(), None);
    assert_eq!(typing(&h), None);
}

/// 続けて置いているときに、コマンドの名前と同じ字を打つと、文字になることを決める前に言う。文字として入るのは同じ。
#[test]
fn a_command_name_typed_as_the_next_text_is_pointed_out() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "L");
    let note = "LINE は Esc → Enter の後で";
    assert!(!shows(&h, note), "1 つ目は、文字を打つつもりで始めている");
    press(&mut h, egui::Key::Enter);

    let enter = |h: &Harness<'_, CadApp>| match h.state().session.cmdline.hint_shown() {
        Some(Hint::Actions(actions)) => {
            let enter = actions.items.iter().find(|a| a.key == "Enter");
            enter.map(|a| a.text.clone()).unwrap_or_default()
        }
        other => panic!("案内が出ている: {other:?}"),
    };
    let ahead = "LINE は、空の Enter で終えてから";
    for (typed, is_command) in [("l", true), ("LINE", true), ("Lx", false), ("h", false)] {
        type_text(&mut h, typed);
        assert_eq!(enter(&h).contains(ahead), is_command, "{typed}");
        press(&mut h, egui::Key::Escape);
    }
    run(&mut h, "L");
    assert!(h.state().session.has_active_tool());
    let at = P1 + egui::vec2(120.0, 60.0);
    click(&mut h, at);
    assert_eq!(typing(&h).as_deref(), Some("L"), "打った字はそのまま入る");
    assert!(shows(&h, note));
    // 変換中の字は読まない。
    type_text(&mut h, "x");
    assert!(!shows(&h, note));
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Enter);
    assert!(
        !h.state().session.has_active_tool(),
        "言われたとおりに終わる"
    );
}
