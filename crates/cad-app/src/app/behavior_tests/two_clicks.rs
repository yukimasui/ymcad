//! 2 回のクリックで囲む（Issue #143、ADR-0094）と、囲みをやめる `Esc`。

use super::basic_keys::{ctrl_z, hold, press_with, release, CTRL};
use super::grips::selected_line;
use super::hint::hint_actions;
use super::redo_ids::{enter_edit, errors, run, with_bound_component};
use super::text_rescue::click_quick;
use super::window_select::{around, button, flick, middle, selected, three_lines, window_is_shown};
use super::{
    app, app_with_dynamic, click, focus_layer_name_field, frame, hover, input_rect, preedit, press,
    settle, type_text, CadApp, P1, P2,
};
use crate::cmdline::hint::Hint;
use crate::session::CORNER_PROMPT;
use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, ColorSpec, Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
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

    // 文字を打つ。打っている間は残り、決めるか、文字を捨てると消える。
    click(&mut h, from);
    type_text(&mut h, "L");
    assert!(is_waiting(&h));
    press(&mut h, egui::Key::Enter);
    assert!(!is_waiting(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    press(&mut h, egui::Key::Escape);
    click(&mut h, from);
    run(&mut h, "QQQ");
    assert!(!is_waiting(&h), "断られた文字でも");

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

/// 囲みの途中で文字を打ち始めても、変換を始めてやめても、入力欄は動かない（ADR-0002・0053）。
///
/// 画面下の欄は、変換を始めると「変換中」の印の幅だけ右へ寄る。それは囲みが無いときと同じで、それより動かない。
#[test]
fn typing_does_not_move_the_input_while_a_window_waits() {
    // 案内の文は囲みを始めると替わるので、替わった後の場所から測る。
    let compose = |h: &mut Harness<'_, CadApp>, text| {
        frame(h, [preedit(text)]);
        settle(h);
        input_rect(h).min
    };
    for dynamic in [false, true] {
        for command in ["", "E", "M", "S"] {
            let what = format!("動的入力 {dynamic} {command:?}");
            let mut h = app_with_dynamic(dynamic);
            hover(&mut h, P2);
            // 選択肢のある案内では印の前後の間隔が違うので、同じく選択肢の無い、何もしていない所で測る。
            let mark = if dynamic {
                egui::Vec2::ZERO
            } else {
                let plain = input_rect(&h).min;
                let by = compose(&mut h, "に") - plain;
                assert_eq!(compose(&mut h, ""), plain, "前提: {what}");
                by
            };
            if !command.is_empty() {
                run(&mut h, command);
            }
            // 動的入力の欄は、何もしていないときは打ち始めてから出る。
            let is_drawn = !dynamic || !command.is_empty();

            click(&mut h, P2);
            assert!(is_waiting(&h), "前提: {what}");
            let before = is_drawn.then(|| input_rect(&h).min);
            let composing = before.map(|at| at + mark);
            let first = compose(&mut h, "に");
            assert_eq!(composing.unwrap_or(first), first, "{what}");
            assert_eq!(compose(&mut h, "にほ"), first, "{what}");
            assert!(is_waiting(&h), "{what}");
            let after = compose(&mut h, "");
            if let Some(before) = before {
                assert_eq!(after, before, "{what}");
            }
            type_text(&mut h, "x");
            assert!(is_waiting(&h), "{what}");
            assert_eq!(input_rect(&h).min, before.unwrap_or(first), "{what}");
        }
    }
}

/// 何もしていないときの囲みでも、`Esc` は候補の一覧 → 打った文字 → 囲みの順にやめる。
#[test]
fn escape_works_back_to_an_idle_window() {
    for dynamic in [false, true] {
        let mut h = app_with_dynamic(dynamic);
        click(&mut h, P2);
        type_text(&mut h, "L");
        let mut left = Vec::new();
        for _ in 0..3 {
            press(&mut h, egui::Key::Escape);
            let text = h.state().session.cmdline.input().to_owned();
            left.push((text, is_waiting(&h)));
        }
        let wanted = [("L", true), ("", true), ("", false)];
        assert_eq!(left, wanted.map(|(t, w)| (t.to_owned(), w)), "{dynamic}");
    }
}

/// 何もしていないときの囲みでも、カーソルのそばに案内が出る。入力欄の枠は出さず、文字を打ち始めたら、
/// いつもの枠と候補の説明に替わる。`HINT` か動的入力がオフなら出さない。
#[test]
fn an_idle_window_says_what_to_do() {
    let mut h = app_with_dynamic(true);
    let corners = {
        let canvas = h.state().viewport.rect().shrink(30.0);
        [
            canvas.center(),
            canvas.left_top(),
            canvas.right_bottom(),
            canvas.left_bottom(),
        ]
    };
    for at in corners {
        hover(&mut h, at);
        assert_eq!(hint_actions(&h), None, "始める前");
        click(&mut h, at);
        assert!(is_waiting(&h), "前提");
        let told = hint_actions(&h).expect("案内が出ている").items;
        let told: Vec<String> = told
            .iter()
            .map(|a| format!("{} {}", a.key, a.text))
            .collect();
        assert_eq!(
            told,
            [
                "クリック 囲む（左→右は窓、右→左は交差）",
                "Esc 囲むのをやめる"
            ]
        );
        let hint = h.state().session.cmdline.hint_rect().expect("見えている");
        assert!(h.state().viewport.rect().contains_rect(hint), "{at:?}");
        let (near, far) = (hint.distance_to_pos(at), hint.intersects(around_point(at)));
        assert!(near < 40.0 && !far, "カーソルのそばで、覆わない: {hint:?}");
        press(&mut h, egui::Key::Escape);
        assert_eq!(hint_actions(&h), None, "やめたら消える");
    }

    click(&mut h, P2);
    type_text(&mut h, "L");
    assert!(is_waiting(&h) && hint_actions(&h).is_none());
    let shown = h.state().session.cmdline.hint_shown();
    assert!(matches!(shown, Some(Hint::Command { name: "LINE", .. })));
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    assert!(hint_actions(&h).is_some(), "文字を消したら、また案内");

    let toggle = h.get_by_label("HINT").rect().center();
    click(&mut h, toggle);
    click(&mut h, P2);
    assert!(is_waiting(&h), "前提");
    assert_eq!(hint_actions(&h), None, "HINT がオフ");

    let mut h = app_with_dynamic(false);
    click(&mut h, P2);
    assert!(is_waiting(&h), "前提");
    assert_eq!(hint_actions(&h), None, "動的入力がオフ");
}

/// カーソルの周り（スナップの印と十字の範囲より、少し内側）。
fn around_point(at: egui::Pos2) -> egui::Rect {
    egui::Rect::from_center_size(at, egui::Vec2::splat(36.0))
}

/// 囲みが見えている間の「元に戻す」は、囲みだけをやめる。図面も選択もコマンドも変えない。次の 1 回からは
/// いつもどおり。
#[test]
fn undo_only_drops_the_window() {
    type Undo = fn(&mut Harness<'_, CadApp>);
    let ways: [(&str, Undo); 4] = [
        ("Ctrl+Z", ctrl_z),
        ("U", |h| run(h, "U")),
        ("ボタン", |h| click_quick(h, "UNDO")),
        ("押し続け", |h| {
            hold(h, egui::Key::Z, CTRL, 4);
            release(h, egui::Key::Z);
        }),
    ];
    for (name, undo) in ways {
        for command in ["", "M"] {
            let what = format!("{name} {command:?}");
            let (mut h, ids) = three_lines();
            let (from, _) = around(&h, &ids);
            if !command.is_empty() {
                run(&mut h, command);
                let on = middle(&h, ids[0]);
                click(&mut h, on);
            }
            let chosen = selected(&h);
            click(&mut h, from);
            assert!(is_waiting(&h), "前提: {what}");
            undo(&mut h);
            assert!(!is_waiting(&h), "{what}");
            assert_eq!(h.state().doc.entities().len(), 3, "{what}");
            assert_eq!(selected(&h), chosen, "{what}");
            assert_eq!(h.state().session.has_active_tool(), !command.is_empty());

            ctrl_z(&mut h);
            if command.is_empty() {
                assert_eq!(h.state().doc.entities().len(), 2, "{what}");
            } else {
                assert!(selected(&h).is_empty(), "{what}");
            }
        }
    }
}

/// ドラッグの囲みが見えている間も同じ。離しても、囲まない。
#[test]
fn undo_only_drops_the_dragged_window() {
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    let moved = egui::Event::PointerMoved;
    frame(&mut h, [moved(from), button(from, true)]);
    frame(&mut h, [moved(to)]);
    assert!(window_is_shown(&h, from, to), "前提");
    ctrl_z(&mut h);
    assert!(!window_is_shown(&h, from, to));
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    assert!(selected(&h).is_empty() && !is_waiting(&h));
    assert_eq!(h.state().doc.entities().len(), 3);
}

/// 「やり直す」は囲みを消して、いつもどおりやり直す。やり直すものが無くても、囲みは残らない。
#[test]
fn redo_works_over_the_window() {
    type Redo = fn(&mut Harness<'_, CadApp>);
    let key: Redo = |h| press_with(h, egui::Key::Y, CTRL);
    for redo in [key, |h| click_quick(h, "REDO")] {
        let (mut h, ids) = three_lines();
        let (from, _) = around(&h, &ids);
        ctrl_z(&mut h);
        for _ in 0..2 {
            click(&mut h, from);
            assert!(is_waiting(&h), "前提");
            redo(&mut h);
            assert_eq!(h.state().doc.entities().len(), 3);
            assert!(!is_waiting(&h));
        }
    }
}

/// 打ちかけの文字があれば、`Esc` はまず文字だけを消す。
#[test]
fn escape_clears_the_text_before_the_window() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "M");
    click(&mut h, P2);
    type_text(&mut h, "x");
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().session.cmdline.input(), "");
    assert!(is_waiting(&h));
    press(&mut h, egui::Key::Escape);
    assert!(!is_waiting(&h));
    assert_eq!(h.state().session.active_command(), Some("MOVE"));
}

