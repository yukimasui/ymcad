use super::*;
use crate::entity::Geometry;
use crate::geom::test_util::{pick as below, random_polyline};
use crate::geom::tolerance::EPS_REL;
use crate::geom::{ArcSegment, Line, PolyVertex, Polyline};
use crate::snap::test_util::Lcg;
use std::f64::consts::{FRAC_PI_2, PI};

/// 比べるときに許すずれ。座標は ±100、半径は大きくて数百なので、これで十分に細かい。
const LOOSE: f64 = EPS_REL * 1.0e6;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Geometry {
    Geometry::Line(Line::new(p(ax, ay), p(bx, by)))
}

fn poly(points: &[(f64, f64)], closed: bool) -> Polyline {
    Polyline::new(points.iter().map(|(x, y)| p(*x, *y)).collect(), closed)
}

fn fillet(radius: f64) -> CornerKind {
    CornerKind::Fillet { radius }
}

fn chamfer(d1: f64, d2: f64) -> CornerKind {
    CornerKind::Chamfer { d1, d2 }
}

fn as_line(g: &Geometry) -> Line {
    match g {
        Geometry::Line(l) => *l,
        other => panic!("線分のはず: {other:?}"),
    }
}

fn as_polyline(g: &Geometry) -> Polyline {
    match g {
        Geometry::Polyline(p) => p.clone(),
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

/// 断った理由。
fn why(made: crate::error::Result<CornerChange>) -> &'static str {
    match made {
        Err(crate::error::CadError::NotEditable(why)) => why,
        other => panic!("断るはず: {other:?}"),
    }
}

fn near(a: Point2, b: Point2) -> bool {
    a.dist(b) < LOOSE
}

fn same_line(a: Line, ax: f64, ay: f64, bx: f64, by: f64) -> bool {
    a.a.eq_tol(p(ax, ay)) && a.b.eq_tol(p(bx, by))
}

// ---- 線分どうし -------------------------------------------------------------

/// 角丸め・面取り・角でつなぐ。切り詰めた線の向きは変わらない（始点と終点が入れ替わらない）。
#[test]
fn a_right_angle_is_rounded_cut_or_joined() {
    let (a, b) = (line(10.0, 0.0, 0.0, 0.0), line(0.0, 0.0, 0.0, 10.0));
    let at = (p(9.0, 0.0), p(0.0, 9.0));

    let round = between(&a, &b, at.0, at.1, fillet(3.0)).unwrap();
    assert!(same_line(as_line(&round.first), 10.0, 0.0, 3.0, 0.0));
    assert!(same_line(
        as_line(&round.second.unwrap()),
        0.0,
        3.0,
        0.0,
        10.0
    ));
    let Some(Geometry::Arc(arc)) = round.bridge else {
        panic!("弧を挟むはず");
    };
    assert!(arc.center.eq_tol(p(3.0, 3.0)) && eq_len(arc.radius, 3.0));
    assert!(eq_angle(arc.sweep(), FRAC_PI_2), "短いほうの弧");

    let cut = between(&a, &b, at.0, at.1, chamfer(2.0, 4.0)).unwrap();
    assert!(same_line(as_line(&cut.bridge.unwrap()), 2.0, 0.0, 0.0, 4.0));
    assert!(same_line(as_line(&cut.first), 10.0, 0.0, 2.0, 0.0));

    for kind in [fillet(0.0), chamfer(0.0, 0.0)] {
        let short = line(10.0, 0.0, 2.0, 0.0);
        let past = line(0.0, -3.0, 0.0, 10.0);
        let joined = between(&short, &past, at.0, at.1, kind).unwrap();
        assert!(
            same_line(as_line(&joined.first), 10.0, 0.0, 0.0, 0.0),
            "延びる"
        );
        let second = as_line(&joined.second.unwrap());
        assert!(same_line(second, 0.0, 0.0, 0.0, 10.0), "はみ出しは切れる");
        assert_eq!(joined.bridge, None);
        assert_eq!((joined.added.len(), joined.removed.len()), (1, 1));
        assert!(
            between(&a, &b, at.0, at.1, kind).is_err(),
            "もうつながっている"
        );
    }
}

/// 交わる 2 本は、4 通りのどの角でも、指した側が残る。半径が大きく、角のすぐそばを指しても同じ。
#[test]
fn the_clicked_side_stays_in_every_quarter() {
    let (a, b) = (line(-50.0, 0.0, 50.0, 0.0), line(-40.0, -20.0, 40.0, 20.0));
    for (s, t) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        for kind in [fillet(2.0), chamfer(3.0, 5.0), fillet(0.0)] {
            let (q, r) = (p(0.5 * s, 0.0), p(0.4 * t, 0.2 * t));
            let made = between(&a, &b, q, r, kind).unwrap();
            let far = |l: Line, x: f64| l.a.eq_tol(p(x, 0.0)) || l.b.eq_tol(p(x, 0.0));
            assert!(far(as_line(&made.first), 50.0 * s), "{kind:?}: {made:?}");
            let second = as_line(&made.second.unwrap());
            let end = p(40.0 * t, 20.0 * t);
            assert!(second.a.eq_tol(end) || second.b.eq_tol(end), "{kind:?}");
        }
    }
}

#[test]
fn corners_that_cannot_be_made_are_refused() {
    let (a, b) = (line(10.0, 0.0, 0.0, 0.0), line(0.0, 0.0, 0.0, 10.0));
    let at = (p(9.0, 0.0), p(0.0, 9.0));
    let parallel = line(0.0, 5.0, 10.0, 5.0);
    let bad = [
        fillet(-1.0),
        fillet(f64::NAN),
        fillet(f64::INFINITY),
        fillet(10.0),
        fillet(11.0),
        chamfer(-1.0, 1.0),
        chamfer(0.0, 1.0),
        chamfer(1.0, 11.0),
    ];
    for kind in bad {
        assert!(between(&a, &b, at.0, at.1, kind).is_err(), "{kind:?}");
    }
    for kind in [chamfer(1.0, 1.0), chamfer(0.0, 0.0)] {
        assert!(between(&a, &parallel, at.0, p(5.0, 5.0), kind).is_err());
    }
}

/// 原点から遠くても、接点がずれない。
#[test]
fn corners_work_far_from_the_origin() {
    let o = 1.0e6;
    let (a, b) = (line(o + 100.0, o, o, o), line(o, o, o, o + 100.0));
    let made = between(&a, &b, p(o + 90.0, o), p(o, o + 90.0), fillet(10.0)).unwrap();
    assert!(same_line(as_line(&made.first), o + 100.0, o, o + 10.0, o));
}

