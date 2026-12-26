use std::f64::consts::{FRAC_PI_2, TAU};

use super::*;
use crate::geom::{PolyVertex, Vec2};
use crate::snap::test_util::Lcg;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(a: (f64, f64), b: (f64, f64)) -> Geometry {
    Geometry::Line(Line::new(p(a.0, a.1), p(b.0, b.1)))
}

fn arc(x: f64, y: f64, r: f64, from: f64, to: f64) -> Geometry {
    let (from, to) = (from.to_radians(), to.to_radians());
    Geometry::Arc(Arc::new(p(x, y), r, from, to))
}

fn open(points: &[(f64, f64)]) -> Geometry {
    let points = points.iter().map(|(x, y)| p(*x, *y)).collect();
    Geometry::Polyline(Polyline::new(points, false))
}

fn closed(points: &[(f64, f64)]) -> Geometry {
    let points = points.iter().map(|(x, y)| p(*x, *y)).collect();
    Geometry::Polyline(Polyline::new(points, true))
}

fn join_by(geoms: &[Geometry], gap: Allowance) -> Joined {
    join(&geoms.iter().collect::<Vec<_>>(), gap)
}

fn joined(geoms: &[Geometry], gap: f64) -> Joined {
    join_by(geoms, Allowance::any(gap))
}

fn is_closed(geom: &Geometry) -> bool {
    matches!(geom, Geometry::Polyline(p) if p.closed)
}

/// 全部が 1 つにまとまった形。
fn one(geoms: &[Geometry], gap: f64) -> Geometry {
    let done = joined(geoms, gap);
    assert_eq!(done.left, [], "残らない: {done:?}");
    assert_eq!(done.chains.len(), 1, "{done:?}");
    assert_eq!(done.chains[0].members, (0..geoms.len()).collect::<Vec<_>>());
    done.chains[0].geom.clone()
}

/// 線の長さ。
fn length(geom: &Geometry) -> f64 {
    match geom {
        Geometry::Line(l) => l.length(),
        Geometry::Arc(a) => a.length(),
        Geometry::Circle(c) => c.radius * TAU,
        Geometry::Polyline(p) => p.length(),
        _ => 0.0,
    }
}

#[test]
fn touching_lines_become_a_polyline_in_the_direction_of_the_first() {
    let shapes = [
        line((10.0, 0.0), (0.0, 0.0)),
        line((10.0, 5.0), (10.0, 0.0)),
        line((10.0, 5.0), (20.0, 5.0)),
    ];
    assert_eq!(
        one(&shapes, 0.0),
        open(&[(20.0, 5.0), (10.0, 5.0), (10.0, 0.0), (0.0, 0.0)])
    );
}

#[test]
fn four_lines_become_a_closed_polyline() {
    let shapes = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((10.0, 5.0), (0.0, 5.0)),
        line((10.0, 5.0), (10.0, 0.0)),
        line((0.0, 5.0), (0.0, 0.0)),
    ];
    assert_eq!(
        one(&shapes, 0.0),
        closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)])
    );
}

/// 重なる線分も接する線分も 1 本。端の座標はもとのまま。
#[test]
fn lines_on_one_line_become_one_line() {
    let shapes = [
        line((0.0, 0.0), (3.0, 1.0)),
        line((9.0, 3.0), (2.4, 0.8)),
        line((9.0, 3.0), (12.0, 4.0)),
        line((3.0, 1.0), (6.0, 2.0)),
    ];
    assert_eq!(one(&shapes, 0.0), line((0.0, 0.0), (12.0, 4.0)));
    let parallel = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((0.0, 0.01), (10.0, 0.01)),
    ];
    assert_eq!(joined(&parallel, 0.0).left, [0, 1]);
}

