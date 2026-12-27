//! 文字を打つ間に、打った文字を失わない・取り違えないこと（Issue #10 のレビューで見つかったもの、ADR-0058）。

use cad_core::command::SetLayerProperties;
use cad_core::geom::tolerance::{eq_len, wrap_signed};
use cad_core::geom::Point2;
use cad_core::text::{TextAlign, VAlign};
use cad_core::LayerId;
use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::Harness;

use super::context_menu::{button, drag};
use super::file_dialog::{app_with_fake_dialogs, lines_of, request_close};
use super::open_file::app_with_settings;
use super::redo_ids::{errors, run};
use super::text_entry::{
    add_text, click_label, command, commit, contents, double_click, double_click_text, field,
    on_text, start_typing, texts, typing, typing_at_p1,
};
use super::{
    app, click, frame, hover, key, key_with, lines, model, preedit, press, settle, type_text,
    CadApp, P1, P2,
};
use crate::cmdline::LineKind;

fn height(h: &Harness<'_, CadApp>) -> f64 {
    let entry = h.state().session.text_entry().expect("打っている");
    entry.text.height
}

/// `n` 番目の数値の欄（高さ・角度・折返し）をクリックする。
fn click_value(h: &mut Harness<'_, CadApp>, n: usize) {
    use egui_kittest::kittest::Queryable as _;
    let role = egui::accesskit::Role::SpinButton;
    let at = h.query_all_by_role(role).nth(n).expect("数値の欄").rect();
    click(h, at.center());
}

pub(super) fn click_quick(h: &mut Harness<'_, CadApp>, name: &str) {
    let buttons = &h.state().ribbon.probe().buttons;
    let at = buttons.iter().find(|b| b.name == name).expect(name).rect;
    click(h, at.center());
}

fn infos(h: &Harness<'_, CadApp>) -> Vec<String> {
    lines_of(h, LineKind::Info)
}

fn active(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

/// `P1` から `P2` へ線を引いて、`T` を始めて `P1` をクリックした所。
fn typing_after_a_line() -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "L");
    click(&mut h, P1);
    click(&mut h, P2);
    press(&mut h, Key::Escape);
    start_typing(&mut h);
    h
}

// ---- 日本語入力 ----------------------------------------------------------------

/// 変換を終えた後も空の `Preedit` を送り続ける環境（GNOME の Wayland + fcitx5）でも、確定も取り消しも効く。
#[test]
fn empty_preedits_do_not_block_the_keys() {
    for k in [Key::Enter, Key::Escape] {
        let mut h = typing_at_p1(true);
        frame(&mut h, [preedit("いま")]);
        frame(&mut h, [preedit(""), commit("居間")]);
        for _ in 0..3 {
            frame(&mut h, [preedit("")]);
        }
        let events = [preedit("")].into_iter().chain(key(k));
        frame(&mut h, events);
        settle(&mut h);
        assert_eq!(typing(&h), None, "{k:?}");
        let want: &[&str] = if k == Key::Enter { &["居間"] } else { &[] };
        assert_eq!(contents(&h), want);
    }
}

/// 日本語入力をオンにしたまま、数値の欄に打てる。文字の欄へ移らず、変換を決めた `Enter` で数値も文字も確定しない。
#[test]
fn values_are_typed_with_the_ime_on() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    click_value(&mut h, 0);
    command(&mut h, Key::A);
    for text in ["１", "１２"] {
        frame(&mut h, [preedit(text)]);
        settle(&mut h);
        assert_eq!(typing(&h).as_deref(), Some("居間"), "文字には入らない");
    }
    // 変換を決めた Enter が、同じフレームに届く。
    let committed = [preedit(""), commit("12")].into_iter();
    frame(&mut h, committed.chain(key(Key::Enter)));
    settle(&mut h);
    press(&mut h, Key::Enter);
    assert!(eq_len(height(&h), 12.0), "{}", height(&h));
    // 数値を決めたら、また文字が打てる。
    type_text(&mut h, "2");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間2"]);
}

/// 変換中にほかの欄へ移って離れたら、続きが打てる。
#[test]
fn the_field_takes_the_focus_back() {
    let mut h = typing_at_p1(true);
    frame(&mut h, [preedit("いま")]);
    settle(&mut h);
    let other = egui::Id::new("ほかの欄");
    h.ctx.memory_mut(|m| m.request_focus(other));
    settle(&mut h);
    h.ctx.memory_mut(|m| m.surrender_focus(other));
    settle(&mut h);
    type_text(&mut h, "2");
    assert_eq!(typing(&h).as_deref(), Some("いま2"));
}

