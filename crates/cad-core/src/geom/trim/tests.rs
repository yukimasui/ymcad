//! 切る・伸ばすのテスト。
//!
//! 乱数のテストは、図形を細かい折れ線に割って、線分どうしの交わりだけで求めた答えと比べる。本体の式
//! （円周の 2 次式・ふくらみ・長さから角度への換算）を 1 つも使わない。

mod by_points;

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::*;
use crate::component::DefinitionTable;
use crate::geom::test_util::{folded, pick, random_polyline};
use crate::geom::tolerance::eq_len;
use crate::geom::{Arc, Circle, Line, PolyVertex, Polyline, Vec2, Xline};
use crate::snap::test_util::Lcg;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Line(Line::new(p(x0, y0), p(x1, y1)))
}

fn circle(x: f64, y: f64, r: f64) -> Geometry {
    Geometry::Circle(Circle::new(p(x, y), r))
}

fn edges(geoms: &[Geometry]) -> Vec<Edge<'_>> {
    let defs = DefinitionTable::new();
    let edge = |geom: &'_ Geometry| geom.bbox(&defs);
    geoms
        .iter()
        .map(|geom| Edge {
            geom,
            bounds: edge(geom),
        })
        .collect()
}

fn cut(target: &Geometry, others: &[Geometry], at: Point2) -> Result<Trimmed> {
    trim(target, edges(others), &[at])
}

fn grow(target: &Geometry, others: &[Geometry], at: Point2) -> Result<Extended> {
    extend(target, edges(others), &[at])
}

fn length(geom: &Geometry) -> f64 {
    match geom {
        Geometry::Line(l) => l.length(),
        Geometry::Circle(c) => TAU * c.radius,
        Geometry::Arc(a) => a.length(),
        Geometry::Polyline(p) => p.length(),
        other => panic!("長さの無い図形: {other:?}"),
    }
}

/// 両端。
fn ends(geom: &Geometry) -> (Point2, Point2) {
    match geom {
        Geometry::Line(l) => (l.a, l.b),
        Geometry::Arc(a) => (a.start_point(), a.end_point()),
        Geometry::Polyline(p) if !p.closed => {
            (p.vertices[0].point, p.vertices[p.vertices.len() - 1].point)
        }
        other => panic!("端の無い図形: {other:?}"),
    }
}

// ---- 線分 --------------------------------------------------------------------

#[test]
fn a_line_loses_the_part_between_two_edges() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    let others = [line(3.0, -1.0, 3.0, 1.0), line(7.0, -1.0, 7.0, 1.0)];
    let r = cut(&target, &others, p(5.0, 0.0)).unwrap();
    assert_eq!(
        r.kept,
        [line(0.0, 0.0, 3.0, 0.0), line(7.0, 0.0, 10.0, 0.0)]
    );
    assert_eq!(r.removed, [line(3.0, 0.0, 7.0, 0.0)]);
    let r = cut(&target, &others, p(1.0, 0.0)).unwrap();
    assert_eq!(r.kept, [line(3.0, 0.0, 10.0, 0.0)]);
}

#[test]
fn nothing_crosses_nothing_is_cut() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    assert_eq!(cut(&target, &[], p(5.0, 0.0)), Err(NO_CROSSING));
    // 平行・重なって走る線は、切る所にならない。
    let along = [line(0.0, 5.0, 10.0, 5.0), line(2.0, 0.0, 6.0, 0.0)];
    assert_eq!(cut(&target, &along, p(5.0, 0.0)), Err(NO_CROSSING));
}

/// 端の上だけで交わる線は、全部消える（#69 の 5）。
#[test]
fn a_line_that_only_meets_at_its_ends_vanishes() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    let others = [line(0.0, -5.0, 0.0, 5.0), line(10.0, 0.0, 10.0, 5.0)];
    let r = cut(&target, &others, p(5.0, 0.0)).unwrap();
    assert!(r.kept.is_empty());
    assert_eq!(r.removed, [target]);
}

/// 端のごく近くで交わっても、極小の断片を残さない。消える部分にも同じ形が出る（#69 の 7）。
#[test]
fn no_sliver_is_left_at_an_end() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    let near = 0.5 * crate::geom::EPS_LEN;
    let others = [line(near, -5.0, near, 5.0), line(4.0, -5.0, 4.0, 5.0)];
    let r = cut(&target, &others, p(2.0, 0.0)).unwrap();
    assert_eq!(r.kept, [line(4.0, 0.0, 10.0, 0.0)]);
    assert_eq!(r.removed, [line(0.0, 0.0, 4.0, 0.0)]);
}