#[test]
fn arcs_on_one_circle_become_one_arc_or_the_circle() {
    let near = |geom: Geometry, from: f64, to: f64| match geom {
        Geometry::Arc(a) => {
            assert!(eq_angle(a.start_angle, from.to_radians()), "{a:?}");
            assert!(eq_angle(a.end_angle, to.to_radians()), "{a:?}");
        }
        other => panic!("円弧のはず: {other:?}"),
    };
    let a = arc(5.0, 5.0, 10.0, 300.0, 20.0);
    let b = arc(5.0, 5.0, 10.0, 20.0, 170.0);
    let c = arc(5.0, 5.0, 10.0, 280.0, 310.0);
    near(one(&[a.clone(), b.clone()], 0.0), 300.0, 170.0);
    near(one(&[a.clone(), c.clone()], 0.0), 280.0, 20.0);
    near(one(&[c.clone(), b.clone(), a.clone()], 0.0), 280.0, 170.0);
    let d = arc(5.0, 5.0, 10.0, 160.0, 285.0);
    assert_eq!(
        one(&[a, b, c, d], 0.0),
        Geometry::Circle(Circle::new(p(5.0, 5.0), 10.0))
    );
    // 半径が違えば、別の円弧のまま。
    let others = [
        arc(0.0, 0.0, 10.0, 0.0, 90.0),
        arc(0.0, 0.0, 11.0, 90.0, 180.0),
    ];
    assert_eq!(joined(&others, 0.0).left, [0, 1]);
}

/// 角丸つきの四角は、線と円弧から 1 本の閉じたポリラインになる。
#[test]
fn a_rounded_corner_keeps_its_arc() {
    let shapes = [
        line((0.0, 0.0), (8.0, 0.0)),
        arc(8.0, 2.0, 2.0, 270.0, 0.0),
        open(&[(10.0, 2.0), (10.0, 6.0), (0.0, 6.0), (0.0, 0.0)]),
    ];
    let Geometry::Polyline(made) = one(&shapes, 0.0) else {
        panic!("ポリラインのはず");
    };
    assert!(made.closed);
    assert_eq!(made.vertices.len(), 5);
    assert!((made.vertices[1].bulge - (FRAC_PI_2 / 4.0).tan()).abs() < EPS);
}

const EPS: f64 = crate::geom::EPS_LEN;

/// 3 本が集まる所は、つながない。輪に別の線が触れているだけなら、輪は閉じる。
#[test]
fn a_fork_is_left_alone() {
    let star = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((0.0, 0.0), (0.0, 10.0)),
        line((0.0, 0.0), (-7.0, -7.0)),
        line((10.0, 0.0), (10.0, 5.0)),
    ];
    let done = joined(&star, 0.0);
    assert_eq!(done.forks, [p(0.0, 0.0)]);
    assert_eq!(done.left, [1, 2]);
    assert_eq!(done.chains[0].members, [0, 3]);
    // すき間を広く許しても、集まっている端は使わない。
    assert_eq!(joined(&star, 1.0).left, [1, 2]);

    let tailed = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((10.0, 0.0), (10.0, 10.0)),
        line((10.0, 10.0), (0.0, 0.0)),
        // 斜めの辺のまっすぐ先へ出ているが、輪を閉じるほうが先。
        line((0.0, 0.0), (-5.0, -5.0)),
    ];
    let done = joined(&tailed, 0.0);
    assert_eq!(done.chains.len(), 1);
    assert_eq!(done.chains[0].members, [0, 1, 2]);
    assert!(is_closed(&done.chains[0].geom));
    assert_eq!(done.left, [3]);
    assert_eq!(done.forks, [p(0.0, 0.0)]);
}

/// 途中に別の線が当たって切れている線は、まっすぐなほうが 1 本に戻る。
#[test]
fn a_line_broken_at_a_tee_becomes_one_again() {
    let shapes = [
        line((0.0, 0.0), (4.0, 0.0)),
        line((4.0, 0.0), (4.0, 7.0)),
        line((9.0, 0.0), (4.0, 0.0)),
    ];
    let done = joined(&shapes, 0.0);
    assert_eq!(done.chains[0].geom, line((0.0, 0.0), (9.0, 0.0)));
    assert_eq!(done.left, [1]);
}

