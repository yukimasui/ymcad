//! 曲線の近似を、元の式とじかに比べる。式は、本体の計算（ベジエ曲線への直し方）を使わずに書く。

use super::*;
use crate::geom::tolerance::EPS_LEN;
use crate::geom::Segment;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 歯止めの無い、いつもの細かさ。
fn plenty() -> Budget {
    Budget::new(usize::MAX, usize::MAX)
}

/// 組の並び。
fn pairs<'a>(all: &[(i32, &'a str)]) -> Vec<Pair<'a>> {
    let pair = |&(code, value)| Pair {
        code,
        value,
        line: 0,
    };
    all.iter().map(pair).collect()
}

/// B スプラインの定義の式（Cox–de Boor）そのままの、`i` 番目の重み。
fn basis(knots: &[f64], i: usize, degree: usize, t: f64) -> f64 {
    if degree == 0 {
        // 最後の節点も、最後の区間に入れる。
        let is_last = t >= knots[i + 1] && knots[i + 1..].iter().all(|k| *k <= knots[i + 1]);
        let is_inside = knots[i] <= t && (t < knots[i + 1] || is_last);
        return f64::from(u8::from(knots[i] < knots[i + 1] && is_inside));
    }
    let part = |above: f64, below: f64, i: usize| {
        if below == 0.0 {
            0.0
        } else {
            above / below * basis(knots, i, degree - 1, t)
        }
    };
    part(t - knots[i], knots[i + degree] - knots[i], i)
        + part(
            knots[i + degree + 1] - t,
            knots[i + degree + 1] - knots[i + 1],
            i + 1,
        )
}

impl BSpline {
    fn by_definition(&self, t: f64) -> Point2 {
        let (mut sum, mut total) = (Vec2::ZERO, 0.0);
        for (i, point) in self.controls.iter().enumerate() {
            let weight = self.weights.get(i).copied().unwrap_or(1.0);
            let share = weight * basis(&self.knots, i, self.degree, t);
            sum = sum + point.to_vec() * share;
            total += share;
        }
        Point2::ORIGIN + sum / total
    }

    /// 曲線の上の点を、細かく。
    fn samples(&self) -> Vec<Point2> {
        let (from, to) = (self.knots[self.degree], self.knots[self.controls.len()]);
        let at = |n: u32| self.by_definition(from + (to - from) * f64::from(n) / 2000.0);
        (0..=2000).map(at).collect()
    }

    fn fitted(&self) -> Option<Geometry> {
        fit(&self.beziers()?, &mut plenty())
    }
}

fn polyline(geom: &Geometry) -> &Polyline {
    match geom {
        Geometry::Polyline(p) => p,
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

/// 形が、`curve`（細かく取った点の並び）と許す幅の中で重なる。
fn assert_fits(geom: &Geometry, curve: &[Point2]) {
    let shape = polyline(geom);
    let tolerance = Aabb::from_points(curve.iter().copied()).size().len() * CURVE_FIT_RATIO;
    for q in curve {
        let away = shape.dist_to(*q);
        assert!(
            away <= tolerance * 1.01,
            "{q:?} から {away}（{tolerance} まで）"
        );
    }
    // 逆に、曲線の無い所へはみ出していない。点と点のあいだの弦のぶん、少し緩く。
    let chords = Polyline::new(curve.to_vec(), false);
    for segment in shape.segments() {
        for n in 0..=10 {
            let q = segment.point_at(f64::from(n) / 10.0);
            let away = chords.dist_to(q);
            assert!(away <= tolerance * 3.0, "{q:?} が {away} はみ出した");
        }
    }
    let first = shape.vertices[0].point;
    assert!(first.dist(curve[0]) <= EPS_LEN, "始点");
    if !shape.closed {
        let last = shape.vertices[shape.vertices.len() - 1].point;
        assert!(last.dist(curve[curve.len() - 1]) <= EPS_LEN, "終点");
    }
}

/// 区間のつなぎ目で、向きが変わる角 [rad] の、大きいほうから。
fn turns(shape: &Polyline) -> Vec<f64> {
    let segments: Vec<Segment> = shape.segments().collect();
    let leaving = |s: &Segment| Segment::new(s.end(), s.start(), -bulge_of(s)).end_direction();
    let mut turns: Vec<f64> = segments
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0].end_direction(), leaving(&pair[1]));
            let (a, b) = (a.expect("長さがある"), -b.expect("長さがある"));
            a.cross(b).atan2(a.dot(b)).abs()
        })
        .collect();
    turns.sort_by(|a, b| b.total_cmp(a));
    turns
}

