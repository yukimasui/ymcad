//! 作図の描き方（Issue #129、ADR-0086）を、画面と同じ入力で。
//!
//! RECTANGLE の幅と高さの 2 欄（`Tab`・固定・計算・日本語入力）と、マウスだけで最後まで描けること。

use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Point2, Polyline};
use cad_core::Geometry;
use egui::Key;
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::{
    app_with_dynamic, click, frame, hover, model, preedit, press, settle, type_text, CadApp, P1, P2,
};
use crate::cmdline::dimension::{DimValues, Field};

fn shapes(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(_, e)| e.geom.clone()).collect()
}

fn polyline(h: &Harness<'_, CadApp>) -> Polyline {
    match shapes(h).pop() {
        Some(Geometry::Polyline(poly)) => poly,
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

fn start(h: &mut Harness<'_, CadApp>, command: &str) {
    hover(h, P1);
    type_text(h, command);
    press(h, Key::Enter);
}

/// 矩形の 1 つ目の角を P1 に置き、カーソルを P2（右下）へ動かした状態。
fn rectangle_from_p1() -> (Harness<'static, CadApp>, Point2) {
    let mut h = app_with_dynamic(true);
    start(&mut h, "REC");
    click(&mut h, P1);
    hover(&mut h, P2);
    let base = model(&h, P1);
    (h, base)
}

/// 大きさと、`base` から見て右下に伸びていること。
fn assert_box(poly: &Polyline, base: Point2, width: f64, height: f64) {
    let far = poly.vertices[2].point;
    let is_there = eq_len(far.x, base.x + width) && eq_len(far.y, base.y - height);
    assert!(
        is_there,
        "{base:?} から {far:?}（{width} × {height} のはず）"
    );
}

fn locks(h: &Harness<'_, CadApp>) -> Option<DimValues> {
    h.state().session.cmdline.dimension_locks()
}

fn field(h: &Harness<'_, CadApp>) -> Field {
    h.state().session.cmdline.dimension_field()
}

/// 幅 → `Tab` → 高さ → `Enter`。式も使える。伸びる側は、カーソルのある側。
#[test]
fn width_tab_height_draws_the_rectangle() {
    let (mut h, base) = rectangle_from_p1();
    assert_eq!(field(&h), Field::Width);
    type_text(&mut h, "30*2");
    press(&mut h, Key::Tab);
    assert_eq!(field(&h), Field::Height);
    let width = Some(60.0);
    let only_width = DimValues {
        width,
        ..DimValues::default()
    };
    assert_eq!(locks(&h), Some(only_width));
    type_text(&mut h, "25");
    press(&mut h, Key::Enter);
    assert_box(&polyline(&h), base, 60.0, 25.0);
    assert_eq!(h.state().session.active_command(), None);
}

/// 幅だけを固定してクリックすると、高さはカーソルの所まで。見えている形のとおりになる。
/// `Esc` は、まず固定だけを外す。
#[test]
fn a_locked_width_holds_while_the_mouse_sets_the_height() {
    let (mut h, base) = rectangle_from_p1();
    for _ in 0..2 {
        type_text(&mut h, "60");
        press(&mut h, Key::Tab);
        assert!(locks(&h).is_some());
        press(&mut h, Key::Tab);
        assert_eq!(field(&h), Field::Width, "2 欄を行き来する");
        press(&mut h, Key::Escape);
        assert_eq!((locks(&h), field(&h)), (None, Field::Width));
    }
    type_text(&mut h, "60");
    press(&mut h, Key::Tab);
    let height = base.y - model(&h, P2).y;
    let cursor = h.state().cursor_model;
    let shown = h.state().session.preview(cursor, &h.state().doc);
    click(&mut h, P2);
    assert_box(&polyline(&h), base, 60.0, height);
    assert_eq!(shown, shapes(&h), "見えていた形");
}

/// 値にならない幅は、固定も確定もしない。
#[test]
fn a_width_of_zero_is_refused() {
    let (mut h, _) = rectangle_from_p1();
    type_text(&mut h, "0");
    press(&mut h, Key::Tab);
    assert_eq!((locks(&h), field(&h)), (None, Field::Width));
    press(&mut h, Key::Enter);
    assert!(shapes(&h).is_empty());
}

/// 変換中の文字は、幅として読まない。確定した全角の数字は読む（ADR-0002）。
#[test]
fn composing_does_not_become_a_width() {
    let (mut h, base) = rectangle_from_p1();
    frame(&mut h, [preedit("６０")]);
    settle(&mut h);
    press(&mut h, Key::Tab);
    press(&mut h, Key::Enter);
    assert_eq!((locks(&h), shapes(&h).len()), (None, 0), "変換中");
    let commit = egui::ImeEvent::Commit("６０".to_owned());
    frame(&mut h, [preedit(""), egui::Event::Ime(commit)]);
    settle(&mut h);
    press(&mut h, Key::Tab);
    type_text(&mut h, "25");
    press(&mut h, Key::Enter);
    assert_box(&polyline(&h), base, 60.0, 25.0);
}

/// 直交が入っていても、矩形は面積 0 にならない。
#[test]
fn ortho_does_not_flatten_the_rectangle() {
    let mut h = app_with_dynamic(true);
    press(&mut h, Key::F8);
    start(&mut h, "REC");
    click(&mut h, P1);
    click(&mut h, P2);
    let (a, b) = (model(&h, P1), model(&h, P2));
    assert_box(&polyline(&h), a, b.x - a.x, a.y - b.y);
}

/// 多角形は、覚えている辺の数のまま、2 回のクリックで描ける。右クリックで先へ進んでもよい。
#[test]
fn a_polygon_needs_only_the_mouse() {
    for by_right_click in [false, true] {
        let mut h = app_with_dynamic(true);
        start(&mut h, "POLYGON");
        if by_right_click {
            right_click(&mut h, P1);
        }
        click(&mut h, P1);
        click(&mut h, P2);
        let made = polyline(&h);
        assert_eq!((made.vertex_count(), made.closed), (6, true));
        let (a, b) = (model(&h, P1), model(&h, P2));
        assert!(made.vertices[0].point.eq_tol(b), "指した点が角");
        assert!(eq_len(made.vertices[3].point.dist(a), a.dist(b)));
    }
}

/// 打ちかけの半径は、形に映る。クリックは、その形に決める（指した所の大きさにしない）。
#[test]
fn a_click_confirms_the_typed_radius() {
    let mut h = app_with_dynamic(true);
    start(&mut h, "POL");
    type_text(&mut h, "8");
    click(&mut h, P2);
    assert!(shapes(&h).is_empty());
    let prompt = h.state().session.prompt();
    assert!(prompt.contains("8 角形の中心点"), "{prompt}");
    click(&mut h, P1);
    type_text(&mut h, "40");
    click(&mut h, P2);
    let made = polyline(&h);
    let center = model(&h, P1);
    assert_eq!(made.vertex_count(), 8);
    assert!(made.points().all(|q| eq_len(q.dist(center), 40.0)));
}
