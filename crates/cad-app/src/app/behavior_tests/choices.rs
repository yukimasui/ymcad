//! プロンプトの選択肢（`[閉じる(C)] <Enter で終了>`）をマウスで押す（Issue #159、ADR-0091）。
//!
//! 段階と選択肢は、案内のテスト（`session/hint_tests.rs`）がツールのソースと突き合わせて数え上げた
//! ものを使う。ここで選んで書き並べない。

use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::redo_ids::run;
use super::typed_then_click::{error_texts, typed};
use super::{app_with_dynamic, click, frame, hover, input_lines, input_rect, key, lines};
use super::{preedit, press, settle, type_text, CadApp, P1, P2};
use crate::cmdline::options::{Act, Choice};
use crate::cmdline::Submission;
use crate::session::hint_tests::{replay, stages};
use crate::session::step_back_tests::{self, state};

/// `script` を進めた所から始める。段階を全部回すので、フレームは要るだけにする。
fn put(h: &mut Harness<'_, CadApp>, script: &[step_back_tests::Act]) {
    let dynamic = h.state().session.cmdline.is_dynamic();
    let app = h.state_mut();
    // 今の図面のものを捨ててから入れ替える（実行中のコマンドも終わるので、順序は変えられない）。
    app.drop_derived_state();
    (app.session, app.doc) = replay(script);
    app.session.cmdline.clear_input();
    app.session.cmdline.set_assists(dynamic, true);
    h.step();
}

/// 画面下のボタン。無ければ落ちる。
fn button(h: &Harness<'_, CadApp>, text: &str) -> egui::Rect {
    h.get_by_role_and_label(egui::accesskit::Role::Button, text)
        .rect()
}

fn choices(h: &Harness<'_, CadApp>) -> Vec<Choice> {
    h.state().session.choices()
}

/// 押す。
fn choose(h: &mut Harness<'_, CadApp>, text: &str) {
    let at = button(h, text).center();
    click(h, at);
}

/// 押した後の様子の全部と、履歴。
fn after(h: &Harness<'_, CadApp>) -> Vec<String> {
    let app = h.state();
    let mut all = state(&app.session, &app.doc);
    all.push(format!("設定 {:?}", app.session.tool_settings()));
    all.push(format!("欄 {:?}", app.session.cmdline.input()));
    let lines = app.session.cmdline.history();
    all.extend(lines.map(|l| format!("{:?} {}", l.kind, l.text)));
    all
}

