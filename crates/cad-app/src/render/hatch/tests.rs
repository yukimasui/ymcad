//! 塗りの描画のテスト。`Painter` に積まれた形を見る。

use std::f64::consts::FRAC_PI_4;
use std::time::Duration;

use super::*;
use crate::render::draw_entities_directly;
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
    draw_entities_directly(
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

/// 対角線の向きに点が並ぶ模様。間隔も `spacing`。
fn dotted(spacing: f64) -> HatchFill {
    let mut dots = HatchLine::parallel(Point2::ORIGIN, FRAC_PI_4, spacing);
    dots.dashes = vec![0.0, -spacing];
    HatchFill::Lines(vec![dots])
}

fn count_dots(shapes: &[egui::Shape]) -> usize {
    let is_dot = |s: &&egui::Shape| matches!(s, egui::Shape::Circle(_));
    shapes.iter().filter(is_dot).count()
}

/// 線にできるほど大きく見えていても、画面の中だけで多すぎる模様は、消さずに薄い塗りにする。
#[test]
fn a_pattern_with_too_many_lines_on_screen_becomes_a_tint() {
    // 1 本 2 点の破線にして、1 つの繰り返し（3.2px）に、点を 8 つ入れる。
    let mut dots = HatchLine::parallel(Point2::ORIGIN, FRAC_PI_4, 3.2);
    dots.dashes = [0.0, -0.4].repeat(8);
    let fill = HatchFill::Lines(vec![dots]);
    let doc = doc_with(vec![Geometry::Hatch(hatch(
        vec![square(0.0, 0.0, 5_000.0)],
        fill,
    ))]);
    let mut resolved = ResolvedInstances::new();
    let far = draw(&doc, &viewport(1.0), &mut resolved);
    assert_eq!(far.len(), 1, "{far:?}");
    assert!(is_mesh(&far[0]));
    let area = area_of(&triangles(&far, &viewport(1.0)));
    assert!(area >= 800.0 * 600.0, "{area}");
    // 拡大の段階が変わらないうちでも、線にできる大きさになれば点に戻る。少しの拡大では、試し直さない。
    let mut dots_at = |scale: f64| {
        let dots = count_dots(&draw(&doc, &viewport(scale), &mut resolved));
        let shapes = resolved.take_hatch_shapes();
        let made = shapes.made;
        resolved.put_hatch_shapes(shapes);
        (dots, made)
    };
    assert_eq!(dots_at(1.05), (0, 2), "拡大の段階が 1 つ上がる");
    assert_eq!(dots_at(1.2), (0, 2));
    let (dots, made) = dots_at(1.9);
    assert!(dots > 1_000 && made == 3, "{dots} {made}");
}

/// 全体では多すぎる模様も、見えている所の近くだけを作って覚え、少し動かしただけでは作り直さない。
#[test]
fn a_huge_pattern_is_built_around_the_view_and_kept() {
    let doc = doc_with(vec![Geometry::Hatch(hatch(
        vec![square(0.0, 0.0, 10_000.0)],
        dotted(10.0),
    ))]);
    let mut resolved = ResolvedInstances::new();
    let mut made_at = |x: f64, y: f64| {
        let mut vp = viewport(1.0);
        vp.look_at(p(x, y), 1.0);
        let dots = count_dots(&draw(&doc, &vp, &mut resolved));
        assert!((4_700..=5_000).contains(&dots), "{dots}");
        let shapes = resolved.take_hatch_shapes();
        let made = shapes.made;
        resolved.put_hatch_shapes(shapes);
        made
    };
    assert_eq!(made_at(5_000.0, 5_000.0), 1);
    assert_eq!(made_at(5_300.0, 4_700.0), 1);
    assert_eq!(made_at(5_500.0, 5_000.0), 2, "作った範囲をはみ出した");
}

/// 模様がいくつあっても、覚える線の数には上限がある。
#[test]
fn the_lines_kept_in_memory_are_limited() {
    let huge = || hatch(vec![square(0.0, 0.0, 1_000.0)], dotted(3.1));
    let doc = doc_with((0..25).map(|_| Geometry::Hatch(huge())).collect());
    let mut resolved = ResolvedInstances::new();
    let shapes = draw(&doc, &viewport(1.0), &mut resolved);
    let kept = resolved.take_hatch_shapes();
    assert!(kept.lines <= MAX_KEPT_LINES && kept.lines > MAX_KEPT_LINES / 2);
    let sum: usize = kept.built.values().map(|k| k.built.line_count()).sum();
    assert_eq!(kept.lines, sum);
    assert_eq!(kept.built.len(), 25);
    assert!(shapes.iter().any(is_mesh), "入りきらない分は薄い塗り");
}

/// 割れないほど複雑な輪は、輪だけを描く。
#[test]
fn a_ring_too_tangled_to_fill_is_outlined() {
    // となりの頂点が、いつも反対側にある星形。どの辺も、ほかの辺のほとんどと交わる。
    let star = (0..4_001).map(|i| {
        let turn = f64::from(i) * std::f64::consts::TAU * 2_000.0 / 4_001.0;
        p(400.0, 300.0) + Vec2::polar(turn, 200.0)
    });
    let star = Hatch {
        loops: vec![Polyline::new(star.collect(), true)],
        fill: HatchFill::Solid,
    };
    let doc = doc_with(vec![Geometry::Hatch(star)]);
    let shapes = draw(&doc, &viewport(1.0), &mut ResolvedInstances::new());
    assert!(!shapes.is_empty() && !shapes.iter().any(is_mesh));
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

/// 仮の塗りは、同じものを描いている間は作り直さない。広すぎて見える所だけを作った模様も、少しずらす間は同じ。
#[test]
fn a_loose_fill_is_built_once_while_it_stays_the_same() {
    let doc = Document::new();
    let mut resolved = ResolvedInstances::new();
    let mut frame = |hatch: &Hatch, vp: &Viewport| {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = ctx.layer_painter(egui::LayerId::background());
        let shown = [Geometry::Hatch(hatch.clone())];
        crate::render::draw_preview(&painter, vp, &doc, &shown, &mut resolved);
        ctx.end_pass().textures_delta.clear();
        let shapes = resolved.take_hatch_shapes();
        let made = shapes.made;
        resolved.put_hatch_shapes(shapes);
        made
    };
    // 100 m 四方に、間隔 10 の線と点。
    let dots = HatchPattern::Dots.fill(0.0, 10.0);
    let dots = hatch(vec![square(0.0, 0.0, 100_000.0)], dots);
    assert_eq!(dots.pattern_lines(), None, "前提: 全体は作れない");
    let mut vp = viewport(2.0);
    for _ in 0..5 {
        assert_eq!(frame(&dots, &vp), 1);
        vp.pan_px(egui::vec2(-3.0, 2.0));
    }
    let wider = hatch(vec![square(0.0, 0.0, 100_000.0)], slanted(50.0));
    assert_eq!(frame(&wider, &vp), 2, "模様が変われば作り直す");
    let small = hatch(vec![square(0.0, 0.0, 100.0)], slanted(50.0));
    assert_eq!(frame(&small, &vp), 3, "輪が変われば作り直す");
    assert_eq!(frame(&small, &vp), 3);
}