/// 許容誤差は長さで決まる。とても長い線の上の近い 2 点を 1 つにまとめず、とても短い線も切れる。
#[test]
fn very_long_and_very_short_lines_are_compared_by_length() {
    let long = line(0.0, 0.0, 1.0e7, 0.0);
    let others = [
        line(500.0, -1.0, 500.0, 1.0),
        line(500.01, -1.0, 500.01, 1.0),
    ];
    let r = cut(&long, &others, p(500.005, 0.0)).unwrap();
    assert_eq!(r.kept.len(), 2);
    assert!((length(&r.removed[0]) - 0.01).abs() < 0.0001);

    let u = 0.00001;
    let short = line(0.0, 0.0, 10.0 * u, 0.0);
    let others = [line(3.0 * u, -u, 3.0 * u, u), line(7.0 * u, -u, 7.0 * u, u)];
    let r = cut(&short, &others, p(5.0 * u, 0.0)).unwrap();
    assert_eq!(r.kept.len(), 2);
    assert!(eq_len(length(&r.removed[0]), 4.0 * u));
}

/// 何か所を指しても、区切り方は切る前の形で決まる。指した順では変わらない。
#[test]
fn several_parts_go_at_once() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    let others: Vec<Geometry> = [2.0, 4.0, 6.0, 8.0].map(|x| line(x, -1.0, x, 1.0)).into();
    let r = trim(
        &target,
        edges(&others),
        &[p(7.0, 0.0), p(3.0, 0.0), p(1.0, 0.0)],
    )
    .unwrap();
    assert_eq!(
        r.kept,
        [line(4.0, 0.0, 6.0, 0.0), line(8.0, 0.0, 10.0, 0.0)]
    );
    assert_eq!(
        r.removed,
        [line(0.0, 0.0, 4.0, 0.0), line(6.0, 0.0, 8.0, 0.0)]
    );
}

// ---- 円・円弧 ------------------------------------------------------------------

#[test]
fn a_circle_needs_two_crossings_and_becomes_an_arc() {
    let target = circle(0.0, 0.0, 5.0);
    let one = [line(0.0, 0.0, 10.0, 0.0)];
    assert_eq!(cut(&target, &one, p(0.0, 5.0)), Err(ONE_CROSSING));

    let across = [line(-10.0, 0.0, 10.0, 0.0)];
    let r = cut(&target, &across, p(0.0, 5.0)).unwrap();
    let [Geometry::Arc(left)] = r.kept[..] else {
        panic!("円弧になる: {:?}", r.kept)
    };
    assert_eq!((left.center, left.radius), (p(0.0, 0.0), 5.0));
    assert!(left.mid_point().eq_tol(p(0.0, -5.0)), "下半分が残る");
    assert!(eq_len(left.sweep(), PI));
}

/// 円の継ぎ目（右端）をまたぐ部分も、1 つの円弧として残る・消える。
#[test]
fn the_seam_of_a_circle_does_not_show() {
    let target = circle(0.0, 0.0, 5.0);
    let across = [line(3.0, -10.0, 3.0, 10.0)];
    for at in [p(5.0, 0.0), p(-5.0, 0.0)] {
        let r = cut(&target, &across, at).unwrap();
        assert_eq!((r.kept.len(), r.removed.len()), (1, 1));
        assert!(r.removed[0].dist_to(&DefinitionTable::new(), at) < 0.001);
    }
}

#[test]
fn an_arc_is_cut_and_keeps_its_far_end() {
    let target = Geometry::Arc(Arc::new(p(0.0, 0.0), 5.0, 0.0, PI));
    let others = [line(0.0, 0.0, 0.0, 10.0)];
    let r = cut(&target, &others, p(5.0, 1.0)).unwrap();
    let [Geometry::Arc(a)] = r.kept[..] else {
        panic!("円弧のまま")
    };
    assert!(eq_len(a.start_angle, FRAC_PI_2));
    assert_eq!(a.end_angle, PI, "切っていない端は 1 ビットも動かない");
}

// ---- ポリライン ------------------------------------------------------------------

/// 半径の大きい円弧の端や、円の近い 2 か所で切っても、短すぎる切れ端が 1 周の円に化けない。
#[test]
fn a_tiny_piece_of_a_huge_arc_never_becomes_a_circle() {
    let mut rng = Lcg::new(8);
    let mut slivers = 0;
    for n in 0..3000 {
        let radius = [1.0e5, 1.0e6, 1.0e7][n % 3];
        let from = rng.next_f64(0.0, TAU);
        let to = from + rng.next_f64(0.3, 5.0);
        let near = rng.next_f64(0.0, 5.0) * crate::geom::EPS_ANGLE;
        let spoke = |a: f64| {
            let out = Vec2::polar(a, radius);
            Geometry::Line(Line::new(
                Point2::ORIGIN + out * 0.5,
                Point2::ORIGIN + out * 1.5,
            ))
        };
        let far = Point2::ORIGIN + Vec2::polar(from + 0.2, radius);
        let arc = Geometry::Arc(Arc::new(Point2::ORIGIN, radius, from, to));
        let circle = circle(0.0, 0.0, radius);
        for (target, others) in [
            (&arc, vec![spoke(from + near)]),
            (&circle, vec![spoke(from), spoke(from + near)]),
        ] {
            let Ok(r) = cut(target, &others, far) else {
                continue;
            };
            slivers += usize::from(!r.kept.is_empty());
            let total: f64 = r.kept.iter().chain(&r.removed).map(length).sum();
            let error = (total - length(target)).abs() / radius;
            assert!(error < 0.000_001, "{n}: {error} {r:?}");
        }
    }
    assert!(slivers > 500, "切れ端が残った回数: {slivers}");
}

