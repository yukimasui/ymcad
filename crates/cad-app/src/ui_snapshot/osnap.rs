//! スナップの印・種類の一覧・次の 1 点の絞り込み・2 点の中点（Issue #117）の見た目。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::snap::SnapModes;
use cad_core::{Entity, Geometry, LayerId};
use egui::PointerButton::{Primary, Secondary};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{harness, hover, shot, type_text, STEPS};
use crate::app::CadApp;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport().model_to_screen(at)
}

fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
}

fn click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2, button: egui::PointerButton) {
    hover(h, pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        // 1 フレームで離す。長く押すと、egui はクリックとみなさない。
        h.run_steps(1);
    }
    h.run_steps(STEPS);
}

/// 線分・円・矩形・コンポーネント。
fn drawing() -> Harness<'static, CadApp> {
    let mut h = harness();
    let shapes = [
        Geometry::Line(Line::new(p(20.0, 60.0), p(140.0, 60.0))),
        Geometry::Line(Line::new(p(50.0, 30.0), p(50.0, 100.0))),
        Geometry::Circle(Circle::new(p(220.0, 80.0), 40.0)),
        Geometry::Polyline(Polyline::rectangle(p(60.0, 130.0), p(180.0, 200.0))),
    ];
    let part = Entity::new(
        Geometry::Circle(Circle::new(p(20.0, 10.0), 8.0)),
        LayerId::ZERO,
    );
    let (doc, _) = h.state_mut().parts_mut();
    let entities = shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("足せる");
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![part]);
    doc.apply(Box::new(define)).expect("定義できる");
    let part = doc.definitions().by_name("部品").expect("部品");
    let at = Placement::at(p(230.0, 170.0));
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        part,
        at,
        LayerId::ZERO,
    )))
    .expect("置ける");
    h.run_steps(STEPS);
    h
}

/// 種類ごとの印。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_markers() {
    let mut h = drawing();
    let mut settings = h.state().current_settings();
    settings.osnap_modes = SnapModes::all();
    h.state_mut().apply_settings(&settings);
    enter(&mut h, "L");
    enter(&mut h, "300,30");
    // (300,30) から円への接点の、右のほうと、垂線の足。
    let circle = Circle::new(p(220.0, 80.0), 40.0);
    let to_base = p(300.0, 30.0) - circle.center;
    let turn = (circle.radius / to_base.len()).acos();
    let tangent = circle.point_at_angle(to_base.angle() + turn);
    let foot = circle.point_at_angle(to_base.angle());
    for (name, at) in [
        ("end", p(140.0, 60.0)),
        ("mid", p(80.0, 60.0)),
        ("cen", p(220.0, 80.0)),
        ("gce", p(120.0, 165.0)),
        ("qua", p(180.0, 80.0)),
        ("int", p(50.0, 60.0)),
        ("ins", p(230.0, 170.0)),
        ("per", foot),
        ("tan", tangent),
        ("nea", p(110.0, 60.0)),
    ] {
        let pos = screen(&h, at);
        hover(&mut h, egui::pos2(700.0, 60.0));
        hover(&mut h, pos + egui::vec2(1.0, 1.0));
        shot(&mut h, &format!("osnap_marker_{name}"));
    }
}

/// `OSNAP` の一覧。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_list() {
    let mut h = drawing();
    let at = h.get_by_label("スナップの種類を選ぶ").rect().center();
    click(&mut h, at, Primary);
    let row = h.get_by_label("交点").rect().center();
    click(&mut h, row, Primary);
    shot(&mut h, "osnap_list");
}

/// 指した図形の離れた点へ吸い付いているところ。点が画面の中と外。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_reach() {
    let mut h = drawing();
    enter(&mut h, "L");
    enter(&mut h, "20,150");
    enter(&mut h, "CEN");
    let rim = screen(&h, p(220.0 + 40.0 * 0.6, 80.0 + 40.0 * 0.8));
    hover(&mut h, rim);
    shot(&mut h, "osnap_reach");

    let big = Geometry::Circle(Circle::new(p(-900.0, 100.0), 1000.0));
    let (doc, _) = h.state_mut().parts_mut();
    let add = AddEntities::one("TEST", Entity::new(big, LayerId::ZERO));
    doc.apply(Box::new(add)).expect("足せる");
    let rim = screen(&h, p(100.0, 100.0));
    hover(&mut h, rim);
    shot(&mut h, "osnap_reach_off_screen");
}

/// 種類を全部オフにした一覧と、下の行。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_no_kinds() {
    let mut h = drawing();
    let mut settings = h.state().current_settings();
    settings.osnap_modes = SnapModes::none();
    h.state_mut().apply_settings(&settings);
    enter(&mut h, "L");
    let at = h.get_by_label("スナップの種類を選ぶ").rect().center();
    click(&mut h, at, Primary);
    shot(&mut h, "osnap_no_kinds");
}

/// 次の 1 点だけの絞り込み・断り・メニュー・2 点の中点。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_next_point() {
    let mut h = drawing();
    enter(&mut h, "L");
    enter(&mut h, "END");
    let away = screen(&h, p(110.0, 100.0));
    hover(&mut h, away);
    shot(&mut h, "osnap_once_note");
    click(&mut h, away, Primary);
    shot(&mut h, "osnap_once_refused");

    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    h.run_steps(1);
    click(&mut h, away, Secondary);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(STEPS);
    shot(&mut h, "osnap_menu");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    enter(&mut h, "20,150");
    enter(&mut h, "M2P");
    let end = screen(&h, p(140.0, 60.0));
    click(&mut h, end, Primary);
    let center = screen(&h, p(220.0, 80.0));
    hover(&mut h, center);
    shot(&mut h, "osnap_between");
}

/// 線を指しているのに吸い付いていないときのヒントと、円の直径を決める間のメニュー。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_beside_a_line() {
    let mut h = drawing();
    enter(&mut h, "L");
    enter(&mut h, "20,150");
    let beside = screen(&h, p(90.0, 202.0));
    hover(&mut h, beside);
    shot(&mut h, "osnap_beside_a_line");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    // 右下の、入力欄の下にも右にも入らない所。
    let (doc, _) = h.state_mut().parts_mut();
    let low = Line::new(p(230.0, 22.0), p(330.0, 22.0));
    doc.apply(Box::new(AddEntities::one(
        "TEST",
        Entity::new(Geometry::Line(low), LayerId::ZERO),
    )))
    .expect("足せる");
    enter(&mut h, "L");
    let beside = screen(&h, p(262.0, 25.0));
    hover(&mut h, beside);
    shot(&mut h, "osnap_beside_a_low_line");
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);

    enter(&mut h, "C");
    enter(&mut h, "20,150");
    enter(&mut h, "D");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    h.run_steps(1);
    let away = screen(&h, p(110.0, 100.0));
    click(&mut h, away, Secondary);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(STEPS);
    shot(&mut h, "osnap_menu_diameter");
}

/// 動的入力がオフのとき。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_osnap_once_without_dynamic_input() {
    let mut h = drawing();
    hover(&mut h, super::CANVAS_CENTER);
    h.key_press(egui::Key::F12);
    h.run_steps(STEPS);
    enter(&mut h, "L");
    enter(&mut h, "CEN");
    shot(&mut h, "osnap_once_dyn_off");
}
