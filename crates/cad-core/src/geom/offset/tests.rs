//! 正しさの検算は、ずらす計算の式を使わずに**元の線からの距離**で行う。

use super::*;
use crate::geom::test_util::{folded, pick};
use crate::geom::tolerance::{eq_len, EPS_LEN};
use crate::geom::{PolyVertex, Polyline, Xline};
use crate::snap::test_util::Lcg;

/// 距離の検算で許すずれ。浅い角の交点の誤差が、線に沿って広がるぶんを見込む。
const SLIP: f64 = 2000.0 * EPS_LEN;

fn pt(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn poly(points: &[(f64, f64)], closed: bool) -> Polyline {
    Polyline::new(points.iter().map(|(x, y)| pt(*x, *y)).collect(), closed)
}

fn arcs(vertices: &[(f64, f64, f64)], closed: bool) -> Polyline {
    let v = |(x, y, b): &(f64, f64, f64)| PolyVertex::new(pt(*x, *y), *b);
    Polyline::with_bulges(vertices.iter().map(v).collect(), closed)
}

/// ずらしたポリライン。残らなければ空。
fn shift(p: &Polyline, d: f64, side: Side, corner: OffsetCorner) -> Vec<Polyline> {
    match offset(&Geometry::Polyline(p.clone()), d, side, corner) {
        Ok(found) => found
            .into_iter()
            .map(|g| match g {
                Geometry::Polyline(p) => p,
                other => panic!("ポリラインのはず: {other:?}"),
            })
            .collect(),
        Err(CadError::DegenerateGeometry(_)) => Vec::new(),
        Err(other) => panic!("{other:?}"),
    }
}

/// 頂点の位置（順番と始まりは問わない）が、書いた点と同じか。
fn assert_corners(p: &Polyline, expected: &[(f64, f64)]) {
    assert_eq!(p.vertex_count(), expected.len(), "{p:?}");
    for (x, y) in expected {
        assert!(
            p.points().any(|q| q.dist(pt(*x, *y)) < SLIP),
            "({x}, {y}) が無い: {p:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 検算の道具
// ---------------------------------------------------------------------------

/// 囲みの内側か（折れ線に割った形で、交差の回数を数える）。
fn encloses(folded: &Polyline, p: Point2) -> bool {
    folded.segments().fold(false, |inside, s| {
        let (a, b) = (s.start(), s.end());
        let crosses =
            (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
        inside != crosses
    })
}

/// 折れ線に割った形で見た `p` の側。開いた線の端の先など、側が決まらない所は `None`。
fn side_by_folding(folded: &Polyline, p: Point2) -> Option<Side> {
    let pick = |left: bool| if left { Side::Left } else { Side::Right };
    if folded.closed {
        return Some(pick(encloses(folded, p) == (folded.area() > 0.0)));
    }
    let edges: Vec<Line> = folded
        .segments()
        .map(|s| Line::new(s.start(), s.end()))
        .filter(|l| !l.is_degenerate())
        .collect();
    let i =
        (0..edges.len()).min_by(|a, b| edges[*a].dist_to(p).total_cmp(&edges[*b].dist_to(p)))?;
    let t = edges[i].closest_param(p);
    let own = edges[i].dir()?;
    // 頂点がいちばん近いときは、前後の向きの真ん中で見る。
    let along = if t >= 1.0 {
        own + edges.get(i + 1)?.dir()?
    } else if t <= 0.0 {
        own + edges[i.checked_sub(1)?].dir()?
    } else {
        own
    };
    Some(pick(along.cross(p - edges[i].closest_point(p)) > 0.0))
}

/// 自分と交わらない（近づきすぎもしない）形か。
fn is_simple(p: &Polyline) -> bool {
    let edges: Vec<Line> = folded(p, 5)
        .segments()
        .map(|s| Line::new(s.start(), s.end()))
        .filter(|l| !l.is_degenerate())
        .collect();
    // 頂点のすぐそばで弧どうしが重なるほど折り返す角は、割った形では見えない。
    let segments: Vec<Segment> = p.segments().filter(|s| !s.is_degenerate()).collect();
    let m = segments.len();
    let folds_back = (0..if p.closed { m } else { m - 1 }).any(|i| {
        let (into, out) = (
            segments[i].end_direction(),
            segments[(i + 1) % m].start_direction(),
        );
        into.zip(out).is_none_or(|(a, b)| a.dot(b) < -0.98)
    });
    if folds_back {
        return false;
    }
    let n = edges.len();
    (0..n).all(|i| {
        (i + 1..n).all(|j| {
            let next_to = j == i + 1 || (p.closed && i == 0 && j == n - 1);
            if next_to {
                return true;
            }
            let (a, b) = (&edges[i], &edges[j]);
            crate::geom::intersect::line_line(a, b).is_empty()
                && [
                    a.dist_to(b.a),
                    a.dist_to(b.b),
                    b.dist_to(a.a),
                    b.dist_to(a.b),
                ]
                .iter()
                // 割った弧は、元の弧から最大で 0.1 ほど内側に寄っている（これより近い組は見分けられない）。
                .all(|d| *d > 0.2)
        })
    })
}

/// 線の上の点を細かく取る（端は除く）。
fn samples(p: &Polyline) -> impl Iterator<Item = Point2> + '_ {
    p.segments()
        .flat_map(|s| (1..16).map(move |k| s.point_at(f64::from(k) / 16.0)))
}

/// 1 つの形・距離・側について、丸めた角と尖らせた角の両方を検算する。
fn check(p: &Polyline, d: f64, side: Side, what: &str) {
    let what = format!("{what} 距離 {d} {side:?}\n{p:?}");
    let slip = SLIP * (1.0 + d);
    let round = shift(p, d, side, OffsetCorner::Round);
    let sharp = shift(p, d, side, OffsetCorner::Sharp);
    let outline = folded(p, 8);

    for (name, result) in [("丸", &round), ("尖", &sharp)] {
        for r in result {
            assert_eq!(r.closed, p.closed || r.closed, "{name} {what}\n→ {r:?}");
            for q in samples(r) {
                let gap = p.dist_to(q) - d;
                assert!(gap > -slip, "{name}: 近すぎる {q:?} {gap} {what}\n→ {r:?}");
                if name == "丸" {
                    assert!(gap < slip, "{name}: 遠すぎる {q:?} {gap} {what}\n→ {r:?}");
                }
                if gap.abs() < slip {
                    let actual = side_by_folding(&outline, q);
                    assert!(
                        actual.is_none_or(|s| s == side),
                        "{name}: 反対側 {q:?} {what}\n→ {r:?}"
                    );
                }
            }
        }
    }

    // 取りこぼし: 距離がちょうど d の点を格子から作り、結果の上にあることを見る。
    let bounds = p.bbox().expanded(1.5 * d);
    let steps = 24;
    for (i, j) in (0..=steps).flat_map(|i| (0..=steps).map(move |j| (i, j))) {
        let near = pt(
            bounds.min.x + bounds.width() * f64::from(i) / f64::from(steps),
            bounds.min.y + bounds.height() * f64::from(j) / f64::from(steps),
        );
        let foot = p
            .segments()
            .map(|s| s.closest_point(near))
            .min_by(|a, b| near.dist(*a).total_cmp(&near.dist(*b)))
            .expect("区間がある");
        // 開いた線の端の先は、どちらの側でもない。
        let ends = [p.vertices.first(), p.vertices.last()];
        if !p.closed && ends.iter().flatten().any(|v| v.point.eq_tol(foot)) {
            continue;
        }
        let Some(away) = (near - foot).normalized() else {
            continue;
        };
        let q = foot + away * d;
        // ちょうど d の幅で向かい合う所（線 1 本ぶんの厚みも残らない）は除く。
        let outside = foot + away * (d + 100.0 * slip);
        if p.dist_to(q) < d - EPS_LEN || p.dist_to(outside) < d + 50.0 * slip {
            continue;
        }
        if side_by_folding(&outline, q) != Some(side) {
            continue;
        }
        let miss = |result: &[Polyline]| {
            result
                .iter()
                .map(|r| r.dist_to(q))
                .fold(f64::INFINITY, f64::min)
        };
        assert!(
            miss(&round) < slip,
            "丸: 取りこぼし {q:?} {} {what}\n→ {round:?}",
            miss(&round)
        );
        // 尖らせると、角のまわりだけは外へ逃げる（どの角からも遠い所は同じ線になる）。
        let by_corner = p
            .points()
            .any(|v| v.dist(q) <= outline::MAX_REACH * d + slip);
        assert!(
            miss(&sharp) < slip || by_corner,
            "尖: 取りこぼし {q:?} {what}\n→ {sharp:?}"
        );
    }
}

/// 直角ばかりの形で、角を尖らせた結果を検算する。
///
/// 直角の角を尖らせた範囲は、元の線から「縦横それぞれの差の大きいほう」が d 以内の所と同じになる。
fn check_square_corners(p: &Polyline, d: f64, side: Side, what: &str) {
    let what = format!("{what} 距離 {d} {side:?}\n{p:?}");
    let reach = |q: Point2| {
        p.segments()
            .map(|s| {
                let b = s.bbox();
                let dx = (b.min.x - q.x).max(q.x - b.max.x).max(0.0);
                let dy = (b.min.y - q.y).max(q.y - b.max.y).max(0.0);
                dx.max(dy)
            })
            .fold(f64::INFINITY, f64::min)
    };
    let result = shift(p, d, side, OffsetCorner::Sharp);
    for r in &result {
        assert!(r.closed, "開いた {what}\n→ {r:?}");
        for q in samples(r) {
            assert!((reach(q) - d).abs() < SLIP, "ずれ {q:?} {what}\n→ {r:?}");
        }
    }
    // 囲みの広さは、細かい升目で数えた範囲の広さと同じはず（余りも取りこぼしも無い）。
    let bounds = p.bbox().expanded(2.0 * d);
    let steps = 120;
    let (w, h) = (
        bounds.width() / f64::from(steps),
        bounds.height() / f64::from(steps),
    );
    for (i, j) in (0..steps).flat_map(|i| (0..steps).map(move |j| (i, j))) {
        let q = pt(
            bounds.min.x + (f64::from(i) + 0.4871) * w,
            bounds.min.y + (f64::from(j) + 0.5123) * h,
        );
        if (reach(q) - d).abs() < 0.01 {
            continue;
        }
        let within = encloses(p, q);
        let inner = (p.area() > 0.0) == (side == Side::Left);
        let expected = if inner {
            within && reach(q) > d
        } else {
            within || reach(q) < d
        };
        let actual = result.iter().fold(false, |a, r| a != encloses(r, q));
        assert_eq!(actual, expected, "内外 {q:?} {what}\n→ {result:?}");
    }
}

// ---------------------------------------------------------------------------
// ばらついた形
// ---------------------------------------------------------------------------

/// 中心のまわりを回る、凹凸のある閉じた形。円弧の区間が混ざる。
fn random_ring(rng: &mut Lcg) -> Polyline {
    let n = 3 + pick(rng, 8);
    let vertices = (0..n)
        .map(|i| {
            let angle = (f64::from(i) + rng.next_f64(0.0, 0.8)) / f64::from(n);
            let at = Point2::ORIGIN
                + Vec2::polar(angle * std::f64::consts::TAU, rng.next_f64(15.0, 100.0));
            PolyVertex::new(at, gentle_bulge(rng))
        })
        .collect();
    let ring = Polyline::with_bulges(vertices, true);
    if pick(rng, 2) == 0 {
        ring
    } else {
        ring.reversed()
    }
}

/// 向きを少しずつ変えて歩く、開いた形。
fn random_walk(rng: &mut Lcg) -> Polyline {
    let n = 2 + pick(rng, 7);
    let mut at = Point2::ORIGIN;
    let mut heading = 0.0;
    let vertices = (0..n)
        .map(|_| {
            let v = PolyVertex::new(at, gentle_bulge(rng));
            heading += rng.next_f64(-2.4, 2.4);
            at += Vec2::polar(heading, rng.next_f64(5.0, 60.0));
            v
        })
        .collect();
    Polyline::with_bulges(vertices, false)
}

fn gentle_bulge(rng: &mut Lcg) -> f64 {
    let sign = if pick(rng, 2) == 0 { 1.0 } else { -1.0 };
    sign * match pick(rng, 7) {
        0..=2 => 0.0,
        3 => rng.next_f64(0.0, 1.0) / 1.0e6,
        4 => rng.next_f64(0.001, 0.1),
        5 => rng.next_f64(0.1, 0.9),
        _ => rng.next_f64(0.9, 2.5),
    }
}

/// 上下の高さが整数の、直角だけでできた閉じた形。高さが同じ所には長さ 0 の区間が残る。
fn random_steps(rng: &mut Lcg) -> Polyline {
    let columns = 2 + pick(rng, 6);
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    let mut x = 0.0;
    for _ in 0..columns {
        let width = f64::from(1 + pick(rng, 3));
        let (low, high) = (f64::from(pick(rng, 4)), f64::from(5 + pick(rng, 5)));
        bottom.extend([pt(x, low), pt(x + width, low)]);
        top.extend([pt(x, high), pt(x + width, high)]);
        x += width;
    }
    top.reverse();
    bottom.extend(top);
    Polyline::new(bottom, true)
}

fn run_random(seed: u32, count: u32) {
    let mut rng = Lcg::new(seed);
    let mut done = 0;
    while done < count {
        let p = if pick(&mut rng, 2) == 0 {
            random_ring(&mut rng)
        } else {
            random_walk(&mut rng)
        };
        // 曲線を細かい折れ線にした形（浅い角がたくさん続く）も混ぜる。
        let p = if pick(&mut rng, 6) == 0 {
            folded(&p, 4)
        } else {
            p
        };
        if !is_simple(&p) {
            continue;
        }
        done += 1;
        let d = rng.next_f64(0.3, 6.0).powi(2);
        for side in [Side::Left, Side::Right] {
            check(&p, d, side, &format!("種 {seed} の {done} 個目"));
        }
    }
}

fn run_steps(seed: u32, count: u32) {
    let mut rng = Lcg::new(seed);
    for k in 0..count {
        let p = random_steps(&mut rng);
        // 半分の倍数にして、向かい合う線がちょうど重なる形を多く作る。
        let d = 0.5 * f64::from(1 + pick(&mut rng, 6));
        for side in [Side::Left, Side::Right] {
            let what = format!("種 {seed} の段々 {k} 個目");
            check(&p, d, side, &what);
            check_square_corners(&p, d, side, &what);
        }
    }
}

#[test]
fn random_shapes_keep_the_distance_and_miss_nothing() {
    run_random(1, 30);
}

#[test]
fn random_square_shapes_keep_the_distance_and_miss_nothing() {
    run_steps(2, 15);
}

/// 数を増やした版。手元だけで流す（`cargo test -p cad-core --release -- --ignored many_random`）。
#[test]
#[ignore = "数分かかる"]
fn many_random_shapes_keep_the_distance() {
    // 時間がかかるので、種を分けて並行に流す。
    std::thread::scope(|s| {
        for first in 0..4 {
            s.spawn(move || {
                for seed in (first..40).step_by(4) {
                    run_random(1000 + 2 * seed, 1000);
                    run_steps(5000 + 2 * seed, 100);
                }
            });
        }
    });
}

// ---------------------------------------------------------------------------
// 決まった形
// ---------------------------------------------------------------------------

/// 折れているのが分からないほど浅い角でも、線が途切れない。
///
/// 2 本がほとんど平行なので、交点の位置は線に沿って大きく揺れる。
#[test]
fn a_corner_that_is_almost_straight_does_not_break_the_line() {
    let mut rng = Lcg::new(77);
    for step in 0..100 {
        let bend = 10f64.powf(-11.0 + 0.1 * f64::from(step));
        for _ in 0..12 {
            let (d, turn) = (rng.next_f64(0.5, 60.0), rng.next_f64(0.0, 6.0));
            let place = |x: f64, y: f64| Point2::ORIGIN + pt(x, y).to_vec().rotated(turn);
            // 上下の辺の真ん中が、片方は内へ、片方は外へ、わずかに折れている。
            let dip = 150.0 * bend;
            for bulge in [0.0, 0.2, -0.2] {
                let mut vertices = vec![
                    PolyVertex::from(place(0.0, 0.0)),
                    PolyVertex::from(place(150.0, dip)),
                    PolyVertex::from(place(300.0, 0.0)),
                    PolyVertex::from(place(300.0, 200.0)),
                    PolyVertex::from(place(150.0, 200.0 + dip)),
                    PolyVertex::from(place(0.0, 200.0)),
                ];
                vertices[2].bulge = bulge;
                let p = Polyline::with_bulges(vertices, true);
                for (side, corner) in [Side::Left, Side::Right]
                    .into_iter()
                    .flat_map(|s| [OffsetCorner::Sharp, OffsetCorner::Round].map(|c| (s, c)))
                {
                    let made = shift(&p, d, side, corner);
                    assert!(
                        made.len() == 1 && made[0].closed,
                        "角 {bend:e} 距離 {d} {side:?} {corner:?}\n{p:?}\n→ {made:?}"
                    );
                }
            }
        }
    }
}

fn only(found: Vec<Polyline>) -> Polyline {
    assert_eq!(found.len(), 1, "{found:?}");
    found.into_iter().next().expect("1 本ある")
}

/// 開いた L 字と コの字。端は元の端の真横に来る。
#[test]
fn open_corners_are_cut_inside_and_sharp_outside() {
    let l = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 8.0)], false);
    let inside = only(shift(&l, 2.0, Side::Left, OffsetCorner::Sharp));
    assert_eq!(inside, poly(&[(0.0, 2.0), (8.0, 2.0), (8.0, 8.0)], false));
    let outside = only(shift(&l, 2.0, Side::Right, OffsetCorner::Sharp));
    assert_eq!(
        outside,
        poly(&[(0.0, -2.0), (12.0, -2.0), (12.0, 8.0)], false)
    );
    let round = only(shift(&l, 2.0, Side::Right, OffsetCorner::Round));
    assert_eq!(round.vertex_count(), 4);
    assert!(round.has_bulge());

    let u = poly(&[(0.0, 9.0), (0.0, 0.0), (10.0, 0.0), (10.0, 9.0)], false);
    let inside = only(shift(&u, 3.0, Side::Left, OffsetCorner::Sharp));
    assert_corners(&inside, &[(3.0, 9.0), (3.0, 3.0), (7.0, 3.0), (7.0, 9.0)]);
    assert!(
        shift(&u, 5.5, Side::Left, OffsetCorner::Sharp).is_empty(),
        "幅の半分を超えたら残らない"
    );
}

/// 部屋の外形から壁の線。元の線とたどる向きが同じで、1 本のまま。
#[test]
fn a_room_gets_a_wall_on_either_side() {
    let room = Polyline::rectangle(pt(0.0, 0.0), pt(6000.0, 4000.0));
    let wall = only(shift(&room, 120.0, Side::Left, OffsetCorner::Sharp));
    let expected = [
        (120.0, 120.0),
        (5880.0, 120.0),
        (5880.0, 3880.0),
        (120.0, 3880.0),
    ];
    assert_corners(&wall, &expected);
    assert!(wall.closed && wall.area() > 0.0, "向きが変わらない");
    let outer = only(shift(&room, 120.0, Side::Right, OffsetCorner::Sharp));
    assert!(eq_len(outer.area(), 6240.0 * 4240.0));
}

/// くびれより太くずらすと 2 つに分かれ、ちょうどくびれの幅なら線を残さない。
#[test]
fn a_narrow_waist_splits_the_shape() {
    let dumbbell = poly(
        &[
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 4.0),
            (20.0, 4.0),
            (20.0, 0.0),
            (30.0, 0.0),
            (30.0, 10.0),
            (20.0, 10.0),
            (20.0, 6.0),
            (10.0, 6.0),
            (10.0, 10.0),
            (0.0, 10.0),
        ],
        true,
    );
    let one = only(shift(&dumbbell, 0.5, Side::Left, OffsetCorner::Sharp));
    assert_eq!(one.vertex_count(), 12);
    for d in [1.0, 2.0] {
        let two = shift(&dumbbell, d, Side::Left, OffsetCorner::Sharp);
        assert_eq!(two.len(), 2, "距離 {d}: {two:?}");
        let side = 10.0 - 2.0 * d;
        for part in &two {
            assert!(part.closed);
            assert!(eq_len(part.area(), side * side), "距離 {d}: {part:?}");
        }
    }
    assert!(shift(&dumbbell, 5.0, Side::Left, OffsetCorner::Sharp).is_empty());
}