fn bulge_of(s: &Segment) -> f64 {
    match s {
        Segment::Line(_) => 0.0,
        Segment::Arc(a) => a.bulge(),
    }
}

fn spline_of(degree: usize, knots: &[f64], weights: &[f64], controls: &[Point2]) -> BSpline {
    BSpline {
        degree,
        knots: knots.to_vec(),
        weights: weights.to_vec(),
        controls: controls.to_vec(),
    }
}

/// S 字の 3 次。節点の間隔がそろっていない。
fn wave() -> BSpline {
    let controls = [
        p(0.0, 0.0),
        p(10.0, 30.0),
        p(40.0, -20.0),
        p(60.0, 25.0),
        p(75.0, 5.0),
        p(100.0, 10.0),
    ];
    let knots = [0.0, 0.0, 0.0, 0.0, 1.0, 5.0, 6.0, 6.0, 6.0, 6.0];
    spline_of(3, &knots, &[], &controls)
}

/// 制御点の始まりを終わりに繰り返して、一周する曲線（端の節点は重ならない）。
fn periodic() -> BSpline {
    let ring = [p(0.0, 0.0), p(50.0, -10.0), p(60.0, 40.0), p(10.0, 50.0)];
    let controls: Vec<Point2> = (0..7).map(|i| ring[i % 4]).collect();
    let knots: Vec<f64> = (0..11).map(f64::from).collect();
    spline_of(3, &knots, &[], &controls)
}

#[test]
fn splines_stay_within_the_allowed_width_and_do_not_kink() {
    let half = 0.5_f64.sqrt();
    // 重みつきの 2 次で、ちょうど 1/4 円。
    let quarter = spline_of(
        2,
        &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        &[1.0, half, 1.0],
        &[p(10.0, 0.0), p(10.0, 10.0), p(0.0, 10.0)],
    );
    // 端が固定でない（始まりの節点が重ならない）もの。
    let mut open_ended = wave();
    open_ended.knots = (0..10).map(f64::from).collect();
    // 重みが大きく違うものと、次数の高いもの。
    let mut pulled = wave();
    pulled.weights = vec![1.0, 20.0, 0.1, 3.0, 1.0, 1.0];
    let mut high = wave();
    high.degree = 5;
    high.knots = [[0.0; 6], [1.0; 6]].concat();
    for curve in [quarter, wave(), periodic(), open_ended, pulled, high] {
        let geom = curve.fitted().expect("読める");
        assert_fits(&geom, &curve.samples());
        let largest = turns(polyline(&geom))[0];
        assert!(largest <= 1.0 / 1000.0, "{largest} rad 折れている");
        assert!(polyline(&geom).vertices.len() < 120, "細かすぎる");
    }
}

/// 1/4 円は、式どおり円の上にある。
#[test]
fn a_rational_quarter_circle_is_round() {
    let weight = 0.5_f64.sqrt();
    let quarter = spline_of(
        2,
        &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        &[1.0, weight, 1.0],
        &[p(10.0, 0.0), p(10.0, 10.0), p(0.0, 10.0)],
    );
    let geom = quarter.fitted().expect("読める");
    for segment in polyline(&geom).segments() {
        for n in 0..=10 {
            let away = segment.point_at(f64::from(n) / 10.0).dist(Point2::ORIGIN);
            assert!(eq_len(away, 10.0), "{away}");
        }
    }
}

/// 一周する曲線は、始点を繰り返さずに閉じる。
#[test]
fn curves_that_come_back_are_closed() {
    let geom = periodic().fitted().expect("読める");
    let shape = polyline(&geom);
    assert!(shape.closed);
    let [first, .., last] = &shape.vertices[..] else {
        panic!("頂点が足りない")
    };
    assert!(first.point.dist(last.point) > 1.0);
    assert!(!polyline(&wave().fitted().expect("読める")).closed);
}

/// 節点が次数だけ重なる所は角で、そこを正確に通る。
#[test]
fn corners_are_kept() {
    let corner = p(20.0, 20.0);
    let controls = [
        p(0.0, 0.0),
        p(5.0, 20.0),
        corner,
        p(20.0, 5.0),
        p(40.0, 0.0),
    ];
    let knots = [0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 2.0];
    let curve = spline_of(2, &knots, &[], &controls);
    let geom = curve.fitted().expect("読める");
    assert_fits(&geom, &curve.samples());
    let shape = polyline(&geom);
    assert!(shape.points().any(|q| q == corner));
    let turns = turns(shape);
    assert!(
        eq_angle(turns[0], FRAC_PI_2) && turns[1] < 1.0 / 1000.0,
        "{turns:?}"
    );
}

