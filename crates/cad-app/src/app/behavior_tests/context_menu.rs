//! 右クリック（Issue #116、ADR-0052）。確定するものがあれば Enter、何も無ければメニュー。
//!
//! メニューの項目の並び・有効無効の規則は `context_menu.rs` の単体テスト。ここでは実際の右ボタンと
//! キーで、確定・メニューの開閉・選択の合わせ方・項目の実行を確かめる。

use cad_core::command::{AddEntities, CreateGroup, SetLayerProperties};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui::PointerButton::{Middle, Primary, Secondary};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::basic_keys::{ctrl_z, press_with, CTRL};
use super::grips::{grab_end, selected_line};
use super::{
    app, app_with_dynamic, app_with_unsaved_modal, click, focus_layer_name_field, frame, hover,
    input_lines, key_with, layer_name_field_value, line_with_first_point, lines, preedit, press,
    settle, type_text, CadApp, P1, P2, SCREEN,
};

const P3: egui::Pos2 = egui::pos2(650.0, 500.0);

pub(super) fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// `pos` を右クリックする（押す・離すを別フレームで）。
pub(super) fn right_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    frame(
        h,
        [egui::Event::PointerMoved(pos), button(pos, Secondary, true)],
    );
    frame(h, [button(pos, Secondary, false)]);
    settle(h);
}

/// `from` で押して `to` で離す。
pub(super) fn drag(
    h: &mut Harness<'_, CadApp>,
    b: egui::PointerButton,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    hold_and_move(h, b, from, to);
    frame(h, [button(to, b, false)]);
    settle(h);
}

/// `from` で押して、離さずに `to` まで動かす。
fn hold_and_move(
    h: &mut Harness<'_, CadApp>,
    b: egui::PointerButton,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    frame(h, [egui::Event::PointerMoved(from), button(from, b, true)]);
    for pos in [from.lerp(to, 0.5), to] {
        frame(h, [egui::Event::PointerMoved(pos)]);
    }
}

fn menu_open(h: &Harness<'_, CadApp>) -> bool {
    h.state().context_menu.is_open()
}

/// メニューの項目の矩形と、使えるか。`label` は「名前 キー」（`元に戻す Ctrl+Z`）。
pub(super) fn item(h: &Harness<'_, CadApp>, label: &str) -> (egui::Rect, bool) {
    let node = h
        .query_all_by_role_and_label(egui::accesskit::Role::Button, label)
        .next()
        .unwrap_or_else(|| panic!("メニューに {label} があるはず"));
    (node.rect(), !node.accesskit_node().is_disabled())
}

pub(super) fn choose(h: &mut Harness<'_, CadApp>, label: &str) {
    let (rect, enabled) = item(h, label);
    assert!(enabled, "前提: {label} は使える");
    click(h, rect.center());
}

/// 横の線分を、y = 100 から 30 間隔で 1 本ずつ足す（1 本ずつ取り消せる）。
fn drawing(n: u32) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app();
    hover(&mut h, P1);
    let ids = add_lines(&mut h, n);
    (h, ids)
}

