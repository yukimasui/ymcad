//! ステータスバーの、選んだ図形の合計（Issue #126）。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::{press, shot, type_text, CadApp, STEPS};

/// 線だけ → 部屋も。広い画面と 1280px と 800px。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_selection_totals() {
    let p = Point2::new;
    let wall = Geometry::Line(Line::new(p(0.0, 6000.0), p(8000.0, 6000.0)));
    let room = Geometry::Polyline(Polyline::rectangle(p(500.0, 500.0), p(5500.0, 4250.0)));
    for width in [1920.0, 1280.0, 800.0] {
        let mut h = Harness::builder()
            .with_size(egui::vec2(width, 600.0))
            .wgpu()
            .build_eframe(|cc| {
                let font = crate::jp_font::install(&cc.egui_ctx)
                    .map(|f| format!("{} (face {})", f.path.display(), f.index));
                CadApp::new(font)
            });
        for (name, geom) in [("a_line", &wall), ("b_room", &room)] {
            let shape = Entity::new(geom.clone(), LayerId::ZERO);
            let add = AddEntities::one("TEST", shape);
            let doc = h.state_mut().parts_mut().0;
            doc.apply(Box::new(add)).expect("足せる");
            for text in ["ZOOM", "E", "SELECTALL"] {
                type_text(&mut h, text);
                press(&mut h, egui::Key::Enter);
            }
            h.run_steps(STEPS);
            shot(&mut h, &format!("selection_totals_{width}_{name}"));
        }
    }
}