// ---- 円弧と円 ---------------------------------------------------------------

/// 図形を、線・円としての位置で見たときの、点 `q` からの距離。
fn off_carrier(g: &Geometry, q: Point2) -> f64 {
    match g {
        Geometry::Line(l) => l.dir().unwrap().cross(q - l.a).abs(),
        Geometry::Arc(a) => (a.center.dist(q) - a.radius).abs(),
        Geometry::Circle(c) => (c.center.dist(q) - c.radius).abs(),
        other => panic!("{other:?}"),
    }
}

/// 端と、端から少し中へ入った点。円には端が無い。
fn ends(g: &Geometry) -> Vec<(Point2, Point2)> {
    const STEP: f64 = 0.001;
    match g {
        Geometry::Line(l) => vec![(l.a, l.point_at(STEP)), (l.b, l.point_at(1.0 - STEP))],
        Geometry::Arc(a) => vec![
            (a.start_point(), a.point_at(STEP)),
            (a.end_point(), a.point_at(1.0 - STEP)),
        ],
        _ => Vec::new(),
    }
}

fn length(g: &Geometry) -> f64 {
    match g {
        Geometry::Line(l) => l.length(),
        Geometry::Arc(a) => a.length(),
        Geometry::Polyline(p) => p.length(),
        Geometry::Circle(_) => 0.0,
        other => panic!("{other:?}"),
    }
}

/// 弧 `arc` が `shape` の端で触れ、折り返さずにつながっているか。`before` … 変わる前の形。
fn assert_joined(arc: &Arc, shape: &Geometry, before: &Geometry) {
    let bridge = ends(&Geometry::Arc(*arc));
    // 触れている: 中心から線・円までが半径と同じ（円の内側で触れるときは、遠いほうの側で測る）。
    let gap = off_carrier(shape, arc.center);
    let across = match shape {
        Geometry::Arc(a) => a.center.dist(arc.center) + a.radius,
        Geometry::Circle(c) => c.center.dist(arc.center) + c.radius,
        _ => gap,
    };
    let touches = (gap - arc.radius).abs() < LOOSE || (across - arc.radius).abs() < LOOSE;
    assert!(touches, "{shape:?} {arc:?}");
    if matches!(shape, Geometry::Circle(_)) {
        assert_eq!(shape, before, "円は切らない");
        assert!(bridge.iter().any(|(e, _)| off_carrier(shape, *e) < LOOSE));
        return;
    }
    let mut joints = ends(shape)
        .into_iter()
        .flat_map(|e| bridge.iter().map(move |b| (e, *b)))
        .filter(|(e, b)| near(e.0, b.0));
    let ((at, inside), (_, on_arc)) = joints.next().expect("端がつながっている");
    assert!((inside - at).dot(on_arc - at) < 0.0, "折り返さない");
    // もう片方の端と、乗っている線・円は変わらない。
    let same = ends(before)
        .iter()
        .any(|(e, _)| ends(shape).iter().any(|(f, _)| near(*e, *f)));
    assert!(same, "{before:?} → {shape:?}");
    for (e, inside) in ends(shape) {
        assert!(off_carrier(before, e) < LOOSE && off_carrier(before, inside) < LOOSE);
    }
}

fn random_point(rng: &mut Lcg) -> Point2 {
    p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0))
}

fn random_shape(rng: &mut Lcg) -> Geometry {
    let radius = rng.next_f64(5.0, 80.0);
    match below(rng, 4) {
        0 | 1 => Geometry::Line(Line::new(random_point(rng), random_point(rng))),
        2 => Geometry::Circle(Circle::new(random_point(rng), radius)),
        _ => {
            let from = rng.next_f64(0.0, TAU);
            let to = from + rng.next_f64(0.3, 6.0);
            Geometry::Arc(Arc::new(random_point(rng), radius, from, to))
        }
    }
}

fn point_on(rng: &mut Lcg, g: &Geometry) -> Point2 {
    let t = rng.next_f64(0.02, 0.98);
    match g {
        Geometry::Line(l) => l.point_at(t),
        Geometry::Arc(a) => a.point_at(t),
        Geometry::Circle(c) => c.point_at_angle(t * TAU),
        other => panic!("{other:?}"),
    }
}

/// 乱数の 2 本を丸めると、弧は両方に触れ、半径は指定どおりで、端がつながる。見せる部分の長さも合う。
#[test]
fn random_fillets_touch_both_shapes_and_keep_the_radius() {
    let mut rng = Lcg::new(123);
    let mut made = 0;
    for _ in 0..20_000 {
        let (a, b) = (random_shape(&mut rng), random_shape(&mut rng));
        let (q, r) = (point_on(&mut rng, &a), point_on(&mut rng, &b));
        let radius = rng.next_f64(0.5, 60.0);
        let Ok(change) = between(&a, &b, q, r, fillet(radius)) else {
            continue;
        };
        made += 1;
        let second = change.second.unwrap();
        let Some(Geometry::Arc(arc)) = &change.bridge else {
            panic!("弧を挟むはず");
        };
        assert!(eq_len(arc.radius, radius));
        assert!(arc.sweep() < PI + LOOSE, "半周以下: {arc:?}");
        assert_joined(arc, &change.first, &a);
        assert_joined(arc, &second, &b);

        let sum = |all: &[Geometry]| all.iter().map(length).sum::<f64>();
        let after = length(&change.first) + length(&second) + arc.length();
        let expected = length(&a) + length(&b) + sum(&change.added) - sum(&change.removed);
        assert!((after - expected).abs() < LOOSE, "{after} {expected}");
    }
    assert!(made > 8_000, "{made}");
}