/// 2 回目が図形の上なら、その図形を足すか外すかは、2 回目の `Shift` で決まる。
#[test]
fn shift_of_the_second_click_decides_on_a_shape() {
    let (mut h, ids) = three_lines();
    let (from, _) = around(&h, &ids);
    let on = middle(&h, ids[0]);
    run(&mut h, "E");
    with_shift(&mut h, from);
    assert!(is_waiting(&h));
    click(&mut h, on);
    assert_eq!(selected(&h), ids[..1], "足す");
    click(&mut h, from);
    assert!(is_waiting(&h));
    with_shift(&mut h, on);
    assert!(selected(&h).is_empty(), "外す");
}

/// 囲みの途中でも、グリップはクリックでもドラッグでも掴める。乗せた時点で、囲みは消える。
#[test]
fn a_grip_can_be_held_while_a_window_waits() {
    for drags in [false, true] {
        let (mut h, id) = selected_line();
        let end = h
            .state()
            .viewport
            .model_to_screen(Point2::new(200.0, 100.0));
        let missed = end + egui::vec2(60.0, 80.0);
        with_shift(&mut h, missed);
        assert!(is_waiting(&h));
        hover(&mut h, end);
        assert!(!window_is_shown(&h, missed, end));
        assert!(h.state().hover.hovered_grip().is_some());
        if drags {
            frame(&mut h, [button(end, true)]);
            for by in [4.0, 8.0, 15.0, 50.0] {
                let to = end + egui::Vec2::splat(by);
                frame(&mut h, [egui::Event::PointerMoved(to)]);
                assert!(!window_is_shown(&h, missed, to), "{by}");
                assert!(!window_is_shown(&h, end, to), "{by}");
            }
        } else {
            click(&mut h, end);
        }
        assert!(h.state().session.is_gripping());
        assert_eq!(selected(&h), [id]);
    }
}