/// 変換中は、パネルからの変更を断る（直している文字のレイヤを固定すると、打った分ごと消える）。
#[test]
fn panels_wait_for_a_conversion() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    double_click_text(&mut h, id);
    frame(&mut h, [preedit("と")]);
    settle(&mut h);
    let before = h.state().doc.revision();
    let erase = cad_core::command::DeleteEntities::new("ERASE", vec![id]);
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(erase), doc);
    settle(&mut h);
    assert_eq!(h.state().doc.revision(), before);
    assert_eq!(typing(&h).as_deref(), Some("居間と"));
    assert!(errors(&h).iter().any(|e| e.starts_with("変換中です")));
}

// ---- 数値を打ちかけたクリック ----------------------------------------------------------

/// 高さと角度の途中で数を打っていれば、クリックは見えているその数で決める（2 点の距離にしない）。
#[test]
fn a_click_confirms_the_typed_height_and_angle() {
    for first_clicked in [false, true] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "T");
        for (option, typed) in [("H", "5"), ("R", "30")] {
            run(&mut h, option);
            if first_clicked {
                click(&mut h, P1);
            }
            type_text(&mut h, typed);
            click(&mut h, P2);
        }
        let text = h.state().session.tool_settings().text;
        assert!(text.height.is_some_and(|v| eq_len(v, 5.0)), "{text:?}");
        assert!(eq_len(text.rotation.to_degrees(), 30.0), "{text:?}");
    }
}

// ---- 取り消し --------------------------------------------------------------------

/// `Esc` で捨てた文字は、コマンドが終わった後の `Ctrl+Z` でも欄ごと戻る。前に描いた線は消えない。
#[test]
fn discarded_text_comes_back_after_the_command_ended() {
    let mut h = typing_after_a_line();
    type_text(&mut h, "長い説明");
    for _ in 0..3 {
        press(&mut h, Key::Escape);
    }
    assert_eq!(active(&h), None);
    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some("長い説明"));
    assert_eq!(lines(&h).len(), 1);
    press(&mut h, Key::Enter);
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["長い説明"]);
    command(&mut h, Key::Z);
    assert!(texts(&h).is_empty(), "置いた後は、ふつうの取り消し");
    assert_eq!(typing(&h), None);
}

/// 捨てた後に現在レイヤを替えても、`Ctrl+Z` で戻るのは文字。前に描いた線は消えない。
#[test]
fn discarded_text_comes_back_after_switching_the_current_layer() {
    let mut h = typing_after_a_line();
    let doc = &mut h.state_mut().doc;
    let add = cad_core::command::AddLayer::new("壁", cad_core::AciColor::RED);
    doc.apply(Box::new(add)).expect("レイヤ");
    let wall = doc.layers().by_name("壁").expect("ある");
    type_text(&mut h, "長い説明");
    for _ in 0..3 {
        press(&mut h, Key::Escape);
    }
    let app = h.state_mut();
    app.session.set_current_layer(wall, &mut app.doc);
    settle(&mut h);
    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some("長い説明"));
    assert_eq!(lines(&h).len(), 1);
}

/// 直している途中の `Esc` も同じ。
#[test]
fn a_discarded_edit_comes_back() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    double_click_text(&mut h, id);
    type_text(&mut h, "と台所");
    press(&mut h, Key::Escape);
    assert_eq!(active(&h), None);
    assert!(infos(&h).iter().any(|l| l.contains("Ctrl+Z で戻せます")));
    command(&mut h, Key::Z);
    assert_eq!(typing(&h).as_deref(), Some("居間と台所"));
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間と台所"]);
}

/// 別のコマンドを始めるか図面を変えたら、捨てた文字は戻さない。
#[test]
fn discarded_text_is_forgotten_after_other_work() {
    for draws in [false, true] {
        let mut h = typing_after_a_line();
        type_text(&mut h, "長い説明");
        press(&mut h, Key::Escape);
        press(&mut h, Key::Escape);
        run(&mut h, "L");
        if draws {
            click(&mut h, P2);
            click(&mut h, P1);
        }
        press(&mut h, Key::Escape);
        let before = lines(&h).len();
        command(&mut h, Key::Z);
        assert_eq!(typing(&h), None);
        assert_eq!(lines(&h).len(), before - 1, "線の取り消し");
    }
}