/// 角丸の半径より大きく内側へずらすと、角が尖る。小さければ半径が減った円弧のまま。
#[test]
fn rounded_corners_shrink_and_then_become_sharp() {
    let r = Polyline::rounded_rectangle(pt(0.0, 0.0), pt(20.0, 10.0), 2.0).expect("丸められる");
    let small = only(shift(&r, 1.0, Side::Left, OffsetCorner::Sharp));
    assert_eq!(small.vertex_count(), 8);
    let radii: Vec<f64> = small
        .segments()
        .filter_map(|s| match s {
            Segment::Arc(a) => Some(a.radius()),
            Segment::Line(_) => None,
        })
        .collect();
    assert_eq!(radii.len(), 4);
    assert!(radii.iter().all(|r| eq_len(*r, 1.0)), "{radii:?}");
    for d in [2.0, 3.0] {
        let sharp = only(shift(&r, d, Side::Left, OffsetCorner::Sharp));
        let (w, h) = (20.0 - d, 10.0 - d);
        assert_corners(&sharp, &[(d, d), (w, d), (w, h), (d, h)]);
        assert!(!sharp.has_bulge());
    }
}

/// 長円。円弧は円弧のまま。半径まで内側へずらすと、向かい合う線が重なって何も残らない。
#[test]
fn a_slot_stays_a_slot() {
    let slot = arcs(
        &[
            (0.0, 0.0, 0.0),
            (10.0, 0.0, 1.0),
            (10.0, 4.0, 0.0),
            (0.0, 4.0, 1.0),
        ],
        true,
    );
    let inner = only(shift(&slot, 1.0, Side::Left, OffsetCorner::Sharp));
    assert_eq!(inner.vertex_count(), 4);
    assert!(eq_len(inner.area(), 20.0 + std::f64::consts::PI));
    let outer = only(shift(&slot, 1.0, Side::Right, OffsetCorner::Sharp));
    assert!(eq_len(outer.area(), 60.0 + 9.0 * std::f64::consts::PI));
    assert!(shift(&slot, 2.0, Side::Left, OffsetCorner::Sharp).is_empty());
}