/// 弧から先に作り、その両端から滑らかに出る 2 本を渡す。接点を指せば、同じ弧が見つかる。
///
/// 端は、接点より先まで延びていることも、届いていないこともある。
#[test]
fn a_fillet_that_exists_is_found() {
    let mut rng = Lcg::new(7);
    for case in 0..20_000 {
        let (center, r) = (random_point(&mut rng), rng.next_f64(1.0, 30.0));
        let from = rng.next_f64(0.0, TAU);
        let arc = Arc::new(center, r, from, from + rng.next_f64(0.1, 3.0));
        let start = arc.start_point();
        let end = arc.end_point();
        // 弧の端から外へ出る向き。
        let mut branch = |at: Point2, out: Vec2| {
            let far = rng.next_f64(20.0, 80.0);
            let slack = rng.next_f64(-5.0, 5.0);
            if below(&mut rng, 2) == 0 {
                return Geometry::Line(Line::new(at + out * far, at - out * slack));
            }
            let own = rng.next_f64(30.0, 90.0);
            let left = below(&mut rng, 2) == 0;
            let side = if left { 1.0 } else { -1.0 };
            let c = at + out.perp() * (own * side);
            let angle = (at - c).angle();
            let (a, b) = (angle - slack / own * side, angle + far / own * side);
            Geometry::Arc(if left {
                Arc::new(c, own, a, b)
            } else {
                Arc::new(c, own, b, a)
            })
        };
        let a = branch(start, -(start - center).perp().normalized().unwrap());
        let b = branch(end, (end - center).perp().normalized().unwrap());
        let made = between(&a, &b, start, end, fillet(r));
        let made = made.unwrap_or_else(|e| panic!("{case}: {e} {a:?} {b:?} {arc:?}"));
        let Some(Geometry::Arc(found)) = made.bridge else {
            panic!("弧を挟むはず");
        };
        assert!(
            near(found.center, center),
            "{case}: {found:?} {arc:?} {a:?} {b:?}"
        );
        assert!(near(found.mid_point(), arc.mid_point()));
    }
}

/// 線を円につなぐ・円弧どうしをつなぐ（半径 0）。円は切らない。
#[test]
fn a_zero_radius_joins_curves_at_the_near_crossing() {
    let circle = Geometry::Circle(Circle::new(p(0.0, 0.0), 5.0));
    let short = line(20.0, 0.0, 10.0, 0.0);
    let made = between(&short, &circle, p(12.0, 0.0), p(5.0, 0.0), fillet(0.0)).unwrap();
    assert!(same_line(as_line(&made.first), 20.0, 0.0, 5.0, 0.0));
    assert_eq!(made.second, Some(circle));

    // 半径 5 の弧 2 つ。(3, 4) で交わるはずが、手前で止まっている。
    let left = Geometry::Arc(Arc::new(p(0.0, 0.0), 5.0, FRAC_PI_2, PI));
    let right = Geometry::Arc(Arc::new(p(6.0, 0.0), 5.0, 0.0, FRAC_PI_2));
    let made = between(&left, &right, p(0.0, 5.0), p(6.0, 5.0), fillet(0.0)).unwrap();
    let (Geometry::Arc(a), Some(Geometry::Arc(b))) = (made.first, made.second) else {
        panic!("円弧のまま");
    };
    assert!(a.start_point().eq_tol(p(3.0, 4.0)) && a.end_point().eq_tol(p(-5.0, 0.0)));
    assert!(b.end_point().eq_tol(p(3.0, 4.0)) && b.start_point().eq_tol(p(11.0, 0.0)));
}

// ---- ポリライン -------------------------------------------------------------

/// 矩形の 4 つの角のどれも（最後の頂点から先頭へ戻る角も）、1 本のまま丸められる。
#[test]
fn every_corner_of_a_rectangle_is_rounded_in_place() {
    let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)];
    let rect = poly(&corners, true);
    let sides = [p(20.0, 0.0), p(40.0, 10.0), p(20.0, 20.0), p(0.0, 10.0)];
    for i in 0..4 {
        let next = (i + 1) % 4;
        for (q, r) in [(sides[i], sides[next]), (sides[next], sides[i])] {
            let made = as_polyline(&within(&rect, q, r, fillet(5.0)).unwrap().first);
            assert!(made.closed && made.vertex_count() == 5, "{made:?}");
            assert!(eq_len(made.area(), 800.0 - 25.0 + 25.0 * PI / 4.0));
            let corner = p(corners[next].0, corners[next].1);
            assert!(made.points().all(|v| !v.eq_tol(corner)));
            let others = corners.iter().filter(|c| !corner.eq_tol(p(c.0, c.1)));
            for (x, y) in others {
                assert!(made.points().any(|v| v == p(*x, *y)), "ほかの角は動かない");
            }
        }
    }
    // 面取りの 2 つの距離は、指した順。
    for (q, r, at) in [(sides[0], sides[1], 3.0), (sides[1], sides[0], 7.0)] {
        let made = as_polyline(&within(&rect, q, r, chamfer(3.0, 7.0)).unwrap().first);
        assert!(made.points().any(|v| v.eq_tol(p(40.0 - at, 0.0))));
        assert!(made.points().any(|v| v.eq_tol(p(40.0, 10.0 - at))));
        assert!(!made.has_bulge());
    }
    assert!(
        within(&rect, sides[0], sides[2], fillet(5.0)).is_err(),
        "向かい合う辺"
    );
    assert!(
        within(&rect, sides[0], p(30.0, 0.0), fillet(5.0)).is_err(),
        "同じ辺"
    );
    assert!(
        within(&rect, sides[0], sides[1], fillet(0.0)).is_err(),
        "もう尖っている"
    );
}

/// 丸めた角の両どなりの辺を指すと、半径を変えられ、0 で角に戻る。
#[test]
fn a_rounded_corner_can_be_changed_or_made_sharp_again() {
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let (q, r) = (p(20.0, 0.0), p(40.0, 15.0));
    let round = as_polyline(&within(&rect, q, r, fillet(5.0)).unwrap().first);
    let bigger = within(&round, q, r, fillet(8.0)).unwrap();
    let bigger = as_polyline(&bigger.first);
    assert!(eq_len(bigger.area(), 800.0 - 64.0 + 64.0 * PI / 4.0));
    let sharp = as_polyline(&within(&bigger, q, r, fillet(0.0)).unwrap().first);
    assert!(
        sharp.vertex_count() == 4 && eq_len(sharp.area(), 800.0),
        "{sharp:?}"
    );
}