/// 閉じた形は、切った所から開いた 1 本になる。角はそのまま残る。
#[test]
fn a_rectangle_opens_where_it_is_cut() {
    let target = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(10.0, 6.0)));
    let others = [line(3.0, -1.0, 3.0, 1.0), line(7.0, -1.0, 7.0, 1.0)];
    let r = cut(&target, &others, p(5.0, 0.0)).unwrap();
    let around = [
        p(7.0, 0.0),
        p(10.0, 0.0),
        p(10.0, 6.0),
        p(0.0, 6.0),
        p(0.0, 0.0),
        p(3.0, 0.0),
    ];
    assert_eq!(
        r.kept,
        [Geometry::Polyline(Polyline::new(around.into(), false))]
    );
    assert_eq!(cut(&target, &others[..1], p(5.0, 0.0)), Err(ONE_CROSSING));
}

/// 角丸のつなぎ目（接している所）を、交わりと取り違えない。遠い原点でも同じ。
#[test]
fn tangent_joints_are_not_crossings() {
    for origin in [p(0.0, 0.0), p(1.0e6, -2.0e6)] {
        for radius in [0.5, 7.3, 30.0] {
            let corner = origin + Vec2::new(131.7, 83.1);
            let rounded = Polyline::rounded_rectangle(origin, corner, radius).unwrap();
            // ふくらみが 6 桁に丸められた角丸（DXF から読んだもの）。直線と弧が、ごくわずかに食い込む。
            let mut coarse = rounded.clone();
            for v in coarse.vertices.iter_mut().filter(|v| v.bulge != 0.0) {
                v.bulge = 0.414_214;
            }
            for shape in [
                coarse,
                rounded.clone(),
                rounded.reversed(),
                Polyline::with_bulges(rounded.vertices.clone(), false),
            ] {
                let path = Path::of(&Geometry::Polyline(shape)).unwrap();
                assert_eq!(path.cuts([]), Vec::<f64>::new());
            }
        }
    }
    // 同じ円を分けただけの区間どうしも。
    let halves = vec![
        PolyVertex::new(p(0.1, 0.2), 0.3),
        PolyVertex::new(p(3.3, 0.2), 0.3),
    ];
    let lens = Geometry::Polyline(Polyline::with_bulges(halves, true));
    assert_eq!(Path::of(&lens).unwrap().cuts([]), Vec::<f64>::new());
}

/// 自分と交わる所でも切れる。8 の字の片方の輪だけが消える。
#[test]
fn a_polyline_is_cut_where_it_crosses_itself() {
    let loops = vec![p(0.0, 0.0), p(10.0, 10.0), p(10.0, 0.0), p(0.0, 10.0)];
    let open = Geometry::Polyline(Polyline::new(loops, false));
    let r = cut(&open, &[], p(10.0, 5.0)).unwrap();
    assert_eq!(r.kept.len(), 2);
    let (_, end) = ends(&r.kept[0]);
    assert!(end.eq_tol(p(5.0, 5.0)));
}

/// 線分 1 本ぶんになっても、ポリラインのまま。
#[test]
fn a_single_segment_left_of_a_polyline_is_still_a_polyline() {
    let bent = Geometry::Polyline(Polyline::new(
        vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)],
        false,
    ));
    let others = [line(4.0, -1.0, 4.0, 1.0)];
    let r = cut(&bent, &others, p(10.0, 5.0)).unwrap();
    let left = Polyline::new(vec![p(0.0, 0.0), p(4.0, 0.0)], false);
    assert_eq!(r.kept, [Geometry::Polyline(left)]);
}

/// 頂点の上を斜めに通る線でも、1 か所で切れる。
#[test]
fn an_edge_through_a_vertex_cuts_once() {
    let bent = Geometry::Polyline(Polyline::new(
        vec![p(0.0, 0.0), p(10.0, 0.0), p(20.0, 3.0)],
        false,
    ));
    let others = [line(0.0, -1.0, 20.0, 1.0)];
    let r = cut(&bent, &others, p(1.0, 0.0)).unwrap();
    let left = Polyline::new(vec![p(10.0, 0.0), p(20.0, 3.0)], false);
    assert_eq!(r.kept, [Geometry::Polyline(left)]);
}

