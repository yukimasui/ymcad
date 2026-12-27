//! 選択のクリックと矩形は、押した所で決まる（Issue #140）。
//!
//! egui がドラッグと認めるのは、6px を超えて動いたのを見たフレームなので、その時点のカーソルは
//! 押した所から離れている。速く動かすほど、また 1 フレームが長いほど離れる。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::grips::selected_line;
use super::redo_ids::run;
use super::{app, click, frame, hover, press, settle, CadApp, P1, P2, SCREEN};

pub(super) fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// `from` で押し、**次のフレームでは `to`** にいて、その次で離す。
pub(super) fn flick(h: &mut Harness<'_, CadApp>, from: egui::Pos2, to: egui::Pos2) {
    frame(h, [egui::Event::PointerMoved(from), button(from, true)]);
    frame(h, [egui::Event::PointerMoved(to)]);
    frame(h, [button(to, false)]);
    settle(h);
}

pub(super) fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

/// 横の線を 3 本。上から 30px ずつ、`P1` のすぐ右下に置く。
pub(super) fn three_lines() -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app();
    hover(&mut h, P1);
    let app = h.state_mut();
    for i in [1.0_f32, 2.0, 3.0] {
        let at = |x: f32| app.viewport.screen_to_model(P1 + egui::vec2(x, 30.0 * i));
        let line = Line::new(at(20.0), at(120.0));
        let entity = Entity::new(Geometry::Line(line), LayerId::ZERO);
        app.session
            .apply_external(Box::new(AddEntities::one("TEST", entity)), &mut app.doc);
    }
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

/// 線の上の点（視点が変わると動くので、使う直前に取る）。
fn screen(h: &Harness<'_, CadApp>, p: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(p)
}

/// 線 `id` のまん中。
pub(super) fn middle(h: &Harness<'_, CadApp>, id: EntityId) -> egui::Pos2 {
    match h.state().doc.entities().get(id).unwrap().geom {
        Geometry::Line(line) => screen(h, line.a.lerp(line.b, 0.5)),
        _ => unreachable!(),
    }
}

/// `from` から `to` への選択の矩形が、画面に出ているか。
pub(super) fn window_is_shown(h: &Harness<'_, CadApp>, from: egui::Pos2, to: egui::Pos2) -> bool {
    let window = egui::Rect::from_two_pos(from, to);
    let shapes = &h.output().shapes;
    let is_window = |s: &egui::Shape| matches!(s, egui::Shape::Rect(r) if r.rect == window);
    shapes.iter().any(|s| is_window(&s.shape))
}