/// 開いたポリラインの両端の辺を指すと、つながって閉じる。端の辺は、ほかの図形ともつなげる。
#[test]
fn an_open_polyline_closes_or_joins_other_shapes_at_its_ends() {
    let open = poly(
        &[
            (0.0, 2.0),
            (0.0, 20.0),
            (40.0, 20.0),
            (40.0, 0.0),
            (5.0, 0.0),
        ],
        false,
    );
    for kind in [fillet(0.0), fillet(3.0)] {
        let made = within(&open, p(20.0, 0.0), p(0.0, 10.0), kind).unwrap();
        let made = as_polyline(&made.first);
        let lost = if kind.is_sharp() {
            0.0
        } else {
            9.0 - 9.0 * PI / 4.0
        };
        assert!(
            made.closed && eq_len(made.area().abs(), 800.0 - lost),
            "{made:?}"
        );
    }

    let whole = Geometry::Polyline(open.clone());
    let wall = line(-10.0, -10.0, 60.0, -10.0);
    let made = between(&whole, &wall, p(0.0, 10.0), p(-5.0, -10.0), fillet(4.0)).unwrap();
    let first = as_polyline(&made.first);
    assert!(!first.closed && first.vertices[0].point.eq_tol(p(0.0, -6.0)));
    assert_eq!(first.vertices[1..], open.vertices[1..]);
    // 続きのある側しか残せない。途中の辺と、閉じたポリラインは使えない。
    let above = line(-10.0, 30.0, -5.0, 30.0);
    assert!(between(&whole, &above, p(0.0, 10.0), p(-8.0, 30.0), fillet(2.0)).is_err());
    assert!(between(&whole, &wall, p(20.0, 20.0), p(0.0, -10.0), fillet(2.0)).is_err());
    let closed = Geometry::Polyline(open.with_closed(true));
    assert!(between(&closed, &wall, p(0.0, 10.0), p(0.0, -10.0), fillet(2.0)).is_err());
}

/// 矩形の角ぜんぶ。角丸の矩形として描いたものと同じ形になる。収まらない角は数える。
#[test]
fn all_corners_of_a_rectangle_at_once() {
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let made = all_corners(&rect, fillet(5.0)).unwrap();
    let round = as_polyline(&made.first);
    assert_eq!(
        (made.skipped, made.added.len(), made.removed.len()),
        (0, 4, 8)
    );
    let drawn = Polyline::rounded_rectangle(p(0.0, 0.0), p(40.0, 20.0), 5.0).unwrap();
    assert_eq!(round.vertex_count(), drawn.vertex_count());
    assert!(eq_len(round.area(), drawn.area()) && eq_len(round.length(), drawn.length()));

    // もう丸い角は、新しい半径にする。大きくも小さくもでき、はじめからその半径にした形と同じになる。
    for radius in [1.0, 9.0] {
        let again = all_corners(&round, fillet(radius)).unwrap();
        let direct = as_polyline(&all_corners(&rect, fillet(radius)).unwrap().first);
        let again = (as_polyline(&again.first), again.changed, again.skipped);
        assert_eq!((again.0.vertex_count(), again.1, again.2), (8, 4, 0));
        assert!(eq_len(again.0.area(), direct.area()) && eq_len(again.0.length(), direct.length()));
    }
    assert_eq!(why(all_corners(&round, fillet(5.0))), shape::SAME_RADIUS);
    // 収まらない所は、前の丸みのまま残す。
    let partly = all_corners(&round, fillet(12.0)).unwrap();
    assert_eq!((partly.changed, partly.skipped), (2, 2));
    partly.first.validate().unwrap();
    // 面取りと、平行な辺の間の半円では、丸い所をそのまま残す。
    assert!(all_corners(&round, chamfer(1.0, 1.0)).is_err());
    let track = Polyline::with_bulges(
        vec![
            p(0.0, 0.0).into(),
            PolyVertex::new(p(40.0, 0.0), 1.0),
            p(40.0, 20.0).into(),
            PolyVertex::new(p(0.0, 20.0), 1.0),
        ],
        true,
    );
    assert!(all_corners(&track, fillet(3.0)).is_err());
    // ちょうど使い切る辺は残さない。
    let full = all_corners(&rect, fillet(10.0)).unwrap();
    assert_eq!(as_polyline(&full.first).segment_count(), 6);
    // 短い辺には 1 つしか収まらない。
    let tight = all_corners(&rect, fillet(12.0)).unwrap();
    assert_eq!(tight.skipped, 2);
    assert!(
        all_corners(&rect, fillet(21.0)).is_err(),
        "どこにも収まらない"
    );
    assert!(all_corners(&rect, fillet(0.0)).is_err());

    let cut = all_corners(&rect, chamfer(2.0, 3.0)).unwrap();
    assert!(eq_len(as_polyline(&cut.first).area(), 800.0 - 4.0 * 3.0));
}

/// 乱数のポリライン（円弧の区間つき）の角を丸める。弧の半径は指定どおりで、前後と滑らかにつながり、
/// ほかの部分は、もとの線の上から動かない。
#[test]
fn random_polyline_corners_are_smooth_and_stay_on_the_line() {
    let mut rng = Lcg::new(99);
    let mut made = 0;
    for _ in 0..20_000 {
        let closed = below(&mut rng, 2) == 0;
        let before = random_polyline(&mut rng, closed);
        let count = before.segment_count();
        let last = if closed { count } else { count - 1 };
        if last == 0 || count < 2 {
            continue;
        }
        let i = below(&mut rng, u32::try_from(last).unwrap()) as usize;
        let sides: Vec<Segment> = before.segments().collect();
        let (a, b) = (sides[i], sides[(i + 1) % count]);
        // 平らな弧は中心が遠く、座標の桁が落ちるので、ここでは比べない。
        let flat = |s: &Segment| matches!(s, Segment::Arc(a) if a.bulge().abs() < 0.01);
        if sides.iter().any(flat) {
            continue;
        }
        let radius = rng.next_f64(0.5, 20.0);
        let kind = fillet(radius);
        // 角のすぐ両側を指す（交差する形でも、ほかの辺を拾わない所）。
        let (q, r) = (a.point_at(0.999), b.point_at(0.001));
        let Ok(change) = within(&before, q, r, kind) else {
            continue;
        };
        let after = as_polyline(&change.first);
        let arcs: Vec<(usize, ArcSegment)> = after
            .segments()
            .enumerate()
            .filter_map(|(k, s)| match s {
                Segment::Arc(arc) if (arc.radius() - radius).abs() < LOOSE => Some((k, arc)),
                _ => None,
            })
            .collect();
        assert!(!arcs.is_empty(), "{before:?} {after:?}");
        let sides: Vec<Segment> = after.segments().collect();
        let n = sides.len();
        let smooth = arcs.iter().any(|(k, arc)| {
            let into = (closed || *k > 0).then(|| sides[(k + n - 1) % n].end_direction());
            let out = (closed || k + 1 < n).then(|| sides[(k + 1) % n].start_direction());
            let along = |d: Option<Option<Vec2>>, own: Vec2| {
                d.flatten().is_none_or(|d| (d - own).len() < LOOSE)
            };
            along(into, arc.start_direction())
                && along(out, arc.end_direction())
                && sides.iter().enumerate().all(|(m, s)| {
                    let on = |t: f64| before.dist_to(s.point_at(t)) < LOOSE;
                    m == *k || (on(0.0) && on(0.3) && on(0.7) && on(1.0))
                })
        });
        assert!(smooth, "{radius} {before:?} {after:?}");
        made += 1;
    }
    assert!(made > 2_000, "{made}");
}