fn add_lines(h: &mut Harness<'_, CadApp>, n: u32) -> Vec<EntityId> {
    let app = h.state_mut();
    for i in 0..n {
        let y = 100.0 + f64::from(i) * 30.0;
        let line = Line::new(Point2::new(100.0, y), Point2::new(200.0, y));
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

/// `i` 本目（[`add_lines`]）の線分の上の点。視点が変わると動くので、使う直前に取る。
fn on_line(h: &Harness<'_, CadApp>, i: u32) -> egui::Pos2 {
    let y = 100.0 + f64::from(i) * 30.0;
    h.state().viewport.model_to_screen(Point2::new(130.0, y))
}

/// 図形の無い所。
fn empty(h: &Harness<'_, CadApp>) -> egui::Pos2 {
    h.state()
        .viewport
        .model_to_screen(Point2::new(250.0, 220.0))
}

fn select(h: &mut Harness<'_, CadApp>, ids: &[EntityId]) {
    let app = h.state_mut();
    app.session.selection.clear();
    for id in ids {
        app.session.selection.insert(*id);
    }
    settle(h);
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

fn count(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.entities().len()
}

fn command(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

fn history(h: &Harness<'_, CadApp>) -> Vec<String> {
    h.state()
        .session
        .cmdline
        .history()
        .map(|l| l.text.clone())
        .collect()
}

// ---- コマンドの途中 = Enter ------------------------------------------------------------

/// LINE を右クリックで終えられる（Issue #116 の受け入れ基準）。メニューは出ない。
#[test]
fn right_click_finishes_the_command() {
    for on in [false, true] {
        let (mut h, _) = line_with_first_point(on);
        click(&mut h, P2);
        right_click(&mut h, P3);
        assert_eq!(command(&h), None, "動的入力 {on}");
        assert!(!menu_open(&h), "確定したのでメニューは出ない");
        assert_eq!(lines(&h).len(), 1, "右クリックした所に線は引かれない");
        assert_eq!(input_lines(&h), vec!["> LINE"]);

        right_click(&mut h, P3);
        assert!(menu_open(&h), "終わった後の右クリックはメニュー");
    }
}

/// 描きかけの途中の右クリックは、仮の形を捨てずに、要るものを伝える（Issue #140）。続きはそのまま描ける。
#[test]
fn right_click_midway_keeps_what_is_being_drawn() {
    for on in [false, true] {
        for (name, asked) in [
            ("CIRCLE", "円の半径を指定してください（やめるときは Esc）"),
            (
                "RECTANGLE",
                "矩形のもう一方の角を指定してください（やめるときは Esc）",
            ),
        ] {
            let mut h = app_with_dynamic(on);
            hover(&mut h, P1);
            type_text(&mut h, name);
            press(&mut h, egui::Key::Enter);
            click(&mut h, P1);
            hover(&mut h, P2);
            right_click(&mut h, P2);
            assert_eq!(command(&h), Some(name), "動的入力 {on}");
            assert!(!menu_open(&h));
            assert_eq!(history(&h).last().map(String::as_str), Some(asked));
            let beside = h.state().session.cmdline.attached_shown();
            let beside = beside.is_some_and(|a| a.error);
            assert_eq!(beside, on, "カーソルの横にも出る（動的入力 {on}）");
            click(&mut h, P2);
            assert_eq!((count(&h), command(&h)), (1, None), "{name}: 描けた");
        }
    }
}

/// まだ何も指していなければ、右クリックで終わる。`Esc` と同じ「*取り消し*」が残る。
#[test]
fn right_click_before_the_first_point_says_it_ended() {
    let mut h = app();
    hover(&mut h, P1);
    type_text(&mut h, "CIRCLE");
    press(&mut h, egui::Key::Enter);
    right_click(&mut h, P1);
    assert_eq!(command(&h), None);
    assert_eq!(history(&h)[1..], ["> CIRCLE", "*取り消し*"]);
}

/// `100` と打って右クリックすると、Enter と同じ点に決まる（カーソルの向きへ 100）。
#[test]
fn right_click_confirms_what_is_typed() {
    for on in [false, true] {
        let drawn = |confirm: &dyn Fn(&mut Harness<'_, CadApp>)| {
            let (mut h, _) = line_with_first_point(on);
            hover(&mut h, P2);
            type_text(&mut h, "100");
            confirm(&mut h);
            assert_eq!(h.state().session.cmdline.input(), "", "動的入力 {on}");
            assert!(!menu_open(&h));
            assert_eq!(command(&h), Some("LINE"), "続けて描ける");
            lines(&h)
        };
        let by_enter = drawn(&|h| press(h, egui::Key::Enter));
        let by_right = drawn(&|h| right_click(h, P2));
        assert_eq!(by_right.len(), 1, "動的入力 {on}");
        assert!(eq_len(by_right[0].length(), 100.0), "動的入力 {on}");
        assert_eq!(by_right, by_enter, "動的入力 {on}: Enter と同じ");
    }
}

/// 固定した長さ（Tab）と、オプションの文字（C）も Enter と同じに確定する。
#[test]
fn right_click_confirms_locked_values_and_options() {
    let (mut h, first) = line_with_first_point(true);
    hover(&mut h, P2);
    for (text, k) in [("100", egui::Key::Tab), ("30", egui::Key::Tab)] {
        type_text(&mut h, text);
        press(&mut h, k);
    }
    right_click(&mut h, P2);
    let l = lines(&h)[0];
    assert!(eq_len(l.length(), 100.0), "長さ: {l:?}");
    assert!(
        eq_len((l.b - l.a).angle(), 30.0_f64.to_radians()),
        "角度: {l:?}"
    );

    click(&mut h, P3);
    type_text(&mut h, "C");
    right_click(&mut h, P1);
    assert_eq!(command(&h), None, "C で閉じて終わる");
    let last = lines(&h)[2];
    assert!(eq_len(last.b.dist(first), 0.0), "始点へ戻る: {last:?}");
}

/// 選択待ちの確定。ERASE は消え、MOVE は基点待ちへ進む。右クリックした所の図形は選ばれない。
#[test]
fn right_click_finishes_selecting() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 3);
        type_text(&mut h, "E");
        press(&mut h, egui::Key::Enter);
        let (first, second) = (on_line(&h, 0), on_line(&h, 1));
        click(&mut h, first);
        assert_eq!(selected(&h), vec![ids[0]], "前提");
        right_click(&mut h, second);
        assert_eq!(count(&h), 2, "選んだ 1 本だけ消える（動的入力 {on}）");
        assert!(!menu_open(&h));

        type_text(&mut h, "M");
        press(&mut h, egui::Key::Enter);
        let second = on_line(&h, 1);
        click(&mut h, second);
        right_click(&mut h, second);
        assert_eq!(command(&h), Some("MOVE"));
        assert!(h.state().session.wants_point(), "基点待ち（動的入力 {on}）");
        assert_eq!(selected(&h), vec![ids[1]]);
    }
}

/// 図形を指すコマンドも、指した図形に何もせずに終わる。
#[test]
fn right_click_finishes_trim_without_cutting() {
    let (mut h, _) = drawing(1);
    let cutter = Line::new(Point2::new(150.0, 80.0), Point2::new(150.0, 120.0));
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(AddEntities::one(
            "LINE",
            Entity::new(Geometry::Line(cutter), LayerId::ZERO),
        )),
        &mut app.doc,
    );
    settle(&mut h);
    let before = lines(&h);
    type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);
    let on = on_line(&h, 0);
    right_click(&mut h, on);
    assert_eq!(command(&h), None);
    assert_eq!(lines(&h), before, "切らない");
}

