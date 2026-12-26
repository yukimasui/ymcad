//! 塗りの描画のテスト。`Painter` に積まれた形を見る。

use std::f64::consts::FRAC_PI_4;
use std::time::Duration;

use super::*;
use crate::render::draw_entities;
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::average_time;
use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{HatchLine, PolyVertex, Polyline, Vec2};
use cad_core::{Document, Entity, Geometry, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn square(x: f64, y: f64, size: f64) -> Polyline {
    let corners = [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)];
    Polyline::new(corners.map(|(dx, dy)| p(x + dx, y + dy)).to_vec(), true)
}

fn hatch(loops: Vec<Polyline>, fill: HatchFill) -> Hatch {
    Hatch::new(loops, fill).expect("塗りになる")
}

/// 45 度の線の模様。
fn slanted(spacing: f64) -> HatchFill {
    HatchFill::Lines(vec![HatchLine::parallel(
        Point2::ORIGIN,
        FRAC_PI_4,
        spacing,
    )])
}

fn doc_with(geoms: Vec<Geometry>) -> Document {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    doc.apply(Box::new(add)).expect("足せる");
    doc
}

/// 800 × 600 の画面。左下が原点。
fn viewport(scale: f64) -> Viewport {
    let mut vp = Viewport::default();
    vp.set_rect(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(800.0, 600.0),
    ));
    vp.look_at(p(400.0 / scale, 300.0 / scale), scale);
    vp
}

/// 1 フレームぶんを描いて、積まれた形を返す。
fn draw(doc: &Document, vp: &Viewport, resolved: &mut ResolvedInstances) -> Vec<egui::Shape> {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let painter = egui::Painter::new(ctx.clone(), layer, screen);
    let none = Selection::new();
    draw_entities(
        &painter,
        doc,
        vp,
        &none,
        resolved,
        None,
        egui::Color32::BLACK,
    );
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    output.shapes.into_iter().map(|s| s.shape).collect()
}

/// 描いた面の三角形（モデル座標）。
fn triangles(shapes: &[egui::Shape], vp: &Viewport) -> Vec<[Point2; 3]> {
    let mut out = Vec::new();
    for shape in shapes {
        if let egui::Shape::Mesh(mesh) = shape {
            let at = |i: u32| vp.screen_to_model(mesh.vertices[i as usize].pos);
            let corners = mesh.indices.chunks(3);
            out.extend(corners.map(|t| [at(t[0]), at(t[1]), at(t[2])]));
        }
    }
    out
}

fn area_of(triangles: &[[Point2; 3]]) -> f64 {
    let areas = triangles
        .iter()
        .map(|[a, b, c]| (*b - *a).cross(*c - *a).abs() / 2.0);
    areas.sum()
}

fn is_mesh(shape: &egui::Shape) -> bool {
    matches!(shape, egui::Shape::Mesh(_))
}

fn count_segments(shapes: &[egui::Shape]) -> usize {
    let is_segment = |s: &&egui::Shape| matches!(s, egui::Shape::LineSegment { .. });
    shapes.iter().filter(is_segment).count()
}

/// 塗りは、あとから足しても線の下。穴は塗らない。
#[test]
fn a_fill_lies_under_the_lines_and_leaves_its_holes_open() {
    let line = Geometry::Line(Line::new(p(0.0, 150.0), p(300.0, 150.0)));
    let fill = hatch(
        vec![square(100.0, 100.0, 200.0), square(150.0, 150.0, 50.0)],
        HatchFill::Solid,
    );
    let doc = doc_with(vec![line, Geometry::Hatch(fill)]);
    let vp = viewport(1.0);
    let shapes = draw(&doc, &vp, &mut ResolvedInstances::new());
    assert_eq!(shapes.len(), 2, "{shapes:?}");
    assert!(is_mesh(&shapes[0]), "塗りが先");
    let area = area_of(&triangles(&shapes, &vp));
    assert!((area - (40_000.0 - 2_500.0)).abs() < 10.0, "{area}");
}

/// 模様は線で描き、線に見えない細かさになったら薄い塗りにする。
#[test]
fn a_pattern_turns_into_a_tint_when_it_gets_too_fine() {
    let doc = doc_with(vec![Geometry::Hatch(hatch(
        vec![square(0.0, 0.0, 100.0)],
        slanted(5.0),
    ))]);
    let mut resolved = ResolvedInstances::new();
    let near = draw(&doc, &viewport(1.0), &mut resolved);
    assert!(!near.iter().any(is_mesh));
    // 対角線の長さ 141 を 5 ずつ。
    assert!((26..=30).contains(&count_segments(&near)), "{}", near.len());
    let far = draw(&doc, &viewport(0.4), &mut resolved);
    assert_eq!(far.len(), 1, "{far:?}");
    assert!(is_mesh(&far[0]));
    // 拡大し直すと、線に戻る。
    let again = draw(&doc, &viewport(1.0), &mut resolved);
    assert_eq!(count_segments(&again), count_segments(&near));
}

