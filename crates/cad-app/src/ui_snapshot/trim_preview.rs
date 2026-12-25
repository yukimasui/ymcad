//! TRIM / EXTEND の結果プレビュー（Issue #34 段階 2）の見た目。
//!
//! 作図領域は履歴が伸びると上下に縮み、画面上の y がずれる（x はずれない）。
//! 乗せる位置が図形から外れないよう、乗せる図形は縦の線分にする。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp, CANVAS_CENTER};

/// 画面上の 2 点を結ぶ線分を引く。
fn draw_line(h: &mut Harness<'_, CadApp>, a: egui::Pos2, b: egui::Pos2) {
    type_text(h, "L");
    press(h, egui::Key::Enter);
    click(h, a);
    click(h, b);
    press(h, egui::Key::Escape);
}

/// TRIM 中: 2 本の横線の間に乗せる → 縦の線分の間の部分が赤の破線になる（下の実線は見えない）。
/// 続けて上の端に乗せる → 端から交点までが赤の破線になる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_trim_preview() {
    let mut h = harness();
    draw_line(&mut h, egui::pos2(640.0, 180.0), egui::pos2(640.0, 520.0));
    draw_line(&mut h, egui::pos2(500.0, 280.0), egui::pos2(800.0, 280.0));
    draw_line(&mut h, egui::pos2(500.0, 420.0), egui::pos2(800.0, 420.0));
    type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);
    hover(&mut h, egui::pos2(642.0, 350.0));
    shot(&mut h, "trim_preview_a_middle_goes_away");
    hover(&mut h, egui::pos2(642.0, 230.0));
    shot(&mut h, "trim_preview_b_end_goes_away");
}

/// EXTEND 中: 短い縦の線分の上の端寄りに乗せる → 上の横線まで琥珀色の破線が伸びる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_extend_preview() {
    let mut h = harness();
    draw_line(&mut h, egui::pos2(640.0, 320.0), egui::pos2(640.0, 440.0));
    draw_line(&mut h, egui::pos2(500.0, 200.0), egui::pos2(800.0, 200.0));
    type_text(&mut h, "EX");
    press(&mut h, egui::Key::Enter);
    hover(&mut h, egui::pos2(642.0, 340.0));
    shot(&mut h, "trim_preview_c_extend_grows_to_the_boundary");
}

/// 円と角丸の四角形も切れる。何も起きない図形では理由が出る。なぞっている間は、跡の線と、消える部分が全部見える。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_trim_curves_and_trace() {
    let p = Point2::new;
    let line = |a: Point2, b: Point2| Geometry::Line(Line::new(a, b));
    let mut geoms = vec![
        Geometry::Circle(Circle::new(p(60.0, 160.0), 35.0)),
        Geometry::Polyline(
            Polyline::rounded_rectangle(p(110.0, 120.0), p(190.0, 200.0), 15.0)
                .expect("作れる大きさ"),
        ),
        line(p(10.0, 170.0), p(280.0, 170.0)),
        line(p(40.0, 90.0), p(120.0, 90.0)),
    ];
    geoms.extend((0..8_u8).map(|i| {
        let x = 205.0 + 8.0 * f64::from(i);
        line(p(x, 110.0), p(x, 220.0))
    }));
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(add), doc);
    type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);

    let screen = |h: &Harness<'_, CadApp>, at| h.state().viewport().model_to_screen(at);
    for (at, name) in [
        (p(60.0, 125.0), "trim_preview_d_circle"),
        (p(190.0, 150.0), "trim_preview_e_rounded_rectangle"),
        (p(80.0, 90.0), "trim_preview_f_reason"),
    ] {
        let pos = screen(&h, at);
        hover(&mut h, pos);
        shot(&mut h, name);
    }
    let (from, to) = (screen(&h, p(198.0, 130.0)), screen(&h, p(270.0, 150.0)));
    hover(&mut h, from);
    h.event(egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(1);
    hover(&mut h, to);
    shot(&mut h, "trim_preview_g_trace");
}