/// **全部のコマンドの全部の段階で、選択肢を押すと、その字を打って `Enter` を押したのと同じになる。**
#[test]
fn pressing_a_choice_is_the_same_as_typing_it() {
    let mut h = app_with_dynamic(true);
    let (mut pressed, mut wrong) = (0, Vec::new());
    for ((name, prompt), places) in &stages() {
        let place = &places[0];
        put(&mut h, place);
        for choice in choices(&h) {
            let what = format!("{name} {prompt:?} {}", choice.text);
            put(&mut h, place);
            let mut events = Vec::new();
            if let Act::Key(text) = &choice.act {
                events.push(egui::Event::Text(text.clone()));
            }
            events.extend(key(egui::Key::Enter));
            frame(&mut h, events);
            h.step();
            let typed = after(&h);

            put(&mut h, place);
            let at = button(&h, &choice.text).center();
            for pressed in [true, false] {
                let button = egui::PointerButton::Primary;
                let modifiers = egui::Modifiers::NONE;
                let press = egui::Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers,
                };
                frame(&mut h, [egui::Event::PointerMoved(at), press]);
            }
            h.step();
            if after(&h) != typed {
                wrong.push(what);
            }
            pressed += 1;
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(pressed > 200, "前提: 数え上げている（{pressed}）");
}

/// 途中で折れて、2 行に分かれた選択肢（カーソルのそばの窓も、画面下のボタンも）。
fn broken(h: &Harness<'_, CadApp>) -> Vec<String> {
    let mut rows = Vec::new();
    let mut whole = String::new();
    for shape in &h.output().shapes {
        if let egui::Shape::Text(text) = &shape.shape {
            rows.extend(text.galley.rows.iter().map(|row| row.text()));
            let folded = text.galley.rows.iter().map(|row| row.text());
            whole.push_str(&folded.collect::<String>());
            whole.push('\n');
        }
    }
    let texts = choices(h).into_iter().map(|c| c.text);
    let seen = |rows: &[String], text: &str| rows.iter().filter(|r| r.contains(text)).count();
    texts
        .filter(|t| whole.matches(t.as_str()).count() > seen(&rows, t))
        .collect()
}

/// どの段階の選択肢も、狭い画面でも、動的入力がオフでも、全部が画面の中に見えて押せる。行の高さは変わらない。
#[test]
fn every_choice_fits_on_the_screen() {
    let stages = stages();
    for (dynamic, width) in [
        (true, 1280.0),
        (true, 800.0),
        (false, 800.0),
        (false, 640.0),
    ] {
        let mut h = app_with_dynamic(dynamic);
        h.set_size(egui::vec2(width, 600.0));
        settle(&mut h);
        let canvas = h.state().viewport.rect();
        for ((name, prompt), places) in &stages {
            put(&mut h, &places[0]);
            // 寸法の文字の位置は、いちばん長い値で確かめる。
            let is_short = |h: &Harness<'_, CadApp>| {
                let all = choices(h);
                let place = all.iter().find(|c| c.text.contains("文字の位置(L)"));
                place.is_some_and(|c| !c.text.contains("水平"))
            };
            while is_short(&h) {
                let app = h.state_mut();
                let turn = Submission::Text("L".to_owned());
                app.session.handle_submission(turn, &mut app.doc);
            }
            h.step();
            let what = format!("{name} {prompt:?} {dynamic} {width}");
            // 番号や例の一覧が続くものだけ、行が増える。
            let is_one_line = h.state().session.prompt().lines().count() == 1;
            let now = h.state().viewport.rect();
            assert!(!is_one_line || now == canvas, "{what}: 図が動かない");
            let shown = h.get_all_by_role(egui::accesskit::Role::Button);
            let row: Vec<_> = shown
                .map(|b| b.rect())
                .filter(|r| r.top() > canvas.bottom() + 40.0)
                .collect();
            // 作図領域で文字を打っている間は、書いてあるだけで押せない。
            let is_typing = h.state().session.text_entry().is_some();
            assert!(is_typing || row.len() == choices(&h).len(), "{what}");
            for (i, rect) in row.iter().enumerate() {
                assert!(rect.right() <= width && rect.height() >= 16.0, "{what}");
                let mut others = row[..i].iter();
                assert!(!others.any(|o| o.intersects(*rect)), "{what}: 重ならない");
            }
            assert_eq!(broken(&h), [""; 0], "{what}: 途中で折れている");
            if !dynamic && !is_typing {
                let input = input_rect(&h);
                assert!(input.right() <= width, "{what}: 入力欄 {input:?}");
                assert!(input.width() >= 100.0, "{what}: 入力欄 {input:?}");
            }
        }
    }
}

/// マウスだけで、円弧の入った閉じたポリラインを描ける。
#[test]
fn a_closed_shape_can_be_drawn_with_the_mouse_alone() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        run(&mut h, "LINE");
        for at in [P1, P2, egui::pos2(500.0, 450.0)] {
            click(&mut h, at);
        }
        choose(&mut h, "閉じる(C)");
        assert_eq!(lines(&h).len(), 3, "{dynamic}");
        assert!(!h.state().session.has_active_tool());

        press(&mut h, egui::Key::Enter);
        click(&mut h, P1);
        click(&mut h, P2);
        choose(&mut h, "Enter で終了");
        assert!(!h.state().session.has_active_tool());
        assert_eq!(lines(&h).len(), 4);
        assert_eq!(error_texts(&h), Vec::<String>::new());
    }
}

/// 打ちかけの文字があれば、捨てることも、次の段階へ持ち越すこともせずに、断って残す。`Enter` だけは
/// いつもどおり打った値で決まり、ボタンの字もそう変わる（場所は変わらない）。
#[test]
fn a_half_typed_value_is_neither_lost_nor_carried_over() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        hover(&mut h, P2);
        run(&mut h, "C");
        click(&mut h, P1);
        type_text(&mut h, "50");
        choose(&mut h, "直径(D)");
        assert_eq!(typed(&h), "50");
        assert!(error_texts(&h)[0].contains("Esc"), "{:?}", error_texts(&h));
        assert!(h.state().session.prompt().contains("半径"), "進まない");
        press(&mut h, egui::Key::Escape);
        choose(&mut h, "直径(D)");
        assert!(h.state().session.prompt().contains("直径を"));
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);

        run(&mut h, "FILLET");
        run(&mut h, "R");
        let was = button(&h, "Enter で 10 のまま");
        type_text(&mut h, "7");
        assert_eq!(button(&h, "Enter で確定"), was, "場所は同じ");
        choose(&mut h, "Enter で確定");
        assert!(
            h.state().session.prompt().contains("半径(R)=7"),
            "{}",
            h.state().session.prompt()
        );
    }
}