/// 半円の付いた形の、弧と線の角。延ばすと交わる側は尖り、円弧は円弧のまま。
#[test]
fn an_arc_and_a_line_meet_at_a_sharp_corner() {
    let half_disc = arcs(&[(0.0, 0.0, 0.0), (10.0, 0.0, 1.0)], true);
    let outer = only(shift(&half_disc, 1.0, Side::Right, OffsetCorner::Sharp));
    let reach = 35.0_f64.sqrt(); // 半径 6 の円と、直径から 1 離れた線の交点
    assert_corners(&outer, &[(5.0 - reach, -1.0), (5.0 + reach, -1.0)]);
    let inner = only(shift(&half_disc, 1.0, Side::Left, OffsetCorner::Sharp));
    let reach = 15.0_f64.sqrt();
    assert_corners(&inner, &[(5.0 - reach, 1.0), (5.0 + reach, 1.0)]);
    let round = only(shift(&half_disc, 1.0, Side::Right, OffsetCorner::Round));
    assert_eq!(round.vertex_count(), 4, "{round:?}");
}

/// 星形。外は角が尖ったまま、内は小さくなって消える。
#[test]
fn a_star_keeps_its_points() {
    let tau = std::f64::consts::TAU;
    let points = (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { 50.0 } else { 20.0 };
            Point2::ORIGIN + Vec2::polar(f64::from(i) * tau / 10.0, r)
        })
        .collect();
    let star = Polyline::new(points, true);
    for (d, side) in [(3.0, Side::Right), (3.0, Side::Left)] {
        let moved = only(shift(&star, d, side, OffsetCorner::Sharp));
        assert_eq!(moved.vertex_count(), 10, "{moved:?}");
        assert!(!moved.has_bulge());
        check(&star, d, side, "星形");
    }
    assert!(shift(&star, 30.0, Side::Left, OffsetCorner::Sharp).is_empty());
}