/// 6 桁に丸めた線が矩形の角をかすめても、頂点の無いポリラインを作らない。角は何番目の頂点でも同じ。
#[test]
fn a_line_grazing_a_corner_never_leaves_an_empty_polyline() {
    let mut rng = Lcg::new(4);
    let round = |v: f64| (v * 1.0e6).round() / 1.0e6;
    let mut refused = 0;
    for n in 0..4000 {
        let far = [100.0, 1.0e6, 3.0e6][n % 3];
        let mut at = |lo: f64, hi: f64| rng.next_f64(lo, hi);
        let (x, y) = (round(far + at(0.0, 50.0)), round(far + at(0.0, 50.0)));
        let (l, m) = (at(5.0, 50.0), at(5.0, 50.0));
        let graze = line(round(x - l), round(y + l), round(x + m), round(y - m));
        let mut corners = vec![
            p(x, y),
            p(x + 60.0, y),
            p(x + 60.0, y + 60.0),
            p(x, y + 60.0),
        ];
        corners.rotate_left(n % 4);
        let room = Geometry::Polyline(Polyline::new(corners, true));
        // かすめる線だけ。角で 1 回しか切れないなら断り、2 回切れるなら（極小でも）線が残る。
        let alone = match cut(&room, std::slice::from_ref(&graze), p(x + 30.0, y)) {
            Err(e) => {
                assert!(matches!(e, NO_CROSSING | ONE_CROSSING), "{n}: {e}");
                refused += usize::from(e == ONE_CROSSING);
                None
            }
            Ok(r) => Some(r),
        };
        // 反対の角の近くをもう 1 本が横切れば、必ず 2 つに分かれる。
        let other = line(x + 30.0, y + 70.0, x + 70.0, y + 30.0);
        let both = cut(&room, &[graze, other], p(x + 30.0, y)).unwrap();
        for r in [Some(both), alone].into_iter().flatten() {
            assert!(!r.kept.is_empty(), "{n}");
            let all = || r.kept.iter().chain(&r.removed);
            for part in all() {
                let ok = part.validate();
                ok.unwrap_or_else(|e| panic!("{n}: {e} {part:?}"));
            }
            let total: f64 = all().map(length).sum();
            assert!((total - 240.0).abs() < 0.0001, "{n}: {total}");
        }
    }
    assert!(refused > 300, "角で 1 回だけ切れた回数: {refused}");
}

/// 部屋の角をごくわずかにかすめる線は、角で 1 回切ったことになり、見えない切れ端を残さない。始点の角でも同じ。
#[test]
fn a_graze_too_small_to_see_cuts_once() {
    for turn in 0..4 {
        let mut corners = vec![
            p(0.0, 0.0),
            p(3600.0, 0.0),
            p(3600.0, 2700.0),
            p(0.0, 2700.0),
        ];
        corners.rotate_left(turn);
        let room = Geometry::Polyline(Polyline::new(corners, true));
        let graze = |by: f64| line(-100.0, 100.0 + by, 100.0 + by, -100.0);
        let tiny = [graze(0.000_001), line(1800.0, -9.0, 1800.0, 9.0)];
        let bottom = [p(900.0, 0.0)];
        let made = trim(&room, edges(&tiny), &bottom).unwrap();
        assert_eq!((made.kept.len(), made.removed.len()), (1, 1), "{turn}");
        assert_eq!(length(&made.removed[0]), 1800.0, "{turn}");
        // 角の両側を消しても、切れ端は残らない。
        let sides = [p(900.0, 0.0), p(0.0, 900.0)];
        let across = [
            tiny[0].clone(),
            tiny[1].clone(),
            line(-9.0, 1800.0, 9.0, 1800.0),
        ];
        let made = trim(&room, edges(&across), &sides).unwrap();
        assert_eq!(made.kept.len(), 1, "{turn} {:?}", made.kept);
        assert_eq!(cut(&room, &tiny[..1], bottom[0]), Err(ONE_CROSSING));
        // 目に見える大きさなら、角の切れ端も残る。
        let seen = [graze(1.0), tiny[1].clone(), across[2].clone()];
        let made = trim(&room, edges(&seen), &sides).unwrap();
        assert_eq!(made.kept.len(), 2, "{turn}");
    }
}

/// 片方の辺に対して急な線では、切り口の 1 つが角とちょうど同じ所になる。どちらの辺に対して急でも、切れ端は残らない。
#[test]
fn a_steep_graze_cuts_once_too() {
    for (turn, is_upright, far) in [0, 1, 2, 3]
        .into_iter()
        .flat_map(|turn| [(turn, true), (turn, false)])
        .flat_map(|(turn, up)| [0.000_000_1, 0.000_001, 0.000_01].map(|far| (turn, up, far)))
    {
        let mut corners = vec![
            p(0.0, 0.0),
            p(3600.0, 0.0),
            p(3600.0, 2700.0),
            p(0.0, 2700.0),
        ];
        corners.rotate_left(turn);
        let room = Geometry::Polyline(Polyline::new(corners, true));
        // 片方の辺とは角から `near`、もう片方とは `far` の所で交わる。
        let near = 0.000_000_000_2;
        let long = 100.0 / far;
        let (a, b) = ((near * (1.0 + long), -100.0), (-near * long, 100.0 + far));
        let graze = if is_upright {
            line(a.0, a.1, b.0, b.1)
        } else {
            line(a.1, a.0, b.1, b.0)
        };
        let across = [
            graze,
            line(1800.0, -9.0, 1800.0, 9.0),
            line(-9.0, 1800.0, 9.0, 1800.0),
        ];
        let sides = [p(900.0, 0.0), p(0.0, 900.0)];
        let made = trim(&room, edges(&across), &sides).unwrap();
        let what = format!("{turn} {is_upright} {far} {:?}", made.kept);
        assert_eq!(made.kept.len(), 1, "{what}");
    }
}

