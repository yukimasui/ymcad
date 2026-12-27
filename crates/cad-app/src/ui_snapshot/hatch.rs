//! 塗り（Issue #127 段階 1、ADR-0062）の見た目。

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use cad_core::command::{AddEntities, ReplaceGeometries};
use cad_core::geom::{Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, Polyline, Vec2};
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

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport().model_to_screen(at)
}

/// 線で仕切った部屋 12 個と、1 つ目の中の円。右下に、開いた囲み。
fn rooms() -> Vec<Entity> {
    let line = |a, b| part(Geometry::Line(Line::new(a, b)), 7);
    let mut out = Vec::new();
    for i in 0..5 {
        let x = 90.0 * f64::from(i);
        out.push(line(p(x, 0.0), p(x, 240.0)));
    }
    for i in 0..4 {
        let y = 80.0 * f64::from(i);
        out.push(line(p(0.0, y), p(360.0, y)));
    }
    out.push(part(Geometry::Circle(Circle::new(p(45.0, 200.0), 20.0)), 3));
    let open = [
        (260.0, -20.0),
        (260.0, -70.0),
        (360.0, -70.0),
        (360.0, -20.0),
    ];
    for ends in open.windows(2) {
        out.push(line(p(ends[0].0, ends[0].1), p(ends[1].0, ends[1].1)));
    }
    out.push(line(p(360.0, -20.0), p(266.0, -20.0)));
    out
}

/// 塗るコマンド: 始めた直後の仮の塗りと模様の欄、全部の模様、すき間の印、小さい画面。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_hatch_command() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = show(rooms());
    run(&mut h, "Z");
    run(&mut h, "A");
    let at = screen(&h, p(15.0, 172.0));
    hover(&mut h, at);
    run(&mut h, "H");
    shot(&mut h, "hatch_d_started");
    let patterns = crate::hatch_patterns::HatchPattern::ALL.into_iter();
    for (i, pattern) in patterns.enumerate() {
        let i = u8::try_from(i).expect("12 個");
        let label = format!("模様 {}", pattern.name());
        let sample = h.get_by_label(&label).rect().center();
        click(&mut h, sample);
        let (x, y) = (f64::from(i % 4) * 90.0, f64::from(2 - i / 4) * 80.0);
        let at = screen(&h, p(x + 8.0, y + 12.0));
        click(&mut h, at);
    }
    let at = screen(&h, p(-30.0, -30.0));
    hover(&mut h, at);
    shot(&mut h, "hatch_e_all_patterns");
    let at = screen(&h, p(310.0, -45.0));
    click(&mut h, at);
    shot(&mut h, "hatch_f_gap");
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    let at = screen(&h, p(200.0, 100.0));
    hover(&mut h, at);
    shot(&mut h, "hatch_g_small");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
    let at = screen(&h, p(100.0, 100.0));
    click(&mut h, at);
    run(&mut h, "PR");
    shot(&mut h, "hatch_h_panel");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
    run(&mut h, "PR");
    h.set_size(egui::vec2(640.0, 480.0));
    run(&mut h, "H");
    let label = format!("模様 {}", crate::hatch_patterns::HatchPattern::Wood.name());
    let sample = h.get_by_label(&label).rect().center();
    click(&mut h, sample);
    // 塗りつぶした所。差し替わった後が見える。
    let at = screen(&h, p(12.0, 172.0));
    hover(&mut h, at);
    shot(&mut h, "hatch_i_replace_at_640");
}

/// 差し渡し 6800 の 2 部屋。間仕切りは、下の壁に 20 届かない。中に、開いた扉。
fn nearly_two_rooms() -> Vec<Entity> {
    let line = |a, b| part(Geometry::Line(Line::new(a, b)), 7);
    let swing = Arc::new(
        p(6000.0, 3200.0),
        800.0,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    vec![
        line(p(0.0, 0.0), p(6000.0, 0.0)),
        line(p(6000.0, 0.0), p(6000.0, 3200.0)),
        line(p(6000.0, 3200.0), p(0.0, 3200.0)),
        line(p(0.0, 3200.0), p(0.0, 0.0)),
        line(p(3000.0, 20.0), p(3000.0, 3200.0)),
        line(p(6000.0, 2400.0), p(5200.0, 2400.0)),
        part(Geometry::Arc(swing), 7),
    ]
}

/// 間仕切りがわずかに届かない部屋: 塗る前・塗った後・測る前・測った後と、壁を動かして塗り直した後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_hatch_near_miss() {
    let mut h = show(nearly_two_rooms());
    run(&mut h, "Z");
    run(&mut h, "A");
    let click_model = |h: &mut Harness<'_, CadApp>, x, y| {
        let at = screen(h, p(x, y));
        hover(h, at);
        click(h, at);
    };
    let at = screen(&h, p(1000.0, 1500.0));
    hover(&mut h, at);
    run(&mut h, "H");
    shot(&mut h, "near_miss_a_hatch_hover");
    click_model(&mut h, 1000.0, 1500.0);
    shot(&mut h, "near_miss_b_hatch_filled");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
    let at = screen(&h, p(4000.0, -300.0));
    hover(&mut h, at);
    shot(&mut h, "near_miss_c_mark_stays");
    run(&mut h, "AA");
    let at = screen(&h, p(1000.0, 1500.0));
    hover(&mut h, at);
    shot(&mut h, "near_miss_d_area_hover");
    click_model(&mut h, 1000.0, 1500.0);
    // 扉の囲みも足す。合計だけを見ても、離れた所が入っていると分かる。
    click_model(&mut h, 5800.0, 3000.0);
    let at = screen(&h, p(-500.0, 1500.0));
    hover(&mut h, at);
    shot(&mut h, "near_miss_e_area_answer");
}

/// 壁を大きく動かして塗り直すと、前の塗りが残る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_hatch_left_under() {
    let room = |right| {
        let ring = Polyline::rectangle(p(0.0, 0.0), p(right, 200.0));
        Geometry::Polyline(ring)
    };
    let mut h = show(vec![part(room(200.0), 7)]);
    let id = h.state_mut().parts_mut().0.entities().ids().next();
    let at = screen(&h, p(50.0, 50.0));
    run(&mut h, "H");
    click(&mut h, at);
    let (doc, session) = h.state_mut().parts_mut();
    let wider = ReplaceGeometries::one("TEST", id.expect("部屋"), room(300.0));
    session.apply_external(Box::new(wider), doc);
    h.run_steps(STEPS);
    click(&mut h, at);
    shot(&mut h, "hatch_left_under");
}
