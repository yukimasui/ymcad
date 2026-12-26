//! 寸法（Issue #9 段階 1、ADR-0068）の見た目。

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use cad_core::command::AddEntities;
use cad_core::dimension::{ArrowShape, TextPlace};
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::{AciColor, ColorSpec, DimShape, DimStyle, Dimension, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::{harness, hover, shot, CadApp, CANVAS_CENTER, STEPS};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn style() -> DimStyle {
    DimStyle {
        scale: 4.0,
        ..DimStyle::default()
    }
}

fn dim(shape: DimShape) -> Dimension {
    Dimension::new(shape, style())
}

fn linear(a: Point2, b: Point2, angle: Option<f64>, line_at: Point2) -> Dimension {
    dim(DimShape::Linear {
        a,
        b,
        angle,
        line_at,
    })
}

/// 測る図形は、寸法と見分けられるように色を付ける。
fn part(geom: Geometry) -> Entity {
    Entity {
        color: ColorSpec::Aci(AciColor(3)),
        ..Entity::new(geom, LayerId::ZERO)
    }
}

fn line(a: Point2, b: Point2) -> Geometry {
    Geometry::Line(Line::new(a, b))
}

fn entity(d: Dimension) -> Entity {
    Entity::new(Geometry::Dimension(Box::new(d)), LayerId::ZERO)
}

fn add(h: &mut Harness<'_, CadApp>, entities: Vec<Entity>) {
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(Box::new(AddEntities::many("TEST", entities)), doc);
    h.run_steps(STEPS);
}

/// 部品図。並んだ寸法・狭い寸法・縦・斜め・半径・直径・角度。
fn plate() -> Vec<Entity> {
    let outline = Polyline::new(
        vec![
            p(60.0, 60.0),
            p(260.0, 60.0),
            p(260.0, 130.0),
            p(200.0, 180.0),
            p(60.0, 180.0),
        ],
        true,
    );
    let hole = Circle::new(p(110.0, 120.0), 26.0);
    let small = Circle::new(p(200.0, 110.0), 7.0);
    let mut out = vec![
        part(Geometry::Polyline(outline)),
        part(Geometry::Circle(hole)),
        part(Geometry::Circle(small)),
    ];
    let bottom = |a: f64, b: f64, y: f64| linear(p(a, 60.0), p(b, 60.0), Some(0.0), p(a, y));
    let mut inside = dim(DimShape::Diameter {
        center: hole.center,
        on: hole.center + (p(1.0, 1.0) - Point2::ORIGIN) * (26.0 * 0.5f64.sqrt()),
    });
    inside.style.scale = 2.5;
    let mut four = dim(DimShape::Diameter {
        center: small.center,
        on: p(193.0, 110.0),
    });
    four.text = Some("4-<>".to_owned());
    out.extend(
        [
            bottom(60.0, 110.0, 40.0),
            bottom(110.0, 200.0, 40.0),
            bottom(200.0, 208.0, 40.0),
            bottom(60.0, 260.0, 18.0),
            linear(p(60.0, 60.0), p(60.0, 180.0), None, p(36.0, 60.0)),
            linear(p(260.0, 60.0), p(260.0, 130.0), None, p(290.0, 60.0)),
            linear(p(260.0, 130.0), p(200.0, 180.0), None, p(275.0, 148.0)),
            linear(p(60.0, 180.0), p(200.0, 180.0), None, p(60.0, 200.0)),
            inside,
            four.with_text_at(p(185.0, 88.0)),
            dim(DimShape::Radius {
                center: hole.center,
                on: p(84.0, 120.0),
            })
            .with_text_at(p(72.0, 150.0)),
            dim(DimShape::Angular {
                vertex: p(260.0, 130.0),
                a: p(260.0, 60.0),
                b: p(200.0, 180.0),
                arc_at: p(232.0, 120.0),
            }),
        ]
        .map(entity),
    );
    out
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dimension_plate() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    add(&mut h, plate());
    shot(&mut h, "dimension_a_plate");
    // 180 度まわした図。文字は、下か右から読めるまま。
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let turned = plate().into_iter().map(|e| e.rotated(p(170.0, 110.0), PI));
    add(&mut h, turned.collect());
    shot(&mut h, "dimension_b_turned");
}

/// 向きを 30 度ずつ変えた寸法、幅を狭めていった寸法、矢印の形、角度の大きさ、小さい円の半径。
fn variations() -> Vec<Entity> {
    let mut out = Vec::new();
    let small = |mut d: Dimension| {
        d.style.scale = 2.5;
        d
    };
    for i in 0..12 {
        let turn = f64::from(i) * PI / 6.0;
        let d = linear(p(22.0, 0.0), p(58.0, 0.0), None, p(22.0, 0.0));
        let center = p(70.0, 200.0);
        let moved = small(d).rotated(Point2::ORIGIN, turn);
        out.push(entity(moved.translated(center - Point2::ORIGIN)));
    }
    for (i, width) in [40.0, 24.0, 16.0, 10.0, 5.0, 1.0].into_iter().enumerate() {
        let y = 240.0 - 22.0 * f64::from(u32::try_from(i).expect("6 つ"));
        let (a, b) = (p(160.0, y - 8.0), p(160.0 + width, y - 8.0));
        out.push(entity(small(linear(a, b, None, p(160.0, y)))));
        out.push(part(line(a, b)));
    }
    for (i, arrow) in ArrowShape::ALL.into_iter().enumerate() {
        let y = 240.0 - 22.0 * f64::from(u32::try_from(i).expect("5 つ"));
        let mut d = small(linear(
            p(250.0, y - 8.0),
            p(300.0, y - 8.0),
            None,
            p(250.0, y),
        ));
        d.style.arrow = arrow;
        out.push(entity(d));
    }
    for (i, angle) in [5.0_f64, 20.0, 45.0, 120.0, 200.0, 300.0]
        .into_iter()
        .enumerate()
    {
        let x = 35.0 + 62.0 * f64::from(u32::try_from(i).expect("6 つ"));
        let vertex = p(x, 60.0);
        let at =
            |degrees: f64, r: f64| vertex + cad_core::geom::Vec2::polar(degrees.to_radians(), r);
        let shape = DimShape::Angular {
            vertex,
            a: at(0.0, 14.0),
            b: at(angle, 14.0),
            arc_at: at(0.5 * angle, 22.0),
        };
        out.push(entity(small(dim(shape))));
        out.push(part(line(vertex, at(0.0, 14.0))));
        out.push(part(line(vertex, at(angle, 14.0))));
    }
    for (i, turn) in [0.4, FRAC_PI_4, FRAC_PI_2, 2.4, 3.6, 5.2]
        .into_iter()
        .enumerate()
    {
        let x = 330.0 + 40.0 * f64::from(u32::try_from(i % 2).expect("2 つ"));
        let y = 230.0 - 45.0 * f64::from(u32::try_from(i / 2).expect("3 つ"));
        let center = p(x, y);
        let on = center + cad_core::geom::Vec2::polar(turn, 6.0);
        out.push(part(Geometry::Circle(Circle::new(center, 6.0))));
        out.push(entity(small(dim(DimShape::Radius { center, on }))));
    }
    out
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dimension_variations() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    add(&mut h, variations());
    shot(&mut h, "dimension_c_variations");
}

/// 文字を線の間に置いた寸法（ADR-0090）。線に沿わせたものと、水平にしたもの。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dimension_text_between() {
    for (place, name) in [(TextPlace::Between, "between"), (TextPlace::Level, "level")] {
        for (entities, what) in [(plate(), "plate"), (variations(), "variations")] {
            let placed = |mut e: Entity| {
                if let Geometry::Dimension(d) = &mut e.geom {
                    d.style.text_place = place;
                }
                e
            };
            let mut h = harness();
            hover(&mut h, CANVAS_CENTER);
            add(&mut h, entities.into_iter().map(placed).collect());
            shot(&mut h, &format!("dimension_f_{name}_{what}"));
        }
    }
    // DIM の途中で、`L` で切り替えたところ。ヒントの窓と、位置を決める前の見本。
    let mut h = harness();
    add(&mut h, vec![part(line(p(60.0, 60.0), p(200.0, 60.0)))]);
    for text in ["D", "L"] {
        super::type_text(&mut h, text);
        super::press(&mut h, egui::Key::Enter);
    }
    let screen = |h: &Harness<'_, CadApp>, x, y| h.state().viewport().model_to_screen(p(x, y));
    let on = screen(&h, 120.0, 60.0);
    super::click(&mut h, on);
    let place = screen(&h, 130.0, 90.0);
    hover(&mut h, place);
    shot(&mut h, "dimension_g_command");
}

/// 選んだ寸法の、つまみとパネル。1 つと、複数。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dimension_panel() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let mut noted = linear(p(40.0, 60.0), p(200.0, 60.0), None, p(40.0, 90.0));
    noted.text = Some("4-<>".to_owned());
    let noted = noted.with_text_at(p(80.0, 90.0));
    let vertical = linear(p(200.0, 60.0), p(200.0, 200.0), None, p(230.0, 60.0));
    add(&mut h, vec![entity(noted), entity(vertical)]);
    let ids: Vec<_> = h.state_mut().parts_mut().0.entities().ids().collect();
    super::type_text(&mut h, "PR");
    super::press(&mut h, egui::Key::Enter);
    h.state_mut().parts_mut().1.selection.insert(ids[0]);
    h.run_steps(STEPS);
    shot(&mut h, "dimension_d_panel_one");
    h.state_mut().parts_mut().1.selection.insert(ids[1]);
    h.run_steps(STEPS);
    shot(&mut h, "dimension_e_panel_several");
}