/// どれだけ速く動かしても、押した所から囲む。左から右（窓）も、右から左（交差）も。
#[test]
fn a_fast_drag_selects_from_where_it_was_pressed() {
    let (mut h, ids) = three_lines();
    let b = h.state().doc.bbox();
    let (a, z) = (screen(&h, b.min), screen(&h, b.max));
    let (min, max) = (a.min(z), a.max(z));

    flick(
        &mut h,
        min - egui::vec2(10.0, 10.0),
        max + egui::vec2(10.0, 10.0),
    );
    assert_eq!(selected(&h), ids, "左から右: 3 本とも入る");

    h.state_mut().session.selection.clear();
    let half = egui::pos2((min.x + max.x) / 2.0, min.y - 10.0);
    flick(&mut h, egui::pos2(max.x + 10.0, max.y + 10.0), half);
    assert_eq!(selected(&h), ids, "右から左: 掛かった 3 本とも選ぶ");

    // Shift は押したときのもの。動かす前に離しても、選択から外す囲みのまま。
    let (from, to) = (min - egui::vec2(10.0, 10.0), max + egui::vec2(10.0, 10.0));
    let shift = egui::Event::ModifiersChanged(egui::Modifiers::SHIFT);
    frame(
        &mut h,
        [shift, egui::Event::PointerMoved(from), button(from, true)],
    );
    frame(
        &mut h,
        [egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    assert!(selected(&h).is_empty(), "Shift: 3 本とも外す");
}

/// 図形の上で押しても、押した所からの矩形になる（その図形を選ぶクリックにはならない）。
#[test]
fn a_drag_starting_on_an_entity_is_still_a_rectangle() {
    let (mut h, ids) = three_lines();
    let on = middle(&h, ids[0]);
    // 1 本目の線の途中から右下へ。窓なので、途中から始まる 1 本目も、2・3 本目も入らない。
    flick(&mut h, on, on + egui::vec2(200.0, 100.0));
    assert!(selected(&h).is_empty(), "窓に入りきった線は無い");
    // 同じ所から左上へ戻すと、交差窓に 1 本目だけが掛かる。
    flick(&mut h, on, on - egui::vec2(200.0, 15.0));
    assert_eq!(selected(&h), ids[..1]);
    // 動かさなければ、今までどおりクリック。
    h.state_mut().session.selection.clear();
    click(&mut h, on);
    assert_eq!(selected(&h), ids[..1]);
}

/// 作図領域の外で押したドラッグでは始めない。離した所のクリックにもしない。
#[test]
fn a_drag_pressed_outside_the_canvas_selects_nothing() {
    let (mut h, ids) = three_lines();
    h.state_mut().layer_panel.toggle();
    settle(&mut h);
    let canvas = h.state().viewport.rect();
    assert!(canvas.right() + 60.0 < SCREEN.x, "前提: 右のパネルが開いた");
    let on = middle(&h, ids[2]);
    for (what, from) in [
        ("下のすぐ外", egui::pos2(P2.x, canvas.bottom() + 2.0)),
        ("上のすぐ外", egui::pos2(P2.x, canvas.top() - 2.0)),
        (
            "右のパネル",
            egui::pos2(canvas.right() + 60.0, canvas.center().y),
        ),
    ] {
        assert!(!canvas.contains(from), "前提: {what}");
        flick(&mut h, from, on);
        assert!(selected(&h).is_empty(), "{what}: 何も選ばない");
        assert!(h.state().rect_drag.is_none(), "{what}");
        // 次のクリックは普通に効く。
        click(&mut h, on);
        assert_eq!(selected(&h), ids[2..], "{what}: 次のクリック");
        h.state_mut().session.selection.clear();
    }
}

/// 押している間に手が滑っても、押した図形を選ぶ。縦横とも 10px までは矩形にせず、押した図形を
/// 強調したままにする。ゆっくり押しても、1 フレームのうちに動いて離しても（重い図面）同じ。
#[test]
fn a_slipped_click_selects_what_was_pressed() {
    let (mut h, ids) = three_lines();
    // 線の 3px 上で押す。上へ滑ると、すぐに拾える範囲（6px）から外れる。
    let beside = |h: &Harness<'_, CadApp>| middle(h, ids[0]) - egui::vec2(0.0, 3.0);
    for slip in [(0.0, -5.0), (0.0, -9.0), (10.0, 0.0), (-10.0, -10.0)] {
        for at_once in [false, true] {
            h.state_mut().session.selection.clear();
            let on = beside(&h);
            let to = on + egui::Vec2::from(slip);
            frame(&mut h, [egui::Event::PointerMoved(on), button(on, true)]);
            if at_once {
                // 離した後のカーソルの動きは、クリックに関係ない。
                let away = egui::Event::PointerMoved(to + egui::vec2(60.0, 60.0));
                let moved = egui::Event::PointerMoved(to);
                frame(&mut h, [moved, button(to, false), away]);
            } else {
                frame(&mut h, [egui::Event::PointerMoved(to)]);
                settle(&mut h);
                assert_eq!(h.state().hover.highlighted(), &ids[..1], "{slip:?}");
                assert!(!window_is_shown(&h, on, to), "{slip:?}");
                frame(&mut h, [button(to, false)]);
            }
            settle(&mut h);
            assert_eq!(selected(&h), ids[..1], "{slip:?}・1 フレーム {at_once}");
        }
    }

    // 10px を超えたら矩形。線に掛かっても囲んではいないので、何も選ばない。
    h.state_mut().session.selection.clear();
    let on = beside(&h);
    let to = on + egui::vec2(1.0, 11.0);
    frame(&mut h, [egui::Event::PointerMoved(on), button(on, true)]);
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    assert!(window_is_shown(&h, on, to));
    assert!(h.state().hover.highlighted().is_empty());
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    assert!(selected(&h).is_empty());
}

/// 押す・離すが 1 フレームに重なっても、クリックを取りこぼさない。
#[test]
fn clicks_are_not_lost_in_a_slow_frame() {
    let (mut h, ids) = three_lines();
    let [a, b, c] = [0, 1, 2].map(|i| middle(&h, ids[i]));
    let moved = egui::Event::PointerMoved;
    // 押して離し、次へ動くまでが 1 フレーム。その次は、離して次を押すまでが 1 フレーム。
    let next = moved(a.lerp(b, 0.5));
    frame(&mut h, [moved(a), button(a, true), button(a, false), next]);
    frame(&mut h, [moved(b), button(b, true)]);
    frame(&mut h, [button(b, false), moved(c), button(c, true)]);
    frame(&mut h, [button(c, false)]);
    settle(&mut h);
    assert_eq!(selected(&h), ids);
}

/// 3 本とも入る囲みの、始点と終点。
pub(super) fn around(h: &Harness<'_, CadApp>, ids: &[EntityId]) -> (egui::Pos2, egui::Pos2) {
    let margin = egui::vec2(75.0, 15.0);
    (middle(h, ids[0]) - margin, middle(h, ids[2]) + margin)
}

/// 前のぶんを離すのと次に押すのが 1 フレームに重なっても、そのまま囲める。前がクリックでも、囲みでも、
/// コマンドの最後の点でも。前のぶんも、離した所で終わる。
#[test]
fn a_press_in_the_frame_of_the_last_release_starts_a_rectangle() {
    let moved = egui::Event::PointerMoved;
    for before in ["クリック", "囲み", "CIRCLE の最後の点"] {
        let (mut h, ids) = three_lines();
        let on = middle(&h, ids[0]);
        let (a, b) = match before {
            "クリック" => (on, on),
            "囲み" => (on - egui::vec2(75.0, 15.0), on + egui::vec2(75.0, 15.0)),
            _ => {
                hover(&mut h, P1);
                run(&mut h, "C");
                click(&mut h, P2);
                (P2, P2 + egui::vec2(15.0, 0.0))
            }
        };
        frame(&mut h, [moved(a), button(a, true)]);
        frame(&mut h, [moved(b)]);
        let (from, to) = around(&h, &ids);
        frame(&mut h, [button(b, false), moved(from), button(from, true)]);
        assert_eq!(h.state().session.active_command(), None, "前提: {before}");
        let first = usize::from(before != "CIRCLE の最後の点");
        assert_eq!(selected(&h), ids[..first], "{before}: 前のぶん");

        frame(&mut h, [moved(to)]);
        assert!(window_is_shown(&h, from, to), "{before}");
        frame(&mut h, [button(to, false)]);
        settle(&mut h);
        assert_eq!(selected(&h), ids, "{before}: 続けて囲んだぶん");
    }

    // 次に離すまでが同じフレームに入っても、前の囲みを次の所まで広げない。
    let (mut h, ids) = three_lines();
    let (from, last) = around(&h, &ids);
    let to = middle(&h, ids[0]) + egui::vec2(75.0, 15.0);
    frame(&mut h, [moved(from), button(from, true)]);
    frame(&mut h, [moved(to)]);
    let next = [moved(last), button(last, true), button(last, false)];
    frame(&mut h, [button(to, false)].into_iter().chain(next));
    settle(&mut h);
    assert_eq!(selected(&h), ids[..1]);
}

/// 離した知らせが届かなくても（押している間に OS にマウスを奪われたときなど）、次のクリックは普通に
/// 効く。前の囲みの終わりにはしない。
#[test]
fn a_lost_release_does_not_eat_the_next_click() {
    let moved = egui::Event::PointerMoved;
    for at_once in [false, true] {
        let (mut h, ids) = three_lines();
        let (from, to) = around(&h, &ids);
        frame(&mut h, [moved(from), button(from, true)]);
        frame(&mut h, [moved(to)]);
        assert!(window_is_shown(&h, from, to), "前提: 囲んでいる");
        frame(&mut h, [egui::Event::PointerGone]);
        let on = middle(&h, ids[1]);
        if at_once {
            frame(&mut h, [moved(on), button(on, true), button(on, false)]);
            settle(&mut h);
        } else {
            click(&mut h, on);
        }
        assert_eq!(selected(&h), ids[1..2], "1 フレームで {at_once}");
    }
}

/// 離した知らせが届かないまま作図領域の外をクリックしても、図面には何もしない。グリップはその位置で
/// 確定せず、LINE の点も入らない。どちらも、続きを作図領域でクリックできる。
#[test]
fn a_click_outside_after_a_lost_release_leaves_the_drawing_alone() {
    let moved = egui::Event::PointerMoved;
    for grip in [true, false] {
        let (mut h, id) = selected_line();
        let line = |h: &Harness<'_, CadApp>| match h.state().doc.entities().get(id).unwrap().geom {
            Geometry::Line(line) => line,
            _ => unreachable!(),
        };
        let before = line(&h);
        if !grip {
            press(&mut h, egui::Key::Escape);
            run(&mut h, "L");
            click(&mut h, P1);
        }
        let from = if grip { screen(&h, before.b) } else { P2 };
        frame(&mut h, [moved(from), button(from, true)]);
        frame(&mut h, [moved(from + egui::vec2(30.0, 30.0))]);
        frame(&mut h, [egui::Event::PointerGone]);
        let bottom_panel = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 30.0);
        click(&mut h, bottom_panel);
        assert_eq!(h.state().doc.entities().ids().count(), 1, "グリップ {grip}");
        assert_eq!(line(&h).b, before.b, "グリップ {grip}");
        assert_eq!(h.state().session.is_gripping(), grip);

        click(&mut h, P2 + egui::vec2(0.0, 40.0));
        assert_eq!(line(&h).b != before.b, grip, "続けてクリックすれば確定する");
        let count = h.state().doc.entities().ids().count();
        assert_eq!(count, if grip { 1 } else { 2 });
    }
}

/// 囲んでいる途中にキーでコマンドを始めたら、囲みはやめる。コマンドが終わった後に、続きから
/// 選び始めない。
#[test]
fn a_command_started_while_dragging_drops_the_rectangle() {
    let (mut h, _) = three_lines();
    let b = h.state().doc.bbox();
    let (a, z) = (screen(&h, b.min), screen(&h, b.max));
    let from = a.min(z) - egui::vec2(10.0, 10.0);
    let to = a.max(z) + egui::vec2(10.0, 10.0);
    frame(
        &mut h,
        [egui::Event::PointerMoved(from), button(from, true)],
    );
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    assert!(window_is_shown(&h, from, to), "前提: 囲んでいる");
    run(&mut h, "L");
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().session.active_command(), None);
    assert!(selected(&h).is_empty());

    // 押したまま、キーだけでコマンドを終えても同じ。
    frame(
        &mut h,
        [egui::Event::PointerMoved(from), button(from, true)],
    );
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    for text in ["C", "0,0", "5"] {
        run(&mut h, text);
    }
    assert_eq!(h.state().session.active_command(), None, "前提");
    frame(&mut h, [egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    assert!(h.state().rect_drag.is_none());
}