/// グリップを掴んでいる間は、空の Enter と同じく取り消し。打った値があれば確定。
#[test]
fn right_click_while_gripping_acts_like_enter() {
    let (mut h, id) = selected_line();
    let before = lines(&h);
    grab_end(&mut h);
    hover(&mut h, P1);
    right_click(&mut h, P1);
    assert!(!h.state().session.is_gripping(), "放した");
    assert_eq!(lines(&h), before, "形は変わらない");
    assert_eq!(selected(&h), vec![id], "選択は残る");
    assert!(!menu_open(&h));

    grab_end(&mut h);
    hover(&mut h, P1);
    type_text(&mut h, "50");
    right_click(&mut h, P1);
    assert!(!h.state().session.is_gripping());
    assert!(eq_len(lines(&h)[0].length(), 50.0), "{:?}", lines(&h)[0]);
}

/// 何も実行していなくても、打ちかけの文字があれば Enter と同じ（先頭の候補が始まる）。
#[test]
fn right_click_runs_a_half_typed_command() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        type_text(&mut h, "L");
        right_click(&mut h, P1);
        assert_eq!(command(&h), Some("LINE"), "動的入力 {on}");
        assert_eq!(input_lines(&h), vec!["> LINE"]);
        assert_eq!(h.state().session.cmdline.input(), "");
        assert!(!menu_open(&h));
        assert_eq!(
            h.state().session.last_point(),
            None,
            "右クリックした所は始点にならない"
        );
    }
}

// ---- 右クリックと数えるもの ---------------------------------------------------------------

/// ゆっくり押しても（egui がドラッグと判定しても）、少し手が動いても右クリックとして効く。
#[test]
fn slow_or_shaky_right_clicks_still_count() {
    for (dx, frames) in [(0.0, 8), (8.0, 1), (8.0, 8)] {
        let (mut h, _) = drawing(1);
        let at = empty(&h);
        let to = at + egui::vec2(dx, 0.0);
        frame(
            &mut h,
            [egui::Event::PointerMoved(at), button(at, Secondary, true)],
        );
        // 1 フレーム = 0.25 秒。8 フレームで egui のクリックの上限（0.8 秒）を超える。
        for _ in 0..frames {
            frame(&mut h, [egui::Event::PointerMoved(to)]);
        }
        frame(&mut h, [button(to, Secondary, false)]);
        settle(&mut h);
        assert!(menu_open(&h), "{dx}px・{frames} フレーム");
    }
}

