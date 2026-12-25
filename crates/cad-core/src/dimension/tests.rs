use super::*;
use crate::component::{place, Placement};
use crate::geom::tolerance::{eq_angle, eq_len};
use crate::geom::{Line, Point2, Vec2};
use std::f64::consts::{FRAC_PI_2, PI};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn linear(a: Point2, b: Point2, line_at: Point2) -> Dimension {
    let shape = DimShape::Linear {
        a,
        b,
        angle: None,
        line_at,
    };
    Dimension::new(shape, DimStyle::default())
}

fn angular(a: Point2, b: Point2, arc_at: Point2) -> Dimension {
    let vertex = Point2::ORIGIN;
    let shape = DimShape::Angular {
        vertex,
        a,
        b,
        arc_at,
    };
    Dimension::new(shape, DimStyle::default())
}

/// 書いた値と、出る字。四捨五入・末尾の 0・桁区切り・符号・大きな数。
#[test]
fn values_are_written_as_a_drafter_would() {
    let style = DimStyle::default();
    for (value, text) in [
        (100.0, "100"),
        (12.5, "12.5"),
        (12.345, "12.35"),
        (2.675, "2.68"),
        (0.125, "0.13"),
        (99.999, "100"),
        (0.001, "0"),
        (-0.001, "0"),
        (-3.0, "-3"),
        (0.1 + 0.2, "0.3"),
        (1234.5, "1234.5"),
        (1.5e300, "1.5e300"),
    ] {
        assert_eq!(style.format_length(value), text, "{value}");
    }
    let style = DimStyle {
        decimals: 1,
        trim_zeros: false,
        thousands: true,
        measure_factor: 1000.0,
        ..style
    };
    for (value, text) in [(0.999, "999.0"), (1.0, "1,000.0"), (1234.56, "1,234,560.0")] {
        assert_eq!(style.format_length(value), text, "{value}");
    }
    assert_eq!(DimStyle::default().format_angle(FRAC_PI_2), "90");
}

#[test]
fn a_template_wraps_the_value_and_never_doubles_the_symbol() {
    let center = Point2::ORIGIN;
    let on = p(10.0, 0.0);
    let style = DimStyle::default();
    let label = |shape: DimShape, text: Option<&str>| {
        let mut d = Dimension::new(shape, style);
        d.text = text.map(str::to_owned);
        d.label()
    };
    let line = linear(p(0.0, 0.0), p(20.0, 0.0), p(0.0, 5.0)).shape;
    let (radius, diameter) = (
        DimShape::Radius { center, on },
        DimShape::Diameter { center, on },
    );
    assert_eq!(label(line, None), "20");
    assert_eq!(label(line, Some("φ<>H7")), "φ20H7");
    assert_eq!(label(line, Some("現場合わせ")), "現場合わせ");
    assert_eq!(label(radius, None), "R10");
    assert_eq!(label(radius, Some("4-<>")), "4-R10");
    assert_eq!(label(radius, Some("R<>")), "R10");
    assert_eq!(label(diameter, None), "φ20");
    assert_eq!(label(diameter, Some("2-φ<>")), "2-φ20");
    let corner = angular(p(1.0, 0.0), p(0.0, 1.0), p(5.0, 5.0)).shape;
    assert_eq!(label(corner, None), "90°");
    assert_eq!(label(corner, Some("<>° 以下")), "90° 以下");
}

/// 上下左右・斜め・逆さまのどの寸法も、文字は線の上（読む向きの上）にあり、下か右から読める。
#[test]
fn text_sits_above_the_line_and_reads_from_below_or_the_right() {
    for step in 0..24 {
        let turn = f64::from(step) * PI / 12.0;
        for flip in [1.0, -1.0] {
            let d =
                linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0 * flip)).rotated(Point2::ORIGIN, turn);
            let parts = d.parts();
            assert!(parts.text.is_upright(), "{turn}");
            let up = Vec2::from_angle(parts.text.rotation).perp();
            let [from, to] = d.line_ends();
            let height = (parts.text.position - from).dot(up);
            assert!(eq_len(height, 0.6 + 1.25), "{turn}: {height}");
            let middle = Line::new(from, to).midpoint();
            assert!(eq_len((parts.text.position - middle).dot(up.perp()), 0.0));
            assert_eq!(d.label(), "40");
        }
    }
    let vertical = linear(p(0.0, 40.0), p(0.0, 0.0), p(8.0, 0.0));
    assert!(eq_angle(vertical.parts().text.rotation, FRAC_PI_2));
}

