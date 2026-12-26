//! 塗り（Issue #127 段階 1、ADR-0062）の見た目。

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Hatch, HatchFill, HatchLine, Line, Point2, Polyline, Vec2};
use cad_core::{AciColor, ColorSpec, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::{click, harness, hover, shot, type_text, CadApp, CANVAS_CENTER, STEPS};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn part(geom: Geometry, color: u8) -> Entity {
    Entity {
        color: ColorSpec::Aci(AciColor(color)),
        ..Entity::new(geom, LayerId::ZERO)
    }
}

fn line(angle: f64, spacing: f64) -> HatchLine {
    HatchLine::parallel(Point2::ORIGIN, angle, spacing)
}

/// れんが。横の目地と、1 段ごとにずれた縦の目地。
fn bricks() -> HatchFill {
    let upright = |x: f64| HatchLine {
        angle: FRAC_PI_2,
        base: p(x, 0.0),
        offset: Vec2::new(-16.0, 0.0),
        dashes: vec![8.0, -8.0],
    };
    let mut second = upright(8.0);
    second.base.y = 8.0;
    HatchFill::Lines(vec![line(0.0, 8.0), upright(0.0), second])
}

fn dots() -> HatchFill {
    HatchFill::Lines(vec![HatchLine {
        dashes: vec![0.0, -6.0],
        ..line(0.0, 6.0)
    }])
}

fn star(center: Point2, r: f64) -> Polyline {
    let points = (0..10).map(|i| {
        let r = if i % 2 == 0 { r } else { r * 0.45 };
        center + Vec2::polar(FRAC_PI_2 + f64::from(i) * std::f64::consts::PI / 5.0, r)
    });
    Polyline::new(points.collect(), true)
}

/// 塗りつぶし・斜線・交差・れんが・点・細かすぎる模様を、穴の空いた四角・角丸・星に。
fn samples() -> Vec<Entity> {
    let fills = [
        HatchFill::Solid,
        HatchFill::Lines(vec![line(FRAC_PI_4, 6.0)]),
        HatchFill::Lines(vec![line(FRAC_PI_4, 6.0), line(-FRAC_PI_4, 6.0)]),
        bricks(),
        dots(),
        HatchFill::Lines(vec![line(FRAC_PI_4, 0.5)]),
    ];
    let mut out = Vec::new();
    for (i, fill) in fills.into_iter().enumerate() {
        let i = u8::try_from(i).expect("6 つ");
        let (x, y) = (f64::from(i % 3) * 120.0, f64::from(1 - i / 3) * 110.0);
        let outer = Polyline::rounded_rectangle(p(x, y), p(x + 100.0, y + 90.0), 15.0);
        let loops = vec![outer.expect("角丸"), star(p(x + 60.0, y + 48.0), 30.0)];
        for ring in &loops {
            out.push(part(Geometry::Polyline(ring.clone()), 7));
        }
        // 塗りはあとに足す。それでも線の下になる。
        let hatch = Hatch::new(loops, fill).expect("塗りになる");
        out.push(part(Geometry::Hatch(hatch), i + 1));
    }
    let across = Line::new(p(-10.0, 150.0), p(350.0, 130.0));
    out.push(part(Geometry::Line(across), 3));
    out.push(part(Geometry::Circle(Circle::new(p(60.0, 45.0), 12.0)), 1));
    out
}

fn show(entities: Vec<Entity>) -> Harness<'static, CadApp> {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(AddEntities::many("TEST", entities)), doc);
    h.run_steps(STEPS);
    h
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_hatch_patterns() {
    let mut h = show(samples());
    shot(&mut h, "hatch_a_patterns");
    let screen = |h: &Harness<'_, CadApp>, at| h.state().viewport().model_to_screen(at);
    // 塗りの中に乗せる。
    let at = screen(&h, p(130.0, 120.0));
    hover(&mut h, at);
    shot(&mut h, "hatch_b_hover");
    click(&mut h, at);
    type_text(&mut h, "PR");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "hatch_c_selected");
}
