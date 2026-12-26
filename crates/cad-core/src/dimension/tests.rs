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

/// 線の間に文字を置く `d`。
fn between(d: Dimension, text_place: TextPlace) -> Dimension {
    let style = DimStyle {
        text_place,
        ..d.style
    };
    Dimension { style, ..d }
}

/// 文字と、そのまわりの離れの中に、線も円弧も通っていないこと。
fn assert_text_is_clear(d: &Dimension, name: &str) {
    let parts = d.parts();
    let text = &parts.text;
    let layout = text.layout();
    let gap = 0.99 * d.style.text_gap * d.style.scale;
    let half = Vec2::new(0.5 * layout.width() + gap, 0.5 * text.height + gap);
    let is_inside = |p: Point2| {
        let at = (p - text.position).rotated(-text.rotation);
        at.x.abs() < half.x && at.y.abs() < half.y
    };
    let steps = || (0..=400).map(|i| f64::from(i) / 400.0);
    for line in &parts.lines {
        assert!(!steps().any(|t| is_inside(line.point_at(t))), "{name}");
    }
    for arc in &parts.arcs {
        assert!(!steps().any(|t| is_inside(arc.point_at(t))), "{name}");
    }
}

/// 線の間の文字は、寸法線の真ん中にあり、線は文字の両側で切れる。水平な文字は、どの向きの線でも水平。
#[test]
fn text_between_the_line_cuts_it() {
    for step in 0..24 {
        let turn = f64::from(step) * PI / 12.0;
        let d = linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0)).rotated(Point2::ORIGIN, turn);
        for place in [TextPlace::Between, TextPlace::Level] {
            let d = between(d.clone(), place);
            let name = format!("{place:?} {turn}");
            let parts = d.parts();
            let [from, to] = d.line_ends();
            let middle = Line::new(from, to).midpoint();
            assert!(parts.text.position.eq_tol(middle), "{name}");
            assert!(parts.text_at.eq_tol(middle), "{name}");
            if place == TextPlace::Level {
                assert!(eq_angle(parts.text.rotation, 0.0), "{name}");
            }
            assert_text_is_clear(&d, &name);
            // 補助線 2 本と、切れた寸法線 2 本。両端は、矢印の先に届く。
            assert_eq!(parts.lines.len(), 4, "{name}");
            assert!(parts.lines[2].a.eq_tol(from), "{name}");
            assert!(parts.lines[3].b.eq_tol(to), "{name}");
        }
    }
    // 縦の線の水平な文字は、文字の高さの分だけ切る。
    let d = linear(p(0.0, 0.0), p(0.0, 40.0), p(-8.0, 0.0));
    let parts = between(d, TextPlace::Level).parts();
    let cut = parts.lines[2].b.dist(parts.lines[3].a);
    assert!(eq_len(cut, 2.5 + 2.0 * 0.6), "{cut}");
}

/// 長さを少しずつ変えても、文字は線にも補助線にも矢印にも重ならず、値はそのまま。
#[test]
fn text_between_a_short_line_never_touches_anything() {
    let turns = [0.0, 0.1, 0.5, 1.0, FRAC_PI_2, 2.5, -FRAC_PI_2];
    for (place, turn) in [TextPlace::Between, TextPlace::Level]
        .into_iter()
        .flat_map(|place| turns.map(|turn| (place, turn)))
    {
        let (mut inside, mut outside) = (0, 0);
        for step in 1..200 {
            let width = f64::from(step) * 0.1;
            let d = linear(p(0.0, 0.0), p(width, 0.0), p(0.0, 10.0));
            let mut d = between(d.rotated(Point2::ORIGIN, turn), place);
            d.text = Some("88".to_owned());
            let name = format!("{place:?} {turn} {width}");
            assert_text_is_clear(&d, &name);
            let parts = d.parts();
            let [from, to] = d.line_ends();
            let along = (parts.text.position - from).dot((to - from) / width) / width;
            if eq_len(along, 0.5) {
                inside += 1;
            } else {
                assert!(along > 1.0, "{name}");
                outside += 1;
            }
            // 矢印の 3 点が、文字の四角に入らない。
            let frame = parts.text.frame();
            for fill in &parts.fills {
                let DimFill::Triangle(points) = fill else {
                    panic!("矢印のはず");
                };
                for corner in points {
                    let d = (*corner - parts.text.position).rotated(-parts.text.rotation);
                    let half = 0.5 * frame[0].dist(frame[1]);
                    assert!(d.x.abs() > half || d.y.abs() > 1.25, "{name}");
                }
            }
        }
        assert!(
            inside > 20 && outside > 10,
            "{place:?} {turn}: {inside} / {outside}"
        );
    }
}