/// 補助線は、測る点から 1 空けて始まり、寸法線を 1.5 越える。測る点の上を通る寸法線には付かない。
#[test]
fn extension_lines_leave_a_gap_and_vanish_on_the_points() {
    let parts = linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0)).parts();
    assert!(parts.lines.contains(&Line::new(p(0.0, 1.0), p(0.0, 9.5))));
    assert!(parts.lines.contains(&Line::new(p(0.0, 8.0), p(40.0, 8.0))));
    assert_eq!(parts.lines.len(), 3);
    let parts = linear(p(0.0, 0.0), p(40.0, 0.0), p(20.0, 0.0)).parts();
    assert_eq!(parts.lines, [Line::new(p(0.0, 0.0), p(40.0, 0.0))]);
}

/// 狭いときは、矢印が外から当たり、文字は b の側の外へ出て、その下まで寸法線が続く。
#[test]
fn a_tight_dimension_moves_arrows_and_text_outside() {
    let parts = linear(p(0.0, 0.0), p(1.0, 0.0), p(0.0, 8.0)).parts();
    let DimFill::Triangle([tip, base, _]) = parts.fills[0] else {
        panic!("矢印のはず");
    };
    assert!(tip.eq_tol(p(0.0, 8.0)) && base.x < 0.0);
    assert!(parts.text.frame()[0].x > 1.0);
    let line = parts.lines.last().expect("寸法線");
    assert!(line.b.x >= parts.text.frame()[1].x);
}

/// 幅を少しずつ変えても、数字は補助線の間に隙間を残して入るか、完全に外へ出るかのどちらか。
#[test]
fn the_text_never_touches_the_extension_lines() {
    let (mut inside, mut outside) = (0, 0);
    for step in 0..200 {
        let width = 1.0 + f64::from(step) * 0.05;
        let mut d = linear(p(0.0, 0.0), p(width, 0.0), p(0.0, 10.0));
        d.text = Some("88".to_owned());
        let gap = d.style.text_gap * 0.99;
        let text = d.parts().text.bbox();
        if text.min.x >= gap && text.max.x <= width - gap {
            inside += 1;
        } else {
            let is_outside = text.min.x >= width + gap || text.max.x <= -gap;
            assert!(is_outside, "幅 {width}: {text:?}");
            outside += 1;
        }
    }
    assert!(inside > 20 && outside > 20, "{inside} / {outside}");
}

/// 測る点の片方だけを伸ばすと値が変わり、寸法線の離れと文字の位置は保たれる。
#[test]
fn stretching_one_point_changes_the_value_and_keeps_the_gap() {
    let around = |q: Point2| [crate::geom::Aabb::new(q, q).expanded(1.0)];
    let d = linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0)).with_text_at(p(10.0, 8.0));
    let long = d.stretched(&around(p(40.0, 0.0)), Vec2::new(20.0, 0.0));
    assert_eq!(long.label(), "60");
    assert!(long.text_at.is_some_and(|q| q.eq_tol(p(15.0, 8.0))));

    // 斜めに動かした後も、寸法線は測る 2 点に平行で、離れは 8。
    let slanted = d.stretched(&around(p(40.0, 0.0)), Vec2::new(0.0, 30.0));
    assert_eq!(slanted.label(), "50");
    let [from, to] = slanted.line_ends();
    assert!(eq_len(from.dist(Point2::ORIGIN), 8.0) && eq_len(to.dist(p(40.0, 30.0)), 8.0));

    // 水平の寸法は、動いた点が寸法線を越えても、測る点の外側に残る。
    let mut level = d.clone();
    if let DimShape::Linear { angle, .. } = &mut level.shape {
        *angle = Some(0.0);
    }
    let raised = level.stretched(&around(p(40.0, 0.0)), Vec2::new(5.0, 30.0));
    assert_eq!(raised.label(), "45");
    assert!(raised.line_ends().iter().all(|q| eq_len(q.y, 38.0)));
}

