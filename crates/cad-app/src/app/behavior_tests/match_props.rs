//! MATCHPROP の相手は、クリックでも、左ドラッグで囲んでも指せる（Issue #129、ADR-0088）。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui::PointerButton::Primary;
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::context_menu::drag;
use super::redo_ids::{click_model, run};
use super::{app, hover, settle, CadApp, P1};

fn layers(h: &Harness<'_, CadApp>) -> Vec<LayerId> {
    let all = h.state().doc.entities().iter();
    all.map(|(_, e)| e.layer).collect()
}

/// 元をクリックして、残りを右から左へ囲む。選択は変わらず、`Ctrl+Z` 1 回で戻る。
#[test]
fn the_targets_are_enclosed_with_the_mouse() {
    let mut h = app();
    hover(&mut h, P1);
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
        .expect("レイヤ");
    let wall = doc.layers().by_name("壁").expect("ある");
    for (y, layer) in [
        (50.0, wall),
        (80.0, LayerId::ZERO),
        (110.0, LayerId::ZERO),
        (140.0, LayerId::ZERO),
    ] {
        let line = Line::new(Point2::new(100.0, y), Point2::new(200.0, y));
        let line = Entity::new(Geometry::Line(line), layer);
        doc.apply(Box::new(AddEntities::one("LINE", line)))
            .expect("線");
    }
    settle(&mut h);
    run(&mut h, "MA");
    // 元を指す段階では、ドラッグしても囲まない。
    click_model(&mut h, Point2::new(150.0, 50.0));
    let vp = &h.state().viewport;
    let from = vp.model_to_screen(Point2::new(180.0, 125.0));
    let to = vp.model_to_screen(Point2::new(120.0, 65.0));
    drag(&mut h, Primary, from, to);
    assert_eq!(layers(&h), [wall, wall, wall, LayerId::ZERO]);
    assert!(h.state().session.selection.is_empty());

    click_model(&mut h, Point2::new(150.0, 140.0));
    assert_eq!(layers(&h), [wall; 4]);
    ctrl_z(&mut h);
    ctrl_z(&mut h);
    let zero = LayerId::ZERO;
    assert_eq!(layers(&h), [wall, zero, zero, zero]);
}