/// 打っている間のボタンの ↶ ↷ は、欄の中で効く。打った文字は確定されず、図面の線も消えない。
#[test]
fn undo_buttons_work_inside_the_field() {
    let mut h = typing_after_a_line();
    type_text(&mut h, "居間");
    h.run_steps(10);
    type_text(&mut h, "と台所");
    click_quick(&mut h, "UNDO");
    assert_eq!(typing(&h).as_deref(), Some("居間"));
    click_quick(&mut h, "REDO");
    assert_eq!(typing(&h).as_deref(), Some("居間と台所"));
    assert_eq!((texts(&h).len(), lines(&h).len()), (0, 1));
    type_text(&mut h, "2");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["居間と台所2"], "続けて打てる");
}

// ---- 高さ ------------------------------------------------------------------------

/// 自動で決めた高さは、同じ図面の中だけで使う。利用者が変えた高さは、次の図面でも使う。
#[test]
fn only_a_chosen_height_is_remembered() {
    let remembered = |h: &Harness<'_, CadApp>| h.state().current_settings().tools.text.height;
    let mut h = typing_at_p1(true);
    let first = height(&h);
    type_text(&mut h, "居間");
    press(&mut h, Key::Enter);
    assert_eq!(remembered(&h), None);

    // 拡大しても、同じ図面の次の文字は同じ高さ。
    run(&mut h, "");
    frame(
        &mut h,
        [Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 20.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }],
    );
    h.run_steps(30);
    start_typing(&mut h);
    assert!(eq_len(height(&h), first));
    press(&mut h, Key::Escape);
    press(&mut h, Key::Escape);

    // 新しい図面では、その表示に合わせて決め直す。
    h.state_mut().doc.mark_saved(None);
    command(&mut h, Key::N);
    assert!(texts(&h).is_empty(), "前提: 新しい図面");
    start_typing(&mut h);
    assert!(!eq_len(height(&h), first), "{first}");

    click_value(&mut h, 0);
    command(&mut h, Key::A);
    type_text(&mut h, "7");
    press(&mut h, Key::Enter);
    type_text(&mut h, "台所");
    press(&mut h, Key::Enter);
    assert!(remembered(&h).is_some_and(|v| eq_len(v, 7.0)));
}

/// 前に決めた高さが、いまの表示で読めない大きさなら、欄に出す。
#[test]
fn an_unreadable_height_is_pointed_out() {
    use egui_kittest::kittest::Queryable as _;
    for (typed, word) in [("0.01", "小さく"), ("100000", "大きく"), ("20", "")] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "T");
        run(&mut h, "H");
        run(&mut h, typed);
        click(&mut h, P1);
        let warned = h.query_by_label_contains("この表示では").is_some();
        assert_eq!(warned, !word.is_empty(), "{typed}");
        if warned {
            assert!(h.query_by_label_contains(word).is_some(), "{typed}");
        }
    }
}

// ---- 置けない形 --------------------------------------------------------------------

/// 長すぎる・大きすぎて置けない文字を打っている間は、別のコマンド・新規・保存・✕ を断る。文字は消えない。
#[test]
fn text_that_cannot_be_placed_is_not_thrown_away() {
    for leave in ["LINE", "新規", "保存", "✕"] {
        let (mut h, _) = app_with_fake_dialogs();
        start_typing(&mut h);
        type_text(&mut h, "居間");
        if leave == "LINE" {
            frame(&mut h, [Event::Paste("あ".repeat(100_000))]);
        } else {
            let entry = h.state_mut().session.text_entry_mut();
            entry.expect("打っている").text.height = f64::MAX;
        }
        settle(&mut h);
        let typed = typing(&h);
        match leave {
            "LINE" => click_label(&mut h, "LINE"),
            "新規" => command(&mut h, Key::N),
            "保存" => command(&mut h, Key::S),
            _ => request_close(&mut h),
        }
        assert_eq!(active(&h), Some("TEXT"), "{leave}");
        assert!(typed.is_some() && typing(&h) == typed, "{leave}");
        assert!(!h.state().files.is_modal(), "{leave}");
        let refused = errors(&h);
        assert_eq!(refused.len(), 1, "{leave}: {refused:?}");
        assert!(refused[0].contains("図面に置けません"), "{refused:?}");
        assert!(!refused[0].contains("ジオメトリ"), "{refused:?}");
    }
}

