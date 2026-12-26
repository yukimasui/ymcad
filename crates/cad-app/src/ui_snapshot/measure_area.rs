//! 面積を測る（AREA。Issue #126 の段階 2）の見た目。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{Entity, Geometry, LayerId};

use egui_kittest::Harness;

use super::{click, harness, hover, shot, type_text, CadApp, STEPS};

/// 柱のある部屋と隣の部屋、角の開いた部屋。
fn rooms() -> Vec<Entity> {
    let p = Point2::new;
    let wall = |a: (f64, f64), b: (f64, f64)| Geometry::Line(Line::new(p(a.0, a.1), p(b.0, b.1)));
    let shapes = [
        wall((0.0, 0.0), (6000.0, 0.0)),
        wall((6000.0, 0.0), (6000.0, 3000.0)),
        wall((6000.0, 3000.0), (0.0, 3000.0)),
        wall((0.0, 3000.0), (0.0, 0.0)),
        wall((3500.0, 0.0), (3500.0, 3000.0)),
        Geometry::Circle(Circle::new(p(1500.0, 1500.0), 400.0)),
        wall((7000.0, 0.0), (9000.0, 0.0)),
        wall((9000.0, 0.0), (9000.0, 3000.0)),
        wall((9000.0, 3000.0), (7000.0, 3000.0)),
        wall((7000.0, 3000.0), (7000.0, 120.0)),
    ];
    let entity = |g| Entity::new(g, LayerId::ZERO);
    shapes.into_iter().map(entity).collect()
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_measure_area() {
    let mut h = harness();
    let (doc, _) = h.state_mut().parts_mut();
    doc.apply(Box::new(AddEntities::many("TEST", rooms())))
        .expect("追加できる");
    for text in ["Z", "E", "AA"] {
        type_text(&mut h, text);
        h.key_press(egui::Key::Enter);
        h.run_steps(STEPS);
    }
    let at = |h: &Harness<'_, CadApp>, x: f64, y: f64| {
        h.state().viewport().model_to_screen(Point2::new(x, y))
    };
    let left = at(&h, 600.0, 600.0);
    hover(&mut h, left);
    shot(&mut h, "area_hover");
    click(&mut h, left);
    // 線の上では、柱を抜かない「閉じた図形」になる。
    let column = at(&h, 1900.0, 1500.0);
    hover(&mut h, column);
    shot(&mut h, "area_on_a_circle");
    type_text(&mut h, "S");
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    // 始めから抜けている柱は、引けない。
    hover(&mut h, column);
    shot(&mut h, "area_left_out");
    let right = at(&h, 4700.0, 900.0);
    click(&mut h, right);
    let open = at(&h, 8000.0, 1500.0);
    click(&mut h, open);
    shot(&mut h, "area_removed_and_a_gap");
}