/// ほとんど折り返す針は、尖らせると先がどこまでも伸びるので丸くつなぐ。
#[test]
fn a_needle_is_capped() {
    let needle = poly(&[(0.0, 0.0), (100.0, 0.5), (0.0, 1.0)], false);
    let moved = only(shift(&needle, 2.0, Side::Right, OffsetCorner::Sharp));
    assert!(moved.bbox().max.x < 102.0 + SLIP, "{moved:?}");
    assert!(moved.has_bulge());
    // まったく同じ線を戻る形でも、崩れずに回り込む。
    let back = poly(&[(0.0, 0.0), (100.0, 0.0), (0.0, 0.0)], false);
    for side in [Side::Left, Side::Right] {
        let moved = only(shift(&back, 2.0, side, OffsetCorner::Sharp));
        assert!(moved.bbox().max.x < 102.0 + SLIP, "{side:?} {moved:?}");
    }
}

/// 尖らせた先が向かいの線を突き抜けても、突き抜けた先のかけらを残さない。
#[test]
fn a_point_through_the_far_wall_leaves_no_scrap() {
    let p = arcs(
        &[
            (13.872715475949464, 21.638022832480544, 0.0),
            (-81.15830692426546, -6.302129280076716, -1.4721881841710276),
            (12.376633708803517, -16.493325166466946, -0.0809740138482242),
        ],
        true,
    );
    check(&p, 9.33048989930722, Side::Right, "突き抜け");
}