/// 始点と終点が重なった「開いた」ポリラインは、閉じた形と同じに切れる。1 回のクリックで全部は消えない。
#[test]
fn an_open_polyline_that_returns_to_its_start_is_a_ring() {
    let corners = [
        (0.0, 0.0, 0.0),
        (10.0, 0.0, 1.0),
        (10.0, 10.0, 0.0),
        (0.0, 10.0, 0.0),
        (0.0, 0.0, 0.0),
    ];
    let vertices = corners.map(|(x, y, b)| PolyVertex::new(p(x, y), b));
    let room = Geometry::Polyline(Polyline::with_bulges(vertices.into(), false));
    assert_eq!(cut(&room, &[], p(5.0, 0.0)), Err(NO_CROSSING));
    // 始点の角で触れる壁が 1 本あるだけでも、消えない。
    let wall = line(-5.0, 0.0, 0.0, 0.0);
    assert_eq!(
        cut(&room, std::slice::from_ref(&wall), p(5.0, 0.0)),
        Err(ONE_CROSSING)
    );
    assert_eq!(grow(&room, &[wall], p(5.0, 0.0)), Err(NO_END));

    let others = [line(3.0, -1.0, 3.0, 1.0), line(7.0, -1.0, 7.0, 1.0)];
    let r = cut(&room, &others, p(5.0, 0.0)).unwrap();
    assert_eq!(r.kept.len(), 1, "継ぎ目で 2 つに分かれない: {r:?}");
    assert_eq!(ends(&r.kept[0]), (p(7.0, 0.0), p(3.0, 0.0)));
}

#[test]
fn other_kinds_say_why_they_cannot_be_cut() {
    let endless = Geometry::Xline(Xline::horizontal(p(0.0, 0.0)));
    let others = [line(3.0, -1.0, 3.0, 1.0)];
    assert!(cut(&endless, &others, p(0.0, 0.0)).is_err());
    assert!(grow(&endless, &others, p(0.0, 0.0)).is_err());
    assert_eq!(
        grow(&circle(0.0, 0.0, 5.0), &others, p(5.0, 0.0)),
        Err(NO_END)
    );
}

// ---- 伸ばす ----------------------------------------------------------------------

#[test]
fn a_line_grows_to_the_nearest_edge_on_the_clicked_side() {
    let target = line(0.0, 0.0, 5.0, 0.0);
    let others = [
        line(12.0, -1.0, 12.0, 1.0),
        line(8.0, -1.0, 8.0, 1.0),
        circle(-10.0, 0.0, 3.0),
        // 線分の途中を横切るものは、先に無い。
        line(2.0, -1.0, 2.0, 1.0),
    ];
    let r = grow(&target, &others, p(4.0, 0.0)).unwrap();
    assert_eq!(r.geom, line(0.0, 0.0, 8.0, 0.0));
    assert_eq!(r.added, [line(5.0, 0.0, 8.0, 0.0)]);
    let r = grow(&target, &others, p(1.0, 0.0)).unwrap();
    assert_eq!(r.geom, line(-7.0, 0.0, 5.0, 0.0));
    assert_eq!(grow(&target, &others[3..], p(4.0, 0.0)), Err(NOTHING_AHEAD));
    // 両側をなぞれば、両側が伸びる。
    let r = extend(&target, edges(&others), &[p(1.0, 0.0), p(4.0, 0.0)]).unwrap();
    assert_eq!(r.geom, line(-7.0, 0.0, 8.0, 0.0));
}

#[test]
fn an_arc_grows_along_its_circle_but_never_all_the_way_round() {
    let target = Geometry::Arc(Arc::new(p(0.0, 0.0), 5.0, 0.0, FRAC_PI_2));
    let others = [line(-10.0, 0.0, -1.0, 0.0)];
    let r = grow(&target, &others, p(0.0, 5.0)).unwrap();
    let Geometry::Arc(a) = r.geom else {
        panic!("円弧のまま")
    };
    assert_eq!(a.start_angle, 0.0);
    assert!(eq_len(a.end_angle, PI));
    // 始点の側は、逆に回って同じ所に着く。
    let r = grow(&target, &others, p(5.0, 0.1)).unwrap();
    let Geometry::Arc(a) = r.geom else {
        panic!("円弧のまま")
    };
    assert!(eq_len(a.sweep(), 1.5 * PI));
    // 自分の上でしか交わらない線には届かない。
    let inside = [line(0.0, 0.0, 9.0, 9.0)];
    assert_eq!(grow(&target, &inside, p(0.0, 5.0)), Err(NOTHING_AHEAD));
}

