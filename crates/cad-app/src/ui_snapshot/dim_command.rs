//! 寸法を付ける `DIM`（Issue #9 段階 2）の見た目。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp, STEPS};

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn at(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport().model_to_screen(p(x, y))
}

fn hover_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    hover(h, pos);
}

fn click_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = at(h, x, y);
    click(h, pos);
}

/// 部屋を 3 つ並べた図（mm）と、円と斜めの線。
fn plan() -> Harness<'static, CadApp> {
    let line = |a: (f64, f64), b: (f64, f64)| Geometry::Line(Line::new(p(a.0, a.1), p(b.0, b.1)));
    let shapes = vec![
        Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(9100.0, 3640.0))),
        line((3640.0, 0.0), (3640.0, 3640.0)),
        line((6370.0, 0.0), (6370.0, 3640.0)),
        Geometry::Circle(Circle::new(p(7700.0, 1700.0), 600.0)),
        line((600.0, 600.0), (2800.0, 600.0)),
        line((600.0, 600.0), (2200.0, 1900.0)),
    ];
    let mut h = harness();
    let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(add), doc);
    hover(&mut h, super::CANVAS_CENTER);
    run(&mut h, "Z");
    run(&mut h, "E");
    // まわりに、寸法を置く場所を空ける。
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -300.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(STEPS);
    h
}

/// 部屋の連続寸法と全体の寸法を付け、円・角度・縦の寸法まで付けた図。途中の見本も撮る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dim_command() {
    let mut h = plan();
    let zoom = h.state().viewport().px_to_model_len(1.0);
    assert!(zoom > 1.0, "1px = {zoom}mm");
    run(&mut h, "D");
    hover_at(&mut h, 2000.0, 3640.0);
    shot(&mut h, "dim_command_a_pointed");
    click_at(&mut h, 0.0, 3640.0);
    click_at(&mut h, 3640.0, 3640.0);
    hover_at(&mut h, 1800.0, 4100.0);
    shot(&mut h, "dim_command_b_place");
    click_at(&mut h, 1800.0, 4100.0);
    hover_at(&mut h, 6370.0, 3640.0);
    shot(&mut h, "dim_command_c_next");
    click_at(&mut h, 6370.0, 3640.0);
    click_at(&mut h, 9100.0, 3640.0);
    click_at(&mut h, 0.0, 3640.0);
    click_at(&mut h, 9100.0, 3640.0);
    let settings = *h.state_mut().parts_mut().0.settings();
    let scale = settings.dim_style.expect("決めた").scale;
    let row = 4100.0 + 7.0 * scale;
    hover_at(&mut h, 4500.0, row + 2.0 * zoom);
    shot(&mut h, "dim_command_d_whole");
    click_at(&mut h, 4500.0, row + 2.0 * zoom);
    press(&mut h, egui::Key::Enter);
    click_at(&mut h, 8300.0, 1700.0);
    hover_at(&mut h, 8600.0, 2700.0);
    shot(&mut h, "dim_command_e_circle");
    click_at(&mut h, 8600.0, 2700.0);
    click_at(&mut h, 1900.0, 600.0);
    click_at(&mut h, 1400.0, 1250.0);
    hover_at(&mut h, 2400.0, 1100.0);
    shot(&mut h, "dim_command_f_angle");
    click_at(&mut h, 2400.0, 1100.0);
    click_at(&mut h, 0.0, 2500.0);
    hover_at(&mut h, -300.0, 2300.0);
    type_text(&mut h, "500");
    shot(&mut h, "dim_command_g_typed");
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Enter);
    hover_at(&mut h, 4900.0, 900.0);
    shot(&mut h, "dim_command_h_done");
    run(&mut h, "D");
    run(&mut h, "S");
    run(&mut h, "50");
    shot(&mut h, "dim_command_i_scale_question");
    press(&mut h, egui::Key::Enter);
    shot(&mut h, "dim_command_j_resized");
}

/// 狭い所の続く寸法。数字は、測っていない隣の上に乗らず、自分の範囲の上に上がる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dim_narrow_row() {
    let mut h = plan();
    run(&mut h, "D");
    run(&mut h, "S");
    run(&mut h, "50");
    press(&mut h, egui::Key::Enter);
    let above: &[f64] = &[0.0, 3640.0, 3760.0, 3880.0, 6370.0, 6490.0, 9100.0];
    let below: &[f64] = &[
        0.0, 150.0, 300.0, 450.0, 600.0, 3640.0, 3760.0, 4000.0, 9100.0,
    ];
    for (y, line_at, xs) in [(3640.0, 4200.0, above), (0.0, -600.0, below)] {
        run(&mut h, "D");
        run(&mut h, &format!("{},{y}", xs[0]));
        run(&mut h, &format!("{},{y}", xs[1]));
        run(&mut h, &format!("{},{line_at}", xs[1]));
        for x in &xs[2..] {
            run(&mut h, &format!("{x},{y}"));
        }
        press(&mut h, egui::Key::Enter);
    }
    press(&mut h, egui::Key::Escape);
    shot(&mut h, "dim_command_k_narrow_row");
}