/// 遠い座標と小さい距離でも崩れない。
#[test]
fn far_coordinates_and_small_distances_hold() {
    let million = 1000.0 * 1000.0;
    let far = Vec2::new(3.0 * million, -7.0 * million);
    let star = shift(
        &poly(&[(0.0, 0.0), (9.0, 1.0), (12.0, 8.0), (4.0, 5.0)], true),
        0.0,
        Side::Left,
        OffsetCorner::Sharp,
    );
    assert!(star.is_empty(), "距離 0 は断る");
    for p in [
        poly(&[(0.0, 0.0), (9.0, 1.0), (12.0, 8.0), (4.0, 5.0)], true),
        Polyline::rounded_rectangle(pt(0.0, 0.0), pt(20.0, 10.0), 2.0).expect("丸められる"),
    ] {
        for d in [0.001, 0.5] {
            for side in [Side::Left, Side::Right] {
                let near = only(shift(&p, d, side, OffsetCorner::Sharp));
                let moved = only(shift(&p.translated(far), d, side, OffsetCorner::Sharp));
                assert_eq!(moved.vertex_count(), near.vertex_count());
                assert_eq!(moved.vertex_count(), p.vertex_count());
                for (a, b) in moved.points().zip(near.points()) {
                    assert!(a.dist(b + far) < SLIP, "{a:?} {b:?}");
                }
            }
        }
    }
}

