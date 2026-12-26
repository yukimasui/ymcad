//! 図形の貼り付け（Issue #125、ADR-0064）の見た目。`target/ui-snapshots/paste_*.png` に撮る。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui::Event;

use super::{harness, hover, shot, CANVAS_CENTER, STEPS};

/// 同じ名前で中身の違うコンポーネントを貼る途中と、置いた後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_paste() {
    let mut h = harness();
    let line = |x: f64, y: f64| {
        let line = Line::new(Point2::new(0.0, 0.0), Point2::new(x, y));
        Entity::new(Geometry::Line(line), LayerId::ZERO)
    };
    let circle = Circle::new(Point2::new(120.0, 110.0), 25.0);
    let (doc, _) = h.state_mut().parts_mut();
    let contents = vec![line(40.0, 0.0), line(0.0, 40.0), line(40.0, 40.0)];
    let define = DefineComponent::new("COMPONENT", "ドア", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let def = doc.definitions().by_name("ドア").expect("ある");
    let at = Placement::at(Point2::new(60.0, 60.0));
    let insert = InsertInstance::new("INSERT", def, at, LayerId::ZERO);
    doc.apply(Box::new(insert)).expect("配置");
    let circle = Entity::new(Geometry::Circle(circle), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("TEST", circle)))
        .expect("追加");
    let ids: Vec<_> = doc.entities().ids().collect();
    let text = crate::clipboard::encode(doc, &ids, None).expect("写せる");
    while doc.history().can_undo() {
        doc.undo().expect("戻せる");
    }
    let define = DefineComponent::new("COMPONENT", "ドア", Point2::ORIGIN, vec![line(9.0, 9.0)]);
    doc.apply(Box::new(define)).expect("定義");
    h.run_steps(STEPS);

    hover(&mut h, CANVAS_CENTER);
    h.event(Event::Paste(text));
    h.run_steps(STEPS);
    let at = CANVAS_CENTER + egui::vec2(60.0, 30.0);
    hover(&mut h, at);
    shot(&mut h, "paste_a_following_the_cursor");
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(STEPS);
    shot(&mut h, "paste_b_placed");
}
