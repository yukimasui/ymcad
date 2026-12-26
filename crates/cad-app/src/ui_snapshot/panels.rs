//! 右に積むパネル・リボンのレイヤの欄・ステータスバー（Issue #121、ADR-0059）。

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::geom::{Circle, Line, Point2};
use cad_core::{AciColor, Command, Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CANVAS_CENTER, STEPS};
use crate::app::CadApp;

const LAYERS: [(&str, u8); 7] = [
    ("壁", 2),
    ("壁芯", 1),
    ("建具", 4),
    ("家具", 3),
    ("寸法", 6),
    ("外壁_RC造_耐火被覆あり_2F", 5),
    ("下書き", 8),
];

fn apply(h: &mut Harness<'_, CadApp>, command: impl Command + 'static) {
    let (doc, _) = h.state_mut().parts_mut();
    doc.apply(Box::new(command)).expect("適用できる");
}

/// レイヤが 8 枚、部品が 1 つ、壁の四角と家具の円のある図面。
fn plan() -> Harness<'static, CadApp> {
    let mut h = harness();
    for (name, color) in LAYERS {
        apply(&mut h, AddLayer::new(name, AciColor(color)));
    }
    let id = |h: &mut Harness<'_, CadApp>, name: &str| {
        let (doc, _) = h.state_mut().parts_mut();
        doc.layers().by_name(name).expect("レイヤ")
    };
    let (wall, furniture, draft) = (id(&mut h, "壁"), id(&mut h, "家具"), id(&mut h, "下書き"));
    let corners = [(40.0, 40.0), (360.0, 40.0), (360.0, 250.0), (40.0, 250.0)];
    let corners = corners.map(|(x, y)| Point2::new(x, y));
    for i in 0..4 {
        let line = Line::new(corners[i], corners[(i + 1) % 4]);
        let wall = Entity::new(Geometry::Line(line), wall);
        apply(&mut h, AddEntities::one("LINE", wall));
    }
    let table = Circle::new(Point2::new(200.0, 140.0), 45.0);
    let table = Entity::new(Geometry::Circle(table), furniture);
    apply(&mut h, AddEntities::one("CIRCLE", table.clone()));
    let leaf = Line::new(Point2::ORIGIN, Point2::new(80.0, 0.0));
    let leaf = Entity::new(Geometry::Line(leaf), LayerId::ZERO);
    apply(
        &mut h,
        DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, vec![leaf]),
    );
    apply(&mut h, SetLayerProperties::new(draft).locked(true));
    h.run_steps(STEPS);
    h
}

fn at(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport().model_to_screen(Point2::new(x, y))
}

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// 何も開かない・2 枚・3 枚を、1280×800 と 1920×1080 で。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_panels() {
    for (size, name) in [
        (egui::vec2(1280.0, 800.0), "1280"),
        (egui::vec2(1920.0, 1080.0), "1920"),
    ] {
        let mut h = plan();
        h.set_size(size);
        h.run_steps(STEPS);
        hover(&mut h, CANVAS_CENTER);
        shot(&mut h, &format!("panels_a_none_{name}"));
        let wall = at(&h, 120.0, 40.0);
        click(&mut h, wall);
        run(&mut h, "LAYER");
        run(&mut h, "PROPERTIES");
        hover(&mut h, CANVAS_CENTER);
        shot(&mut h, &format!("panels_b_two_{name}"));
        run(&mut h, "COMPONENTS");
        hover(&mut h, CANVAS_CENTER);
        shot(&mut h, &format!("panels_c_three_{name}"));
    }
}

/// たたんだところと、境目に乗せたところ。800×600 の 3 枚。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_panels_folded_and_small() {
    let mut h = plan();
    for name in ["LAYER", "COMPONENTS", "PROPERTIES"] {
        run(&mut h, name);
    }
    let header = h.get_by_label("コンポーネントパネル").rect().center();
    click(&mut h, header);
    let edge = h.state().viewport().rect().right_center() + egui::vec2(3.0, 0.0);
    hover(&mut h, edge);
    shot(&mut h, "panels_d_folded_edge_hovered");
    click(&mut h, header);
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    hover(&mut h, egui::pos2(200.0, 300.0));
    shot(&mut h, "panels_e_three_800");
}

/// リボンのレイヤの欄: 開いたところ・図形を選んだところ・混ざっているところ・LINE の途中。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_layer_box() {
    let mut h = plan();
    let open = |h: &mut Harness<'_, CadApp>, label: &str| {
        let list = h.get_by_label_contains(label).rect().center();
        click(h, list);
        h.run_steps(STEPS);
    };
    open(&mut h, "現在レイヤ: ");
    shot(&mut h, "layer_box_a_open");
    press(&mut h, egui::Key::Escape);

    let wall = at(&h, 120.0, 40.0);
    click(&mut h, wall);
    hover(&mut h, CANVAS_CENTER);
    shot(&mut h, "layer_box_b_wall_chosen");
    let table = at(&h, 245.0, 140.0);
    click(&mut h, table);
    open(&mut h, "選んだ図形: ");
    shot(&mut h, "layer_box_c_mixed_open");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    run(&mut h, "LINE");
    let start = at(&h, 100.0, 100.0);
    click(&mut h, start);
    hover(&mut h, CANVAS_CENTER);
    open(&mut h, "現在レイヤ: ");
    shot(&mut h, "layer_box_d_while_drawing");
    press(&mut h, egui::Key::Escape);
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    hover(&mut h, egui::pos2(300.0, 250.0));
    shot(&mut h, "layer_box_e_640");
}

/// ステータスバー: `ortho` に乗せたところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_status_hover() {
    let mut h = plan();
    let ortho = h.get_by_label("ortho").rect().center();
    h.hover_at(ortho);
    h.run_steps(1);
    shot(&mut h, "status_a_ortho_hovered");
}