#[test]
fn simple_shapes_move_in_parallel() {
    let line = Geometry::Line(Line::new(pt(0.0, 0.0), pt(10.0, 0.0)));
    let up = offset(&line, 2.0, Side::Left, OffsetCorner::Sharp).expect("ずらせる");
    assert_eq!(up, [Geometry::Line(Line::new(pt(0.0, 2.0), pt(10.0, 2.0)))]);
    let x = Geometry::Xline(Xline::vertical(pt(5.0, 5.0)));
    let right = offset(&x, 3.0, Side::Right, OffsetCorner::Sharp).expect("ずらせる");
    assert_eq!(right, [Geometry::Xline(Xline::vertical(pt(8.0, 5.0)))]);
    for g in [
        Geometry::Circle(Circle::new(pt(1.0, 1.0), 5.0)),
        Geometry::Arc(Arc::new(pt(1.0, 1.0), 5.0, 0.0, 1.0)),
    ] {
        let radius = |d, side| match offset(&g, d, side, OffsetCorner::Sharp).as_deref() {
            Ok([Geometry::Circle(Circle { radius, .. }) | Geometry::Arc(Arc { radius, .. })]) => {
                Some(*radius)
            }
            Ok(other) => panic!("{other:?}"),
            Err(_) => None,
        };
        assert_eq!(radius(2.0, Side::Left), Some(3.0));
        assert_eq!(radius(2.0, Side::Right), Some(7.0));
        assert_eq!(radius(5.0, Side::Left), None, "半径が残らない");
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(offset(&line, bad, Side::Left, OffsetCorner::Sharp).is_err());
    }
}