// ---- 直す ----------------------------------------------------------------------

/// 末尾に空白や改行を足しただけなら、直したことにしない。
#[test]
fn trailing_blanks_are_not_a_change() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    let before = h.state().doc.revision();
    double_click_text(&mut h, id);
    type_text(&mut h, "  ");
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    press(&mut h, Key::Enter);
    assert_eq!(typing(&h), None);
    assert_eq!(h.state().doc.revision(), before);
}

/// 直している途中に別の文字をダブルクリックしたら、確定してそのまま直しに入る。
#[test]
fn double_clicking_another_text_moves_on_to_it() {
    let mut h = app();
    let (a, b) = (add_text(&mut h, P1, "居間"), add_text(&mut h, P2, "台所"));
    double_click_text(&mut h, a);
    type_text(&mut h, "1");
    h.run_steps(20);
    double_click_text(&mut h, b);
    assert_eq!(contents(&h), ["居間1", "台所"]);
    assert_eq!(typing(&h).as_deref(), Some("台所"));
}

/// 中身を消している間は、確定すると元のままになることを欄に出す。
#[test]
fn a_blank_edit_says_what_happens() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    double_click_text(&mut h, id);
    assert!(h.query_by_label_contains("元のまま").is_none());
    command(&mut h, Key::A);
    press(&mut h, Key::Backspace);
    settle(&mut h);
    assert!(h.query_by_label_contains("空なら元のまま").is_some());
}

// ---- 位置を決める ------------------------------------------------------------------

/// 位置を待っている間のドラッグは、折り返しの枠になる。取り消しは 1 回で枠を引く前に戻る。
#[test]
fn a_drag_while_placing_makes_a_box() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    drag(&mut h, PointerButton::Primary, P1, P2);
    assert_eq!(typing(&h).as_deref(), Some(""));
    type_text(&mut h, "説明");
    press(&mut h, Key::Enter);
    let text = &texts(&h)[0];
    let width = model(&h, P2).x - model(&h, P1).x;
    assert!(text.wrap_width.is_some_and(|w| eq_len(w, width)));
    assert_eq!(text.align.v, VAlign::Top);
    command(&mut h, Key::Z);
    assert!(texts(&h).is_empty());
    let prompt = h.state().session.prompt();
    assert!(prompt.starts_with("文字の位置"), "{prompt}");
}

/// 手が揺れただけのクリックと、押したまま止まっていただけのクリックは、枠にしない。
#[test]
fn a_shaky_click_is_not_a_box() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    drag(
        &mut h,
        PointerButton::Primary,
        P1,
        P1 + egui::vec2(8.0, 14.0),
    );
    assert_eq!(typing(&h).as_deref(), Some(""));
    let entry = h.state().session.text_entry().expect("打っている");
    assert_eq!(entry.text.wrap_width, None);

    // 離した後にマウスを動かしても、枠は始まらない。
    press(&mut h, Key::Escape);
    frame(&mut h, [button(P1, PointerButton::Primary, true)]);
    frame(&mut h, [button(P1, PointerButton::Primary, false)]);
    press(&mut h, Key::Escape);
    frame(&mut h, [Event::PointerMoved(P2)]);
    settle(&mut h);
    let prompt = h.state().session.prompt();
    assert!(prompt.contains("文字の位置を指定"), "{prompt}");
}

/// 位置より先に打った文字は、次に開く欄に入る。オプションの字は、これまでどおりオプション。
#[test]
fn text_typed_before_placing_is_carried_over() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    run(&mut h, "Kitchen台所");
    assert_eq!(errors(&h), Vec::<String>::new());
    let prompt = h.state().session.prompt();
    assert!(prompt.starts_with("打った文字の位置"), "{prompt}");
    run(&mut h, "h");
    run(&mut h, "12");
    press(&mut h, Key::Enter);
    assert_eq!(active(&h), Some("TEXT"), "打った文字があるうちは終わらない");
    click(&mut h, P1);
    assert_eq!(typing(&h).as_deref(), Some("Kitchen台所"));
    assert!(eq_len(height(&h), 12.0));
    type_text(&mut h, "2");
    press(&mut h, Key::Enter);
    assert_eq!(contents(&h), ["Kitchen台所2"]);
    click(&mut h, P2);
    assert_eq!(typing(&h).as_deref(), Some(""), "次には残らない");
}

