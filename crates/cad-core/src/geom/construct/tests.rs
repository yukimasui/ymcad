use super::*;
use crate::geom::test_util::{pick, random_polyline};
use crate::geom::tolerance::EPS_REL;
use crate::geom::{Line, Xline};
use crate::snap::test_util::Lcg;
use std::f64::consts::FRAC_PI_4;

/// 比べるときに許すずれ。座標は ±100、半径は大きくて数百なので、これで十分に細かい。
const LOOSE: f64 = EPS_REL * 1.0e6;
/// 乱数で試す回数。
const ROUNDS: u32 = 3000;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn anywhere(rng: &mut Lcg) -> Point2 {
    p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0))
}

fn near(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= LOOSE, "{what}: {a} と {b}");
}

/// 線分・構築線・円・円弧・ポリラインのどれかと、指した所。
fn random_contact(rng: &mut Lcg) -> Contact {
    loop {
        let (a, b) = (anywhere(rng), anywhere(rng));
        let radius = rng.next_f64(1.0, 50.0);
        let from = rng.next_f64(0.0, TAU);
        let geom = match pick(rng, 5) {
            0 => Some(Geometry::Line(Line::new(a, b))),
            1 => Xline::new(a, b - a).map(Geometry::Xline),
            2 => Some(Geometry::Circle(Circle::new(a, radius))),
            3 => Some(Geometry::Arc(Arc::new(a, radius, from, from + 2.0))),
            _ => Some(Geometry::Polyline(random_polyline(rng, true))),
        };
        if let Some(contact) = geom.and_then(|g| Contact::of(&g, b)) {
            return contact;
        }
    }
}

/// 相手の線・円から円の中心までの距離で、接していることを確かめる（`touch` を使わない）。
fn assert_tangent(c: &Circle, contact: &Contact, what: &str) {
    let off = match contact.carrier {
        Carrier::Line(q, d) => (d.cross(c.center - q).abs() - c.radius).abs(),
        Carrier::Circle(q, r) => {
            let gap = c.center.dist(q);
            (gap - (r + c.radius))
                .abs()
                .min((gap - (r - c.radius).abs()).abs())
        }
    };
    // 巨大な円では、半径の桁が残りを決める。ほとんどまっすぐな弧の辺は、半径が 10 億を超える。
    let theirs = match contact.carrier {
        Carrier::Line(..) => 0.0,
        Carrier::Circle(_, r) => r,
    };
    let allowed = LOOSE * (c.radius.max(theirs) / 100.0).max(1.0);
    assert!(
        off <= allowed,
        "{what}: 接点でのずれ {off}、半径 {}",
        c.radius
    );
}

#[test]
fn a_circle_through_three_points_passes_all_of_them() {
    let mut rng = Lcg::new(1291);
    let mut made = 0;
    for _ in 0..ROUNDS {
        let points = [anywhere(&mut rng), anywhere(&mut rng), anywhere(&mut rng)];
        let Some(c) = circle_through(points[0], points[1], points[2]) else {
            continue;
        };
        made += 1;
        for q in points {
            let allowed = LOOSE * (c.radius / 100.0).max(1.0);
            let off = (c.center.dist(q) - c.radius).abs();
            assert!(off <= allowed, "{points:?}: ずれ {off}、半径 {}", c.radius);
        }
    }
    assert!(made > ROUNDS - 10, "{made}");
}

#[test]
fn three_points_in_a_row_have_no_circle() {
    let row = [p(0.0, 0.0), p(3.0, 1.0), p(9.0, 3.0)];
    for [i, j, k] in [[0, 1, 2], [1, 0, 2], [2, 0, 1]] {
        assert_eq!(circle_through(row[i], row[j], row[k]), None);
    }
    assert_eq!(circle_through(row[0], row[0], row[1]), None, "2 点が重なる");
    assert_eq!(circle_through(row[0], row[1], row[0]), None);
    assert_eq!(circle_through(row[0], row[0], row[0]), None);
    // 原点から遠い小さな円でも、桁が落ちない。
    let far = p(1.0e6, -1.0e6);
    let c = circle_through(far, far + Vec2::new(2.0, 0.0), far + Vec2::new(1.0, 1.0));
    near(c.expect("円がある").radius, 1.0, "半径");
}

