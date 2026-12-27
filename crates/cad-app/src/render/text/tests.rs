use super::*;
use crate::render::{draw_entities_directly, draw_geometry};
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::average_time;
use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::layer::LineType;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{DimShape, DimStyle, Dimension, Document, Entity, Geometry, LayerId};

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
    let width = 1.0;
    lines(drawn_shapes(vp, text, linetype, width))
}

fn drawn_shapes(vp: &Viewport, text: &Text, linetype: LineType, width: f32) -> Vec<egui::Shape> {
    let stroke = egui::Stroke::new(width, egui::Color32::WHITE);
    let geom = Geometry::Text(text.clone());
    let doc = Document::new();
    shapes(vp, |painter| {
        draw_geometry(painter, vp, &doc, &geom, stroke, linetype);
    })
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
    // 高さ 4 なので、画面では 3.8 px。
    let vp = viewport(0.95);
    let small = drawn(&vp, &note(), LineType::Continuous);
    assert_eq!(small.len(), 2);
    let on_screen = |p: egui::Pos2| note().dist_to(vp.screen_to_model(p));
    // 線は枠の中を通る。
    assert!(small.iter().flatten().all(|p| on_screen(*p) < 1.001));
    assert!(!mesh_points(&viewport(1.05), 1.0).is_empty());
}

/// 1 つの図形にまとめて描いた [`note`] の、色の付いた頂点。まとめていなければ空。
fn mesh_points(vp: &Viewport, width: f32) -> Vec<egui::Pos2> {
    let shapes = drawn_shapes(vp, &note(), LineType::Dashed, width);
    let [egui::Shape::Mesh(mesh)] = &shapes[..] else {
        return Vec::new();
    };
    assert!(mesh.is_valid());
    let colored = mesh.vertices.iter();
    let colored = colored.filter(|v| v.color != egui::Color32::TRANSPARENT);
    colored.map(|v| v.pos).collect()
}

/// 小さい字は 1 つの図形にまとめる。線は字の線の上を通り、画面の端では切れる。太い線（乗せたときの帯）と
/// 大きい字は、1 本ずつの折れ線で描く。
#[test]
fn small_letters_are_drawn_as_one_shape_in_place() {
    let vp = viewport(2.0);
    let on_screen = mesh_points(&vp, 1.0);
    let strokes = note().strokes();
    assert!(on_screen.len() >= 2 * strokes.len());
    let segments: Vec<Line> = strokes
        .iter()
        .flat_map(|s| s.windows(2).map(|w| Line::new(w[0], w[1])))
        .collect();
    for at in &on_screen {
        let at = vp.screen_to_model(*at);
        let off = segments.iter().map(|s| s.dist_to(at));
        // 画素の 1/100。
        assert!(off.fold(f64::INFINITY, f64::min) < 0.005, "{at:?}");
    }

    let mut edge = viewport(2.0);
    edge.pan_px(egui::vec2(595.0, 0.0));
    let cut = mesh_points(&edge, 1.0);
    assert!(!cut.is_empty() && cut.len() < on_screen.len());
    let right = edge.rect().right() + 2.0;
    assert!(cut.iter().all(|p| p.x < right));

    assert!(mesh_points(&vp, 7.0).is_empty());
    assert!(mesh_points(&viewport(3.5), 1.0).is_empty());
}

