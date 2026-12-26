//! 縮小した図面（Issue #158）の見た目。`target/ui-snapshots/zoomed_out_*.png` に撮る。
//!
//! 見るところ: 階段（縦と横だけの短い線）が、同じ長さの斜めの線と同じように、どの縮尺でも残る。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Document, Entity, Geometry, LayerId};

use super::{harness, hover, shot, type_text, CANVAS_CENTER, STEPS};

/// 左に、縦と横の線でできた階段を、右に、同じ長さの斜めの線を並べる。線の長さは 100。
fn draw(doc: &mut Document) {
    let line = |x: f64, y: f64, dx: f64, dy: f64| {
        let ends = [Point2::new(x, y), Point2::new(x + dx, y + dy)];
        Entity::new(Geometry::Line(Line::new(ends[0], ends[1])), LayerId::ZERO)
    };
    let mut entities = Vec::new();
    for row in 0..20 {
        for step in 0..100 {
            let along = f64::from(step) * 100.0;
            let (x, y) = (along, along + f64::from(row) * 1000.0);
            entities.push(line(x, y, 100.0, 0.0));
            entities.push(line(x + 100.0, y, 0.0, 100.0));
            entities.push(line(x + 12_000.0, y, 70.0, 70.0));
        }
    }
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("追加");
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_zoomed_out() {
    let mut h = harness();
    draw(h.state_mut().parts_mut().0);
    hover(&mut h, CANVAS_CENTER);
    // 線 1 本が、2 画素弱・0.5 画素・1 画素。
    for (name, zoom) in [("all", "E"), ("small", "0.25"), ("middle", "2")] {
        for text in ["ZOOM", zoom] {
            type_text(&mut h, text);
            h.key_press(egui::Key::Enter);
            h.run_steps(STEPS);
        }
        shot(&mut h, &format!("zoomed_out_{name}"));
    }
}