/// 手を付けない辺のふくらみは、ビット単位で変わらない。重なった頂点があっても動く。
#[test]
fn untouched_sides_keep_their_exact_values() {
    let bulgy = PolyVertex::new(p(0.0, 20.0), 0.3);
    let vertices = vec![
        p(0.0, 0.0).into(),
        p(40.0, 0.0).into(),
        p(40.0, 0.0).into(),
        p(40.0, 20.0).into(),
        bulgy,
    ];
    let shape = Polyline::with_bulges(vertices, true);
    let made = within(&shape, p(20.0, 0.0), p(40.0, 10.0), fillet(5.0)).unwrap();
    assert!(as_polyline(&made.first).vertices.contains(&bulgy));
}

// ---- ほぼまっすぐな角と、もう滑らかな所 -----------------------------------------

/// ほぼまっすぐな 2 本では、2 本の曲がりに見合う短い弧になるか、断る。1 周する円は増えない。
/// ポリラインの中でも、同じ頂点が 2 つ並ばない。
#[test]
fn almost_straight_corners_never_make_a_whole_circle() {
    let (mut made, mut refused) = (0, 0);
    let mut rng = Lcg::new(11);
    for i in 0..20_000 {
        // 1 つ目は、図面にあった形そのもの。ほかは、曲がりを広い幅で変える。
        let (radius, off) = if i == 0 {
            (10.0, EPS_REL * 1.0e7)
        } else {
            let scale = 10.0_f64.powf(rng.next_f64(-3.0, 6.0));
            (
                10.0_f64.powf(rng.next_f64(-2.0, 2.0)),
                EPS_REL * 1.0e6 * scale,
            )
        };
        let turn = if i == 0 { 0.0 } else { rng.next_f64(0.0, TAU) };
        let away = if i == 0 {
            Vec2::new(0.0, 0.0)
        } else {
            random_point(&mut rng).to_vec()
        };
        let [s, x, e] = [p(0.0, 0.0), p(1000.0, 0.0), p(2000.0, off)]
            .map(|q| Point2::ORIGIN + q.to_vec().rotated(turn) + away);
        let bend = (x - s).cross(e - x).abs() / 1.0e6;
        let (a, b) = (
            Geometry::Line(Line::new(s, x)),
            Geometry::Line(Line::new(x, e)),
        );
        let (at, to) = (s.lerp(x, 0.5), x.lerp(e, 0.5));
        match between(&a, &b, at, to, fillet(radius)) {
            Ok(change) => {
                let Some(Geometry::Arc(arc)) = change.bridge else {
                    panic!("弧を挟むはず");
                };
                made += 1;
                assert!(
                    arc.sweep() < bend + LOOSE,
                    "{off} {radius}: {}",
                    arc.sweep()
                );
            }
            Err(_) => refused += 1,
        }

        let bent = Polyline::new(vec![s, x, e], false);
        let whole = all_corners(&bent, fillet(radius));
        for change in [within(&bent, at, to, fillet(radius)), whole]
            .into_iter()
            .flatten()
        {
            let points = as_polyline(&change.first).vertices;
            assert!(
                points.windows(2).all(|w| !w[0].point.eq_tol(w[1].point)),
                "{points:?}"
            );
        }
    }
    assert!(
        made > 1000 && refused > 1000,
        "両方を確かめている: {made} {refused}"
    );
}

/// 角丸の矩形の「辺 → 丸い所」は、いろいろな寸法・半径・向きで断る。ばらした線と円弧でも同じ。
/// 両どなりの辺なら、作り直せる。
#[test]
fn a_side_and_the_round_corner_next_to_it_are_refused() {
    let mut rng = Lcg::new(12);
    for _ in 0..5_000 {
        let (w, h) = (rng.next_f64(20.0, 300.0), rng.next_f64(20.0, 300.0));
        let own = rng.next_f64(1.0, w.min(h) * 0.45);
        // きりのよい値では、弧の半径がちょうど同じになることもある。
        let radius = if below(&mut rng, 3) == 0 {
            own
        } else {
            rng.next_f64(0.5, 40.0)
        };
        let turn = rng.next_f64(0.0, TAU);
        let away = random_point(&mut rng).to_vec();
        let mut round = Polyline::rounded_rectangle(p(0.0, 0.0), p(w, h), own).unwrap();
        for v in &mut round.vertices {
            v.point = Point2::ORIGIN + v.point.to_vec().rotated(turn) + away;
        }
        let sides: Vec<Segment> = round.segments().collect();
        let count = sides.len();
        let shape = |s: &Segment| match s {
            Segment::Line(l) => Geometry::Line(*l),
            Segment::Arc(a) => Geometry::Arc(a.to_arc().expect("円弧")),
        };
        for i in 0..count {
            let (s, t) = (&sides[i], &sides[(i + 1) % count]);
            for (s, t) in [(s, t), (t, s)] {
                let (at, to) = (s.midpoint(), t.midpoint());
                let made = within(&round, at, to, fillet(radius));
                assert!(made.is_err(), "{w} {h} {own} {radius}: {made:?}");
                let made = between(&shape(s), &shape(t), at, to, fillet(radius));
                assert!(made.is_err(), "{w} {h} {own} {radius}: {made:?}");
            }
        }
        let (s, t) = (&sides[0], &sides[2]);
        if matches!((s, t), (Segment::Line(_), Segment::Line(_))) {
            assert!(within(&round, s.midpoint(), t.midpoint(), fillet(own / 2.0)).is_ok());
        }
    }
}