/// 変換中は何もしない。文字も消えない（ADR-0002）。
#[test]
fn nothing_happens_while_composing() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        run(&mut h, "LINE");
        for at in [P1, P2, egui::pos2(500.0, 450.0)] {
            click(&mut h, at);
        }
        let (input, end) = (input_rect(&h), button(&h, "Enter で終了"));
        let at = button(&h, "閉じる(C)").center();
        frame(&mut h, [preedit("か")]);
        settle(&mut h);
        assert_eq!(button(&h, "Enter で終了"), end, "字も場所も変わらない");
        // 動的入力がオフなら、`[変換中]` の分だけ動く。
        assert!(!dynamic || input_rect(&h) == input, "入力欄は動かない");
        click(&mut h, at);
        assert_eq!(lines(&h).len(), 2, "閉じていない");
        assert!(h.state().session.has_active_tool());
        assert!(error_texts(&h).iter().any(|e| e.contains("変換中")));
    }
}

/// 押しても、続けて打つ字はコマンドラインに入る。作図領域の点にもならない。
#[test]
fn the_keyboard_stays_with_the_command_line() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        run(&mut h, "C");
        choose(&mut h, "2点(2P)");
        run(&mut h, "0,0");
        run(&mut h, "40,0");
        assert_eq!(h.state().doc.entities().len(), 1, "{dynamic}");
        assert_eq!(input_lines(&h), ["> CIRCLE", "> 2P", "> 0,0", "> 40,0"]);
    }
}

/// `Shift`+右クリックでは、カーソルのすぐ上に選択肢が並ぶ。スナップの行は、選択肢があってもなくても同じ所。
/// ただの右クリックは `Enter` のまま。
#[test]
fn choices_open_beside_the_cursor_with_shift_and_the_right_button() {
    let mut h = app_with_dynamic(true);
    let open = |h: &mut Harness<'_, CadApp>, at| {
        frame(h, [egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)]);
        right_click(h, at);
        frame(h, [egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        settle(h);
    };
    let at = egui::pos2(500.0, 400.0);
    run(&mut h, "LINE");
    open(&mut h, at);
    let snap_row = h.get_by_label("端点 END").rect();
    press(&mut h, egui::Key::Escape);
    for at in [P1, P2, egui::pos2(500.0, 450.0)] {
        click(&mut h, at);
    }
    open(&mut h, at);
    assert_eq!(h.get_by_label("端点 END").rect(), snap_row);
    let close = h.get_by_label("閉じる C").rect();
    assert!(
        close.bottom() <= at.y && at.y - close.top() < 60.0,
        "{close:?}"
    );
    click(&mut h, close.center());
    assert_eq!(lines(&h).len(), 3);

    press(&mut h, egui::Key::Enter);
    click(&mut h, P1);
    right_click(&mut h, P2);
    assert!(!h.state().context_menu.is_open());
    assert!(!h.state().session.has_active_tool(), "Enter で終わった");
}

/// 長さだけを打って「Enter で確定」を押すと、カーソルが図面の外で向きが決まらない。断って、文字は残す。
#[test]
fn a_length_that_needs_the_cursor_is_kept_when_the_button_is_pressed() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        run(&mut h, "LINE");
        click(&mut h, P1);
        hover(&mut h, P2);
        type_text(&mut h, "50");
        choose(&mut h, "Enter で確定");
        assert_eq!(typed(&h), "50", "{dynamic}");
        assert_eq!(error_texts(&h).len(), 1, "{dynamic}");
        hover(&mut h, P2);
        press(&mut h, egui::Key::Enter);
        assert_eq!(lines(&h).len(), 1, "{dynamic}: 図面の上なら決まる");
    }
}

/// 画面下のボタン（字と場所）。
fn row(h: &Harness<'_, CadApp>) -> Vec<(String, egui::Rect)> {
    let below = h.state().viewport.rect().bottom() + 40.0;
    let shown = h.get_all_by_role(egui::accesskit::Role::Button);
    shown
        .filter(|b| b.rect().top() > below)
        .map(|b| (b.accesskit_node().label().unwrap_or_default(), b.rect()))
        .collect()
}