/// 部品の中の塗りは、置いた位置・向き・倍率で描く。
#[test]
fn a_fill_inside_a_component_is_drawn_where_it_is_placed() {
    let mut doc = Document::new();
    let fill = Geometry::Hatch(hatch(vec![square(0.0, 0.0, 10.0)], HatchFill::Solid));
    let contents = vec![Entity::new(fill, LayerId::ZERO)];
    let define = DefineComponent::new("COMPONENT", "柱", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義を作れる");
    let def = doc.definitions().by_name("柱").expect("ある");
    let turned = Placement::new(p(300.0, 200.0), std::f64::consts::FRAC_PI_2, 5.0, false);
    let insert = InsertInstance::new("INSERT", def, turned.expect("置ける"), LayerId::ZERO);
    doc.apply(Box::new(insert)).expect("置ける");
    let vp = viewport(1.0);
    let drawn = triangles(&draw(&doc, &vp, &mut ResolvedInstances::new()), &vp);
    assert!((area_of(&drawn) - 2_500.0).abs() < 2.0);
    let bounds = Aabb::from_points(drawn.iter().flatten().copied());
    for (got, expected) in [(bounds.min, p(250.0, 200.0)), (bounds.max, p(300.0, 250.0))] {
        assert!(got.dist(expected) < 0.1, "{got:?} {expected:?}");
    }
}

/// 図面が変わらない間は、作った形を使い回す。少しの拡大でも作り直さない。
#[test]
fn shapes_are_kept_until_the_drawing_or_the_zoom_changes() {
    let mut doc = doc_with(vec![Geometry::Hatch(hatch(
        vec![square(0.0, 0.0, 100.0)],
        HatchFill::Solid,
    ))]);
    let mut resolved = ResolvedInstances::new();
    let mut made_after = |doc: &Document, scale: f64| {
        draw(doc, &viewport(scale), &mut resolved);
        let shapes = resolved.take_hatch_shapes();
        let made = shapes.made;
        resolved.put_hatch_shapes(shapes);
        made
    };
    assert_eq!(made_after(&doc, 1.1), 1);
    assert_eq!(made_after(&doc, 1.1), 1);
    assert_eq!(made_after(&doc, 1.9), 1);
    assert_eq!(made_after(&doc, 4.1), 2);
    let line = Entity::new(
        Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
        LayerId::ZERO,
    );
    doc.apply(Box::new(AddEntities::one("LINE", line)))
        .expect("足せる");
    assert_eq!(made_after(&doc, 4.1), 3);
}

/// うんと拡大しても、egui に渡すのは画面の近くの座標だけ。
#[test]
fn zooming_far_in_hands_over_only_what_is_near_the_screen() {
    let circle = Polyline::with_bulges(
        [0.0, 100.0]
            .map(|x| PolyVertex::new(p(x, 0.0), 1.0))
            .to_vec(),
        true,
    );
    let doc = doc_with(vec![Geometry::Hatch(hatch(vec![circle], HatchFill::Solid))]);
    let mut vp = viewport(1.0);
    vp.look_at(p(50.0, 0.0), 100_000.0);
    let shapes = draw(&doc, &vp, &mut ResolvedInstances::new());
    let mut seen = 0;
    for shape in &shapes {
        let egui::Shape::Mesh(mesh) = shape else {
            panic!("面のはず: {shape:?}");
        };
        for v in &mesh.vertices {
            assert!((-10.0..=810.0).contains(&v.pos.x), "{:?}", v.pos);
            assert!((-10.0..=610.0).contains(&v.pos.y), "{:?}", v.pos);
            seen += 1;
        }
    }
    assert!(seen > 0, "画面いっぱいが塗りの中");
}

/// 簡単にした輪は、もとの点から決めた長さより離れない。
#[test]
fn a_simplified_ring_stays_close_to_the_original() {
    let wavy: Vec<Point2> = (0..1_000)
        .map(|i| {
            let turn = f64::from(i) * std::f64::consts::TAU / 1_000.0;
            Point2::ORIGIN + Vec2::polar(turn, 100.0 + 3.0 * (turn * 40.0).sin())
        })
        .collect();
    for tolerance in [0.01, 0.5, 2.0] {
        let kept = simplified(&wavy, tolerance);
        assert!(kept.len() < wavy.len() && kept.len() >= 3, "{}", kept.len());
        let ring = Polyline::new(kept, true);
        let far = wavy.iter().map(|q| ring.dist_to(*q)).fold(0.0, f64::max);
        assert!(far <= tolerance * 1.001, "{far} {tolerance}");
    }
}

/// 頂点 1,000 の塗りが 1,000 個あっても、2 フレーム目からは滑らかに動く。
#[test]
fn many_large_fills_are_quick_to_redraw() {
    let ring = |cx: f64, cy: f64| {
        let points = (0..1_000).map(|i| {
            let turn = f64::from(i) * std::f64::consts::TAU / 1_000.0;
            p(cx, cy) + Vec2::polar(turn, 8.0 + (turn * 50.0).sin())
        });
        Polyline::new(points.collect(), true)
    };
    let mut fills = Vec::new();
    for i in 0..1_000 {
        let (x, y) = (
            f64::from(i % 40) * 20.0 + 10.0,
            f64::from(i / 40) * 20.0 + 10.0,
        );
        let fill = if i % 2 == 0 {
            HatchFill::Solid
        } else {
            slanted(4.0)
        };
        fills.push(Geometry::Hatch(hatch(vec![ring(x, y)], fill)));
    }
    let doc = doc_with(fills);
    let vp = viewport(1.0);
    let mut resolved = ResolvedInstances::new();
    let first = average_time(1, || drop(draw(&doc, &vp, &mut resolved)));
    let later = average_time(5, || drop(draw(&doc, &vp, &mut resolved)));
    println!("1 回目 {first:?}、2 回目から {later:?}");
    // 目標は 16ms（最適化したビルド）。最適化しないビルドは、その何倍も遅い。
    let limit = if cfg!(debug_assertions) { 160 } else { 16 };
    assert!(later < Duration::from_millis(limit), "{later:?}");
}