/// 図形を押した手が滑っても、囲みに何も入らなければ、押した図形を選ぶ。
#[test]
fn a_slip_on_a_shape_still_selects_it() {
    for slip in [(0.0, -5.0), (0.0, -9.0), (9.0, -9.0), (-9.0, 9.0)] {
        let (mut h, ids) = three_lines();
        let (from, _) = around(&h, &ids);
        click(&mut h, from);
        let on = middle(&h, ids[0]) - egui::vec2(0.0, 3.0);
        flick(&mut h, on, on + egui::Vec2::from(slip));
        assert_eq!(selected(&h), ids[..1], "{slip:?}");
    }
}

/// 囲みの途中に `F1`・`F2` で窓を開いたら、`Esc` はまずその窓を閉じる。
#[test]
fn escape_closes_what_was_opened_over_the_window() {
    let is_open = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        app.help.is_open() || app.session.cmdline.is_full_history_open()
    };
    for key in [egui::Key::F1, egui::Key::F2] {
        let mut h = app();
        click(&mut h, P2);
        press(&mut h, key);
        assert!(is_open(&h) && is_waiting(&h), "前提: {key:?}");
        press(&mut h, egui::Key::Escape);
        assert!(!is_open(&h), "{key:?}");
        assert!(is_waiting(&h), "{key:?}");
        press(&mut h, egui::Key::Escape);
        assert!(!is_waiting(&h), "{key:?}");
    }
}

/// ダブルクリックの 1 回目が当て損ねで囲みを始め、2 回目の編集が断られても、囲みは残らない。
#[test]
fn a_refused_double_click_leaves_no_window() {
    let mut h = app();
    let (_, at) = with_bound_component(&mut h);
    let doc = &mut h.state_mut().doc;
    let line = Line::new(Point2::ORIGIN, Point2::new(60.0, 0.0));
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "扉",
        Point2::ORIGIN,
        vec![Entity::new(Geometry::Line(line), LayerId::ZERO)],
    )))
    .expect("定義");
    let door = doc.definitions().by_name("扉").expect("扉");
    settle(&mut h);
    enter_edit(&mut h, at);
    let place = Placement::at(Point2::new(200.0, 160.0));
    let app = h.state_mut();
    let insert = InsertInstance::new("INSERT", door, place, LayerId::ZERO);
    app.session.apply_external(Box::new(insert), &mut app.doc);
    settle(&mut h);
    let on = h
        .state()
        .viewport
        .model_to_screen(Point2::new(230.0, 160.0));
    for off in [8.0, 3.0] {
        let at = on + egui::vec2(0.0, off);
        frame(
            &mut h,
            [
                egui::Event::PointerMoved(at),
                button(at, true),
                button(at, false),
            ],
        );
        assert_eq!(is_waiting(&h), off > 5.0);
    }
    assert_eq!(errors(&h).len(), 1, "前提: 断られた");
}