/// まっすぐなものは線分、折れ線（1 次）は、同じ頂点の折れ線になる。
#[test]
fn straight_parts_become_lines() {
    let zigzag = [p(0.0, 0.0), p(10.0, 5.0), p(20.0, 0.0), p(20.0, 9.0)];
    let knots = [0.0, 0.0, 1.0, 2.0, 3.0, 3.0];
    let geom = spline_of(1, &knots, &[], &zigzag).fitted();
    let expected = Geometry::Polyline(Polyline::new(zigzag.to_vec(), false));
    assert_eq!(geom, Some(expected));

    let along = [p(0.0, 0.0), p(1.0, 2.0), p(3.0, 6.0), p(5.0, 10.0)];
    let knots = [[0.0; 4], [1.0; 4]].concat();
    let geom = spline_of(3, &knots, &[], &along).fitted();
    let expected = Geometry::Line(Line::new(along[0], along[3]));
    assert_eq!(geom, Some(expected));
}

/// 値の合わないものは読まない。
#[test]
fn broken_splines_are_refused() {
    let change = |change: fn(&mut BSpline)| {
        let mut spline = wave();
        change(&mut spline);
        spline.beziers().map(|_| ())
    };
    assert_eq!(change(|_| {}), Some(()));
    for broken in [
        change(|s| s.knots.truncate(9)),
        change(|s| s.knots[4] = 9.0),
        change(|s| s.knots[4] = f64::NAN),
        change(|s| s.knots.fill(1.0)),
        change(|s| s.controls[2].x = f64::NAN),
        change(|s| s.controls[2].x = f64::INFINITY),
        change(|s| s.weights = vec![1.0; 5]),
        change(|s| s.weights = vec![1.0, 1.0, 0.0, 1.0, 1.0, 1.0]),
        change(|s| s.weights = vec![1.0, 1.0, -1.0, 1.0, 1.0, 1.0]),
        change(|s| s.weights = vec![1.0, 1.0, f64::NAN, 1.0, 1.0, 1.0]),
        change(|s| s.weights = vec![1.0, f64::INFINITY, 1.0, 1.0, 1.0, 1.0]),
        change(|s| s.degree = 0),
        change(|s| s.degree = 6),
        // 節点が次数より多く重なると、線が途中で切れる。
        change(|s| {
            s.degree = 1;
            s.knots = vec![0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 3.0, 3.0];
        }),
    ] {
        assert_eq!(broken, None);
    }
    // 1 点に潰れたもの。
    let dot = spline_of(1, &[0.0, 0.0, 1.0, 1.0], &[], &[p(3.0, 3.0); 2]);
    assert_eq!(dot.fitted(), None);
}

/// 途中で止まって折り返す点（尖点）があっても、割り続けずに終わり、そこを通る。
#[test]
fn a_cusp_does_not_blow_up() {
    let controls = [p(0.0, 0.0), p(10.0, 10.0), p(0.0, 10.0), p(10.0, 0.0)];
    let knots = [[0.0; 4], [1.0; 4]].concat();
    let cusp = spline_of(3, &knots, &[], &controls);
    let geom = cusp.fitted().expect("読める");
    assert_fits(&geom, &cusp.samples());
    assert!(polyline(&geom).vertices.len() < 100);
    // 尖点が、割る所とずれているもの。
    let shifted = [controls[0], controls[1], p(0.0, 10.001), p(10.0, 0.0)];
    let shifted = spline_of(3, &knots, &[], &shifted);
    let geom = shifted.fitted().expect("読める");
    assert_fits(&geom, &shifted.samples());
    assert!(polyline(&geom).vertices.len() < 100);
}