#[test]
fn transforms_keep_the_letters_and_change_only_the_value() {
    let d = linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0));
    let double = d.scaled(p(3.0, 4.0), 2.0);
    assert_eq!(double.label(), "80");
    assert!(eq_len(double.parts().text.height, 2.5));
    let axis = Line::new(p(100.0, 0.0), p(100.0, 1.0));
    let mirrored = d.mirrored(&axis);
    assert_eq!(mirrored.label(), "40");
    assert!(mirrored.parts().text.is_upright());
    let back = mirrored.mirrored(&axis);
    assert!(back.parts().text.position.eq_tol(d.parts().text.position));
}

/// 円弧が辺の上（吸い付かせた端点・辺の真ん中）を通っていても、鏡像・回転・反転した配置で角が変わらない。
#[test]
fn an_arc_on_a_side_keeps_its_angle_through_transforms() {
    let mut rng = crate::snap::test_util::Lcg::new(9);
    for round in 0..2000 {
        // 座標が大きいほど、点の誤差も大きい。
        let far = [0.0, 1000.0, 1.0e7][round % 3];
        let vertex = p(rng.next_f64(-1.0, 1.0) * far, rng.next_f64(-1.0, 1.0) * far);
        let (from, turn) = (rng.next_f64(-PI, PI), rng.next_f64(0.2, 3.0));
        let on = |angle: f64, len: f64| vertex + Vec2::polar(angle, len);
        let (a, b) = (on(from, 40.0), on(from + turn, 7.0));
        for arc_at in [
            a,
            b,
            a.lerp(vertex, 0.5),
            b.lerp(vertex, 0.5),
            on(from, 90.0),
        ] {
            for (a, b) in [(a, b), (b, a)] {
                let shape = DimShape::Angular {
                    vertex,
                    a,
                    b,
                    arc_at,
                };
                let d = Dimension::new(shape, DimStyle::default());
                let is_kept = |d: &Dimension| (d.measured() - turn).abs() < 0.001;
                assert!(is_kept(&d), "{d:?}");
                let angle = rng.next_f64(-PI, PI);
                let axis = Line::new(vertex, vertex + Vec2::from_angle(angle));
                let center = p(rng.next_f64(-50.0, 50.0), 3.0);
                let placement = Placement::new(center, angle, 1.5, true).unwrap();
                let geom = crate::Geometry::Dimension(Box::new(d.clone()));
                let crate::Geometry::Dimension(placed) = place(&geom, center, placement) else {
                    panic!("寸法のはず");
                };
                for moved in [d.mirrored(&axis), d.rotated(center, angle), *placed] {
                    assert!(is_kept(&moved), "{d:?} → {moved:?}");
                }
            }
        }
    }
}

/// 180 度の角では、辺の上で測る点を伸ばしても、弧と文字は同じ側に残る。
#[test]
fn a_straight_angle_stays_on_its_side() {
    for step in 0..200 {
        let dir = Vec2::from_angle(f64::from(step) * 0.031);
        let vertex = p(1234.5, -77.7);
        for (side, sign) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            let (a, b) = (vertex + dir * (30.0 * sign), vertex - dir * (20.0 * sign));
            let shape = DimShape::Angular {
                vertex,
                a,
                b,
                arc_at: vertex + dir.perp() * (15.0 * side),
            };
            let d = Dimension::new(shape, DimStyle::default());
            let moved = d.with_measured(&[vertex, vertex + dir * (47.3 * sign), b]);
            assert_eq!(moved.label(), "180°");
            let DimShape::Angular { arc_at, .. } = moved.shape else {
                panic!("角度のはず");
            };
            assert!(
                (arc_at - vertex).dot(dir.perp()) * side > 14.0,
                "{step} {side}"
            );
        }
    }
}