/// 点を通る距離でその側へずらすと、その点を通る。
#[test]
fn the_distance_through_a_point_reaches_it() {
    let shapes = [
        Geometry::Line(Line::new(pt(0.0, 0.0), pt(10.0, 0.0))),
        Geometry::Circle(Circle::new(pt(1.0, 1.0), 5.0)),
        Geometry::Polyline(poly(
            &[(0.0, 0.0), (10.0, 0.0), (12.0, 9.0), (1.0, 7.0)],
            true,
        )),
        Geometry::Polyline(arcs(
            &[(0.0, 0.0, 0.3), (10.0, 0.0, 0.0), (12.0, 9.0, 0.0)],
            false,
        )),
    ];
    let mut rng = Lcg::new(7);
    let mut reached = 0;
    for g in &shapes {
        for _ in 0..200 {
            let p = pt(rng.next_f64(-15.0, 25.0), rng.next_f64(-15.0, 25.0));
            for corner in [OffsetCorner::Sharp, OffsetCorner::Round] {
                let (Some(side), Some(d)) = (Side::toward(g, p), distance_through(g, p, corner))
                else {
                    continue;
                };
                let Ok(moved) = offset(g, d, side, corner) else {
                    continue;
                };
                let gap = moved
                    .iter()
                    .map(|m| match m {
                        // 線分は、端の先でも延ばした線が通ればよい。
                        Geometry::Line(l) => {
                            Xline::through(l.a, l.b).map_or(f64::INFINITY, |x| x.dist_to(p))
                        }
                        Geometry::Circle(c) => c.dist_to(p),
                        Geometry::Polyline(m) => m.dist_to(p),
                        other => panic!("{other:?}"),
                    })
                    .fold(f64::INFINITY, f64::min);
                let beyond_an_end = matches!(g, Geometry::Polyline(p) if !p.closed);
                assert!(
                    gap < SLIP || beyond_an_end,
                    "{p:?} {corner:?} {d}\n{g:?}\n{moved:?}"
                );
                reached += usize::from(gap < SLIP);
            }
        }
    }
    assert!(reached > 1000, "{reached}");
}