/// 離れた端は、許すすき間のときだけつなぐ。いちばん広いすき間を許せば、全部つながる。
#[test]
fn gaps_are_told_and_can_be_allowed() {
    let shapes = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((10.0, 0.02), (10.0, 5.0)),
        line((10.0, 5.0), (0.0, 5.0)),
        line((0.0, 5.0), (0.01, 0.01)),
    ];
    let done = joined(&shapes, 0.0);
    assert_eq!(done.apart.len(), 2, "{done:?}");
    let widest = done.widest().expect("離れている").width();
    assert!((widest - 0.02).abs() < EPS);
    assert_eq!(done.chains.len(), 1);
    assert_eq!(done.left, [0]);

    let Geometry::Polyline(room) = one(&shapes, widest) else {
        panic!("ポリラインのはず");
    };
    assert!(room.closed);
    // 角は 2 本の線の出会う所。すき間を埋める短い辺は残らない。
    assert_eq!(room.vertices.len(), 4, "{room:?}");
    assert_eq!(room.vertices[1].point, p(10.0, 0.0));
    assert_eq!(joined(&shapes, widest).bridged.len(), 2);
}

/// すき間は図面の値で比べる。近い相手から先につなぐ。
#[test]
fn the_nearest_end_is_joined_first() {
    let shapes = [
        line((0.0, 0.0), (10.0, 0.0)),
        line((13.0, 1.0), (13.0, 9.0)),
        line((11.0, 0.5), (11.0, -9.0)),
    ];
    let done = joined(&shapes, 2.0);
    assert_eq!(done.chains[0].members, [0, 2]);
    assert_eq!(done.left, [1]);
}

/// まっすぐな線 1 本や、コの字の口は、すき間を広く許しても閉じない。
#[test]
fn a_line_is_never_folded_onto_itself() {
    let line = [line((0.0, 0.0), (10.0, 0.0))];
    let done = joined(&line, 100.0);
    assert_eq!((done.left, done.apart), (vec![0], vec![]));
    // 口の開いたコの字は、離れているとは言わない。
    let mouth = [open(&[(0.0, 0.0), (10.0, 0.0), (10.0, 6.0), (0.0, 6.0)])];
    assert_eq!(joined(&mouth, 0.0).apart, []);
    assert_eq!(joined(&mouth, 7.0).chains.len(), 1);
}

/// 端が重なっている開いたポリラインは、1 本だけでも閉じる。
#[test]
fn a_polyline_whose_ends_meet_is_closed() {
    let loop_ = [open(&[(0.0, 0.0), (10.0, 0.0), (10.0, 6.0), (0.0, 0.0)])];
    assert_eq!(
        one(&loop_, 0.0),
        closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 6.0)])
    );
}

/// 同じ線の続きと、離れた同じ円の円弧も、頂点を残さず 1 つになる。
#[test]
fn a_gap_on_the_same_line_leaves_no_vertex() {
    let dashes = [
        line((0.0, 0.0), (4.0, 0.0)),
        line((5.0, 0.0), (9.0, 0.0)),
        line((14.0, 0.0), (10.0, 0.0)),
    ];
    assert_eq!(one(&dashes, 1.0), line((0.0, 0.0), (14.0, 0.0)));
    let arcs = [
        arc(0.0, 0.0, 10.0, 0.0, 80.0),
        arc(0.0, 0.0, 10.0, 90.0, 300.0),
    ];
    let Geometry::Arc(a) = one(&arcs, 2.0) else {
        panic!("円弧のはず");
    };
    assert!(eq_angle(a.sweep(), 300.0_f64.to_radians()));
}

/// 重なって戻る線はつながない。まったく同じポリラインは 1 本にする。
#[test]
fn copies_and_overlaps_do_not_make_a_folded_line() {
    let l = [(0.0, 0.0), (10.0, 0.0), (10.0, 6.0)];
    let back = [(10.0, 6.0), (10.0, 0.0), (0.0, 0.0)];
    assert_eq!(one(&[open(&l), open(&back)], 0.0), open(&l));
    let over = [open(&l), line((10.0, 6.0), (10.0, 2.0))];
    let done = joined(&over, 0.0);
    assert_eq!(done.left, [0, 1]);
    assert_eq!(done.forks.len(), 1);
}

#[test]
fn shapes_without_ends_are_refused_with_a_reason() {
    assert!(can_join(&closed(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)])).is_err());
    assert!(can_join(&Geometry::Circle(Circle::new(p(0.0, 0.0), 1.0))).is_err());
    assert!(can_join(&line((1.0, 1.0), (1.0, 1.0))).is_err());
    assert!(can_join(&open(&[(0.0, 0.0), (1.0, 0.0)])).is_ok());
    assert!(can_join(&arc(0.0, 0.0, 1.0, 0.0, 90.0)).is_ok());
}