/// DXF のひな形では、`<>` に付く記号を 1 つだけ外す（読む側が足すので、残すと二重になる）。
#[test]
fn symbols_next_to_the_value_are_left_to_the_reader() {
    let (center, on) = (p(0.0, 0.0), p(5.0, 0.0));
    let diameter = Dimension::new(DimShape::Diameter { center, on }, DimStyle::default());
    let radius = Dimension::new(DimShape::Radius { center, on }, DimStyle::default());
    let angle = angular(p(10.0, 0.0), p(0.0, 10.0), p(5.0, 5.0));
    let length = linear(p(0.0, 0.0), p(5.0, 0.0), p(0.0, 5.0));
    for (mut d, text, want) in [
        (diameter.clone(), "4-φ<> 通し", "4-<> 通し"),
        (diameter.clone(), "⌀<>/Ø<>", "<>/<>"),
        (diameter.clone(), "φφ<>", "φ<>"),
        (diameter, "φ <>", "φ <>"),
        (radius, "R<>", "<>"),
        (angle, "約 <>°", "約 <>"),
        (length, "φ<>", "φ<>"),
    ] {
        d.text = Some(text.to_owned());
        assert_eq!(d.template_without_symbols().as_deref(), Some(want));
    }
}

/// 円弧の寸法線がある側の角を測る。鏡像にしても同じ角。
#[test]
fn the_arc_side_decides_which_angle_is_measured() {
    let (a, b) = (p(10.0, 0.0), p(0.0, 10.0));
    let inner = angular(a, b, p(5.0, 5.0));
    let outer = angular(a, b, p(-5.0, -5.0));
    assert_eq!(
        (inner.label(), outer.label()),
        ("90°".to_owned(), "270°".to_owned())
    );
    let axis = Line::new(p(3.0, 0.0), p(4.0, 5.0));
    assert_eq!(inner.mirrored(&axis).label(), "90°");
    assert_eq!(outer.mirrored(&axis).label(), "270°");
    // 辺の端を動かしても、小さい角のまま。
    let points = [Point2::ORIGIN, a, p(5.0, -5.0)];
    assert_eq!(inner.with_measured(&points).label(), "45°");
}

/// 半径の寸法は、文字を動かすと矢印がそちらを向き、寸法線がいつも中心を通る。
#[test]
fn moving_the_text_of_a_radius_turns_the_arrow() {
    let shape = DimShape::Radius {
        center: Point2::ORIGIN,
        on: p(10.0, 0.0),
    };
    let d = Dimension::new(shape, DimStyle::default()).with_text_at(p(0.0, 20.0));
    let DimShape::Radius { on, .. } = d.shape else {
        panic!("半径のはず");
    };
    assert!(on.eq_tol(p(0.0, 10.0)));
    assert_eq!(d.label(), "R10");
    // 折れ線の水平なところに文字が乗る。
    assert!(eq_len(d.parts().text.position.y, 20.0 + 0.6 + 1.25));
}

/// 退化した寸法は、図面へは入れないが、展開しても落ちない。
#[test]
fn degenerate_dimensions_are_refused_but_never_panic() {
    let o = Point2::ORIGIN;
    for d in [
        linear(o, o, p(0.0, 5.0)),
        angular(p(1.0, 0.0), p(2.0, 0.0), p(5.0, 1.0)),
        angular(p(1.0, 0.0), p(0.0, 1.0), o),
        Dimension::new(DimShape::Radius { center: o, on: o }, DimStyle::default()),
    ] {
        assert!(d.validate().is_err());
        assert!(d.validate_values().is_ok(), "{d:?}");
        assert!(!d.bbox().is_empty());
    }
    let mut blank = linear(o, p(10.0, 0.0), p(0.0, 5.0));
    blank.text = Some("  ".to_owned());
    assert!(blank.validate().is_err());
    blank.text = Some("\t<>".to_owned());
    assert!(blank.validate().is_err());
    blank.text = None;
    blank.style.scale = 0.0;
    assert!(blank.validate().is_err());
    assert!(linear(o, p(f64::NAN, 0.0), p(0.0, 5.0)).validate().is_err());
}