/// 行を足しても、1 行目は動かない。揃えを選んだら、クリックした所がその揃えの基準点になる。
#[test]
fn adding_lines_keeps_the_first_line_in_place() {
    let first_line = |h: &Harness<'_, CadApp>| -> Point2 {
        let text = h
            .state()
            .session
            .text_entry()
            .expect("打っている")
            .text
            .clone();
        text.to_model(text.layout().lines[0].origin)
    };
    let mut h = typing_at_p1(true);
    let at = model(&h, P1);
    type_text(&mut h, "居間");
    for _ in 0..2 {
        frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
        settle(&mut h);
        assert!(first_line(&h).eq_tol(at), "{:?}", first_line(&h));
    }
    // 末尾の空の行は落とすが、1 行目はそのまま。
    type_text(&mut h, "x");
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    press(&mut h, Key::Enter);
    let placed = texts(&h)[0].clone();
    assert_eq!(placed.content, "居間\n\nx");
    let first = placed.to_model(placed.layout().lines[0].origin);
    assert!(first.eq_tol(at), "{first:?}");

    click(&mut h, P1);
    type_text(&mut h, "a");
    frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
    type_text(&mut h, "b");
    click_label(&mut h, "揃え 左下");
    press(&mut h, Key::Enter);
    assert!(texts(&h)[1].position.eq_tol(model(&h, P1)));
}

// ---- 見え方 --------------------------------------------------------------------------

/// 上にも下にも入らないときは、欄を横に出す。打っている文字を隠さない。
#[test]
fn the_field_goes_beside_a_tall_text() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    let canvas = h.state().viewport.rect();
    let at = egui::pos2(canvas.center().x, canvas.top() + 60.0);
    click(&mut h, at);
    type_text(&mut h, "1");
    let step = f64::from(canvas.height()) / 1.6 / 15.0;
    for _ in 0..40 {
        let entry = h.state().session.text_entry().expect("打っている");
        let on_screen = entry.frame().map(|p| h.state().viewport.model_to_screen(p));
        let frame_rect = egui::Rect::from_points(&on_screen);
        if f64::from(frame_rect.height()) > step * 15.0 {
            assert!(!field(&h).intersects(frame_rect), "{frame_rect:?}");
            return;
        }
        frame(&mut h, key_with(Key::Enter, Modifiers::SHIFT));
        type_text(&mut h, "1");
    }
    panic!("前提: 背の高い文字になる");
}