/// ばらして混ぜた線は、長さも形ももとに戻る。遠い座標でも同じ。
#[test]
fn a_scattered_path_comes_back_whole() {
    let mut rng = Lcg::new(129);
    for round in 0..200 {
        let far = [0.0, 5.0e6][round % 2];
        let n = 3 + round % 9;
        let mut at = p(far, far);
        let vertices: Vec<PolyVertex> = (0..n)
            .map(|k| {
                // 自分と交わらないように右へ進む。
                at = p(
                    at.x + rng.next_f64(2.0, 9.0),
                    far + rng.next_f64(-20.0, 20.0),
                );
                let bulge = [0.0, 0.0, rng.next_f64(-0.9, 0.9)][(k + round) % 3];
                PolyVertex::new(at, if k + 1 == n { 0.0 } else { bulge })
            })
            .collect();
        let whole = Polyline::with_bulges(vertices, false);
        let mut parts: Vec<Geometry> = whole
            .segments()
            .map(|s| match s {
                Segment::Line(l) => Geometry::Line(l),
                Segment::Arc(a) => Geometry::Arc(a.to_arc().expect("円弧")),
            })
            .collect();
        for i in (1..parts.len()).rev() {
            let j = usize::try_from(rng.next_u32()).expect("入る") % (i + 1);
            parts.swap(i, j);
        }
        let made = one(&parts, 0.0);
        let Geometry::Polyline(made) = &made else {
            panic!("ポリラインのはず: {made:?}");
        };
        assert_eq!(made.vertices.len(), n);
        let same = |q: &Polyline| {
            q.vertices
                .iter()
                .zip(&whole.vertices)
                .all(|(a, b)| a.point.dist(b.point) < 0.001 && (a.bulge - b.bulge).abs() < 0.001)
        };
        assert!(same(made) || same(&made.reversed()), "{round}: {made:?}");
    }
}

/// 数え方の違う同じ答え: 案内したいちばん広い所まで許すと、案内した数だけつながって、残りは無い。
#[test]
fn allowing_the_widest_gap_joins_what_was_told() {
    let mut rng = Lcg::new(7);
    let mut told = 0;
    for _ in 0..200 {
        let mut at = p(0.0, 0.0);
        let parts: Vec<Geometry> = (0..12)
            .map(|_| {
                let from = at + Vec2::new(rng.next_f64(-1.0, 1.0), rng.next_f64(-1.0, 1.0));
                at = from + Vec2::new(rng.next_f64(-9.0, 9.0), rng.next_f64(1.0, 9.0));
                line((from.x, from.y), (at.x, at.y))
            })
            .collect();
        let first = join_by(&parts, Allowance::default());
        let Some(widest) = first.widest() else {
            continue;
        };
        told += first.apart.len();
        let done = join_by(&parts, Allowance::slight(widest.width()));
        assert_eq!(done.apart, [], "{done:?}");
        assert_eq!(done.bridged, first.apart);
        assert!(done.chains.iter().all(|c| length(&c.geom) > 0.0));
    }
    assert!(told > 300, "前提: たくさん見つかる（{told}）");
}

/// 部屋の 5 辺（下の辺は切れている）、切れ目に当たる仕切り、右上の角に触れる外の壁。
fn room() -> Vec<Geometry> {
    vec![
        line((0.0, 0.0), (5.0, 0.0)),
        line((5.0, 0.0), (10.0, 0.0)),
        line((10.0, 0.0), (10.0, 10.0)),
        line((10.0, 10.0), (0.0, 10.0)),
        line((0.0, 10.0), (0.0, 0.0)),
        line((5.0, 0.0), (5.0, 4.0)),
        line((10.0, 10.0), (15.0, 13.0)),
    ]
}

/// 並べ替えて、もとの番号で見た答え。まとまり（番号・閉じたか）と、離れている所・集まる所の数。
fn answer(
    geoms: &[Geometry],
    order: &[usize],
    gap: Allowance,
) -> (Vec<(Vec<usize>, bool)>, [usize; 3]) {
    let shuffled: Vec<Geometry> = order.iter().map(|i| geoms[*i].clone()).collect();
    let done = join_by(&shuffled, gap);
    let mut chains: Vec<(Vec<usize>, bool)> = done
        .chains
        .iter()
        .map(|c| {
            let mut members: Vec<usize> = c.members.iter().map(|k| order[*k]).collect();
            members.sort_unstable();
            (members, is_closed(&c.geom))
        })
        .collect();
    chains.sort();
    let counts = [done.apart.len(), done.bridged.len(), done.forks.len()];
    (chains, counts)
}