/// 縦の寸法の外へ出した水平な文字へは、折れた線がつながる。上の端なら右、下の端なら左へ。
#[test]
fn level_text_outside_a_vertical_line_hangs_on_a_hook() {
    for (end, side) in [(3.0, 1.0), (-3.0, -1.0)] {
        let d = linear(p(0.0, 0.0), p(0.0, end), p(8.0, 0.0));
        let d = between(d, TextPlace::Level);
        let parts = d.parts();
        let half = 0.5 * parts.text.layout().width();
        let knee = p(8.0, end + side * 5.0);
        let text = knee + Vec2::new(side * (2.5 + 0.6 + half), 0.0);
        assert!(
            parts.text.position.eq_tol(text),
            "{:?}",
            parts.text.position
        );
        let hook = Line::new(knee, knee + Vec2::new(side * 2.5, 0.0));
        let is_hook = |l: &Line| l.a.eq_tol(hook.a) && l.b.eq_tol(hook.b);
        assert!(parts.lines.iter().any(is_hook), "{:?}", parts.lines);
        // 狭い寸法の矢印は外から当たり、間には線を引かない。
        let middle = p(8.0, 0.5 * end);
        assert!(parts.lines.iter().all(|l| l.dist_to(middle) > 1.0));

        // 動かした文字にも、線が付いてくる。線から離せば、付いてこない。
        let near = d.with_text_moved(Vec2::new(0.0, side * 4.0)).parts();
        let knee = knee + Vec2::new(0.0, side * 4.0);
        assert!(near
            .lines
            .iter()
            .any(|l| l.a.eq_tol(knee) || l.b.eq_tol(knee)));
        let far = d.with_text_moved(Vec2::new(side * 40.0, 0.0)).parts();
        assert_eq!(far.lines.len(), 4, "{:?}", far.lines);
    }
}

/// 動かした文字が線に重なる所だけが切れる。離せば、切れない。
#[test]
fn a_moved_text_cuts_the_line_only_where_it_lies() {
    let d = linear(p(0.0, 0.0), p(60.0, 0.0), p(0.0, 8.0));
    let d = between(d, TextPlace::Between);
    let on_line = d.with_text_moved(Vec2::new(12.0, 0.3));
    assert!(on_line.parts().text.position.eq_tol(p(42.0, 8.0)));
    assert_eq!(on_line.parts().lines.len(), 4);
    assert_text_is_clear(&on_line, "線の上");
    let off = d.with_text_moved(Vec2::new(0.0, 10.0));
    assert_eq!(off.parts().lines.len(), 3);
    let beyond = d.with_text_moved(Vec2::new(50.0, 0.0));
    assert_text_is_clear(&beyond, "端の先");
    let reach = beyond.parts().lines.last().expect("寸法線").b.x;
    assert!(reach > 70.0 && reach < 80.0, "{reach}");
}

/// 半径・直径・角度・小さい円と狭い角でも、線は文字に当たらない。
#[test]
fn text_between_round_and_angular_lines_is_clear() {
    for place in [TextPlace::Between, TextPlace::Level] {
        for step in 0..48 {
            let turn = f64::from(step) * PI / 24.0;
            for radius in [0.5, 3.0, 8.0, 20.0, 60.0] {
                let center = Point2::ORIGIN;
                let on = center + Vec2::polar(turn, radius);
                for shape in [
                    DimShape::Radius { center, on },
                    DimShape::Diameter { center, on },
                ] {
                    let d = between(Dimension::new(shape, DimStyle::default()), place);
                    let name = format!("{place:?} {shape:?}");
                    assert_text_is_clear(&d, &name);
                    assert!(d.dist_to(d.parts().text.position) < 1.25, "{name}");
                }
                for sweep in [0.05, 0.5, 2.0, 4.0] {
                    let end = center + Vec2::polar(turn + sweep, 5.0);
                    let through = center + Vec2::polar(turn + 0.5 * sweep, radius);
                    let d = angular(center + Vec2::polar(turn, 5.0), end, through);
                    let d = between(d, place);
                    let name = format!("{place:?} {turn} {radius} {sweep}");
                    assert_text_is_clear(&d, &name);
                    assert!(d.validate().is_ok(), "{name}");
                    for part in &d.parts().arcs {
                        assert!(eq_len(part.radius, radius), "{name}");
                    }
                }
            }
        }
    }
    // 広い角では、弧が文字の両側に残る。
    let d = angular(p(1.0, 0.0), p(0.0, 1.0), p(20.0, 20.0));
    for place in [TextPlace::Between, TextPlace::Level] {
        let parts = between(d.clone(), place).parts();
        assert_eq!(parts.arcs.len(), 2, "{place:?}");
        assert!(parts.text.position.eq_tol(p(20.0, 20.0)), "{place:?}");
    }
}

/// 部品の中で回し・縮め・裏返しても、水平な文字は水平で、線は文字に当たらない。
#[test]
fn level_text_stays_level_in_a_turned_component() {
    let d = between(
        linear(p(0.0, 0.0), p(40.0, 0.0), p(0.0, 8.0)),
        TextPlace::Level,
    );
    for (turn, scale, flipped) in [(1.0, 1.0, false), (FRAC_PI_2, 3.0, true), (2.0, 0.2, false)] {
        let placement = Placement::new(p(5.0, 5.0), turn, scale, flipped).expect("配置");
        let geom = crate::entity::Geometry::Dimension(Box::new(d.clone()));
        let crate::entity::Geometry::Dimension(out) = place(&geom, Point2::ORIGIN, placement)
        else {
            panic!("寸法のはず");
        };
        assert!(eq_angle(out.parts().text.rotation, 0.0), "{turn}");
        assert_text_is_clear(&out, &format!("{turn} {scale}"));
        assert_eq!(out.style, d.style);
    }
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