/// 節点の区間がいくつあっても、向きと曲がり方がつながり、通過点を通る。端の向きがあれば、その向きに出る。
#[test]
fn a_curve_through_points_is_smooth() {
    let points = [p(0.0, 0.0), p(10.0, 8.0), p(25.0, 5.0), p(27.0, -9.0)];
    for (leaving, arriving) in [(None, None), (Some(Vec2::Y), Some(-Vec2::X))] {
        let curves = curves_through(&points, leaving, arriving).expect("読める");
        assert_eq!(curves.len(), 3);
        for (curve, ends) in curves.iter().zip(points.windows(2)) {
            assert!(curve.start().eq_tol(ends[0]) && curve.end().eq_tol(ends[1]));
        }
        let control = |c: &Bezier, i: usize| project(c.0[i]);
        // 点と点の距離で割った、端での速さと、その変わり方。
        let step = |i: usize| points[i].dist(points[i + 1]);
        let speed =
            |i: usize, a: usize| (control(&curves[i], a + 1) - control(&curves[i], a)) / step(i);
        let bend = |i: usize, a: usize| (speed(i, a + 1) - speed(i, a)) / step(i);
        for i in 0..2 {
            assert!(speed(i, 2).eq_tol(speed(i + 1, 0)), "向き");
            assert!(bend(i, 1).eq_tol(bend(i + 1, 0)), "曲がり方");
        }
        if let (Some(leaving), Some(arriving)) = (leaving, arriving) {
            assert!((speed(0, 0) * 3.0).eq_tol(leaving));
            assert!((speed(2, 2) * 3.0).eq_tol(arriving));
        } else {
            assert!(
                bend(0, 0).is_zero() && bend(2, 1).is_zero(),
                "端では曲がらない"
            );
        }
    }
    let twice = [points[0], points[0], points[1]];
    assert!(
        matches!(through(&twice, &mut plenty()), Some(Geometry::Line(_))),
        "重なる点"
    );
    for broken in [
        &points[..1],
        &[points[0]; 3],
        &[points[0], p(f64::NAN, 0.0)],
    ] {
        assert_eq!(through(broken, &mut plenty()), None);
    }
}

/// 楕円の式そのまま。中心 (5, 3)・長軸 (20, 10)・比 0.4 を、`from` から `to` まで。
fn on_ellipse(is_back: bool, from: f64, to: f64) -> Vec<Point2> {
    let (center, u) = (p(5.0, 3.0), Vec2::new(20.0, 10.0));
    let v = u.perp() * if is_back { -0.4 } else { 0.4 };
    let at = |n: u32| {
        let angle = from + (to - from) * f64::from(n) / 2000.0;
        center + u * angle.cos() + v * angle.sin()
    };
    (0..=2000).map(at).collect()
}

#[test]
fn ellipses_follow_their_formula() {
    let head = [(10, "5"), (20, "3"), (11, "20"), (21, "10"), (40, "0.4")];
    let back = [(210, "0"), (220, "0"), (230, "-1")];
    for (is_back, ends, from, to) in [
        (false, ["0.0", "6.283185307179586"], 0.0, TAU),
        // 桁を落とした 1 周と、少し余分な 1 周。
        (false, ["0.0", "6.283185"], 0.0, TAU),
        (true, ["0.0", "6.2832"], 0.0, TAU),
        (false, ["0.5", "2.0"], 0.5, 2.0),
        (false, ["5.5", "1.0"], 5.5, 1.0 + TAU),
        // 裏を向いた面では、時計回り。
        (true, ["0.5", "4.0"], 0.5, 4.0),
    ] {
        let mut attrs = head.to_vec();
        attrs.extend([(41, ends[0]), (42, ends[1])]);
        if is_back {
            attrs.extend(back);
        }
        let geom = ellipse(&pairs(&attrs), &mut plenty()).expect("読める");
        let curve = on_ellipse(is_back, from, to);
        assert_fits(&geom, &curve);
        assert_eq!(polyline(&geom).closed, eq_angle(to - from, 0.0), "{ends:?}");
        assert!(turns(polyline(&geom))[0] <= 1.0 / 1000.0);
    }
}

/// 比が 1 なら、円か円弧。裏を向いた面と、傾いた面から見て円になるものも。
#[test]
fn round_ellipses_become_circles() {
    let circle = |attrs: &[(i32, &str)]| ellipse(&pairs(attrs), &mut plenty()).expect("読める");
    let round = [(10, "5"), (11, "3"), (21, "4"), (40, "1")];
    let whole = Geometry::Circle(Circle::new(p(5.0, 0.0), 5.0));
    assert_eq!(circle(&round), whole);
    for (z, middle) in [("1", 1.0), ("-1", -1.0)] {
        let mut attrs = round.to_vec();
        attrs.extend([(41, "0"), (42, "3.141592653589793"), (230, z)]);
        let Geometry::Arc(arc) = circle(&attrs) else {
            panic!("円弧のはず")
        };
        let expected = p(5.0, 0.0) + Vec2::new(-4.0, 3.0) * middle;
        assert!(arc.mid_point().eq_tol(expected), "{arc:?}");
    }
    // 45 度傾いた面の、長軸が 1/√2 に縮んで見える楕円。
    let slant = [
        (11, "1"),
        (31, "1"),
        (40, "0.7071067811865476"),
        (210, "-1"),
        (230, "1"),
    ];
    let Geometry::Circle(seen) = circle(&slant) else {
        panic!("円のはず")
    };
    assert!(eq_len(seen.radius, 1.0));
}

