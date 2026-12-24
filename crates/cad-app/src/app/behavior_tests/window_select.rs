//! 矩形選択の始点（Issue #140）。
//!
//! egui がドラッグと認めるのは、6px を超えて動いたのを見たフレームなので、その時点のカーソルは
//! 押した所から離れている。速く動かすほど、また 1 フレームが長いほど離れる。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::{app, click, frame, hover, settle, CadApp, P1, P2};

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// `from` で押し、**次のフレームでは `to`** にいて、その次で離す。
fn flick(h: &mut Harness<'_, CadApp>, from: egui::Pos2, to: egui::Pos2) {
    frame(h, [egui::Event::PointerMoved(from), button(from, true)]);
    frame(h, [egui::Event::PointerMoved(to)]);
    frame(h, [button(to, false)]);
    settle(h);
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

/// 横の線を 3 本。上から 30px ずつ、`P1` のすぐ右下に置く。
fn three_lines() -> (Harness<'static, CadApp>, Vec<EntityId>) {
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

/// 線の上の点（履歴の行が増えると作図領域が縮んで動くので、使う直前に取る）。
fn screen(h: &Harness<'_, CadApp>, p: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(p)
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
}

/// 図形の上で押しても、押した所からの矩形になる（その図形を選ぶクリックにはならない）。
#[test]
fn a_drag_starting_on_an_entity_is_still_a_rectangle() {
    let (mut h, ids) = three_lines();
    let Geometry::Line(first) = h.state().doc.entities().get(ids[0]).unwrap().geom.clone() else {
        unreachable!();
    };
    let on = screen(&h, first.a.lerp(first.b, 0.5));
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
    let canvas = h.state().viewport.rect();
    let on = {
        let Geometry::Line(l) = &h.state().doc.entities().get(ids[2]).unwrap().geom else {
            unreachable!();
        };
        screen(&h, l.a.lerp(l.b, 0.5))
    };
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