/// 小さな円弧の、滑らかでないつながりは、角として扱う（円弧の向きは半径の長さを持つ）。
#[test]
fn a_corner_beside_a_tiny_arc_is_still_a_corner() {
    let r = EPS_REL * 1.0e8;
    let bump = PolyVertex::new(p(0.0, 0.0), 1.0);
    let path = Polyline::with_bulges(
        vec![p(-1.0, 0.0).into(), bump, p(2.0 * r, 0.0).into()],
        false,
    );
    assert!(all_corners(&path, fillet(r / 10.0)).is_ok());
}

/// 3 辺の開いたポリラインの両端の辺。間の辺を外せなければ、つないで閉じる。
#[test]
fn three_open_sides_close_when_the_middle_cannot_be_dropped() {
    // 上へ狭まる形。延ばすと上で出会う。
    let narrow = poly(&[(5.0, 20.0), (0.0, 0.0), (40.0, 0.0), (35.0, 20.0)], false);
    for kind in [fillet(0.0), fillet(2.0), chamfer(2.0, 3.0)] {
        for (at, to) in [(p(2.5, 10.0), p(37.5, 10.0)), (p(37.5, 10.0), p(2.5, 10.0))] {
            let made = as_polyline(&within(&narrow, at, to, kind).unwrap().first);
            assert!(made.closed, "{made:?}");
            assert!(made
                .vertices
                .iter()
                .all(|v| v.point.y > 20.0 || v.point.y < 1.0));
        }
    }
    // 下へ狭まる形は、間の辺を外す。平行なら、丸めは半円で閉じ、面取りはできない。
    let wide = poly(&[(0.0, 20.0), (5.0, 0.0), (35.0, 0.0), (40.0, 20.0)], false);
    let made = within(&wide, p(2.5, 10.0), p(37.5, 10.0), fillet(0.0)).unwrap();
    assert_eq!(
        (as_polyline(&made.first).vertex_count(), made.removed.len()),
        (3, 1)
    );
    let gate = poly(&[(0.0, 20.0), (0.0, 0.0), (40.0, 0.0), (40.0, 20.0)], false);
    assert!(within(&gate, p(0.0, 10.0), p(40.0, 10.0), chamfer(2.0, 2.0)).is_err());
    let made = within(&gate, p(0.0, 10.0), p(40.0, 10.0), fillet(2.0)).unwrap();
    let made = as_polyline(&made.first);
    assert!(made.closed && made.vertex_count() == 4, "{made:?}");
    assert!(made.bbox().max.eq_tol(p(40.0, 40.0)), "{made:?}");
    // 長穴の 2 本の辺は、もう丸い所を挟んでいる。
    let slot = Polyline::rounded_rectangle(p(0.0, 0.0), p(40.0, 20.0), 10.0).unwrap();
    assert!(within(&slot, p(20.0, 0.0), p(20.0, 20.0), fillet(2.0)).is_err());
}

/// 平行な 2 本は、半径によらず、間隔の半分の半円でつなぐ。端がそろっていなければ、2 本目をそろえる。
#[test]
fn parallel_lines_are_joined_by_a_half_circle() {
    let first = line(0.0, 0.0, 40.0, 0.0);
    // 2 本目の向き・長さ・位置（延ばす・切る・少しだけ重なる）。
    for (from, to) in [
        (0.0, 40.0),
        (40.0, 0.0),
        (10.0, 25.0),
        (-9.0, 70.0),
        (39.0, 60.0),
    ] {
        for (y, radius) in [(20.0, 2.0), (-20.0, 0.0), (20.0, 500.0)] {
            let second = line(from, y, to, y);
            let mid = p(f64::midpoint(from, to), y);
            let made = between(&first, &second, p(39.0, 0.0), mid, fillet(radius));
            let made = made.unwrap();
            assert_eq!(made.first, first, "1 本目は変わらない");
            let Some(Geometry::Arc(arc)) = &made.bridge else {
                panic!("円弧のはず: {made:?}");
            };
            assert!(
                eq_len(arc.radius, 10.0) && eq_len(arc.sweep(), PI),
                "{arc:?}"
            );
            let (x, far) = (40.0, to.min(from));
            assert!(arc.center.eq_tol(p(x, y / 2.0)), "{arc:?}");
            assert!(
                arc.mid_point().eq_tol(p(50.0, y / 2.0)),
                "外へふくらむ {arc:?}"
            );
            let kept = as_line(made.second.as_ref().unwrap());
            let (near, other) = if kept.a.eq_tol(p(x, y)) {
                (kept.a, kept.b)
            } else {
                (kept.b, kept.a)
            };
            assert!(near.eq_tol(p(x, y)) && other.eq_tol(p(far, y)), "{kept:?}");
        }
    }
    let same = line(50.0, 0.0, 60.0, 0.0);
    let made = between(&first, &same, p(39.0, 0.0), p(51.0, 0.0), fillet(2.0));
    assert_eq!(why(made), shape::IN_LINE);
}

/// 横に重なる所が無い平行な 2 本は、どの端を指しても、半径が 0 でも断る。端が 1 点でそろうだけでも同じ。
#[test]
fn parallel_lines_side_by_side_are_not_joined() {
    let first = line(0.0, 0.0, 100.0, 0.0);
    for (from, to) in [
        (200.0, 300.0),
        (300.0, 200.0),
        (100.0, 180.0),
        (-50.0, -10.0),
    ] {
        for radius in [0.0, 5.0] {
            for (at, near) in [(1.0, from), (99.0, from), (99.0, to)] {
                let second = line(from, 20.0, to, 20.0);
                let made = between(&first, &second, p(at, 0.0), p(near, 20.0), fillet(radius));
                assert_eq!(why(made), shape::APART, "{from}..{to}");
            }
        }
    }
    // 閉じた形の向かい合う辺は、理由が違う。
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let made = within(&rect, p(20.0, 0.0), p(20.0, 20.0), fillet(2.0));
    assert_eq!(why(made), shape::NOT_NEIGHBORS);
}

/// `c` を中心とする半径 `r` の円弧と、その内側で触れる、半径が `gap` だけ小さい円弧。どちらも `dir` の接点を通る。
fn nested_arcs(c: Point2, r: f64, gap: f64, dir: f64) -> (Geometry, Geometry) {
    let arc = |c, r| Geometry::Arc(Arc::new(c, r, dir - 1.0, dir + 1.0));
    (arc(c, r), arc(c + Vec2::from_angle(dir) * gap, r - gap))
}