/// 置いた直後は、マウスを動かすまで次の見本を出さない。
#[test]
fn the_sample_waits_for_the_mouse() {
    let mut h = typing_at_p1(true);
    type_text(&mut h, "居間");
    press(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(h.state().typed_at.is_some());
    hover(&mut h, P2);
    assert!(h.state().typed_at.is_none());
}

/// 図面の文字の上でも、欄の外を 2 回押しただけでは直しに入らない（新しく置いている間）。
#[test]
fn a_double_click_while_placing_starts_the_next_text() {
    let mut h = app();
    let id = add_text(&mut h, P2, "台所");
    start_typing(&mut h);
    type_text(&mut h, "居間");
    let at = on_text(&h, id);
    double_click(&mut h, at);
    assert_eq!(contents(&h), ["台所", "居間"]);
    assert_eq!(active(&h), Some("TEXT"));
}

// ---- 枠と折り返しの幅が残る範囲 ------------------------------------------------------------

fn text_settings(h: &Harness<'_, CadApp>) -> crate::tools::text::TextSettings {
    h.state().current_settings().tools.text
}

/// `T` の途中で、`P1` から `P2` へドラッグして文字を置く。
fn place_by_drag(h: &mut Harness<'_, CadApp>) {
    hover(h, P1);
    run(h, "T");
    drag(h, PointerButton::Primary, P1, P2);
    type_text(h, "説明");
    press(h, Key::Enter);
    let placed = texts(h).pop().expect("置いた");
    assert!(placed.wrap_width.is_some(), "前提: 枠で折り返す");
    assert_eq!(placed.align.v, VAlign::Top);
}

/// ドラッグの枠の幅と揃えは、その文字だけ。次の文字には残らない。
#[test]
fn a_dragged_box_is_for_one_text() {
    let mut h = app();
    place_by_drag(&mut h);
    click(&mut h, P2);
    type_text(&mut h, "玄関ホール");
    press(&mut h, Key::Enter);
    let next = texts(&h).pop().expect("置いた");
    assert_eq!(next.wrap_width, None);
    assert_eq!(next.align, TextAlign::default());
}

/// `W` や欄で決めた幅は、同じ図面の次の文字にも使う。新しい図面では「なし」に戻る。
#[test]
fn a_chosen_wrap_width_lasts_for_the_drawing() {
    for by_field in [false, true] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "T");
        if !by_field {
            run(&mut h, "W");
            run(&mut h, "120");
        }
        click(&mut h, P1);
        if by_field {
            click_value(&mut h, 2);
            command(&mut h, Key::A);
            type_text(&mut h, "120");
            press(&mut h, Key::Enter);
        }
        type_text(&mut h, "居間");
        press(&mut h, Key::Enter);
        // 枠で置いた文字を挟んでも、決めた幅のまま。
        drag(&mut h, PointerButton::Primary, P1, P2);
        type_text(&mut h, "説明");
        press(&mut h, Key::Enter);
        click(&mut h, P2);
        let entry = h.state().session.text_entry().expect("打っている");
        assert!(entry.text.wrap_width.is_some_and(|w| eq_len(w, 120.0)));
        press(&mut h, Key::Escape);
        press(&mut h, Key::Escape);

        h.state_mut().doc.mark_saved(None);
        command(&mut h, Key::N);
        assert!(texts(&h).is_empty(), "前提: 新しい図面");
        start_typing(&mut h);
        let entry = h.state().session.text_entry().expect("打っている");
        assert_eq!(entry.text.wrap_width, None, "{by_field}");
    }
}

/// 折り返しの幅は、次の起動に残さない。前の版の設定に書いてあっても使わない。
#[test]
fn a_wrap_width_does_not_survive_a_restart() {
    let dir = crate::test_util::TempDir::new("text_wrap");
    let path = dir.join("settings.conf");
    std::fs::write(&path, "text_wrap_width = 50\ntext_height = 7\n").expect("書ける");
    let mut h = app_with_settings(&path);
    let loaded = text_settings(&h);
    assert_eq!(loaded.wrap_width, None);
    assert!(loaded.height.is_some_and(|v| eq_len(v, 7.0)), "{loaded:?}");

    place_by_drag(&mut h);
    run(&mut h, "W");
    run(&mut h, "120");
    run(&mut h, "R");
    run(&mut h, "30");
    h.run_steps(200);
    let again = text_settings(&app_with_settings(&path));
    assert!(
        eq_len(again.rotation.to_degrees(), 30.0),
        "前提: 書いた: {again:?}"
    );
    assert_eq!(again.wrap_width, None);
    assert_eq!(again.align, TextAlign::default());
}

/// 文字の高さの 3 倍より狭いドラッグは、枠にしない。
#[test]
fn a_narrow_drag_is_a_click() {
    for (px, is_box) in [(110.0, false), (130.0, true)] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "T");
        run(&mut h, "H");
        let height = h.state().viewport.px_to_model_len(40.0);
        run(&mut h, &height.to_string());
        let to = P1 + egui::vec2(px, 30.0);
        drag(&mut h, PointerButton::Primary, P1, to);
        let entry = h.state().session.text_entry().expect("打っている");
        assert_eq!(entry.text.wrap_width.is_some(), is_box, "{px}px");
        if !is_box {
            assert!(entry.text.position.eq_tol(model(&h, to)), "離した所");
        }
    }
    // 広げてから戻して離しても、クリック。
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "T");
    frame(&mut h, [button(P1, PointerButton::Primary, true)]);
    for to in [P2, P1 + egui::vec2(3.0, 0.0)] {
        frame(&mut h, [Event::PointerMoved(to)]);
    }
    let end = P1 + egui::vec2(3.0, 0.0);
    frame(&mut h, [button(end, PointerButton::Primary, false)]);
    settle(&mut h);
    let entry = h.state().session.text_entry().expect("打っている");
    assert_eq!(entry.text.wrap_width, None);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 極端な値を入れても、欄は画面の中に収まる。