/// 1000 区間の計算の時間を測る（`--release -- --ignored --nocapture how_long`）。
#[test]
#[ignore = "時間を測るだけ"]
fn how_long_a_thousand_segments_take() {
    let count = 1000;
    let wavy = |i: i32| {
        let t = f64::from(i) / f64::from(count);
        let r = 1000.0 + 150.0 * (t * 40.0 * std::f64::consts::TAU).sin();
        let at = Point2::ORIGIN + Vec2::polar(t * std::f64::consts::TAU, r);
        PolyVertex::new(at, if i % 3 == 0 { 0.1 } else { 0.0 })
    };
    let shape = Polyline::with_bulges((0..count).map(wavy).collect(), true);
    let grid: Vec<PolyVertex> = (0..count)
        .map(|i| pt(f64::from(i / 2) * 5.0, f64::from((i + 1) / 2 % 2) * 40.0).into())
        .collect();
    let zigzag = Polyline::with_bulges(grid, false);
    for (name, p) in [("波", &shape), ("ジグザグ", &zigzag)] {
        for d in [1.0, 10.0, 50.0, 200.0, 800.0] {
            for side in [Side::Left, Side::Right] {
                let start = std::time::Instant::now();
                let found = shift(p, d, side, OffsetCorner::Sharp).len();
                println!("{name} {d} {side:?}: {:?} → {found} 本", start.elapsed());
            }
        }
    }
}

/// 手間の目安は、距離が小さければ頂点の数に、大きければその 2 乗に比例する。
#[test]
fn the_workload_grows_with_the_distance() {
    let wave = |n: u32| {
        let points = (0..n).map(|i| pt(f64::from(i), f64::from(i % 2)));
        Geometry::Polyline(Polyline::new(points.collect(), false))
    };
    assert!(workload(&wave(10_000), 1.0) < 50_000.0);
    assert!((workload(&wave(10_000), 1e6) - 1e8).abs() < 1.0);
    assert!((workload(&wave(1000), 1e6) - 1e6).abs() < 1.0);
    let point = Geometry::Polyline(Polyline::new(vec![pt(1.0, 1.0); 3], false));
    assert!(workload(&point, 0.0) <= 9.0);
}

/// 図面に置けない大きさの距離は断る。
#[test]
fn a_distance_too_large_for_a_drawing_is_refused() {
    let line = Geometry::Line(Line::new(pt(0.0, 0.0), pt(10.0, 0.0)));
    for d in [1e200, 2.0 * MAX_DISTANCE, f64::INFINITY, f64::NAN] {
        let made = offset(&line, d, Side::Left, OffsetCorner::Sharp);
        assert!(
            matches!(made, Err(CadError::DegenerateGeometry(_))),
            "{d}: {made:?}"
        );
    }
    assert!(offset(&line, MAX_DISTANCE, Side::Left, OffsetCorner::Sharp).is_ok());
}