/// 内側で触れる 2 つの円弧は、中心が近くても、原点から遠くても、触れる点で角になる。
#[test]
fn nested_arcs_join_where_they_touch_far_from_the_origin() {
    for (far, r) in [(0.0, 10.0), (1.0e6, 10.0), (1.0e7, 10.0), (1.0e7, 1000.0)] {
        for step in 0..60_u8 {
            let dir = f64::from(step) / 10.0;
            for gap in [r / 1000.0, r / 100.0, r / 3.0] {
                let what = format!("{far} {r} {dir} {gap}");
                let c = p(far, far * 0.7);
                let (big, small) = nested_arcs(c, r, gap, dir);
                let on = |c: Point2, r: f64, at: f64| c + Vec2::from_angle(at) * r;
                let picks = (on(c, r, dir - 0.5), on(on(c, gap, dir), r - gap, dir + 0.5));
                let made = between(&big, &small, picks.0, picks.1, fillet(0.0));
                let made = made.unwrap_or_else(|e| panic!("{what}: {e}"));
                let Geometry::Arc(first) = &made.first else {
                    panic!("{what}: 円弧のはず");
                };
                // 接点の向きは、半径の比の平方根のぶん甘く決まる。
                let off = first.end_point().dist(on(c, r, dir));
                assert!(off < r / 50.0, "{what}: {off}");
            }
        }
    }
}

/// もう滑らかにつながっている 2 本には、半径を大きくしてとは言わない。
#[test]
fn smooth_arcs_are_never_told_to_grow() {
    let mut rng = Lcg::new(11);
    for _ in 0..400 {
        let r = rng.next_f64(100.0, 1000.0);
        let (gap, dir) = (r * rng.next_f64(0.1, 0.9), rng.next_f64(0.0, TAU));
        let (big, small) = nested_arcs(random_point(&mut rng), r, gap, dir);
        let picks = (point_on(&mut rng, &big), point_on(&mut rng, &small));
        let kind = fillet(rng.next_f64(10.0, 1000.0));
        if let Err(why) = between(&big, &small, picks.0, picks.1, kind) {
            assert!(!why.to_string().contains(shape::TOO_SMALL), "{r} {gap}");
        }
    }
}

/// できない理由は、場合ごとに次にすることを言う。
#[test]
fn refusals_say_what_to_do_next() {
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let (bottom, right) = (p(20.0, 0.0), p(40.0, 10.0));
    let sides = |kind| why(within(&rect, bottom, right, kind));
    assert_eq!(sides(fillet(30.0)), shape::TOO_LARGE);
    assert_eq!(sides(chamfer(30.0, 30.0)), shape::TOO_FAR);
    assert_eq!(sides(fillet(0.0)), shape::ALREADY_SHARP);

    let (a, b) = (line(0.0, 0.0, 10.0, 0.0), line(0.0, 5.0, 10.0, 5.0));
    let lines = |kind| why(between(&a, &b, p(5.0, 0.0), p(5.0, 5.0), kind));
    assert_eq!(lines(chamfer(2.0, 2.0)), shape::PARALLEL_CHAMFER);
    assert_eq!(lines(chamfer(0.0, 0.0)), shape::NO_CROSSING);

    // 離れた円には、小さすぎる弧は届かない。
    let ring = |x: f64| Geometry::Circle(Circle::new(p(x, 0.0), 5.0));
    let far = between(
        &ring(0.0),
        &ring(100.0),
        p(0.0, 5.0),
        p(100.0, 5.0),
        fillet(2.0),
    );
    assert_eq!(why(far), shape::TOO_SMALL);

    let round = as_polyline(&within(&rect, bottom, right, fillet(5.0)).unwrap().first);
    let arc = round.segments().find_map(|s| match s {
        Segment::Arc(a) => Some(a.midpoint()),
        Segment::Line(_) => None,
    });
    let arc = arc.expect("丸い所");
    assert_eq!(
        why(within(&round, bottom, arc, fillet(3.0))),
        shape::ALREADY_SMOOTH
    );
    assert_eq!(
        why(within(&round, bottom, arc, chamfer(1.0, 1.0))),
        shape::ROUND_PART
    );
    // ばらした後の線と円弧も、もう滑らかと言う。
    let parts: Vec<Geometry> = round
        .segments()
        .map(|s| match s {
            Segment::Line(l) => Geometry::Line(l),
            Segment::Arc(a) => Geometry::Arc(a.to_arc().expect("円弧")),
        })
        .collect();
    let at = parts
        .iter()
        .position(|g| matches!(g, Geometry::Arc(_)))
        .expect("円弧");
    let near_side = as_line(&parts[at - 1]).midpoint();
    let made = between(&parts[at - 1], &parts[at], near_side, arc, fillet(3.0));
    assert_eq!(why(made), shape::ALREADY_SMOOTH);
}

/// ふくらみが 6 桁に丸められた角丸（DXF から読んだもの）も、丸い角とみなして新しい半径にする。
#[test]
fn a_rounding_with_six_digits_is_still_a_rounding() {
    let bulge = 0.414_214;
    let corner = |ax, ay, bx, by| [PolyVertex::new(p(ax, ay), bulge), p(bx, by).into()];
    let vertices = [
        corner(35.0, 0.0, 40.0, 5.0),
        corner(40.0, 15.0, 35.0, 20.0),
        corner(5.0, 20.0, 0.0, 15.0),
        corner(0.0, 5.0, 5.0, 0.0),
    ];
    let round = Polyline::with_bulges(vertices.concat(), true);
    let made = all_corners(&round, fillet(3.0)).unwrap();
    assert_eq!((made.changed, made.skipped), (4, 0));
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let direct = as_polyline(&all_corners(&rect, fillet(3.0)).unwrap().first);
    let made = as_polyline(&made.first);
    assert_eq!(made.vertex_count(), 8);
    assert!(eq_len(made.area(), direct.area()) && eq_len(made.length(), direct.length()));
}

/// 印を付ける部分は、ポリラインなら指した辺だけ。
#[test]
fn only_the_picked_side_is_marked() {
    let rect = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0)));
    let side = as_polyline(&picked_part(&rect, p(20.0, 1.0)).unwrap());
    assert_eq!(
        side.vertices,
        poly(&[(0.0, 0.0), (40.0, 0.0)], false).vertices
    );
    let whole = line(0.0, 0.0, 10.0, 0.0);
    assert_eq!(picked_part(&whole, p(5.0, 0.0)), Some(whole));
}

