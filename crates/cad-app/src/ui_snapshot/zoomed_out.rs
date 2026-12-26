//! 縮小した図面（Issue #158）の見た目。`target/ui-snapshots/zoomed_out_*.png` に撮る。
//!
//! 見るところ: 階段（縦と横だけの短い線）が、同じ長さの斜めの線と同じように、どの縮尺でも残る。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Document, Entity, Geometry, LayerId};

use super::{harness, shot, STEPS};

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
    // 線 1 本が、1 画素より短い・1 画素と少し・4 画素。
    for (name, scale) in [("below", 0.006), ("about", 0.013), ("above", 0.04)] {
        let (_, vp) = h.state_mut().parts_mut();
        vp.look_at(Point2::new(11_000.0, 14_000.0), scale);
        h.run_steps(STEPS);
        shot(&mut h, &format!("zoomed_out_{name}"));
    }
}
