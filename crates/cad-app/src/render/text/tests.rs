use super::*;
use crate::render::{draw_entities, draw_geometry};
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::average_time;
use cad_core::command::AddEntities;
use cad_core::geom::Point2;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{Document, Entity, Geometry, LayerId};

/// 1200 × 800 の画面。中央がモデルの原点で、モデルの長さ 1 が `scale` px。
fn viewport(scale: f64) -> Viewport {
    let mut vp = Viewport::default();
    vp.set_rect(egui::Rect::from_center_size(
        egui::pos2(600.0, 400.0),
        egui::vec2(1200.0, 800.0),
    ));
    let center = vp.rect().center();
    vp.zoom_about(center, scale / vp.scale());
    vp
}

/// `draw` が積んだ図形。
fn shapes(vp: &Viewport, draw: impl FnOnce(&egui::Painter)) -> Vec<egui::Shape> {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
    draw(&egui::Painter::new(ctx.clone(), layer, vp.rect()));
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    output.shapes.into_iter().map(|s| s.shape).collect()
}

/// 線の点列。
fn lines(shapes: Vec<egui::Shape>) -> Vec<Vec<egui::Pos2>> {
    let points = |shape| match shape {
        egui::Shape::Path(path) => path.points,
        egui::Shape::LineSegment { points, .. } => points.to_vec(),
        other => panic!("線でない: {other:?}"),
    };
    shapes.into_iter().map(points).collect()
}

fn drawn(vp: &Viewport, text: &Text, linetype: LineType) -> Vec<Vec<egui::Pos2>> {
    let stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
    let geom = Geometry::Text(text.clone());
    let doc = Document::new();
    lines(shapes(vp, |painter| {
        draw_geometry(painter, vp, &doc, &geom, stroke, linetype);
    }))
}

fn note() -> Text {
    Text {
        rotation: 0.5,
        align: TextAlign::new(HAlign::Center, VAlign::Middle),
        ..Text::new(Point2::new(3.0, -2.0), 4.0, "図面 A\n二行目")
    }
}

/// 字の線が、レイヤが破線でも実線で、図面の座標どおりの場所に描かれる。
#[test]
fn letters_are_solid_and_in_place() {
    let vp = viewport(20.0);
    let expected: Vec<Vec<egui::Pos2>> = note()
        .strokes()
        .iter()
        .map(|s| s.iter().map(|p| vp.model_to_screen(*p)).collect())
        .collect();
    for linetype in [LineType::Continuous, LineType::Dashed] {
        assert_eq!(drawn(&vp, &note(), linetype), expected);
    }
}

/// 読めない大きさなら、行ごとに 1 本の線になる。境目より大きければ字になる。
#[test]
fn unreadable_text_becomes_one_line_per_row() {
    let small = drawn(&viewport(0.7), &note(), LineType::Continuous);
    assert_eq!(small.len(), 2);
    let vp = viewport(0.7);
    let on_screen = |p: egui::Pos2| note().dist_to(vp.screen_to_model(p));
    // 線は枠の中を通る。
    assert!(small.iter().flatten().all(|p| on_screen(*p) < 1.001));
    assert!(drawn(&viewport(0.8), &note(), LineType::Continuous).len() > 2);
}

/// 画面の外の文字は、大きくても小さくても描かない。
#[test]
fn text_outside_the_view_is_not_drawn() {
    let mut far = note();
    far.position = Point2::new(100_000.0, 0.0);
    for scale in [0.5, 20.0] {
        assert!(drawn(&viewport(scale), &far, LineType::Continuous).is_empty());
    }
}

/// 文字 1 万個の図面を動かす速さ（Issue #10 の受け入れ基準）。
///
/// 高さ 3 の、漢字と英数字の混ざった 8 文字の注記を並べる。
#[test]
fn ten_thousand_texts_draw_quickly() {
    let entities = (0..10_000_u32).map(|i| {
        let (column, row) = (f64::from(i % 100), f64::from(i / 100));
        let at = Point2::new((column - 50.0) * 30.0, (row - 50.0) * 6.0);
        let text = Text::new(at, 3.0, format!("部品番号{i:04}"));
        Entity::new(Geometry::Text(text), LayerId::ZERO)
    });
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .expect("追加できる");
    let mut resolved = ResolvedInstances::new();
    let selection = Selection::new();
    // 全体が入る（1 本の線になる）・字がやっと読める・ふつうに読める・大きく見る。
    for scale in [0.4, 1.0, 2.0, 4.0, 20.0] {
        let vp = viewport(scale);
        let ctx = egui::Context::default();
        let mut found = Vec::new();
        let assemble = average_time(5, || {
            found = shapes(&vp, |painter| {
                draw_entities(
                    painter,
                    &doc,
                    &vp,
                    &selection,
                    &mut resolved,
                    None,
                    egui::Color32::BLACK,
                );
            });
        });
        let points: usize = lines(found.clone()).iter().map(Vec::len).sum();
        ctx.begin_pass(egui::RawInput::default());
        ctx.end_pass().textures_delta.clear();
        let clipped = |shape| egui::epaint::ClippedShape {
            clip_rect: vp.rect(),
            shape,
        };
        let clipped: Vec<_> = found.iter().cloned().map(clipped).collect();
        let triangles = average_time(5, || {
            let _ = ctx.tessellate(clipped.clone(), 1.0);
        });
        println!(
            "10,000 texts at {scale}: assemble {assemble:?}, tessellate {triangles:?} ({} lines, {points} points)",
            found.len()
        );
    }
}
