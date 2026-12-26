//! 値の一覧（LIST）の見え方（Issue #126）。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::text::{Text, TextAlign};
use cad_core::{Entity, Geometry, LayerId};

use super::{harness, press, shot, type_text, STEPS};

/// 種類の違う 4 つ → 1 つずつ。同じ図形を増やして 6 つ以上 → まとめ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_list() {
    let mut h = harness();
    let p = Point2::new;
    let room = Polyline::rectangle(p(40.0, 60.0), p(200.0, 180.0));
    let name = Text {
        position: p(90.0, 130.0),
        height: 12.0,
        rotation: 0.0,
        align: TextAlign::default(),
        width_factor: 1.0,
        line_spacing: 1.0,
        wrap_width: None,
        content: "居間\n12 帖".to_owned(),
    };
    let shapes = vec![
        Geometry::Line(Line::new(p(230.0, 60.0), p(330.0, 135.0))),
        Geometry::Circle(Circle::new(p(280.0, 160.0), 25.0)),
        Geometry::Polyline(room),
        Geometry::Text(name),
    ];
    let mut add = |shapes: Vec<Geometry>, name: &str| {
        let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
        let add = AddEntities::many("TEST", entities.collect());
        h.state_mut()
            .parts_mut()
            .0
            .apply(Box::new(add))
            .expect("足せる");
        for command in ["SELECTALL", "LIST"] {
            type_text(&mut h, command);
            press(&mut h, egui::Key::Enter);
        }
        h.run_steps(STEPS);
        shot(&mut h, name);
    };
    add(shapes.clone(), "list_one_by_one");
    add(shapes, "list_many");
}
