//! レイヤパネルの 🗑 が、載っている図形も消えることを知らせること（Issue #140）。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Circle, Point2};
use cad_core::{AciColor, Entity, Geometry};

use super::component_cycles::{button, explains};
use super::file_dialog::{ctrl, lines_of};
use super::{app, click, settle};
use crate::cmdline::LineKind;

/// 押す前はホバーで、消した後は警告の色の履歴で、図形ごと消えることと戻し方を言う。空のレイヤなら、
/// 消したことだけを言う。
#[test]
fn deleting_a_layer_tells_that_its_shapes_go_with_it() {
    const BEFORE: &str = "図形 3 個も消えます（Ctrl+Z で戻せます）";
    let mut h = app();
    let doc = &mut h.state_mut().doc;
    for name in ["壁", "空"] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .expect("レイヤ");
    }
    let wall = doc.layers().by_name("壁").expect("作ったレイヤ");
    let circles = [1.0, 2.0, 3.0].map(|r| {
        let circle = Circle::new(Point2::ORIGIN, r);
        Entity::new(Geometry::Circle(circle), wall)
    });
    doc.apply(Box::new(AddEntities::many("CIRCLE", circles.to_vec())))
        .expect("図形");
    h.state_mut().layer_panel.toggle();
    settle(&mut h);

    let (_, of_empty) = button(&h, "🗑", 2);
    assert!(explains(&mut h, of_empty, "削除"));
    assert!(!explains(
        &mut h,
        of_empty,
        "図形 0 個も消えます（Ctrl+Z で戻せます）"
    ));
    click(&mut h, of_empty);
    let told = lines_of(&h, LineKind::Info);
    assert_eq!(told.last().expect("案内"), "レイヤ「空」を消しました");
    assert_eq!(lines_of(&h, LineKind::Warning), [""; 0]);

    let (_, of_wall) = button(&h, "🗑", 1);
    assert!(explains(&mut h, of_wall, BEFORE));
    click(&mut h, of_wall);
    assert!(h.state().doc.entities().is_empty());
    let after = "レイヤ「壁」を、図形 3 個ごと消しました（Ctrl+Z で戻せます）";
    assert_eq!(lines_of(&h, LineKind::Warning), [after]);

    ctrl(&mut h, egui::Key::Z);
    assert_eq!(h.state().doc.entities().len(), 3, "言ったとおりに戻せる");
    assert!(h.state().doc.layers().by_name("壁").is_some());
}