#[test]
fn extreme_values_do_not_stretch_the_field() {
    let mut h = typing_at_p1(true);
    let before = field(&h).width();
    for n in 0..3 {
        click_value(&mut h, n);
        command(&mut h, Key::A);
        type_text(&mut h, "1e300");
        press(&mut h, Key::Enter);
        assert!(
            (field(&h).width() - before).abs() < 1.0,
            "{n}: {:?}",
            field(&h)
        );
    }
}

/// 直している文字が置けない形の間は、パネルからの変更を断る。打った分は消えない。
#[test]
fn panels_wait_while_the_edit_cannot_be_placed() {
    let mut h = app();
    let id = add_text(&mut h, P1, "居間");
    double_click_text(&mut h, id);
    type_text(&mut h, "と台所");
    let entry = h.state_mut().session.text_entry_mut();
    entry.expect("打っている").text.height = f64::MAX;
    settle(&mut h);
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(lock), doc);
    settle(&mut h);
    assert_eq!(typing(&h).as_deref(), Some("居間と台所"));
    assert!(errors(&h)
        .pop()
        .is_some_and(|e| e.contains("図面に置けません")));
}

/// 位置より先に打った文字が置かれずに終わったら、そう伝える。数字だけなら、打つ順を案内する。
#[test]
fn unplaced_text_is_mentioned() {
    for by_ribbon in [false, true] {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "T");
        run(&mut h, "101");
        assert!(errors(&h)
            .pop()
            .is_some_and(|e| e.contains("数字だけの文字")));
        run(&mut h, "台所");
        if by_ribbon {
            click_label(&mut h, "LINE");
        } else {
            press(&mut h, Key::Escape);
        }
        let told = infos(&h);
        let told = told.iter().filter(|l| l.contains("置いていません"));
        assert_eq!(told.count(), 1);
    }
}

/// 数値の欄をクリックして変えずに離れても、表示で丸めた値にならない。打った値は、表示が同じでも入る。
#[test]
fn touching_a_field_keeps_its_exact_value() {
    let height = 12_345_678.123_4;
    let width = 98_765_432.123_4;
    let angle = 0.123_456_789_f64;
    let mut h = typing_at_p1(true);
    let entry = h.state_mut().session.text_entry_mut().expect("打っている");
    entry.text.height = height;
    entry.text.rotation = angle;
    entry.text.wrap_width = Some(width);
    settle(&mut h);
    for n in 0..3 {
        click_value(&mut h, n);
        press(&mut h, Key::Enter);
    }
    let text = &h.state().session.text_entry().expect("打っている").text;
    assert!(text.height.total_cmp(&height).is_eq(), "{}", text.height);
    assert!(text.rotation.total_cmp(&angle).is_eq(), "{}", text.rotation);
    assert_eq!(text.wrap_width, Some(width));

    click_value(&mut h, 0);
    command(&mut h, Key::A);
    type_text(&mut h, "12345678.5678");
    press(&mut h, Key::Enter);
    let text = &h.state().session.text_entry().expect("打っている").text;
    assert!(eq_len(text.height, 12_345_678.567_8), "{}", text.height);
}

/// 値は 1 文字ずつ打てる。打ちかけの値を断ったり直したりしても、続きは打った所に付く。
#[test]
fn values_can_be_typed_one_character_at_a_time() {
    for (n, typed) in [
        (0, "0.05"),
        (1, "0.05"),
        (1, "12.3"),
        (1, "33.7"),
        (1, "-30"),
        (1, "400"),
        (2, "0.05"),
        (2, "120.5"),
    ] {
        let mut h = typing_at_p1(true);
        click_value(&mut h, n);
        command(&mut h, Key::A);
        for c in typed.chars() {
            type_text(&mut h, &c.to_string());
        }
        press(&mut h, Key::Enter);
        let text = &h.state().session.text_entry().expect("打っている").text;
        let want: f64 = typed.parse().expect("数値");
        let (got, want) = match n {
            0 => (text.height, want),
            1 => (text.rotation, wrap_signed(want.to_radians())),
            _ => (text.wrap_width.unwrap_or_default(), want),
        };
        assert!(eq_len(got, want), "{n} {typed}: {got}");
    }
}
