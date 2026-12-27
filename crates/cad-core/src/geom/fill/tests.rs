use std::f64::consts::TAU;

use super::*;
use crate::geom::test_util::{folded, pick, random_polyline, FOLD_DEPTH};
use crate::geom::tolerance::{eq_len, is_zero_len, EPS_LEN};
use crate::geom::PolyVertex;
use crate::snap::test_util::Lcg;

/// この中の輪は、どれも計算できる細かさ。
fn area(loops: &[Polyline]) -> f64 {
    super::area(loops).unwrap()
}

fn triangles_of_rings(rings: &[Vec<Point2>]) -> Vec<Triangle> {
    super::triangles_of_rings(rings).unwrap()
}

fn triangles(loops: &[Polyline], max_sagitta: f64) -> Vec<Triangle> {
    super::triangles(loops, max_sagitta).unwrap()
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn circle(center: Point2, r: f64) -> Polyline {
    let at = |x| PolyVertex::new(p(center.x + x, center.y), 1.0);
    Polyline::with_bulges(vec![at(r), at(-r)], true)
}

fn rect(a: Point2, b: Point2) -> Polyline {
    Polyline::rectangle(a, b)
}

fn triangle_area(t: &Triangle) -> f64 {
    0.5 * (t[1] - t[0]).cross(t[2] - t[0])
}

fn covers(t: &Triangle, q: Point2) -> bool {
    (0..3).all(|i| (t[(i + 1) % 3] - t[i]).cross(q - t[i]) >= 0.0)
}

/// 折れ線だけの、教科書どおりの偶奇の数え上げ。
fn is_inside_by_count(rings: &[Vec<Point2>], q: Point2) -> bool {
    let mut inside = false;
    for ring in rings {
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            if (a.y > q.y) != (b.y > q.y) && q.x < a.x + (b.x - a.x) * (q.y - a.y) / (b.y - a.y) {
                inside = !inside;
            }
        }
    }
    inside
}

#[test]
fn area_of_plain_shapes_is_exact() {
    let (outer, hole) = (
        circle(p(1.0e5, -3.0), 10.0),
        circle(p(1.0e5 + 2.0, -3.0), 4.0),
    );
    assert!(eq_len(area(std::slice::from_ref(&outer)), 100.0 * PI));
    assert!(eq_len(area(&[outer, hole]), 84.0 * PI));
    let room = [rect(p(0.0, 0.0), p(30.0, 20.0)), circle(p(15.0, 10.0), 5.0)];
    assert!(eq_len(area(&room), 600.0 - 25.0 * PI));
    assert!(eq_len(perimeter(&room), 100.0 + 10.0 * PI));
    // 平らな円弧の弓形も落とさない。
    let shallow = Polyline::with_bulges(
        vec![
            PolyVertex::new(p(0.0, 0.0), 0.000_01),
            PolyVertex::new(p(10.0, 0.0), 0.0),
            PolyVertex::new(p(5.0, 5.0), 0.0),
        ],
        true,
    );
    assert!((area(std::slice::from_ref(&shallow)) - shallow.area()).abs() < EPS_LEN);
}

#[test]
fn area_counts_overlaps_and_bow_ties_by_parity() {
    let overlapped = [
        rect(p(0.0, 0.0), p(10.0, 10.0)),
        rect(p(5.0, 5.0), p(15.0, 15.0)),
    ];
    assert!(eq_len(area(&overlapped), 150.0));
    let bow = Polyline::new(
        vec![p(0.0, 0.0), p(10.0, 10.0), p(10.0, 0.0), p(0.0, 10.0)],
        true,
    );
    assert!(eq_len(bow.area(), 0.0));
    assert!(eq_len(area(&[bow]), 50.0));
    // 隣り合う 2 つの部屋。共有する縁は打ち消し合う。
    let rooms = [
        rect(p(0.0, 0.0), p(10.0, 10.0)),
        rect(p(10.0, 0.0), p(25.0, 10.0)),
    ];
    assert!(eq_len(area(&rooms), 250.0));
    // 同じ輪を 2 つ重ねると、塗る所は無くなる。
    let twice = [circle(p(0.0, 0.0), 5.0), circle(p(0.0, 0.0), 5.0)];
    assert!(eq_len(area(&twice), 0.0));
}

#[test]
fn a_rectangle_becomes_two_triangles() {
    let made = triangles(&[rect(p(0.0, 0.0), p(4.0, 3.0))], 1.0);
    assert_eq!(made.len(), 2);
}

#[test]
fn nothing_to_fill_gives_no_triangles() {
    assert!(triangles(&[], 1.0).is_empty());
    let line = Polyline::new(vec![p(0.0, 0.0), p(5.0, 5.0), p(9.0, 9.0)], true);
    assert!(triangles(&[line], 1.0)
        .iter()
        .all(|t| triangle_area(t) < EPS_LEN));
    let broken = Polyline::new(vec![p(f64::NAN, 0.0), p(5.0, 5.0), p(9.0, 1.0)], true);
    assert!(area(&[broken]).is_finite());
}