#[test]
fn the_end_segment_of_a_polyline_grows() {
    let half_turn = vec![
        PolyVertex::new(p(0.0, 0.0), 0.0),
        PolyVertex::new(p(10.0, 0.0), (PI / 8.0).tan()),
        PolyVertex::new(p(15.0, 5.0), 0.0),
    ];
    let target = Geometry::Polyline(Polyline::with_bulges(half_turn, false));
    let others = [line(10.0, 8.0, 10.0, 12.0), line(-4.0, -1.0, -4.0, 1.0)];
    let r = grow(&target, &others, p(15.0, 5.0)).unwrap();
    let Geometry::Polyline(grown) = &r.geom else {
        panic!("ポリラインのまま")
    };
    assert!(grown.vertices[2].point.eq_tol(p(10.0, 10.0)));
    assert!(eq_len(grown.vertices[1].bulge, 1.0), "半円になる");
    let r = grow(&target, &others, p(1.0, 0.0)).unwrap();
    assert_eq!(ends(&r.geom).0, p(-4.0, 0.0));
}

/// 自分のほかの区間にも届く。
#[test]
fn a_polyline_can_grow_to_itself() {
    let hook = vec![
        p(0.0, 0.0),
        p(10.0, 0.0),
        p(10.0, 5.0),
        p(3.0, 5.0),
        p(3.0, 2.0),
    ];
    let target = Geometry::Polyline(Polyline::new(hook, false));
    let r = grow(&target, &[], p(3.0, 2.0)).unwrap();
    assert_eq!(ends(&r.geom).1, p(3.0, 0.0));
}

// ---- 横切った所 ------------------------------------------------------------------

#[test]
fn a_stroke_finds_every_crossing() {
    let (a, b) = (p(-10.0, 1.0), p(10.0, 1.0));
    let hits = crossings(&circle(0.0, 0.0, 5.0), a, b);
    assert_eq!(hits.len(), 2);
    assert!(crossings(&circle(0.0, 9.0, 5.0), a, b).is_empty());
    assert!(crossings(&Geometry::Xline(Xline::vertical(p(0.0, 0.0))), a, b).is_empty());
}

// ---- 折れ線で作った独立な答えと比べる ------------------------------------------------

/// 円弧の区間を割る深さ（2 の 7 乗 = 128 本）。
const DEPTH: u32 = 7;
/// 折れ線で近似したことで、場所がずれてよい長さ。図形の大きさは 100 ほど。
const SLACK: f64 = 0.4;

/// 細かく割った折れ線。閉じた形では、先頭の点を最後にもう一度入れる。
fn chain(geom: &Geometry) -> Vec<Point2> {
    let sampled = |center: Point2, r: f64, from: f64, sweep: f64| -> Vec<Point2> {
        (0..=512)
            .map(|i| {
                let angle = from + sweep * f64::from(i) / 512.0;
                p(center.x + r * angle.cos(), center.y + r * angle.sin())
            })
            .collect()
    };
    match geom {
        Geometry::Line(l) => vec![l.a, l.b],
        Geometry::Circle(c) => sampled(c.center, c.radius, 0.0, TAU),
        Geometry::Arc(a) => {
            let turn = (a.end_angle - a.start_angle).rem_euclid(TAU);
            sampled(a.center, a.radius, a.start_angle, turn)
        }
        Geometry::Xline(x) => vec![
            x.origin - x.direction * 10_000.0,
            x.origin + x.direction * 10_000.0,
        ],
        Geometry::Polyline(pl) => {
            let mut points: Vec<Point2> = folded(pl, DEPTH).points().collect();
            if pl.closed {
                points.push(points[0]);
            }
            points
        }
        other => panic!("割れない図形: {other:?}"),
    }
}

/// 折れ線の `i` 番目までの長さ。
fn lengths(points: &[Point2]) -> Vec<f64> {
    let mut total = 0.0;
    let mut out = vec![0.0];
    for w in points.windows(2) {
        total += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        out.push(total);
    }
    out
}

/// 線分どうしの交わる割合。
fn crossing(a: Point2, b: Point2, c: Point2, d: Point2) -> Option<(f64, f64)> {
    let (rx, ry, sx, sy) = (b.x - a.x, b.y - a.y, d.x - c.x, d.y - c.y);
    let den = rx * sy - ry * sx;
    let t = ((c.x - a.x) * sy - (c.y - a.y) * sx) / den;
    let u = ((c.x - a.x) * ry - (c.y - a.y) * rx) / den;
    let unit = 0.0..1.0;
    (unit.contains(&t) && unit.contains(&u)).then_some((t, u))
}