/// 右ドラッグは今までどおり何もしない。戻ってきて離しても同じ。
#[test]
fn right_drags_do_nothing() {
    let (mut h, ids) = drawing(2);
    select(&mut h, &ids[..1]);
    let (from, to) = (empty(&h), on_line(&h, 1));
    drag(&mut h, Secondary, from, to);
    assert!(!menu_open(&h));
    assert_eq!(selected(&h), vec![ids[0]], "選択も変わらない");

    frame(
        &mut h,
        [
            egui::Event::PointerMoved(from),
            button(from, Secondary, true),
        ],
    );
    for pos in [to, from] {
        frame(&mut h, [egui::Event::PointerMoved(pos)]);
    }
    frame(&mut h, [button(from, Secondary, false)]);
    settle(&mut h);
    assert!(!menu_open(&h), "戻ってきても出さない");

    let (mut h, _) = line_with_first_point(true);
    click(&mut h, P2);
    drag(&mut h, Secondary, P2, P3);
    assert_eq!(command(&h), Some("LINE"), "確定もしない");
}

/// 左ドラッグの矩形選択・中ドラッグのパンの途中に右ボタンを押しても、確定もメニューも出ず、
/// 矩形選択は左ボタンを離した所で終わる。
#[test]
fn a_right_click_during_another_drag_is_ignored() {
    let (mut h, ids) = drawing(2);
    let (a, b) = {
        let vp = &h.state().viewport;
        (
            vp.model_to_screen(Point2::new(90.0, 90.0)),
            vp.model_to_screen(Point2::new(210.0, 140.0)),
        )
    };
    for held in [Primary, Middle] {
        let mid = a.lerp(b, 0.5);
        hold_and_move(&mut h, held, a, mid);
        frame(&mut h, [button(mid, Secondary, true)]);
        frame(&mut h, [button(mid, Secondary, false)]);
        assert!(!menu_open(&h), "{held:?}");
        frame(&mut h, [egui::Event::PointerMoved(b)]);
        frame(&mut h, [button(b, held, false)]);
        settle(&mut h);
        assert!(!menu_open(&h), "{held:?}");
        assert!(h.state().rect_drag.is_none(), "{held:?}: 矩形が残らない");
    }
    assert_eq!(selected(&h), ids, "左ドラッグの矩形で選んだ");
}

/// 日本語の変換中と、モーダルが出ている間は何もしない。
#[test]
fn right_click_does_nothing_while_composing_or_in_a_modal() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        frame(&mut h, [preedit("に")]);
        settle(&mut h);
        right_click(&mut h, P1);
        assert!(!menu_open(&h), "動的入力 {on}");
        assert!(h.state().session.cmdline.is_composing(), "変換は続く");
        assert!(input_lines(&h).is_empty());

        // 変換が始まったのと同じフレームに離しても出さない（入力欄の文字はまだ空）。
        let mut h = app_with_dynamic(on);
        frame(
            &mut h,
            [egui::Event::PointerMoved(P1), button(P1, Secondary, true)],
        );
        frame(&mut h, [preedit("に"), button(P1, Secondary, false)]);
        settle(&mut h);
        assert!(!menu_open(&h), "同じフレーム（動的入力 {on}）");
        assert!(h.state().session.cmdline.is_composing());

        let (mut h, _dir) = app_with_unsaved_modal(on, "context_menu");
        let log = history(&h);
        right_click(&mut h, P1);
        assert!(!menu_open(&h));
        assert_eq!(command(&h), Some("LINE"), "確定しない（動的入力 {on}）");
        assert_eq!(history(&h), log);
        assert!(h.state().files.is_confirming(), "モーダルはそのまま");
    }
}

/// 右ボタンを押している間にモーダルが出たら、離しても何もしない（egui は、離したときのクリックを
/// 押した側の作図領域へ届ける）。
#[test]
fn a_modal_opened_during_the_press_cancels_the_right_click() {
    for on in [false, true] {
        for drawing_a_line in [false, true] {
            let what = format!("動的入力 {on}、LINE の途中 {drawing_a_line}");
            let mut h = app_with_dynamic(on);
            hover(&mut h, P1);
            add_lines(&mut h, 1);
            if drawing_a_line {
                type_text(&mut h, "L");
                press(&mut h, egui::Key::Enter);
                click(&mut h, P1);
            }
            let running = command(&h);
            hover(&mut h, P2);
            frame(&mut h, [button(P2, Secondary, true)]);
            frame(&mut h, key_with(egui::Key::N, CTRL));
            assert!(h.state().files.is_confirming(), "前提: {what}");
            let log = history(&h);
            frame(&mut h, [button(P2, Secondary, false)]);
            assert!(!menu_open(&h), "{what}");
            settle(&mut h);
            assert_eq!(command(&h), running, "確定しない: {what}");
            assert_eq!(history(&h), log, "{what}");
            assert!(h.state().files.is_confirming(), "{what}");
        }
    }
}

