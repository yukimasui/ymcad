//! 円・円弧の見た目。折れ目や節が見えないことと、破線が弦のつなぎ目をまたいで続くこと。

use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::{Arc, Circle};
use cad_core::layer::LineType;
use cad_core::{Entity, Geometry, LayerId};

use super::{harness, hover, shot, CANVAS_CENTER, STEPS};

/// 大小の円と円弧。実線で撮ってから、レイヤの線種を破線・一点鎖線に変えて撮る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_curves_circles() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    // 折れ目の見え方は画面上の大きさで決まるので、位置も半径も px で指定してモデルへ直す。
    let vp = *h.state().viewport();
    let circle = |x: f32, y: f32, radius: f32| {
        let center = vp.screen_to_model(egui::pos2(x, y));
        Circle::new(center, vp.px_to_model_len(radius))
    };
    let arc = |x: f32, y: f32, radius: f32, start: f64, end: f64| {
        let c = circle(x, y, radius);
        Geometry::Arc(Arc::new(c.center, c.radius, start, end))
    };
    let mut geoms: Vec<Geometry> = [
        // 同心円（報告のあった半径 120 px を含む）。
        (180.0, 340.0, 120.0),
        (180.0, 340.0, 60.0),
        (180.0, 340.0, 20.0),
        (180.0, 340.0, 5.0),
        // 中くらいと、ごく小さい円。
        (420.0, 230.0, 80.0),
        (420.0, 420.0, 40.0),
        (420.0, 420.0, 10.0),
        (420.0, 420.0, 2.0),
        // 画面の右端で切れる円。
        (1280.0, 380.0, 200.0),
    ]
    .into_iter()
    .map(|(x, y, r)| Geometry::Circle(circle(x, y, r)))
    .collect();
    geoms.push(arc(760.0, 380.0, 200.0, 0.3, 2.8));
    geoms.push(arc(760.0, 380.0, 120.0, 3.4, 6.0));
    {
        let (doc, session) = h.state_mut().parts_mut();
        let entities = geoms
            .into_iter()
            .map(|g| Entity::new(g, LayerId::ZERO))
            .collect();
        session.apply_external(Box::new(AddEntities::many("TEST", entities)), doc);
    }
    h.run_steps(STEPS);
    // カーソルが図形に重ならないよう、何も無い所へ退ける。
    hover(&mut h, egui::pos2(300.0, 680.0));
    shot(&mut h, "curves_a_continuous");
    for (linetype, name) in [
        (LineType::Dashed, "curves_b_dashed"),
        (LineType::Center, "curves_c_center"),
    ] {
        let (doc, session) = h.state_mut().parts_mut();
        let command = SetLayerProperties::new(LayerId::ZERO).linetype(linetype);
        session.apply_external(Box::new(command), doc);
        h.run_steps(STEPS);
        shot(&mut h, name);
    }
}
