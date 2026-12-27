//! コンポーネントパネルの定義の一覧（Issue #112）と、中身が多すぎて枠だけの部品（Issue #114）。

use cad_core::command::{AddEntities, DefineComponent};
use cad_core::component::{shown_bbox, DefinitionId, Placement};
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{Document, Entity, Geometry, Instance, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CANVAS_CENTER, STEPS};
use crate::app::CadApp;

fn define(doc: &mut Document, name: &str, contents: Vec<Entity>) -> DefinitionId {
    let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    doc.definitions().by_name(name).expect("作った定義")
}

fn put(id: DefinitionId, x: f64, y: f64) -> Entity {
    let inst = Instance::new(id, Placement::at(Point2::new(x, y)));
    Entity::new(Geometry::Instance(inst), LayerId::ZERO)
}

fn circle(radius: f64) -> Entity {
    let circle = Circle::new(Point2::ORIGIN, radius);
    Entity::new(Geometry::Circle(circle), LayerId::ZERO)
}

/// 使っていない定義と匿名の定義が混ざった図面に、部品をいくつか置く。
fn draw(doc: &mut Document) {
    define(doc, "_ArchTick", vec![circle(1.0)]);
    define(doc, "xref-Bishop-Overland-08", vec![circle(1.0)]);
    let marks = ["*U15", "*D21", "*X17"].map(|name| define(doc, name, vec![circle(3.0)]));
    let drum = define(doc, "ドラム", vec![circle(12.0), circle(10.0)]);
    let washer = define(doc, "洗濯機", vec![put(drum, 0.0, 0.0), circle(18.0)]);
    let toilet = define(doc, "便器", vec![circle(15.0)]);
    let mut inner = define(doc, "点", vec![circle(1.0)]);
    let mut step = 1.0;
    for level in 1..=8 {
        let ten = (0..10).map(|n| {
            let along = f64::from(n) * step;
            if level % 2 == 0 {
                put(inner, 0.0, along)
            } else {
                put(inner, along, 0.0)
            }
        });
        let ten = ten.collect();
        inner = define(doc, &format!("点群{level}"), ten);
        step *= if level % 2 == 0 { 2.0 } else { 1.5 };
    }
    let wall = Line::new(Point2::new(-20.0, -30.0), Point2::new(300.0, -30.0));
    let placed = vec![
        Entity::new(Geometry::Line(wall), LayerId::ZERO),
        put(washer, 20.0, 0.0),
        put(washer, 70.0, 0.0),
        put(toilet, 120.0, 0.0),
        put(marks[1], 150.0, 0.0),
        put(inner, 0.0, 60.0),
    ];
    doc.apply(Box::new(AddEntities::many("INSERT", placed)))
        .expect("置ける");
}

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_component_list() {
    let mut h = harness();
    draw(h.state_mut().parts_mut().0);
    h.run_steps(STEPS);
    run(&mut h, "ZOOM");
    run(&mut h, "E");
    run(&mut h, "COMPONENTS");
    hover(&mut h, CANVAS_CENTER);
    shot(&mut h, "component_list_a");
    let folded = h.get_by_label("DXF の匿名ブロック（3）").rect().center();
    click(&mut h, folded);
    h.run_steps(20);
    shot(&mut h, "component_list_b_anonymous");

    // 枠だけの部品に乗せる・選ぶ。対角線の交わる所を指す。
    run(&mut h, "PROPERTIES");
    let (doc, _) = h.state_mut().parts_mut();
    let limit = doc.frame_limit();
    let framed = doc.entities().iter().last().expect("置いた").1.clone();
    let b = shown_bbox(&framed, doc.definitions(), doc.layers(), &limit).expect("見える");
    let at = h.state().viewport().model_to_screen(b.center());
    hover(&mut h, at);
    shot(&mut h, "component_list_c_frame");
    click(&mut h, at);
    h.run_steps(20);
    shot(&mut h, "component_list_d_frame_selected");
}