/// パネルの欄を編集中でも、作図領域の右クリックは作図領域の操作（左クリックと同じ）。
#[test]
fn right_click_works_while_a_panel_field_has_the_focus() {
    let mut h = app();
    hover(&mut h, P1);
    focus_layer_name_field(&mut h);
    type_text(&mut h, "abc");
    let at = empty(&h);
    right_click(&mut h, at);
    assert!(menu_open(&h));
    assert_eq!(layer_name_field_value(&h), "abc", "欄の文字は残る");
}

// ---- メニューの開閉 ---------------------------------------------------------------------

/// Esc はメニューだけを閉じる。選択は次の Esc で外れる。
#[test]
fn escape_closes_only_the_menu() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 2);
        select(&mut h, &ids);
        let at = empty(&h);
        right_click(&mut h, at);
        assert!(menu_open(&h), "前提");
        let log = history(&h);
        press(&mut h, egui::Key::Escape);
        assert!(!menu_open(&h), "動的入力 {on}");
        assert_eq!(selected(&h), ids, "選択は残る（動的入力 {on}）");
        assert_eq!(history(&h), log);
        press(&mut h, egui::Key::Escape);
        assert!(selected(&h).is_empty(), "次の Esc で外れる");
    }
}

/// メニューの外のクリックは閉じるだけ。下の図形を選ばず、選択も外さない。ドラッグでも矩形選択に
/// ならず、右クリックでも開き直さない。その次のクリックからは普通に効く。
#[test]
fn a_press_outside_only_closes_the_menu() {
    let (mut h, ids) = drawing(3);
    select(&mut h, &ids[..1]);
    let outside = on_line(&h, 0);
    // メニューの外に来るように、右下で開く。
    let at = h
        .state()
        .viewport
        .model_to_screen(Point2::new(250.0, 160.0));

    let mut check = |what: &str, act: &mut dyn FnMut(&mut Harness<'_, CadApp>)| {
        right_click(&mut h, at);
        assert!(menu_open(&h), "前提: {what}");
        act(&mut h);
        assert!(!menu_open(&h), "{what}: 閉じる");
        assert_eq!(selected(&h), vec![ids[0]], "{what}: 選択は変わらない");
        assert!(h.state().rect_drag.is_none(), "{what}");
    };
    check("別の図形のクリック", &mut |h| {
        let on = on_line(h, 2);
        click(h, on);
    });
    check("何も無い所のクリック", &mut |h| {
        click(h, outside + egui::vec2(0.0, -40.0));
    });
    check("囲むドラッグ", &mut |h| {
        let (a, b) = around_all(h);
        drag(h, Primary, a, b);
    });
    check("グリップの上からのドラッグ", &mut |h| {
        let end = h
            .state()
            .viewport
            .model_to_screen(Point2::new(200.0, 100.0));
        drag(h, Primary, end, end + egui::vec2(0.0, -60.0));
        assert!(!h.state().session.is_gripping());
    });
    check("右クリック", &mut |h| {
        let on = on_line(h, 2);
        right_click(h, on);
    });

    let second = on_line(&h, 1);
    click(&mut h, second);
    assert_eq!(selected(&h), ids[..2], "閉じた後のクリックは効く");
    let (a, b) = around_all(&h);
    drag(&mut h, Primary, a, b);
    assert_eq!(
        selected(&h),
        ids,
        "同じ囲むドラッグも、開いていなければ効く"
    );
}

/// [`drawing`] の 3 本を右下から左上へ囲む（交差窓）2 点。
fn around_all(h: &Harness<'_, CadApp>) -> (egui::Pos2, egui::Pos2) {
    let vp = &h.state().viewport;
    (
        vp.model_to_screen(Point2::new(205.0, 85.0)),
        vp.model_to_screen(Point2::new(95.0, 175.0)),
    )
}

/// リボンのボタンは、メニューが開いていても押せる（メニューは閉じる）。
#[test]
fn a_ribbon_button_closes_the_menu_and_works() {
    let (mut h, _) = drawing(1);
    let at = empty(&h);
    right_click(&mut h, at);
    super::press_ribbon(&mut h, "LINE");
    assert!(!menu_open(&h));
    assert_eq!(command(&h), Some("LINE"));
    click(&mut h, P1);
    assert!(h.state().session.last_point().is_some(), "続けて点を打てる");
}