/// 半径の範囲の中なら必ず円があり、2 つに接していて、半径は頼んだとおり。範囲の外なら無い。
#[test]
fn a_circle_of_a_radius_touches_both() {
    let mut rng = Lcg::new(1292);
    let (mut made, mut missing) = (0, 0);
    for round in 0..ROUNDS {
        let (a, b) = (random_contact(&mut rng), random_contact(&mut rng));
        let radius = rng.next_f64(0.5, 80.0);
        let ranges = tangent_radii(&a, &b);
        let margin = LOOSE;
        let inside = ranges
            .iter()
            .any(|(lo, hi)| radius > lo + margin && radius < hi - margin);
        let outside = ranges
            .iter()
            .all(|(lo, hi)| radius < lo - margin || radius > hi + margin);
        let what = format!("{round}: {a:?} {b:?} 半径 {radius}");
        match tangent_of_radius(&a, &b, radius) {
            Some(c) => {
                made += 1;
                assert!(!outside, "範囲の外にできた: {what}");
                assert_eq!(c.radius, radius, "{what}");
                assert_tangent(&c, &a, &what);
                assert_tangent(&c, &b, &what);
            }
            None => {
                missing += 1;
                assert!(!inside, "範囲の中に無い: {what} {ranges:?}");
            }
        }
    }
    assert!(made > 1000 && missing > 100, "{made} / {missing}");
}

/// 指した所に近いほう。直角の 2 本なら、4 つの隅のうち指した側の隅。
#[test]
fn the_circle_nearest_to_the_picked_places_wins() {
    let across = Geometry::Line(Line::new(p(-10.0, 0.0), p(10.0, 0.0)));
    let up = Geometry::Line(Line::new(p(0.0, -10.0), p(0.0, 10.0)));
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
        let a = Contact::of(&across, p(6.0 * x, 0.0)).expect("線分");
        let b = Contact::of(&up, p(0.0, 5.0 * y)).expect("線分");
        let c = tangent_of_radius(&a, &b, 2.0).expect("接する円");
        assert!(c.center.eq_tol(p(2.0 * x, 2.0 * y)), "{c:?}");
    }
}

/// 平行な 2 本・同心の 2 円では、半径が決まっている。場所は指した所。
#[test]
fn between_parallels_the_radius_is_given_by_the_gap() {
    let low = Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0)));
    let high = Geometry::Line(Line::new(p(10.0, 6.0), p(0.0, 6.0)));
    let a = Contact::of(&low, p(4.0, 0.0)).expect("線分");
    let b = Contact::of(&high, p(6.0, 6.0)).expect("線分");
    let c = tangent_of_fixed_radius(&a, &b).expect("接する円");
    assert!(
        c.center.eq_tol(p(5.0, 3.0)) && eq_len(c.radius, 3.0),
        "{c:?}"
    );
    assert_eq!(tangent_of_radius(&a, &b, 2.0), None);
    let up = Geometry::Line(Line::new(p(0.0, 0.0), p(0.0, 9.0)));
    let up = Contact::of(&up, p(0.0, 5.0)).expect("線分");
    assert_eq!(
        tangent_of_fixed_radius(&a, &up),
        None,
        "交わる 2 本は選べる"
    );

    let inner = Geometry::Circle(Circle::new(p(0.0, 0.0), 4.0));
    let outer = Geometry::Circle(Circle::new(p(0.0, 0.0), 10.0));
    let a = Contact::of(&inner, p(0.0, 4.0)).expect("円");
    let b = Contact::of(&outer, p(0.0, 10.0)).expect("円");
    let c = tangent_of_fixed_radius(&a, &b).expect("接する円");
    assert!(
        c.center.eq_tol(p(0.0, 7.0)) && eq_len(c.radius, 3.0),
        "{c:?}"
    );
    // 内側の円の反対側を指せば、囲む円。
    let below = Contact::of(&inner, p(0.0, -4.0)).expect("円");
    let c = tangent_of_fixed_radius(&below, &b).expect("接する円");
    assert!(
        c.center.eq_tol(p(0.0, 3.0)) && eq_len(c.radius, 7.0),
        "{c:?}"
    );

    assert!(b.is_on_same_curve(&b) && !a.is_on_same_curve(&b));
    assert_eq!(tangent_of_fixed_radius(&a, &a), None, "同じ円");
}

/// 3 つに接する円。先に円を決めてから、それに接する 3 つを作るので、答えが必ずある。
#[test]
fn a_circle_touching_three_is_always_found() {
    three_that_touch_a_hidden_circle(1293, |rng| rng.next_f64(1.0, 40.0));
}

/// 大きさが 1 万倍まで違う相手が混ざっても見つかる（`settled` で詰めないと、2% ほどが見つからない）。
#[test]
fn shapes_of_very_different_sizes_are_touched_too() {
    three_that_touch_a_hidden_circle(1302, |rng| 10f64.powf(rng.next_f64(0.0, 4.0)));
}

