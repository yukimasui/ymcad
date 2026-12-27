use eframe::egui_wgpu::{wgpu, RendererOptions};
use egui::epaint::ClippedShape;
use egui::{pos2, Color32, Mesh, Rect, Shape, Stroke};
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};

use super::{every, raise, Amount, TriangleLimit, LARGE, MOST_BUFFER, RUN};

/// 離れた三角形を `count` 個。
fn mesh(count: usize) -> Mesh {
    let mut mesh = Mesh::default();
    for i in 0..count {
        let x = f32::from(u16::try_from(i % 60_000).expect("収まる"));
        let first = u32::try_from(mesh.vertices.len()).expect("収まる");
        for at in [pos2(x, 0.0), pos2(x + 1.0, 0.0), pos2(x, 1.0)] {
            mesh.colored_vertex(at, Color32::WHITE);
        }
        mesh.add_triangle(first, first + 1, first + 2);
    }
    mesh
}

fn clipped(shape: Shape) -> ClippedShape {
    ClippedShape {
        clip_rect: Rect::EVERYTHING,
        shape,
    }
}

fn limit(vertices: usize, indices: usize) -> TriangleLimit {
    TriangleLimit {
        most: Amount::new(vertices, indices),
        is_thinning: false,
        has_begun: false,
    }
}

fn total(shapes: &[ClippedShape]) -> Amount {
    shapes.iter().map(|s| Amount::of(&s.shape)).sum()
}

/// 上限ちょうどまでは、何も変えない。1 つでも超えたら、小さいものは残して、大きいものだけを間引く。
#[test]
fn only_large_meshes_are_thinned_and_only_when_needed() {
    let small = mesh(100);
    let large = mesh(100_000);
    assert!(small.vertices.len() < LARGE);
    let made = || {
        let line = Shape::line_segment(
            [pos2(0.0, 0.0), pos2(9.0, 9.0)],
            Stroke::new(1.0, Color32::RED),
        );
        [
            Shape::mesh(small.clone()),
            Shape::mesh(large.clone()),
            line,
            Shape::mesh(large.clone()),
        ]
        .map(clipped)
    };
    let before = total(&made());
    for (most, is_over) in [
        (before, false),
        (Amount::new(before.vertices - 1, before.indices), true),
        (Amount::new(before.vertices, before.indices - 1), true),
        (Amount::new(before.vertices / 7, before.indices), true),
        (Amount::new(before.vertices, before.indices / 30), true),
    ] {
        let mut shapes = made();
        let mut limit = limit(most.vertices, most.indices);
        limit.thin(&mut shapes);
        assert_eq!(limit.is_thinning(), is_over, "{most:?}");
        assert!(total(&shapes).fits(most), "{most:?}: {:?}", total(&shapes));
        let Shape::Mesh(first) = &shapes[0].shape else {
            panic!("並びが変わった");
        };
        assert_eq!(**first, small);
        for i in [1, 3] {
            let Shape::Mesh(left) = &shapes[i].shape else {
                panic!("並びが変わった");
            };
            assert_eq!(**left == large, !is_over);
            // 減らしすぎない。
            assert!(left.indices.len() > large.indices.len() / 80, "{most:?}");
        }
    }
}

/// 大きなかたまりを全部捨てても入らなくても、終わる。
#[test]
fn it_ends_even_if_nothing_fits() {
    let mut shapes = [mesh(100), mesh(50_000)].map(|m| clipped(Shape::mesh(m)));
    limit(10, 10).thin(&mut shapes);
    assert_eq!(total(&shapes), Amount::new(300 + RUN, 300 + RUN));
}

/// 残した三角形は、元と同じ所・同じ色・同じ順。頂点を分け合う所も、切れ目を除いて分け合ったまま。
#[test]
fn what_is_left_is_unchanged() {
    let mut strip = Mesh::default();
    for i in 0..2_000_u16 {
        strip.colored_vertex(
            pos2(f32::from(i), 0.0),
            Color32::from_gray(i.to_le_bytes()[0]),
        );
    }
    for i in 0..1_998 {
        strip.add_triangle(i, i + 1, i + 2);
    }
    let seen = |mesh: &Mesh| -> Vec<_> {
        let at = |i: &u32| mesh.vertices[usize::try_from(*i).expect("収まる")];
        mesh.indices.iter().map(at).collect()
    };
    let thinned = every(&strip, 3);
    let expected: Vec<_> = seen(&strip)
        .chunks(RUN)
        .step_by(3)
        .flatten()
        .copied()
        .collect();
    assert_eq!(seen(&thinned), expected);
    assert!(thinned.vertices.len() < thinned.indices.len() / 2);
    assert_eq!(thinned, every(&strip, 3), "コマごとに変わらない");
}

/// 見積もりは、egui が実際に作る量より少なくならない。
#[test]
fn estimates_are_not_too_small() {
    let line: Vec<_> = (0..40_u16)
        .map(|i| pos2(f32::from(i) * 9.0, f32::from(i % 5) * 7.0))
        .collect();
    let thick = Stroke::new(5.0, Color32::RED);
    let thin = Stroke::new(0.5, Color32::RED);
    let center = pos2(200.0, 200.0);
    let shapes = [
        Shape::line_segment([pos2(1.0, 2.0), pos2(90.0, 50.0)], thick),
        Shape::line_segment([pos2(1.0, 2.0), pos2(90.0, 50.0)], thin),
        Shape::line(line.clone(), thick),
        Shape::closed_line(line.clone(), thin),
        Shape::convex_polygon(line, Color32::BLUE, thick),
        Shape::circle_filled(center, 3.0, Color32::RED),
        Shape::circle_stroke(center, 60.0, thick),
        Shape::rect_filled(
            Rect::from_center_size(center, egui::vec2(90.0, 90.0)),
            9,
            Color32::RED,
        ),
    ];
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    // 使わないまま捨てると、最適化しないビルドの egui が止める。
    output.textures_delta.clear();
    for shape in shapes {
        let estimate = Amount::of(&shape);
        let made = ctx.tessellate(vec![clipped(shape.clone())], 1.0);
        let made: Amount = made
            .iter()
            .map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(mesh) => Amount::of_mesh(mesh),
                egui::epaint::Primitive::Callback(_) => Amount::default(),
            })
            .sum();
        assert!(made.indices > 0, "{shape:?}");
        assert!(made.fits(estimate), "{shape:?}: {made:?} > {estimate:?}");
    }
}

/// 上限を引き上げたデバイスを作れる。引き上げないと、どの GPU でも 256MB。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn the_limit_on_the_gpu_is_raised_as_far_as_the_adapter_allows() {
    let mut setup = default_wgpu_setup();
    raise(&mut setup);
    let state = create_render_state(setup, RendererOptions::default());
    let limit = state.device.limits().max_buffer_size;
    let allowed = state.adapter.limits().max_buffer_size;
    assert_eq!(limit, allowed.min(MOST_BUFFER));
    assert!(limit > wgpu::Limits::default().max_buffer_size);
}