/// 打ち始めたらメニューは閉じ、最初の 1 文字から入力欄に入る。変換も同じ。
#[test]
fn typing_closes_the_menu_and_goes_to_the_input() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        let ids = add_lines(&mut h, 2);
        select(&mut h, &ids);
        let at = empty(&h);
        right_click(&mut h, at);
        type_text(&mut h, "M");
        assert!(!menu_open(&h), "動的入力 {on}");
        assert_eq!(h.state().session.cmdline.input(), "M", "動的入力 {on}");
        press(&mut h, egui::Key::Enter);
        assert_eq!(command(&h), Some("MOVE"));
        press(&mut h, egui::Key::Escape);

        right_click(&mut h, at);
        assert!(menu_open(&h), "前提");
        frame(&mut h, [preedit("に")]);
        settle(&mut h);
        assert!(!menu_open(&h));
        assert!(
            h.state().session.cmdline.is_composing(),
            "変換が始まる（動的入力 {on}）"
        );
    }
}

/// メニューに書いてあるキーは、メニューが開いたままでも効く（閉じて実行する）。
#[test]
fn the_keys_shown_in_the_menu_work_while_it_is_open() {
    let (mut h, ids) = drawing(3);
    let at = empty(&h);
    let open = |h: &mut Harness<'_, CadApp>| {
        right_click(h, at);
        assert!(menu_open(h), "前提");
    };
    open(&mut h);
    ctrl_z(&mut h);
    assert!(!menu_open(&h));
    assert_eq!(count(&h), 2, "Ctrl+Z");
    open(&mut h);
    press_with(&mut h, egui::Key::Y, CTRL);
    assert_eq!(count(&h), 3, "Ctrl+Y");
    open(&mut h);
    press_with(&mut h, egui::Key::A, CTRL);
    assert_eq!(selected(&h).len(), 3, "Ctrl+A");
    open(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(count(&h), 0, "Delete");
    assert!(!menu_open(&h));
    ctrl_z(&mut h);
    assert_eq!(count(&h), ids.len());
}

