//! OFFSET（Issue #122）の見た目。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Point2};
use cad_core::{Command, Entity, Geometry, LayerId};

use super::{click, harness, hover, press, shot, type_text, CadApp};
use egui_kittest::Harness;

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// L 字の部屋と円弧の付いた形で、置く前の形・距離の欄・形が残らない理由・リボンのボタンを見る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_offset() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    run(&mut h, "PL");
    for (x, y) in [(300.0, 200.0), (760.0, 200.0), (760.0, 480.0)] {
        click(&mut h, egui::pos2(x, y));
    }
    for (x, y) in [(560.0, 480.0), (560.0, 340.0)] {
        click(&mut h, egui::pos2(x, y));
    }
    click(&mut h, egui::pos2(300.0, 340.0));
    run(&mut h, "C");
    run(&mut h, "O");
    hover(&mut h, egui::pos2(300.0, 270.0));
    shot(&mut h, "offset_a_pick");
    click(&mut h, egui::pos2(300.0, 270.0));
    hover(&mut h, egui::pos2(330.0, 270.0));
    shot(&mut h, "offset_b_first_passes_the_cursor");
    click(&mut h, egui::pos2(330.0, 270.0));
    run(&mut h, "G");
    click(&mut h, egui::pos2(300.0, 270.0));
    hover(&mut h, egui::pos2(280.0, 270.0));
    type_text(&mut h, "60");
    shot(&mut h, "offset_c_typed_outside_round");
    press(&mut h, egui::Key::Escape);
    hover(&mut h, egui::pos2(400.0, 270.0));
    type_text(&mut h, "400");
    shot(&mut h, "offset_d_nothing_remains");
}

/// 一部だけ形が残らないときの仮の形と知らせ、右の端で配置に乗せたときの断り。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_offset_partly() {
    let mut h = harness();
    hover(&mut h, super::CANVAS_CENTER);
    let center = h.state().viewport().screen_to_model(super::CANVAS_CENTER);
    let edge = h
        .state()
        .viewport()
        .screen_to_model(egui::pos2(1240.0, 400.0));
    let px = h.state().viewport().px_to_model_len(1.0);
    let circle = |at: Point2, r: f64| {
        let shape = Geometry::Circle(Circle::new(at, r * px));
        Entity::new(shape, LayerId::ZERO)
    };
    let rings = [150.0, 40.0, 25.0].map(|r| circle(center, r)).to_vec();
    let part = vec![circle(Point2::ORIGIN, 25.0)];
    let mut all: Vec<Box<dyn Command>> = vec![Box::new(AddEntities::many("TEST", rings))];
    all.push(Box::new(DefineComponent::new(
        "TEST",
        "ボルト",
        Point2::ORIGIN,
        part,
    )));
    for command in all {
        let (doc, session) = h.state_mut().parts_mut();
        session.apply_external(command, doc);
    }
    let (doc, session) = h.state_mut().parts_mut();
    let def = doc.definitions().by_name("ボルト").expect("定義");
    let put = InsertInstance::new("TEST", def, Placement::at(edge), LayerId::ZERO);
    session.apply_external(Box::new(put), doc);

    run(&mut h, "O");
    hover(&mut h, egui::pos2(1240.0 + 25.0, 400.0));
    shot(&mut h, "offset_e_part_at_the_edge");
    press(&mut h, egui::Key::Enter);
    for r in [150.0, 40.0, 25.0] {
        click(&mut h, super::CANVAS_CENTER + egui::vec2(r, 0.0));
    }
    run(&mut h, "O");
    hover(&mut h, super::CANVAS_CENTER + egui::vec2(5.0, 5.0));
    type_text(&mut h, &format!("{}", (60.0 * px).round()));
    shot(&mut h, "offset_f_some_vanish");
    press(&mut h, egui::Key::Enter);
    shot(&mut h, "offset_g_some_left");
}
