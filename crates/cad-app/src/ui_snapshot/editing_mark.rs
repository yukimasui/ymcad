//! ステータスバーの「「扉」を編集中」（Issue #140）の見た目。

use cad_core::command::{AddEntities, DefineComponent};
use cad_core::component::Placement;
use cad_core::geom::{Point2, Polyline};
use cad_core::{Entity, Geometry, Instance, LayerId};

use super::{click, harness, hover, press, shot, type_text, STEPS};

/// 1280px では「「扉」を編集中」、800px・640px では「実行中」の欄に「編集中」。
/// 待機中と LINE 実行中で、ほかの項目の位置が変わらない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_status_bar_while_editing() {
    let frame = Polyline::rectangle(Point2::ORIGIN, Point2::new(80.0, 120.0));
    let on_frame = Point2::new(140.0, 100.0);
    for width in [1280.0, 800.0, 640.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 600.0));
        h.run_steps(STEPS);
        let (doc, session) = h.state_mut().parts_mut();
        let part = Entity::new(Geometry::Polyline(frame.clone()), LayerId::ZERO);
        let define = DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, vec![part]);
        session.apply_external(Box::new(define), doc);
        let door = doc.definitions().by_name("扉").expect("作った");
        let place = |x| {
            let instance = Instance::new(door, Placement::at(Point2::new(x, 100.0)));
            Entity::new(Geometry::Instance(instance), LayerId::ZERO)
        };
        let placed = vec![place(100.0), place(250.0)];
        session.apply_external(Box::new(AddEntities::many("TEST", placed)), doc);
        hover(&mut h, egui::pos2(width / 2.0, 250.0));

        type_text(&mut h, "BE");
        press(&mut h, egui::Key::Enter);
        let at = h.state().viewport().model_to_screen(on_frame);
        click(&mut h, at);
        hover(&mut h, egui::pos2(width / 2.0, 330.0));
        shot(&mut h, &format!("status_editing_{width}_a_idle"));

        type_text(&mut h, "L");
        press(&mut h, egui::Key::Enter);
        hover(&mut h, egui::pos2(width / 2.0 + 20.0, 340.0));
        shot(&mut h, &format!("status_editing_{width}_b_line"));
    }
}