/// 中ボタンのパンとホイールのズームは、メニューが開いていても今までどおり効く。
/// パンはメニューを閉じるが、閉じただけで終わらない。
#[test]
fn panning_and_zooming_still_work_with_the_menu_open() {
    let (mut h, ids) = drawing(1);
    select(&mut h, &ids);
    let at = empty(&h);
    let away = egui::pos2(at.x - 100.0, at.y);
    right_click(&mut h, at);
    hover(&mut h, away);
    let scale = h.state().viewport.scale();
    frame(
        &mut h,
        [egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    settle(&mut h);
    assert!(h.state().viewport.scale() > scale, "ズームする");

    let before = h.state().viewport.screen_to_model(away);
    drag(&mut h, Middle, away, away + egui::vec2(-60.0, 0.0));
    let moved = h
        .state()
        .viewport
        .screen_to_model(away + egui::vec2(-60.0, 0.0));
    assert!(
        eq_len(moved.x, before.x),
        "パンする: {before:?} → {moved:?}"
    );
    assert!(!menu_open(&h), "メニューは閉じる");
    assert_eq!(selected(&h), ids);
}

/// 画面の隅で開いても、メニューは全部見える。
#[test]
fn the_menu_stays_inside_the_window() {
    let (mut h, _) = drawing(1);
    let canvas = h.state().viewport.rect();
    let corner = canvas.max - egui::vec2(3.0, 3.0);
    right_click(&mut h, corner);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
    for label in ["直前のコマンドを繰り返す Enter", "プロパティ Ctrl+1"] {
        let (rect, _) = item(&h, label);
        assert!(screen.contains_rect(rect), "{label}: {rect:?}");
    }
}

/// 未保存の確認が開いたらメニューは閉じる（ウィンドウを閉じようとしたとき）。
#[test]
fn a_modal_closes_the_menu() {
    let (mut h, _) = drawing(1);
    let at = empty(&h);
    right_click(&mut h, at);
    press_with(&mut h, egui::Key::N, CTRL);
    assert!(h.state().files.is_confirming(), "前提: 未保存の確認");
    assert!(!menu_open(&h));
}

// ---- 選択を合わせる ---------------------------------------------------------------------

/// 選んでいない図形の上で右クリックすると、選択をその図形に**替えて**からメニューを出す。
/// 選んである図形の上と、何も無い所では選択を変えない。
#[test]
fn right_click_selects_the_entity_under_the_pointer() {
    let (mut h, ids) = drawing(3);
    select(&mut h, &ids[..2]);
    let third = on_line(&h, 2);
    right_click(&mut h, third);
    assert!(menu_open(&h));
    assert_eq!(selected(&h), vec![ids[2]], "指した図形だけになる");
    assert!(item(&h, "消す Delete").1);
    press(&mut h, egui::Key::Escape);

    select(&mut h, &ids[..2]);
    for at in [on_line(&h, 1), empty(&h)] {
        right_click(&mut h, at);
        assert!(menu_open(&h));
        assert_eq!(selected(&h), ids[..2], "変えない");
        press(&mut h, egui::Key::Escape);
    }

    // グリップの上でも掴まずにメニュー（選んだ図形の一部として扱う）。
    select(&mut h, &ids[..1]);
    let end = h
        .state()
        .viewport
        .model_to_screen(Point2::new(200.0, 100.0));
    right_click(&mut h, end);
    assert!(menu_open(&h));
    assert!(!h.state().session.is_gripping());
    assert_eq!(selected(&h), vec![ids[0]]);
}

/// グループの一員を右クリックしたら、クリックと同じくグループ全体が選ばれる。
#[test]
fn right_click_selects_the_whole_group() {
    let (mut h, ids) = drawing(3);
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(CreateGroup::new("GROUP", "g", ids[..2].to_vec())),
        &mut app.doc,
    );
    settle(&mut h);
    let first = on_line(&h, 0);
    right_click(&mut h, first);
    assert_eq!(selected(&h), ids[..2]);
}

/// ロックされたレイヤの図形は、左クリックと同じく拾わない（何も無い所と同じ）。
#[test]
fn right_click_skips_locked_entities() {
    let (mut h, ids) = drawing(2);
    select(&mut h, &ids[..1]);
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(SetLayerProperties::new(LayerId::ZERO).locked(true)),
        &mut app.doc,
    );
    settle(&mut h);
    assert!(selected(&h).is_empty(), "前提: ロックで選択から外れる");
    let second = on_line(&h, 1);
    right_click(&mut h, second);
    assert!(menu_open(&h), "メニューは出る");
    assert!(selected(&h).is_empty(), "選ばない");
    assert!(!item(&h, "消す Delete").1);
}

/// 交差窓で選んだ後に別の図形を右クリックしたら、STRETCH の範囲も前の窓のままにしない。
/// 残っていると、選び直した図形がどこも範囲に入らず、伸ばしても動かない。
#[test]
fn right_click_forgets_the_window_of_the_replaced_selection() {
    let (mut h, ids) = drawing(2);
    let (a, b) = {
        let vp = &h.state().viewport;
        (
            vp.model_to_screen(Point2::new(210.0, 90.0)),
            vp.model_to_screen(Point2::new(190.0, 112.0)),
        )
    };
    drag(&mut h, Primary, a, b);
    assert_eq!(selected(&h), ids[..1], "前提: 交差窓で 1 本目");
    let second = on_line(&h, 1);
    right_click(&mut h, second);
    assert_eq!(selected(&h), ids[1..]);
    press(&mut h, egui::Key::Escape);
    let before = lines(&h);
    for text in ["STRETCH", "0,0", "10,20"] {
        type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    let after = lines(&h);
    assert_eq!(after[0], before[0]);
    let moved = cad_core::geom::Vec2::new(10.0, 20.0);
    assert_eq!(
        after[1],
        Line::new(before[1].a + moved, before[1].b + moved),
        "2 本目が全体で動く"
    );
}

/// メニューが開いている間は、図形に乗せても強調しない（クリックしても選ばれないので）。
#[test]
fn nothing_is_highlighted_while_the_menu_is_open() {
    let (mut h, _) = drawing(1);
    let on = on_line(&h, 0);
    hover(&mut h, on);
    assert!(!h.state().hover.highlighted().is_empty(), "前提: 強調する");
    let at = empty(&h);
    right_click(&mut h, at);
    hover(&mut h, on);
    assert!(menu_open(&h), "前提: 動かしただけでは閉じない");
    assert!(h.state().hover.highlighted().is_empty());
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().hover.highlighted().is_empty(), "閉じたら戻る");
}

// ---- 項目 ------------------------------------------------------------------------------