fn three_that_touch_a_hidden_circle(seed: u32, size: impl Fn(&mut Lcg) -> f64) {
    let mut rng = Lcg::new(seed);
    for round in 0..ROUNDS {
        let hidden = Circle::new(anywhere(&mut rng), rng.next_f64(2.0, 60.0));
        let start = rng.next_f64(0.0, TAU);
        let contacts: Vec<Contact> = (0..3u32)
            .map(|i| {
                // 接点が 3 つとも離れるようにする。
                let angle = start + 2.0 * f64::from(i) + rng.next_f64(-0.5, 0.5);
                let touch = hidden.center + Vec2::polar(angle, hidden.radius);
                let out = Vec2::polar(angle, 1.0);
                let r = size(&mut rng);
                let geom = match pick(&mut rng, 3) {
                    0 => Geometry::Line(Line::new(touch, touch + out.perp() * r)),
                    1 => Geometry::Circle(Circle::new(touch + out * r, r)),
                    _ => Geometry::Circle(Circle::new(touch - out * r, r)),
                };
                Contact::of(&geom, touch).expect("相手")
            })
            .collect();
        let found = tangent_to_three(&contacts[0], &contacts[1], &contacts[2]);
        let what = format!("{round}: {hidden:?} {contacts:?}");
        let found = found.unwrap_or_else(|| panic!("見つからない: {what}"));
        for contact in &contacts {
            assert_tangent(&found, contact, &what);
        }
        // 接点そのものを指したので、隠した円より離れたものは選ばれない。
        let missed: f64 = contacts.iter().filter_map(|c| c.miss(&found)).sum();
        assert!(missed <= LOOSE * 100.0, "{what}: {found:?} ずれ {missed}");
    }
}

/// 出てきた円は、相手が何であっても接している。
#[test]
fn whatever_is_found_for_three_really_touches() {
    let mut rng = Lcg::new(1294);
    let mut made = 0;
    for round in 0..ROUNDS {
        let c = [(); 3].map(|()| random_contact(&mut rng));
        if let Some(found) = tangent_to_three(&c[0], &c[1], &c[2]) {
            made += 1;
            for contact in &c {
                assert_tangent(&found, contact, &format!("{round}: {c:?}"));
            }
        }
    }
    assert!(made > 2000, "{made}");
}

#[test]
fn the_incircle_of_a_triangle_is_found_far_from_the_origin() {
    for far in [Vec2::ZERO, Vec2::new(1.0e6, -1.0e6)] {
        let corner = [p(0.0, 0.0) + far, p(4.0, 0.0) + far, p(0.0, 3.0) + far];
        let side = |i: usize| {
            let (a, b) = (corner[i], corner[(i + 1) % 3]);
            Contact::of(&Geometry::Line(Line::new(a, b)), a.lerp(b, 0.5)).expect("辺")
        };
        let c = tangent_to_three(&side(0), &side(1), &side(2)).expect("内接円");
        assert!(
            c.center.eq_tol(p(1.0, 1.0) + far) && eq_len(c.radius, 1.0),
            "{c:?}"
        );
    }
    // 平行な 3 本に接する円は無い。
    let level = |y: f64| {
        let l = Line::new(p(0.0, y), p(10.0, y));
        Contact::of(&Geometry::Line(l), p(5.0, y)).expect("線分")
    };
    assert_eq!(
        tangent_to_three(&level(0.0), &level(1.0), &level(3.0)),
        None
    );
}

#[test]
fn a_circle_through_a_point_passes_it() {
    let mut rng = Lcg::new(1295);
    let mut made = 0;
    for round in 0..ROUNDS {
        let (a, b) = (random_contact(&mut rng), random_contact(&mut rng));
        let through = anywhere(&mut rng);
        if let Some(c) = tangent_through(&a, &b, through) {
            made += 1;
            let what = format!("{round}: {a:?} {b:?} {through:?}");
            assert_tangent(&c, &a, &what);
            assert_tangent(&c, &b, &what);
            let allowed = LOOSE * (c.radius / 100.0).max(1.0);
            assert!(
                (c.center.dist(through) - c.radius).abs() <= allowed,
                "{what}"
            );
        }
    }
    assert!(made > 1500, "{made}");
}