/// 選んだ順・描いた順で、つながり方が変わらない。
#[test]
fn the_order_of_the_shapes_does_not_matter() {
    // 右の壁が、角を越えてまっすぐ続いている。それでも輪を閉じるほうが先。
    let mut long_wall = room();
    long_wall[6] = line((10.0, 10.0), (10.0, 15.0));
    // 2 部屋の外周は、仕切りの両端をまっすぐ通り抜けて閉じる。
    let two_rooms = vec![
        line((0.0, 0.0), (5.0, 0.0)),
        line((5.0, 0.0), (10.0, 0.0)),
        line((10.0, 0.0), (10.0, 6.0)),
        line((10.0, 6.0), (5.0, 6.0)),
        line((5.0, 6.0), (0.0, 6.0)),
        line((0.0, 6.0), (0.0, 0.0)),
        line((5.0, 0.0), (5.0, 6.0)),
    ];
    // 同じ幅だけ離れて並ぶ端。どちらとつなぐかも、並び順で決めない。
    let comb: Vec<Geometry> = (0..7)
        .map(|i| line((f64::from(i), 0.0), (f64::from(i), 20.0)))
        .collect();
    // 重なって戻る線と、同じ向きへまっすぐ続く相手が 2 つある所。
    let doubled = vec![
        line((0.0, 0.0), (5.0, 0.0)),
        open(&[(5.0, 0.0), (9.0, 0.0), (9.0, 3.0)]),
        open(&[(5.0, 0.0), (8.0, 0.0), (8.0, -3.0)]),
        line((0.0, 0.0), (0.0, 5.0)),
    ];
    let ring = |members: &[usize]| Some((members.to_vec(), true));
    let mut rng = Lcg::new(131);
    for (name, shapes, gap, closed) in [
        ("部屋", room(), Allowance::default(), ring(&[0, 1, 2, 3, 4])),
        ("離れた先も", room(), Allowance::any(20.0), None),
        (
            "長い壁",
            long_wall,
            Allowance::default(),
            ring(&[0, 1, 2, 3, 4]),
        ),
        (
            "2 部屋",
            two_rooms,
            Allowance::default(),
            ring(&[0, 1, 2, 3, 4, 5]),
        ),
        ("くし", comb.clone(), Allowance::any(1.0), None),
        ("くしの案内", comb, Allowance::default(), None),
        ("重なり", doubled, Allowance::default(), None),
    ] {
        let mut order: Vec<usize> = (0..shapes.len()).collect();
        let expected = answer(&shapes, &order, gap);
        if let Some(ring) = closed {
            assert_eq!(expected.0, [ring], "{name}");
        }
        for round in 0..300 {
            for i in (1..order.len()).rev() {
                let j = usize::try_from(rng.next_u32()).expect("入る") % (i + 1);
                order.swap(i, j);
            }
            let turned: Vec<Geometry> = shapes
                .iter()
                .map(|g| match g {
                    Geometry::Line(l) if rng.next_u32() % 2 == 0 => {
                        Geometry::Line(Line::new(l.b, l.a))
                    }
                    other => other.clone(),
                })
                .collect();
            let found = answer(&turned, &order, gap);
            assert_eq!(found, expected, "{name} {round}: {order:?}");
        }
    }
}

/// もともと離れている端（仕切りの先と外の壁の先）は、数えも、わずかなすき間を許したときにつなぎもしない。
/// 幅を決めて許したときだけつなぐ。
#[test]
fn ends_far_apart_are_not_counted_as_gaps() {
    let shapes = room();
    assert_eq!(join_by(&shapes, Allowance::default()).apart, []);
    assert_eq!(join_by(&shapes, Allowance::slight(20.0)).left, [5, 6]);
    assert_eq!(joined(&shapes, 20.0).bridged.len(), 1);
    // 境目は、短いほうの線の 1/10。
    for (gap, counted) in [(0.39, 1), (0.41, 0)] {
        let pair = [
            line((0.0, 0.0), (90.0, 0.0)),
            line((90.0, gap), (90.0, gap + 4.0)),
        ];
        let told = join_by(&pair, Allowance::default()).apart.len();
        assert_eq!(told, counted, "{gap}");
    }
}