/// 面取りした形にもう一度 `P`。同じ距離なら、変えずに断る。違う距離なら、もとの角から測り直す（角丸めとそろえる）。
#[test]
fn chamfering_all_corners_again_does_not_cut_deeper() {
    let sharp = Polyline::rectangle(p(0.0, 0.0), p(100.0, 60.0));
    let all = |p: &Polyline, kind| all_corners(p, kind).map(|c| as_polyline(&c.first));
    for (kind, start) in [
        (chamfer(10.0, 10.0), 0),
        (chamfer(12.0, 5.0), 3),
        (chamfer(25.0, 25.0), 1),
    ] {
        let mut cut = all(&sharp, kind).unwrap();
        // 面取りの線から始まる並びでも同じ。
        cut.vertices.rotate_left(start);
        assert_eq!(
            why(all_corners(&cut, kind)),
            shape::SAME_DISTANCE,
            "{kind:?}"
        );
        for again in [chamfer(3.0, 3.0), chamfer(6.0, 15.0)] {
            let made = all_corners(&cut, again).unwrap();
            assert_eq!((made.changed, made.skipped), (4, 0), "{kind:?} {again:?}");
            let (made, expected) = (as_polyline(&made.first), all(&sharp, again).unwrap());
            assert_eq!(made.vertices.len(), 8);
            for v in &made.vertices {
                let mut corners = expected.vertices.iter();
                assert!(
                    corners.any(|e| near(e.point, v.point)),
                    "{kind:?} {again:?} {v:?}"
                );
            }
        }
    }
    // 1 か所だけ面取りした形では、残りの 3 つだけが変わる。
    let one = within(&sharp, p(95.0, 0.0), p(100.0, 5.0), chamfer(10.0, 10.0)).unwrap();
    let rest = all_corners(&as_polyline(&one.first), chamfer(10.0, 10.0)).unwrap();
    assert_eq!((rest.changed, rest.skipped), (3, 0));
    assert_eq!(as_polyline(&rest.first).vertices.len(), 8);
    // もとから八角形のものは、角が 8 つある。
    let eighth = std::f64::consts::FRAC_PI_4;
    let corner = |i: u32| {
        let (sin, cos) = (f64::from(i) * eighth).sin_cos();
        (50.0 * cos, 50.0 * sin)
    };
    let octagon = poly(&(0..8).map(corner).collect::<Vec<_>>(), true);
    let made = all_corners(&octagon, chamfer(5.0, 5.0)).unwrap();
    assert_eq!((made.changed, made.skipped), (8, 0));
}

/// 少し先細りの長穴に `P`。どちらの端の丸みも、角とはみなさない。鋭い角の小さな丸みは、角のまま。
#[test]
fn the_ends_of_a_tapered_slot_are_not_corners() {
    let slot = |far: f64| {
        // 半径 10 と `far` の円を、100 離して外から接線でつないだ形。
        let (near_r, length) = (10.0, 100.0);
        let tilt = f64::asin((near_r - far) / length);
        let on = |x: f64, r: f64, side: f64| p(x + r * tilt.sin(), side * r * tilt.cos());
        let bulge = |turn: f64| (turn / 4.0).tan();
        let pi = std::f64::consts::PI;
        let vertices = vec![
            PolyVertex::new(on(0.0, near_r, -1.0), 0.0),
            PolyVertex::new(on(length, far, -1.0), bulge(pi - 2.0 * tilt)),
            PolyVertex::new(on(length, far, 1.0), 0.0),
            PolyVertex::new(on(0.0, near_r, 1.0), bulge(pi + 2.0 * tilt)),
        ];
        Polyline::with_bulges(vertices, true)
    };
    for far in [9.9, 9.0, 11.0] {
        let made = all_corners(&slot(far), fillet(3.0));
        assert_eq!(why(made), "処理する角がありません", "{far}");
    }
    let wedge = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 30.0)], true);
    let round = all_corners(&wedge, fillet(1.0)).unwrap();
    let again = all_corners(&as_polyline(&round.first), fillet(2.0)).unwrap();
    assert_eq!((again.changed, again.skipped), (3, 0));
}

/// わずかに平行でない 2 本（座標の丸められた図面）は、何千万も先の角まで延ばさず、平行な 2 本と同じに扱う。
#[test]
fn almost_parallel_lines_are_parallel() {
    let (a, b) = (line(0.0, 0.0, 100.0, 0.0), line(0.0, 10.0, 100.0, 10.0001));
    let picks = [p(90.0, 0.0), p(90.0, 10.0)];
    for kind in [fillet(3.0), fillet(0.0)] {
        let made = between(&a, &b, picks[0], picks[1], kind).unwrap();
        assert!(made.half_circle.is_some_and(|r| (r - 5.0).abs() < 0.001));
        let second = as_line(&made.second.unwrap());
        assert!((second.length() - 100.0).abs() < 0.001, "{second:?}");
    }
    let cut = between(&a, &b, picks[0], picks[1], chamfer(3.0, 3.0));
    assert_eq!(why(cut), shape::PARALLEL_CHAMFER);
    // 目で見て分かる傾きなら、これまでどおり角まで延ばす。
    let tilted = line(0.0, 10.0, 100.0, 9.0);
    let made = between(&a, &tilted, picks[0], picks[1], fillet(0.0)).unwrap();
    assert!(near(as_line(&made.first).b, p(1000.0, 0.0)));
}

/// 重なりがごく短い平行な 2 本。指した側を残す端でつなぐ。長く残るなら、指した端でつなぐ。
#[test]
fn a_short_overlap_keeps_the_clicked_side() {
    let (a, b) = (line(0.0, 0.0, 100.0, 0.0), line(99.5, 10.0, 200.0, 10.0));
    let made = between(&a, &b, p(98.0, 0.0), p(120.0, 10.0), fillet(3.0)).unwrap();
    assert!(same_line(
        as_line(&made.second.unwrap()),
        0.0,
        10.0,
        200.0,
        10.0
    ));
    let longer = line(0.0, 10.0, 120.0, 10.0);
    let made = between(&a, &longer, p(98.0, 0.0), p(118.0, 10.0), fillet(3.0)).unwrap();
    assert!(same_line(
        as_line(&made.second.unwrap()),
        0.0,
        10.0,
        100.0,
        10.0
    ));
}
