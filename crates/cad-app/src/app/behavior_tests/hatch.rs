//! 塗り（Issue #127 段階 1、ADR-0062）の選択・つまみ・パネル。塗る操作は段階 2。

use std::f64::consts::FRAC_PI_4;

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Hatch, HatchFill, HatchLine, Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId};
use egui::{Event, Key};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::{ctrl, shows};
use super::redo_ids::{click_model, run};
use super::{app, click, frame, hover, press, settle, CadApp, P1};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// (0, 0) から (200, 100) までの塗りと、その真ん中を通る線。
fn drawing(fill: HatchFill) -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let ring = Polyline::rectangle(p(0.0, 0.0), p(200.0, 100.0));
    let geoms = [
        Geometry::Line(Line::new(p(0.0, 50.0), p(200.0, 50.0))),
        Geometry::Hatch(Hatch::new(vec![ring], fill).expect("塗りになる")),
    ];
    let entities = geoms.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    let app = h.state_mut();
    let command = Box::new(AddEntities::many("TEST", entities));
    app.session.apply_external(command, &mut app.doc);
    settle(&mut h);
    h
}

fn slanted() -> HatchFill {
    HatchFill::Lines(vec![HatchLine::parallel(Point2::ORIGIN, FRAC_PI_4, 10.0)])
}

fn hatch(h: &Harness<'_, CadApp>) -> Hatch {
    let mut entities = h.state().doc.entities().iter();
    let found = entities.find_map(|(_, e)| match &e.geom {
        Geometry::Hatch(h) => Some(h.clone()),
        _ => None,
    });
    found.expect("塗りがある")
}

/// 項目名の右の、数値の欄に打って `Enter`。
fn set_number(h: &mut Harness<'_, CadApp>, label: &str, value: &str) {
    let label = h.get_by_label(label).rect();
    click(h, egui::pos2(label.left() + 130.0, label.center().y));
    frame(h, [Event::Text(value.to_owned())]);
    press(h, Key::Enter);
    settle(h);
}

/// 塗りの中を押すと塗りが、線の上を押すと線が選ばれ、強調も同じものに付く。
#[test]
fn a_click_and_the_highlight_take_the_line_before_the_fill() {
    let mut h = drawing(HatchFill::Solid);
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    for (at, expected) in [(p(60.0, 20.0), ids[1]), (p(60.0, 50.0), ids[0])] {
        let pos = h.state().viewport.model_to_screen(at);
        hover(&mut h, pos);
        assert_eq!(h.state().hover.highlighted(), [expected], "{at:?}");
        click_model(&mut h, at);
        assert_eq!(h.state().session.selection.to_vec(), [expected], "{at:?}");
        press(&mut h, Key::Escape);
    }
}

/// パネルに模様・面積・周の長さが出て、角度と間隔を変えられる。1 回ずつ戻せる。
#[test]
fn the_panel_shows_a_fill_and_changes_its_pattern() {
    let mut h = drawing(slanted());
    click_model(&mut h, p(60.0, 20.0));
    run(&mut h, "PR");
    settle(&mut h);
    for text in ["塗り", "線（1 方向）", "20000.0000", "600.0000"] {
        assert!(shows(&h, text), "{text}");
    }
    let before = hatch(&h);
    set_number(&mut h, "角度", "30");
    let turned = hatch(&h);
    let (angle, spacing) = turned.pattern().expect("模様がある");
    assert!(eq_angle(angle, 30.0_f64.to_radians()) && eq_len(spacing, 10.0));
    set_number(&mut h, "間隔", "25");
    let (angle, spacing) = hatch(&h).pattern().expect("模様がある");
    assert!(eq_angle(angle, 30.0_f64.to_radians()) && eq_len(spacing, 25.0));
    set_number(&mut h, "間隔", "0");
    assert!(shows(&h, crate::properties_edit::SPACING_NOT_POSITIVE));
    press(&mut h, Key::Escape);
    ctrl(&mut h, Key::Z);
    assert_eq!(hatch(&h), turned);
    ctrl(&mut h, Key::Z);
    assert_eq!(hatch(&h), before);
}

/// 塗りつぶしには、角度と間隔の欄を出さない。
#[test]
fn a_solid_fill_has_no_pattern_fields() {
    let mut h = drawing(HatchFill::Solid);
    click_model(&mut h, p(60.0, 20.0));
    run(&mut h, "PR");
    settle(&mut h);
    assert!(shows(&h, "塗りつぶし") && shows(&h, "面積"));
    assert!(!shows(&h, "間隔") && !shows(&h, "角度"));
}

/// 真ん中のつまみで、輪と模様がまとめて動く。
#[test]
fn the_grip_moves_the_whole_fill() {
    let mut h = drawing(slanted());
    let before = hatch(&h);
    click_model(&mut h, p(60.0, 20.0));
    click_model(&mut h, p(100.0, 50.0));
    assert!(h.state().session.is_gripping());
    run(&mut h, "@30,40");
    let shift = p(30.0, 40.0) - Point2::ORIGIN;
    assert_eq!(hatch(&h), before.translated(shift));
}