/// 乱数で作った輪の束。自分と交わる・ほかの輪と重なる・頂点が縦や横にそろうものを混ぜる。
fn random_loops(rng: &mut Lcg) -> Vec<Polyline> {
    let count = 1 + pick(rng, 3);
    let snaps = pick(rng, 3) == 0;
    (0..count)
        .map(|_| {
            let l = random_polyline(rng, true);
            // 格子に乗せると、水平な辺・重なる頂点・同じ高さの頂点がたくさんできる。
            let grid = |v: f64| (v / 25.0).round() * 25.0;
            if snaps {
                l.map_points(|q| p(grid(q.x), grid(q.y)))
            } else {
                l
            }
        })
        .collect()
}

#[test]
fn triangles_and_parity_agree_on_random_loops() {
    let mut rng = Lcg::new(127);
    let mut checked = 0;
    for _ in 0..600 {
        let loops = random_loops(&mut rng);
        let rings: Vec<Vec<Point2>> = loops
            .iter()
            .map(|l| folded(l, 6).points().collect())
            .collect();
        let made = triangles_of_rings(&rings);
        let polygons: Vec<Polyline> = rings
            .iter()
            .map(|r| Polyline::new(r.clone(), true))
            .collect();
        let sum: f64 = made.iter().map(triangle_area).sum();
        let whole = area(&polygons);
        assert!((sum - whole).abs() <= 1.0 / 1_000_000.0, "{sum} {whole}");
        for t in &made {
            assert!(triangle_area(t) >= -EPS_LEN);
        }
        for _ in 0..40 {
            let q = p(rng.next_f64(-150.0, 150.0), rng.next_f64(-150.0, 150.0));
            if polygons.iter().any(|l| l.dist_to(q) < 1.0 / 1_000_000.0) {
                continue;
            }
            let inside = is_inside_by_count(&rings, q);
            let count = made.iter().filter(|t| covers(t, q)).count();
            // 三角形どうしの境目に乗ると 2 つに入る。
            assert!(
                if inside { count >= 1 } else { count == 0 },
                "{q:?} {count}"
            );
            assert_eq!(is_inside(&polygons, q), inside);
            checked += 1;
        }
    }
    assert!(checked > 20_000);
}

#[test]
fn arcs_are_counted_exactly() {
    let mut rng = Lcg::new(7);
    for _ in 0..400 {
        let loops = random_loops(&mut rng);
        let fine: Vec<Polyline> = loops.iter().map(|l| folded(l, FOLD_DEPTH)).collect();
        let rings: Vec<Vec<Point2>> = fine.iter().map(|l| l.points().collect()).collect();
        for _ in 0..20 {
            let q = p(rng.next_f64(-250.0, 250.0), rng.next_f64(-250.0, 250.0));
            // 折れ線は、弧から少しだけ離れている。
            if loops.iter().any(|l| l.dist_to(q) < 0.01) {
                continue;
            }
            assert_eq!(
                is_inside(&loops, q),
                is_inside_by_count(&rings, q),
                "{loops:?} {q:?}"
            );
        }
    }
}

#[test]
fn area_with_arcs_matches_fine_triangles() {
    let mut rng = Lcg::new(99);
    for _ in 0..150 {
        let loops = random_loops(&mut rng);
        let exact = area(&loops);
        let fine: Vec<Polyline> = loops.iter().map(|l| folded(l, 9)).collect();
        let near = area(&fine);
        let extent = bounds_of(&loops).size().len();
        assert!(
            (exact - near).abs() <= extent * extent / 10_000.0,
            "{exact} {near}"
        );
    }
}

#[test]
fn the_number_of_triangles_grows_with_the_corners() {
    let ring: Vec<Point2> = (0..1000)
        .map(|i| {
            let angle = f64::from(i) * std::f64::consts::TAU / 1000.0;
            let r = if i % 2 == 0 { 100.0 } else { 80.0 };
            Point2::ORIGIN + Vec2::polar(angle, r)
        })
        .collect();
    // 帯ごとに分けたままだと、星形では数万個になる。
    let made = triangles_of_rings(&[ring]);
    assert!(made.len() < 4000, "{}", made.len());
}