/// 使えない項目は押しても何も起きず、メニューも閉じない。
#[test]
fn unavailable_items_do_nothing() {
    let mut h = app();
    hover(&mut h, P1);
    right_click(&mut h, P1);
    for label in [
        "直前のコマンドを繰り返す Enter",
        "元に戻す Ctrl+Z",
        "やり直す Ctrl+Y",
        "消す Delete",
        "移動",
        "選択を解除 Esc",
    ] {
        let (rect, enabled) = item(&h, label);
        assert!(!enabled, "{label}");
        let log = history(&h);
        click(&mut h, rect.center());
        assert!(menu_open(&h), "{label}: 開いたまま");
        assert_eq!(history(&h), log, "{label}");
        assert_eq!(command(&h), None, "{label}");
    }
}

/// 元に戻す・やり直す・消すは、キーと同じ結果になる（打った扱いにせず、再実行の対象も変えない）。
#[test]
fn undo_redo_and_erase_work_like_the_keys() {
    let (mut h, _) = drawing(2);
    let drawn = lines(&h);
    let at = empty(&h);
    right_click(&mut h, at);
    choose(&mut h, "元に戻す Ctrl+Z");
    assert!(!menu_open(&h), "選んだら閉じる");
    assert_eq!(lines(&h), drawn[..1]);
    right_click(&mut h, at);
    choose(&mut h, "やり直す Ctrl+Y");
    assert_eq!(lines(&h), drawn);

    let first = on_line(&h, 0);
    right_click(&mut h, first);
    choose(&mut h, "消す Delete");
    assert_eq!(lines(&h), drawn[1..]);
    assert_eq!(
        history(&h).last().map(String::as_str),
        Some("1 個のオブジェクトを消しました")
    );
    assert!(input_lines(&h).is_empty());
    assert_eq!(h.state().session.cmdline.last_command(), None);
    // メニューの後も、キーはそのままコマンドラインと図面に効く。
    ctrl_z(&mut h);
    assert_eq!(count(&h), 2);
    type_text(&mut h, "L");
    assert_eq!(h.state().session.cmdline.input(), "L");
}

/// 移動などは、選んだものを対象に基点待ちから始まる。繰り返すは空の Enter と同じ。
#[test]
fn edit_commands_start_with_the_selection_and_can_be_repeated() {
    for (label, name) in [
        ("移動", "MOVE"),
        ("複写", "COPY"),
        ("回転", "ROTATE"),
        ("拡大縮小", "SCALE"),
        ("鏡像", "MIRROR"),
    ] {
        let (mut h, ids) = drawing(2);
        let second = on_line(&h, 1);
        right_click(&mut h, second);
        choose(&mut h, label);
        assert_eq!(command(&h), Some(name));
        assert!(h.state().session.wants_point(), "{name}: 選択待ちを飛ばす");
        assert_eq!(selected(&h), vec![ids[1]], "{name}");
        press(&mut h, egui::Key::Escape);

        let second = on_line(&h, 1);
        right_click(&mut h, second);
        choose(&mut h, &format!("{name} を繰り返す Enter"));
        assert_eq!(command(&h), Some(name), "繰り返す");
        assert_eq!(
            input_lines(&h),
            vec![format!("> {name}"), format!("> {name}")]
        );
    }
}

/// 全選択・選択を解除・全体表示・プロパティ。どれも再実行の対象を変えない。
#[test]
fn selection_and_view_items_work() {
    let (mut h, ids) = drawing(2);
    let at = empty(&h);
    right_click(&mut h, at);
    choose(&mut h, "全選択 Ctrl+A");
    assert_eq!(selected(&h), ids);
    right_click(&mut h, at);
    choose(&mut h, "選択を解除 Esc");
    assert!(selected(&h).is_empty());

    let scale = h.state().viewport.scale();
    let center = h.state().viewport.rect().center();
    h.state_mut().viewport.zoom_about(center, 3.0);
    settle(&mut h);
    right_click(&mut h, center);
    choose(&mut h, "全体表示");
    let ratio = h.state().viewport.scale() / scale;
    assert!(
        (0.8..1.25).contains(&ratio),
        "全体が入る倍率へ戻る: {ratio}"
    );

    assert!(!h.state().properties_panel.is_open(), "前提");
    right_click(&mut h, center);
    choose(&mut h, "プロパティ Ctrl+1");
    assert!(h.state().properties_panel.is_open());
    assert_eq!(h.state().session.cmdline.last_command(), None);
    assert!(input_lines(&h).is_empty());
}