/// 円弧の辺 1 つだけの線は、すき間をまっすぐ結んで閉じる。閉じようの無い線は、もとのまま残す。
#[test]
fn a_single_arc_edge_is_closed_with_a_straight_one() {
    let sweep = 350.0_f64.to_radians();
    let (from, to) = (p(10.0, 0.0), p(10.0 * sweep.cos(), 10.0 * sweep.sin()));
    let edge = PolyVertex::new(from, (sweep / 4.0).tan());
    let arc = Polyline::with_bulges(vec![edge, PolyVertex::from(to)], false);
    let shapes = [Geometry::Polyline(arc.clone())];
    let told = join_by(&shapes, Allowance::default());
    assert_eq!(told.left, [0]);
    let gap = told.widest().expect("離れている").width();
    let done = join_by(&shapes, Allowance::slight(gap));
    assert_eq!(done.left, []);
    let made = &done.chains[0].geom;
    assert!(is_closed(made), "{made:?}");
    assert!((length(made) - arc.length() - gap).abs() < EPS);

    let needle = [open(&[(0.0, 0.0), (10.0, 0.0), (0.0, 0.0)])];
    let done = joined(&needle, 0.0);
    assert_eq!((done.left.len(), done.chains.len()), (1, 0));
}

/// 何万本でも、総当たりにならない。
#[test]
fn tens_of_thousands_of_lines_do_not_freeze() {
    let n = if cfg!(debug_assertions) {
        20_000
    } else {
        100_000
    };
    let zigzag: Vec<Point2> = (0..=n).map(|i| p(f64::from(i), f64::from(i % 2))).collect();
    let parts: Vec<Geometry> = zigzag
        .windows(2)
        .map(|w| Geometry::Line(Line::new(w[0], w[1])))
        .collect();
    // 1 つずつ測る。総当たりなら、どれも 40 秒より長くかかる。
    let timed = |name: &str, shapes: &[Geometry]| {
        let started = std::time::Instant::now();
        let done = joined(shapes, 0.0);
        let took = started.elapsed();
        assert!(took.as_secs() < 30, "{name}: {took:?}");
        done
    };
    assert_eq!(timed("つながった線", &parts).chains.len(), 1);
    // ばらばらの線でも。
    let lone: Vec<Geometry> = (0..n)
        .map(|i| {
            let (x, y) = (f64::from(i % 200) * 10.0, f64::from(i / 200) * 10.0);
            line((x, y), (x + 3.0, y + 1.0))
        })
        .collect();
    assert_eq!(timed("ばらばらの線", &lone).left.len(), parts.len());
    // 同じ所に集まっていても: 重なった線・1 点に集まる線・斜めの平行線・破線。
    let at = |i: i32, x: f64, y: f64| p(f64::from(i) * x, f64::from(i) * y);
    let pile = |line: &dyn Fn(i32) -> Line| -> Vec<Geometry> {
        (0..n).map(|i| Geometry::Line(line(i))).collect()
    };
    let far = Vec2::new(1000.0 * f64::from(n), 1000.0 * f64::from(n));
    let same = pile(&|i| Line::new(at(i, 1.0, 1.0), at(i, 1.0, 1.0) + far));
    assert_eq!(timed("重なった線", &same).chains.len(), 1);
    let star = pile(&|i| {
        let turn = TAU * f64::from(i) / f64::from(n);
        Line::new(p(0.0, 0.0), p(turn.cos() * 1.0e5, turn.sin() * 1.0e5))
    });
    assert_eq!(timed("1 点に集まる線", &star).forks.len(), 1);
    let slanted = pile(&|i| Line::new(at(i, 1.0, 0.0), at(i, 1.0, 0.0) + far));
    assert_eq!(timed("斜めの平行線", &slanted).left.len(), parts.len());
    let dashes = pile(&|i| Line::new(at(i, 3.0, 1.0), at(i, 3.0, 1.0) + Vec2::new(1.5, 0.5)));
    assert_eq!(timed("破線", &dashes).left.len(), parts.len());
}