/// 頂点が多いだけの輪は割れる。自分と何百万回も交わる輪は、いつまでも計算せずにあきらめる。
#[test]
fn a_ring_that_crosses_itself_millions_of_times_is_given_up() {
    let star = |i: i32| {
        let turn = f64::from(i) * std::f64::consts::TAU / 100_000.0;
        Point2::ORIGIN + Vec2::polar(turn, 100.0 + (turn * 300.0).sin())
    };
    let star: Vec<Point2> = (0..100_000).map(star).collect();
    assert!(trapezoids(&[star]).is_some());
    let mut rng = Lcg::new(5);
    let mut tangle = |count: usize| -> Vec<Point2> {
        let one = |_| p(rng.next_f64(0.0, 100.0), rng.next_f64(0.0, 100.0));
        (0..count).map(one).collect()
    };
    assert!(trapezoids(&[tangle(100)]).is_some());
    let ring = tangle(5_000);
    assert!(trapezoids(std::slice::from_ref(&ring)).is_none());
    assert!(super::area(&[Polyline::new(ring, true)]).is_none());
}

/// へこみの無い輪を 1 度たどって求めた面積は、帯に割って求めたものと同じ。交わる輪・へこんだ輪には使わない。
#[test]
fn the_short_way_to_the_area_agrees_with_the_sweep() {
    let mut rng = Lcg::new(126);
    let (mut short, mut long) = (0, 0);
    for _ in 0..4000 {
        let corners = 3 + pick(&mut rng, 4);
        // 粗い格子に乗せて、重なる頂点・一直線に並ぶ頂点・行って戻る辺をたくさん作る。
        let mut at = || rng.next_f64(-2.0, 2.0).round() * 10.0;
        let corners = (0..corners).map(|_| p(at(), at())).collect();
        let ring = Polyline::new(corners, true);
        let swept = swept_area(std::slice::from_ref(&ring)).unwrap();
        match convex_area(&ring) {
            Some(area) => {
                assert!(eq_len(area, swept), "{area} {swept} {ring:?}");
                short += 1;
            }
            None => long += 1,
        }
    }
    assert!(short > 500 && long > 500, "{short} {long}");

    // 同じ側へ曲がり続けて 2 周する星形。
    let star = |i: i32| Point2::ORIGIN + Vec2::polar(f64::from(i * 2) * TAU / 5.0, 10.0);
    assert!(convex_area(&Polyline::new((0..5).map(star).collect(), true)).is_none());
    let room = rect(p(0.0, 0.0), p(30.0, 20.0));
    assert!(convex_area(&room).is_some_and(|a| eq_len(a, 600.0)));
}

/// 円弧の区間がある輪でも、短い求め方は、帯に割って求めたものと同じ。
#[test]
fn the_short_way_agrees_with_the_sweep_on_curved_rings() {
    let mut rng = Lcg::new(158);
    let (mut short, mut long) = (0, 0);
    let mut check = |ring: &Polyline| {
        let swept = swept_area(std::slice::from_ref(ring)).unwrap();
        let size = ring.bbox().size();
        match convex_area(ring) {
            Some(area) => {
                let error = (area - swept).abs() / (size.x * size.y);
                assert!(is_zero_len(error), "{area} {swept} {ring:?}");
                short += 1;
            }
            None => long += 1,
        }
    };
    let bulges = [0.0, 0.0, 0.5, -0.5, 1.0, (TAU / 16.0).tan()];
    for _ in 0..6000 {
        let corners = 2 + pick(&mut rng, 4);
        let vertices = (0..corners).map(|_| {
            let mut at = || rng.next_f64(-2.0, 2.0).round() * 10.0;
            PolyVertex::new(p(at(), at()), 0.0)
        });
        let mut vertices: Vec<_> = vertices.collect();
        for v in &mut vertices {
            v.bulge = bulges[usize::try_from(pick(&mut rng, 6)).unwrap()];
        }
        let size = Polyline::with_bulges(vertices.clone(), true).bbox().size();
        if size.x * size.y > 0.0 {
            check(&Polyline::with_bulges(vertices, true));
        }
    }
    assert!(short > 200 && long > 500, "{short} {long}");
}

/// 角丸の四角は、どこに置いても、どう回しても、短い求め方で求まる。
#[test]
fn rounded_rectangles_take_the_short_way() {
    let mut rng = Lcg::new(159);
    for _ in 0..2000 {
        let (w, h) = (rng.next_f64(10.0, 500.0), rng.next_f64(10.0, 500.0));
        let r = w.min(h) * rng.next_f64(0.01, 0.5);
        let at = p(rng.next_f64(-1.0e5, 1.0e5), rng.next_f64(-1.0e5, 1.0e5));
        let ring = Polyline::rounded_rectangle(at, at + Vec2::new(w, h), r).unwrap();
        let turn = rng.next_f64(0.0, TAU);
        let ring = ring.map_points(|q| at + (q - at).rotated(turn));
        let expected = w * h - (4.0 - std::f64::consts::PI) * r * r;
        let area = convex_area(&ring).unwrap_or_else(|| panic!("{ring:?}"));
        assert!(
            is_zero_len((area - expected) / expected),
            "{area} {expected}"
        );
    }
}