/// 半径から作った弧は、両端を通り、半径が頼んだとおり。4 つのうち、指した所にいちばん近い。
#[test]
fn an_arc_of_a_radius_has_that_radius() {
    let mut rng = Lcg::new(1296);
    for _ in 0..ROUNDS {
        let (a, b, toward) = (anywhere(&mut rng), anywhere(&mut rng), anywhere(&mut rng));
        let half = a.dist(b) / 2.0;
        let radius = half * rng.next_f64(1.01, 4.0);
        let bulge = bulge_of_radius(a, b, radius, Some(toward)).expect("届く");
        let arc = arc_of_bulge(a, b, bulge).expect("弧になる");
        near(arc.radius, radius, "半径");
        let ends = [arc.start_point(), arc.end_point()];
        let far = |q: Point2| ends[0].dist(q).min(ends[1].dist(q));
        near(far(a), 0.0, "始点");
        near(far(b), 0.0, "終点");
        for other in [bulge, -bulge, 1.0 / bulge, -1.0 / bulge] {
            let theirs = Segment::new(a, b, other).dist_to(toward);
            assert!(arc.dist_to(toward) <= theirs + LOOSE, "もっと近い弧がある");
        }
        assert_eq!(bulge_of_radius(a, b, half * 0.99, None), None, "届かない");
    }
    // ちょうど半分なら半円。カーソルが無ければ反時計回りの短いほう。
    let (a, b) = (p(0.0, 0.0), p(10.0, 0.0));
    near(bulge_of_radius(a, b, 5.0, None).expect("半円"), 1.0, "半円");
    assert!(bulge_of_radius(a, b, 10.0, None).is_some_and(|x| x > 0.0 && x < 1.0));
    for bad in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        assert_eq!(bulge_of_radius(a, b, bad, None), None, "{bad}");
    }
    assert_eq!(bulge_of_radius(a, a, 5.0, None), None, "同じ点");
}

/// 中心角から作った弧は、その角度を持ち、指した側へふくらむ。
#[test]
fn an_arc_of_an_angle_has_that_angle() {
    let mut rng = Lcg::new(1297);
    for _ in 0..ROUNDS {
        let (a, b, toward) = (anywhere(&mut rng), anywhere(&mut rng), anywhere(&mut rng));
        let angle = rng.next_f64(0.05, 6.2);
        let bulge = bulge_of_angle(a, b, angle, Some(toward)).expect("ある");
        let arc = arc_of_bulge(a, b, bulge).expect("弧になる");
        near(arc.sweep(), angle, "中心角");
        let side = |q: Point2| (b - a).cross(q - a);
        assert!(side(arc.mid_point()) * side(toward) >= 0.0, "ふくらむ側");
    }
    let (a, b) = (p(0.0, 0.0), p(10.0, 0.0));
    near(bulge_of_angle(a, b, PI, None).expect("半円"), 1.0, "半円");
    for bad in [0.0, -1.0, TAU, f64::NAN] {
        assert_eq!(bulge_of_angle(a, b, bad, None), None, "{bad}");
    }
}

#[test]
fn an_arc_about_a_center_starts_where_it_was_told() {
    let mut rng = Lcg::new(1298);
    for _ in 0..ROUNDS {
        let (center, start) = (anywhere(&mut rng), anywhere(&mut rng));
        let sweep = rng.next_f64(-6.2, 6.2);
        let Some(arc) = arc_about(center, start, sweep) else {
            continue;
        };
        near(arc.sweep(), sweep.abs(), "中心角");
        near(arc.radius, center.dist(start), "半径");
        let first = if sweep > 0.0 {
            arc.start_point()
        } else {
            arc.end_point()
        };
        near(first.dist(start), 0.0, "始点");
    }
    let (center, start) = (p(0.0, 0.0), p(5.0, 0.0));
    let quarter = arc_about(center, start, -FRAC_PI_4).expect("ある");
    assert!(quarter.start_point().y < 0.0, "負なら時計回り: {quarter:?}");
    assert_eq!(arc_about(center, start, 0.0), None);
    assert_eq!(arc_about(center, start, TAU), None);
    assert_eq!(arc_about(center, center, 1.0), None);
}

/// 辺の長さと、中心からの距離が全部そろう。内接なら角が、外接なら辺が円に触れる。
#[test]
fn polygons_are_regular() {
    let mut rng = Lcg::new(1299);
    for round in 0..600 {
        let sides = if round == 0 {
            1024
        } else {
            3 + pick(&mut rng, 30)
        };
        let (center, at) = (anywhere(&mut rng), anywhere(&mut rng));
        let radius = center.dist(at);
        let inside = polygon_inscribed(center, at, sides);
        let around = polygon_circumscribed(center, at, sides);
        let on_edge = polygon_on_edge(center, at, sides);
        assert_eq!(inside.vertices[0].point, at);
        assert!(around.dist_to(at) <= LOOSE, "辺の真ん中");
        assert_eq!(
            [on_edge.vertices[0].point, on_edge.vertices[1].point],
            [center, at]
        );
        for v in &inside.vertices {
            near(v.point.dist(center), radius, "内接の角");
        }
        for s in around.segments() {
            near(
                s.start().lerp(s.end(), 0.5).dist(center),
                radius,
                "外接の辺",
            );
        }
        for made in [&inside, &around, &on_edge] {
            assert!(made.closed && made.vertices.len() == sides as usize);
            let first = made.vertices[0].point.dist(made.vertices[1].point);
            for s in made.segments() {
                near(s.start().dist(s.end()), first, "辺の長さ");
            }
            let q: Vec<Point2> = made.points().take(3).collect();
            assert!((q[1] - q[0]).cross(q[2] - q[1]) > 0.0, "反時計回り");
        }
    }
}

