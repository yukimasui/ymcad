//! FILLET / CHAMFER の 2 本目に乗せたときの見え方と、`Shift` の効き目（Issue #123、ADR-0081）。

use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Point2;
use cad_core::Geometry;
use egui_kittest::Harness;

use super::redo_ids::{click_model, drawing, errors, run};
use super::{app, frame, hover, settle, CadApp, P1};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn hover_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
}

/// `Shift` を押した・離した状態にする。
fn shift(h: &mut Harness<'_, CadApp>, held: bool) {
    let modifiers = if held {
        egui::Modifiers::SHIFT
    } else {
        egui::Modifiers::NONE
    };
    frame(h, [egui::Event::ModifiersChanged(modifiers)]);
    settle(h);
}

/// 増えると見えている部分の長さの合計。
fn shown(h: &Harness<'_, CadApp>) -> Option<f64> {
    let preview = h.state().hover.entity_preview()?;
    let length = |g: &Geometry| match g {
        Geometry::Line(l) => l.length(),
        Geometry::Arc(a) => a.length(),
        Geometry::Polyline(p) => p.length(),
        other => panic!("{other:?}"),
    };
    Some(preview.added.iter().map(length).sum())
}

/// 2 本目に乗せると丸めた形が見える。止めたまま `Shift` を押すと角でつなぐ形に、離すと元に戻る。
/// `Shift` を押したままのクリックは、見えていたとおり角でつなぐ。
#[test]
fn holding_shift_over_the_second_line_shows_and_makes_a_sharp_corner() {
    let mut h = app();
    hover(&mut h, P1);
    for line in ["0,150", "100,150", "", "L", "140,190", "140,290", ""] {
        if line == "0,150" {
            run(&mut h, "L");
        }
        run(&mut h, line);
    }
    run(&mut h, "F");
    run(&mut h, "R");
    run(&mut h, "10");
    hover_model(&mut h, p(50.0, 150.0));
    assert_eq!(shown(&h), None, "1 本目では、まだ何も変わらない");
    click_model(&mut h, p(50.0, 150.0));
    hover_model(&mut h, p(140.0, 240.0));
    let quarter = 10.0 * std::f64::consts::FRAC_PI_2;
    let round = 30.0 + 30.0 + quarter;
    assert!(
        shown(&h).is_some_and(|l| eq_len(l, round)),
        "{:?}",
        shown(&h)
    );

    shift(&mut h, true);
    assert!(
        shown(&h).is_some_and(|l| eq_len(l, 80.0)),
        "{:?}",
        shown(&h)
    );
    shift(&mut h, false);
    assert!(shown(&h).is_some_and(|l| eq_len(l, round)));

    shift(&mut h, true);
    let pos = h.state().viewport.model_to_screen(p(140.0, 240.0));
    for pressed in [true, false] {
        frame(
            &mut h,
            [egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::SHIFT,
            }],
        );
    }
    shift(&mut h, false);
    assert_eq!(errors(&h), Vec::<String>::new());
    assert_eq!(drawing(&h).len(), 2, "弧は入らない");
    let corner = p(140.0, 150.0);
    let meets = |e: &cad_core::Entity| matches!(&e.geom, Geometry::Line(l) if l.a.eq_tol(corner) || l.b.eq_tol(corner));
    let doc = &h.state().doc;
    assert!(doc.entities().iter().all(|(_, e)| meets(e)));
}

/// `P` で収まらない角があるときは、クリックする前に、いくつ変わるかを言う。
#[test]
fn the_number_of_corners_that_fit_is_shown_before_the_click() {
    let mut h = app();
    hover(&mut h, P1);
    for text in ["REC", "0,150", "100,170", "F", "R", "12", "P"] {
        run(&mut h, text);
    }
    hover_model(&mut h, p(50.0, 150.0));
    let note = "2 か所だけ丸めます（2 か所は半径が大きすぎます）";
    assert_eq!(h.state().hover.note(), Some(note));
    assert!(shown(&h).is_some());
    run(&mut h, "R");
    run(&mut h, "5");
    hover_model(&mut h, p(51.0, 150.0));
    assert_eq!(h.state().hover.note(), None);
}

/// 使えない図形と、収まらない角では、クリックする前に理由が出る。クリックすると同じ理由で断る。
#[test]
fn the_reason_is_shown_before_the_click() {
    let mut h = app();
    hover(&mut h, P1);
    for text in [
        "REC", "0,150", "100,210", "XL", "H", "0,250", "", "", "F", "R", "80",
    ] {
        run(&mut h, text);
    }
    let reason = |h: &Harness<'_, CadApp>| h.state().hover.refusal().map(str::to_owned);
    for (first, at) in [
        (None, p(20.0, 250.0)),
        (Some(p(50.0, 150.0)), p(100.0, 180.0)),
    ] {
        if let Some(first) = first {
            click_model(&mut h, first);
        }
        hover_model(&mut h, at);
        assert_eq!(shown(&h), None);
        let why = reason(&h).expect("理由が出る");
        click_model(&mut h, at);
        assert_eq!(errors(&h).last(), Some(&why));
    }
}