/// 真横から見た楕円は線に見える。点に潰れたものと、値の壊れたものは読まない。
#[test]
fn flat_and_broken_ellipses() {
    let edge_on = [(11, "2"), (40, "0.5"), (220, "1"), (230, "0")];
    let geom = ellipse(&pairs(&edge_on), &mut plenty()).expect("読める");
    let box_ = polyline(&geom).bbox();
    assert!(box_.min.eq_tol(p(-2.0, 0.0)) && box_.max.eq_tol(p(2.0, 0.0)));
    for broken in [
        [(11, "0"), (40, "0.5")],
        [(11, "nan"), (40, "0.5")],
        [(11, "2"), (40, "abc")],
        [(11, "2"), (42, "nan")],
        [(11, "1e300"), (40, "0.5")],
    ] {
        assert_eq!(ellipse(&pairs(&broken), &mut plenty()), None, "{broken:?}");
    }
}

/// 重みがけた違いでも、許す幅に収まる。パラメータで等しく取った点は重い側の端に集まるので、曲線の上に広く散らす。
#[test]
fn very_uneven_weights_still_fit() {
    let controls = [p(0.0, 0.0), p(10.0, 30.0), p(40.0, -20.0), p(60.0, 25.0)];
    let knots = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    for power in [4, 12, 16, 24, 36] {
        let heavy = f64::from(power).exp2();
        for heavies in [[false, true, true, false], [true, false, false, false]] {
            let weights = heavies.map(|is_heavy| if is_heavy { heavy } else { 1.0 });
            let spline = spline_of(3, &knots, &weights, &controls);
            let geom = spline.fitted().expect("読める");
            let shape = polyline(&geom);
            let tolerance = shape.bbox().size().len() * CURVE_FIT_RATIO;
            for n in 0..2000 {
                let t = 1.0 / (1.0 + (50.0 - f64::from(n) / 20.0).exp2());
                let away = shape.dist_to(spline.by_definition(t));
                assert!(away <= 1.01 * tolerance, "2^{power} {heavies:?}: {away}");
            }
        }
    }
}

/// 点とみなす幅のそばまで小さい曲線は、割り続けずに終わる。点に潰れたものは読まない。
#[test]
fn tiny_curves_take_few_vertices() {
    let mut most = 0;
    for times in [0.4, 1.0, 3.0, 10.0, 50.0, 1000.0, 1_000_000.0] {
        let major = (times * EPS_LEN).to_string();
        let attrs = [(11, &*major), (40, "0.5")];
        match ellipse(&pairs(&attrs), &mut plenty()) {
            Some(geom) => most = most.max(polyline(&geom).vertices.len()),
            None => assert!(times < 1.0, "{times}"),
        }
    }
    assert!((100..=400).contains(&most), "{most}");
}

/// 頂点が多くなると、残りの曲線は粗くなり、上限を超える曲線からは読まない。
#[test]
fn many_curves_get_coarse_and_then_stop() {
    let one = |budget: &mut Budget| {
        budget.start();
        let geom = fit(&wave().beziers()?, budget)?;
        // 終点は、あとで足す。
        Some(polyline(&geom).vertices.len() - 1)
    };
    let fine = one(&mut plenty()).expect("読める");
    let mut budget = Budget::new(fine, 3 * fine);
    let mut sizes = Vec::new();
    while let Some(size) = one(&mut budget) {
        assert!(sizes.len() < 20, "止まらない");
        assert_eq!(budget.is_coarse, sizes.len() >= 2, "境は、超えた次から");
        assert!(!budget.is_over);
        sizes.push(size);
    }
    assert!(budget.is_over);
    assert_eq!(sizes[..2], [fine, fine]);
    assert!(sizes[2] < fine / 3, "{sizes:?}");
    assert!(sizes.iter().sum::<usize>() <= 3 * fine, "{sizes:?}");
    assert_eq!(one(&mut budget), None, "超えた後は、もう読まない");
}