#[test]
fn an_upright_polygon_stands_on_a_level_side() {
    for sides in 3..12 {
        for circumscribed in [false, true] {
            let at = p(3.0, 4.0) + upright_arm(5.0, sides, circumscribed);
            let make = if circumscribed {
                polygon_circumscribed
            } else {
                polygon_inscribed
            };
            let made = make(p(3.0, 4.0), at, sides);
            let lowest = made.points().map(|q| q.y).fold(f64::INFINITY, f64::min);
            let on_floor = made.points().filter(|q| eq_len(q.y, lowest)).count();
            assert_eq!(on_floor, 2, "{sides} 角形: {made:?}");
        }
    }
}

/// 傾いた矩形は、1 つ目の辺が指した 2 点で、角は直角、残りの辺は高さのとおり。
#[test]
fn a_rectangle_on_an_edge_is_square_to_it() {
    let mut rng = Lcg::new(1300);
    for _ in 0..ROUNDS {
        let (a, b) = (anywhere(&mut rng), anywhere(&mut rng));
        let height = rng.next_f64(1.0, 50.0) * if pick(&mut rng, 2) == 0 { 1.0 } else { -1.0 };
        let made = rectangle_on_edge(a, b, height, 0.0).expect("ある");
        let q: Vec<Point2> = made.points().collect();
        assert_eq!((q.len(), q[0], q[1]), (4, a, b));
        near((q[1] - q[0]).dot(q[2] - q[1]) / a.dist(b), 0.0, "直角");
        near(
            (b - a).normalized().expect("長さ").cross(q[2] - b),
            height,
            "高さ",
        );
        assert!(
            ((q[3] - q[0]) - (q[2] - q[1])).len() <= LOOSE,
            "向かい合う辺"
        );
        // 角丸。面積は、角 4 つで `(4 - π) r²` だけ減る。
        let r = height.abs().min(a.dist(b)) / 4.0;
        let round = rectangle_on_edge(a, b, height, r).expect("丸められる");
        let lost = (4.0 - PI) * r * r;
        near(round.area().abs(), a.dist(b) * height.abs() - lost, "面積");
        assert_eq!(
            rectangle_on_edge(a, b, height, r * 2.1),
            None,
            "丸めきれない"
        );
    }
    assert_eq!(rectangle_on_edge(p(0.0, 0.0), p(0.0, 0.0), 5.0, 0.0), None);
    assert_eq!(rectangle_on_edge(p(0.0, 0.0), p(9.0, 0.0), 0.0, 0.0), None);
}

/// 指した所からけた違いに遠い端点を持つ線でも、接する円が見つかり、指した所の近くで接している。
#[test]
fn far_ends_do_not_cost_precision() {
    let mut rng = Lcg::new(1301);
    for round in 0..ROUNDS {
        let far = 10f64.powf(rng.next_f64(3.0, 9.0));
        let start = rng.next_f64(0.0, TAU);
        let contacts = [0.0, 1.9, 4.1].map(|turn| {
            let (at, dir) = (anywhere(&mut rng), Vec2::polar(start + turn, 1.0));
            let line = Line::new(at - dir * far, at + dir * far * rng.next_f64(0.0, 2.0));
            Contact::of(&Geometry::Line(line), at).expect("線分")
        });
        let [a, b, c] = &contacts;
        let what = format!("{round}: {contacts:?}");
        let radius = rng.next_f64(0.5, 80.0);
        for (found, touched) in [
            (tangent_of_radius(a, b, radius), &contacts[..2]),
            (tangent_through(a, b, c.near), &contacts[..2]),
            (tangent_to_three(a, b, c), &contacts[..]),
        ] {
            let found = found.unwrap_or_else(|| panic!("見つからない: {what}"));
            for contact in touched {
                assert_tangent(&found, contact, &what);
            }
        }
    }
}