/// 選択肢のキー（`続けて(M)=オン` → `M`）。`Enter` は空。
fn key_of(h: &Harness<'_, CadApp>, text: &str) -> String {
    let choice = choices(h).into_iter().find(|c| match &c.act {
        Act::Key(key) => c.text == text || key == text,
        Act::Enter => text.starts_with("Enter"),
    });
    match choice.expect("ある").act {
        Act::Key(key) => key,
        Act::Enter => String::new(),
    }
}

/// **続けて押しても、同じ所に別の選択肢が来ない。** 「元に戻す」は無くなった後も、ほかのボタンが来ない。
/// 切り替えなど、押した後も残るものは、押したボタンの全体が同じボタンのまま。残らないものの所にも、描きかけを
/// 終わらせるもの（`Enter`・「閉じる」）は来ない。
#[test]
fn nothing_else_comes_under_the_pointer_after_a_press() {
    let ends = |text: &str| text.starts_with("Enter") || text.contains("閉じる") || text == "C";
    let stages = stages();
    let (mut undone, mut kept, mut wrong) = (0, 0, Vec::new());
    for (dynamic, width) in [
        (true, 1280.0),
        (true, 800.0),
        (false, 800.0),
        (false, 1920.0),
    ] {
        let mut h = app_with_dynamic(dynamic);
        h.set_size(egui::vec2(width, 600.0));
        settle(&mut h);
        for ((name, prompt), places) in &stages {
            put(&mut h, &places[0]);
            h.step();
            if h.state().session.text_entry().is_some() {
                continue;
            }
            for (text, _) in row(&h) {
                put(&mut h, &places[0]);
                h.step();
                let key = key_of(&h, &text);
                let Some((_, at)) = row(&h).into_iter().find(|(t, _)| *t == text) else {
                    continue;
                };
                // 「元に戻す」は、無くなるまで押す。
                for _ in 0..20 {
                    click(&mut h, at.center());
                    h.step();
                    if h.state().session.text_entry().is_some() || key.is_empty() {
                        break;
                    }
                    let now = row(&h);
                    let is_left = choices(&h).iter().any(|c| c.act == Act::Key(key.clone()));
                    let under: Vec<_> = now.iter().filter(|(_, r)| r.intersects(at)).collect();
                    let others = under.iter().filter(|(t, _)| key_of(&h, t) != key).count();
                    let what = format!("{name} {prompt:?} {dynamic} {width} {text} → {under:?}");
                    if key == "U" {
                        undone += 1;
                        if others > 0 || (is_left && under.is_empty()) {
                            wrong.push(what);
                        }
                        if !is_left {
                            break;
                        }
                        continue;
                    }
                    if is_left {
                        kept += 1;
                        if others > 0 || !under.iter().any(|(_, r)| r.expand(0.5).contains_rect(at))
                        {
                            wrong.push(what);
                        }
                    } else if under.iter().any(|(t, _)| ends(t)) {
                        wrong.push(what);
                    }
                    break;
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        undone > 40 && kept > 40,
        "前提: 数え上げている {undone} {kept}"
    );
}

/// 押しても必ず断られる `Enter`（OFFSET の続けて置く段階）は、ボタンにしない。図面の上の `Enter` では置ける。
#[test]
fn an_enter_that_needs_the_cursor_is_only_written() {
    let mut h = app_with_dynamic(true);
    h.set_size(egui::vec2(1280.0, 600.0));
    run(&mut h, "LINE");
    click(&mut h, P1);
    click(&mut h, P2);
    press(&mut h, egui::Key::Enter);
    run(&mut h, "OFFSET");
    choose(&mut h, "続けて(M)=オフ");
    let middle = P1.lerp(P2, 0.5);
    click(&mut h, middle);
    hover(&mut h, middle + egui::vec2(0.0, 60.0));
    assert!(row(&h).iter().all(|(text, _)| !text.starts_with("Enter")));
    h.get_by_label_contains("図面の上で Enter で 1 本置く");
    run(&mut h, "10");
    let before = lines(&h).len();
    press(&mut h, egui::Key::Enter);
    assert_eq!(error_texts(&h), Vec::<String>::new());
    assert!(lines(&h).len() > before);
}