/// 小さい字の線の帯は、どの角でも細らず、伸びもしない（「4」の尖った角が細ると、斜めの線が消えて見える）。
#[test]
fn small_letters_keep_their_width_at_corners() {
    let text = Text::new(Point2::ORIGIN, 3.0, "4A1図");
    let width = 1.0;
    let shapes = drawn_shapes(&viewport(2.0), &text, LineType::Continuous, width);
    let [egui::Shape::Mesh(mesh)] = shapes.as_slice() else {
        panic!("1 つの図形でない: {shapes:?}");
    };
    for cut in mesh.vertices.chunks(3) {
        for edge in [&cut[0], &cut[2]] {
            let half = (edge.pos - cut[1].pos).length();
            assert!((0.99..1.7).contains(&half), "{half}");
        }
    }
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

/// 高さ 3 の、漢字と数字の混ざった 8 文字の注記を 1 万個並べた図面。
fn ten_thousand_notes() -> Document {
    let entities = (0..10_000_u32).map(|i| {
        let (column, row) = (f64::from(i % 100), f64::from(i / 100));
        let at = Point2::new((column - 50.0) * 30.0, (row - 50.0) * 6.0);
        let text = Text::new(at, 3.0, format!("部品番号{i:04}"));
        Entity::new(Geometry::Text(text), LayerId::ZERO)
    });
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .expect("追加できる");
    doc
}

/// 幅 24、文字の高さ 2.5 の寸法を 1 万個並べた図面。4 個に 1 個は、直径・角度・文字の入らない狭いもの。
fn ten_thousand_dimensions() -> Document {
    let entities = (0..10_000_u32).map(|i| {
        let (column, row) = (f64::from(i % 100), f64::from(i / 100));
        let a = Point2::new((column - 50.0) * 30.0, (row - 50.0) * 12.0);
        let at = |x: f64, y: f64| Point2::new(a.x + x, a.y + y);
        let linear = |width: f64| DimShape::Linear {
            a,
            b: at(width, 0.0),
            angle: Some(0.0),
            line_at: at(0.0, 5.0),
        };
        let shape = match i % 16 {
            0 => DimShape::Diameter {
                center: a,
                on: at(4.0, 2.0),
            },
            4 => DimShape::Angular {
                vertex: a,
                a: at(6.0, 0.0),
                b: at(4.0, 4.0),
                arc_at: at(6.0, 2.0),
            },
            8 | 12 => linear(2.0),
            _ => linear(24.0),
        };
        let dim = Dimension::new(shape, DimStyle::default());
        Entity::new(Geometry::Dimension(Box::new(dim)), LayerId::ZERO)
    });
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .expect("追加できる");
    doc
}

/// 図面を 1 フレーム描くのに積む図形。
fn frame(vp: &Viewport, doc: &Document, resolved: &mut ResolvedInstances) -> Vec<egui::Shape> {
    let selection = Selection::new();
    let background = egui::Color32::BLACK;
    shapes(vp, |painter| {
        draw_entities_directly(painter, doc, vp, &selection, resolved, None, background);
    })
}

/// 画面の外の文字と寸法は、範囲を覚えておくので、いくつあってもほとんど手間が掛からない。
#[test]
fn texts_outside_the_view_cost_little() {
    for (name, doc) in [
        ("texts", ten_thousand_notes()),
        ("dimensions", ten_thousand_dimensions()),
    ] {
        let mut resolved = ResolvedInstances::new();
        let vp = viewport(20.0);
        assert!(!frame(&vp, &doc, &mut resolved).is_empty());
        let average = average_time(10, || {
            frame(&vp, &doc, &mut resolved);
        });
        println!("10,000 {name}, a few in view: {average:?}");
        assert!(average.as_millis() < 60, "{name}: 1 回 {average:?}");
    }
}

/// 文字 1 万個の図面を動かす速さ（Issue #10 の受け入れ基準）を測る。release で流すこと。
#[test]
#[ignore = "速さを測るためのもの"]
fn measure_ten_thousand_texts() {
    measure("texts", 3.0, &ten_thousand_notes());
}

/// 寸法 1 万個の図面を動かす速さ（Issue #9 の受け入れ基準）を測る。release で流すこと。
#[test]
#[ignore = "速さを測るためのもの"]
fn measure_ten_thousand_dimensions() {
    measure("dimensions", 2.5, &ten_thousand_dimensions());
}

/// `height` は文字の高さ。
fn measure(name: &str, height: f64, doc: &Document) {
    let mut resolved = ResolvedInstances::new();
    // 全体が入る（行ごとの線になる）・字に変わる境目・小さい・ふつうに読める・大きく見る。
    for scale in [0.4, 1.34, 1.7, 2.0, 3.0, 4.0, 20.0] {
        let vp = viewport(scale);
        let mut found = Vec::new();
        let assemble = average_time(20, || found = frame(&vp, doc, &mut resolved));
        let clipped: Vec<_> = found
            .iter()
            .map(|shape| egui::epaint::ClippedShape {
                clip_rect: vp.rect(),
                shape: shape.clone(),
            })
            .collect();
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        ctx.end_pass().textures_delta.clear();
        let tessellate = average_time(20, || {
            let _ = ctx.tessellate(clipped.clone(), 1.0);
        });
        println!(
            "10,000 {name}, {:.1} px high: assemble {assemble:?}, tessellate {tessellate:?} ({} shapes)",
            height * scale,
            found.len()
        );
    }
}