/// 折れ線の上の、`others` か自分と交わる所（始点からの長さ、小さい順）。
fn rough_cuts(points: &[Point2], at: &[f64], others: &[Geometry], closed: bool) -> Vec<f64> {
    let place = |i: usize, t: f64| at[i] + (at[i + 1] - at[i]) * t;
    let segments = points.len() - 1;
    let mut cuts = Vec::new();
    let others: Vec<Vec<Point2>> = others.iter().map(chain).collect();
    for i in 0..segments {
        for other in &others {
            for w in other.windows(2) {
                let hit = crossing(points[i], points[i + 1], w[0], w[1]);
                cuts.extend(hit.map(|(t, _)| place(i, t)));
            }
        }
        for j in i + 2..segments {
            if closed && i == 0 && j == segments - 1 {
                continue;
            }
            let hit = crossing(points[i], points[i + 1], points[j], points[j + 1]);
            if let Some((t, u)) = hit {
                cuts.extend([place(i, t), place(j, u)]);
            }
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts
}

fn at_length(points: &[Point2], at: &[f64], s: f64) -> Point2 {
    let i = at.partition_point(|x| *x <= s).clamp(1, points.len() - 1) - 1;
    points[i].lerp(points[i + 1], (s - at[i]) / (at[i + 1] - at[i]))
}

fn random_shape(rng: &mut Lcg, with_endless: bool) -> Geometry {
    let spot = |rng: &mut Lcg| p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
    match pick(rng, if with_endless { 6 } else { 5 }) {
        0 => Geometry::Line(Line::new(spot(rng), spot(rng))),
        1 => Geometry::Circle(Circle::new(spot(rng), rng.next_f64(10.0, 90.0))),
        2 => {
            let from = rng.next_f64(-7.0, 7.0);
            let sweep = rng.next_f64(0.2, 6.1);
            let (center, radius) = (spot(rng), rng.next_f64(10.0, 90.0));
            Geometry::Arc(Arc::new(center, radius, from, from + sweep))
        }
        3 => Geometry::Polyline(random_polyline(rng, false)),
        4 => Geometry::Polyline(random_polyline(rng, true)),
        _ => Geometry::Xline(Xline::at_angle(spot(rng), rng.next_f64(0.0, PI))),
    }
}

/// 図面を原点から動かして、大きな座標でも同じ答えになるかを見る。
const SHIFTS: [Vec2; 2] = [
    Vec2 { x: 0.0, y: 0.0 },
    Vec2 {
        x: 1_000_000.0,
        y: -500_000.0,
    },
];

#[test]
fn cutting_agrees_with_fine_polylines() {
    let mut rng = Lcg::new(123);
    let (mut compared, mut refused, mut skipped) = ([0; 5], 0, 0);
    for round in 0..700 {
        let target = random_shape(&mut rng, false);
        let count = 1 + pick(&mut rng, 3);
        let others: Vec<Geometry> = (0..count).map(|_| random_shape(&mut rng, true)).collect();
        let closed = match &target {
            Geometry::Circle(_) => true,
            Geometry::Polyline(p) => p.closed,
            _ => false,
        };
        let points = chain(&target);
        let at = lengths(&points);
        let total = at[at.len() - 1];
        let mut cuts = rough_cuts(&points, &at, &others, closed);
        let clicked = rng.next_f64(0.0, total);

        // 触れるだけ・ほとんど重なる所は、折れ線では答えが決まらない。
        let mut marks = cuts.clone();
        marks.extend([0.0, total, clicked]);
        marks.sort_by(f64::total_cmp);
        if marks.windows(2).any(|w| w[1] - w[0] < 4.0 * SLACK) {
            skipped += 1;
            continue;
        }
        let expected = if closed {
            (cuts.len() >= 2).then(|| {
                let next = cuts.iter().copied().find(|c| *c > clicked);
                let last = cuts.iter().copied().rev().find(|c| *c < clicked);
                (
                    last.unwrap_or(cuts[cuts.len() - 1] - total),
                    next.unwrap_or(cuts[0] + total),
                )
            })
        } else {
            (!cuts.is_empty()).then(|| {
                cuts.insert(0, 0.0);
                cuts.push(total);
                let k = cuts.partition_point(|c| *c < clicked);
                (cuts[k - 1], cuts[k])
            })
        };

        for shift in SHIFTS {
            let what = format!("{round} 回目 {target:?} を {others:?} で、{clicked} の所");
            let moved: Vec<Geometry> = others.iter().map(|g| g.translated(shift)).collect();
            let click = at_length(&points, &at, clicked) + shift;
            let result = cut(&target.translated(shift), &moved, click);
            let Some((from, to)) = expected else {
                refused += 1;
                assert!(result.is_err(), "切れないはず: {what}");
                continue;
            };
            let result = result.unwrap_or_else(|e| panic!("{e}: {what}"));
            let [removed] = &result.removed[..] else {
                panic!("消えるのは 1 つ: {what}")
            };
            let near = |a: f64, b: f64| (a - b).abs() < 2.0 * SLACK;
            assert!(near(length(removed), to - from), "消える長さ: {what}");
            let kept: f64 = result.kept.iter().map(length).sum();
            assert!(near(kept, total - (to - from)), "残る長さ: {what}");
            if from > 0.0 || to < total {
                let (a, b) = ends(removed);
                let place = |s: f64| at_length(&points, &at, s.rem_euclid(total)) + shift;
                if closed || from > 0.0 {
                    assert!(a.dist(place(from)) < 2.0 * SLACK, "始まり: {what}");
                }
                if closed || to < total {
                    assert!(b.dist(place(to)) < 2.0 * SLACK, "終わり: {what}");
                }
            }
            for geom in result.kept.iter().chain(&result.removed) {
                assert_eq!(geom.validate(), Ok(()), "{what}");
            }
            let kind = match &target {
                Geometry::Line(_) => 0,
                Geometry::Circle(_) => 1,
                Geometry::Arc(_) => 2,
                Geometry::Polyline(p) if !p.closed => 3,
                _ => 4,
            };
            compared[kind] += 1;
        }
    }
    assert!(
        compared.iter().all(|n| *n > 100) && refused > 50,
        "種類ごとに {compared:?}、断られた {refused}、比べられなかった {skipped}"
    );
}

/// 伸ばした端は、独立に求めた「いちばん近い交わり」と同じ所に着く。
#[test]
fn growing_agrees_with_fine_polylines() {
    let mut rng = Lcg::new(60);
    let (mut grew, mut stuck) = ([0; 3], 0);
    for round in 0..700 {
        let target = random_shape(&mut rng, false);
        if can_extend(&target).is_err() {
            continue;
        }
        let count = 1 + pick(&mut rng, 3);
        let others: Vec<Geometry> = (0..count).map(|_| random_shape(&mut rng, true)).collect();
        let points = chain(&target);
        let (a, b) = (points[points.len() - 2], points[points.len() - 1]);
        // 終わりの区間の先を、独立に折れ線で延ばす。
        let (ahead, own): (Vec<Point2>, usize) = match &target {
            Geometry::Line(_) => (vec![b, a + (b - a) * 1000.0], 0),
            Geometry::Arc(arc) => {
                let turn = (arc.end_angle - arc.start_angle).rem_euclid(TAU);
                (around(arc.center, b, TAU - turn), 0)
            }
            Geometry::Polyline(pl) => {
                let v = pl.vertices[pl.vertices.len() - 2];
                if v.bulge.abs() < 0.05 {
                    // 大きな円は、同じ数に割ると粗くなりすぎる。
                    if v.bulge != 0.0 {
                        continue;
                    }
                    (vec![b, v.point + (b - v.point) * 1000.0], 1)
                } else {
                    // 弦の垂直二等分線の上の中心を、定義から直に求める。
                    let chord = b - v.point;
                    let half = 2.0 * v.bulge.atan();
                    let to_center = chord.perp() * (0.5 / half.tan());
                    let center = v.point.lerp(b, 0.5) + to_center;
                    let rest = (TAU - 2.0 * half.abs()).copysign(half);
                    (around(center, b, rest), 1)
                }
            }
            _ => continue,
        };
        let mut walls = others.clone();
        if let (Geometry::Polyline(pl), 1) = (&target, own) {
            if pl.vertices.len() > 2 {
                let rest = pl.vertices[..pl.vertices.len() - 1].to_vec();
                walls.push(Geometry::Polyline(Polyline::with_bulges(rest, false)));
            }
        }
        let far = lengths(&ahead);
        let end = far[far.len() - 1];
        let hits = rough_cuts(&ahead, &far, &walls, true);
        // 端のすぐそばの交わりと、続けて 2 つ並ぶ交わりは、折れ線では決められない。
        let first = hits.first().copied();
        if first.is_some_and(|d| d < 2.0 * SLACK || end - d < 2.0 * SLACK)
            || matches!(hits[..], [d, e, ..] if e - d < 2.0 * SLACK)
        {
            continue;
        }
        for shift in SHIFTS {
            let what = format!("{round} 回目 {target:?} を {others:?} まで");
            let moved: Vec<Geometry> = others.iter().map(|g| g.translated(shift)).collect();
            let result = grow(&target.translated(shift), &moved, b + shift);
            let Some(first) = first else {
                stuck += 1;
                assert!(result.is_err(), "届かないはず: {what}");
                continue;
            };
            let result = result.unwrap_or_else(|e| panic!("{e}: {what}"));
            let reached = ends(&result.geom).1;
            let goal = at_length(&ahead, &far, first) + shift;
            assert!(
                reached.dist(goal) < 2.0 * SLACK,
                "{reached:?} {goal:?}: {what}"
            );
            let grown = length(&result.geom) - at_total(&points);
            assert!((grown - first).abs() < 2.0 * SLACK, "伸びた長さ: {what}");
            assert!((length(&result.added[0]) - first).abs() < 2.0 * SLACK);
            assert_eq!(ends(&result.geom).0, ends(&target.translated(shift)).0);
            grew[match &target {
                Geometry::Line(_) => 0,
                Geometry::Arc(_) => 1,
                _ => 2,
            }] += 1;
        }
    }
    assert!(
        grew.iter().all(|n| *n > 100) && stuck > 50,
        "{grew:?} {stuck}"
    );
}

fn at_total(points: &[Point2]) -> f64 {
    lengths(points)[points.len() - 1]
}

/// `from` から `center` のまわりを `turn` だけ回る折れ線。
fn around(center: Point2, from: Point2, turn: f64) -> Vec<Point2> {
    (0..=512)
        .map(|i| center + (from - center).rotated(turn * f64::from(i) / 512.0))
        .collect()
}
