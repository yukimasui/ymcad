//! TRIM / EXTEND を、なぞる・`Shift` で入れ替える（Issue #123、ADR-0060）。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::basic_keys::CTRL;
use super::{app, click, frame, hover, key_with, press, settle, type_text, CadApp};

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Line(Line::new(Point2::new(x0, y0), Point2::new(x1, y1)))
}

fn shapes(h: &Harness<'_, CadApp>) -> Vec<(EntityId, Geometry)> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(id, e)| (id, e.geom.clone())).collect()
}

fn screen(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport.model_to_screen(Point2::new(x, y))
}

fn removed(h: &Harness<'_, CadApp>) -> usize {
    let preview = h.state().hover.entity_preview();
    preview.map_or(0, |p| p.removed.len())
}

/// 縦の線 10 本（y は 50〜250）と、それを横切る線（y = 150）。`command` を始めてある。
fn ten_lines(command: &str) -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, egui::pos2(500.0, 300.0));
    let mut geoms = vec![line(40.0, 150.0, 260.0, 150.0)];
    geoms.extend((0..10).map(|i| {
        let x = 60.0 + 20.0 * f64::from(i);
        line(x, 50.0, x, 250.0)
    }));
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    let app = h.state_mut();
    app.session.apply_external(Box::new(add), &mut app.doc);
    settle(&mut h);
    type_text(&mut h, command);
    press(&mut h, egui::Key::Enter);
    h
}

/// 線の無い所を押して、`(x, y)` まで動かす。まだ離さない。
fn drag_from_empty(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let from = screen(h, 50.0, 200.0);
    let to = screen(h, x, y);
    frame(h, [egui::Event::PointerMoved(from)]);
    frame(h, [button(from, true)]);
    frame(h, [egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    frame(h, [egui::Event::PointerMoved(to)]);
}

fn release(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let at = screen(h, x, y);
    frame(h, [button(at, false)]);
    settle(h);
}

fn errors(h: &Harness<'_, CadApp>) -> String {
    let lines = h.state().session.cmdline.history();
    lines.map(|l| format!("{}\n", l.text)).collect()
}

/// 10 本をなぞると、離すまでは見えるだけで、離すとまとめて切れる。`Ctrl+Z` 1 回で全部戻る。
#[test]
fn tracing_cuts_ten_lines_and_one_undo_brings_them_back() {
    let mut h = ten_lines("TR");
    let before = shapes(&h);
    drag_from_empty(&mut h, 250.0, 200.0);
    assert_eq!(removed(&h), 10, "離す前に、消える部分が見える");
    assert_eq!(shapes(&h), before, "まだ変わらない");
    release(&mut h, 250.0, 200.0);
    let after = shapes(&h);
    assert_eq!(after.len(), before.len());
    for ((id, was), (now_id, now)) in before[1..].iter().zip(&after[1..]) {
        let Geometry::Line(was) = was else {
            unreachable!()
        };
        assert_eq!(id, now_id, "残りは同じ図形");
        assert_eq!(*now, line(was.a.x, 50.0, was.a.x, 150.0));
    }
    assert_eq!(
        h.state().session.active_command(),
        Some("TRIM"),
        "続けられる"
    );

    frame(&mut h, key_with(egui::Key::Z, CTRL));
    settle(&mut h);
    assert_eq!(shapes(&h), before);
}

/// 途中で `Esc` でやめても `Enter` で終えても、離したときに切れたり選ばれたりしない。
#[test]
fn leaving_the_command_drops_the_trace() {
    for key in [egui::Key::Escape, egui::Key::Enter] {
        let mut h = ten_lines("TR");
        let before = shapes(&h);
        drag_from_empty(&mut h, 150.0, 200.0);
        assert!(removed(&h) > 0, "前提");
        press(&mut h, key);
        assert_eq!(removed(&h), 0, "{key:?}");
        let at = screen(&h, 60.0, 200.0);
        frame(&mut h, [egui::Event::PointerMoved(at)]);
        release(&mut h, 60.0, 200.0);
        assert_eq!(shapes(&h), before, "{key:?}");
        assert!(h.state().session.selection.is_empty(), "{key:?}");
        // 次のクリックは効く。
        let at = screen(&h, 60.0, 200.0);
        click(&mut h, at);
        assert_eq!(h.state().session.selection.len(), 1, "{key:?}");
    }
}

/// 図形の上から始めたドラッグは、なぞりにしない。
#[test]
fn a_drag_from_a_shape_is_still_a_click() {
    let mut h = ten_lines("TR");
    let (from, to) = (screen(&h, 60.0, 220.0), screen(&h, 60.0, 180.0));
    let before = shapes(&h);
    frame(&mut h, [egui::Event::PointerMoved(from)]);
    frame(&mut h, [button(from, true)]);
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    frame(&mut h, [button(to, false)]);
    settle(&mut h);
    let changed = shapes(&h);
    let changed = changed.iter().zip(&before).filter(|(a, b)| a != b);
    assert_eq!(changed.count(), 1);
}

#[test]
fn a_trace_over_nothing_says_so() {
    let mut h = ten_lines("TR");
    let before = shapes(&h);
    drag_from_empty(&mut h, 50.0, 240.0);
    release(&mut h, 50.0, 240.0);
    assert_eq!(shapes(&h), before);
    assert!(errors(&h).contains("横切っていません"), "{}", errors(&h));
}

/// `Shift` を押している間は、プロンプト・見えるもの・クリックの結果がそろって EXTEND になる。
#[test]
fn shift_turns_trim_into_extend_while_held() {
    let mut h = ten_lines("TR");
    let short = AddEntities::one(
        "TEST",
        Entity::new(line(20.0, 100.0, 30.0, 100.0), LayerId::ZERO),
    );
    let app = h.state_mut();
    app.session.apply_external(Box::new(short), &mut app.doc);
    settle(&mut h);
    let at = screen(&h, 29.0, 100.0);
    hover(&mut h, at);
    assert!(h.state().session.prompt().starts_with("切り取る"));
    assert_eq!(
        h.state().hover.refusal(),
        Some("交わる図形がありません（丸ごと消すなら E）")
    );

    let hold = egui::Event::ModifiersChanged;
    frame(&mut h, [hold(egui::Modifiers::SHIFT)]);
    assert!(h.state().session.prompt().starts_with("伸ばす"));
    assert_eq!(h.state().hover.refusal(), None);
    let preview = h.state().hover.entity_preview().expect("伸びる部分");
    assert_eq!(preview.added, [line(30.0, 100.0, 60.0, 100.0)]);
    let at = screen(&h, 29.0, 100.0);
    click(&mut h, at);
    let last = shapes(&h).pop().expect("足した線").1;
    assert_eq!(last, line(20.0, 100.0, 60.0, 100.0));

    frame(&mut h, [hold(egui::Modifiers::NONE)]);
    assert!(h.state().session.prompt().starts_with("切り取る"));
}
