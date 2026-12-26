use super::*;
use crate::geom::test_util::{pick, random_polyline};
use crate::geom::tolerance::EPS_LEN;
use crate::geom::PolyVertex;
use crate::snap::test_util::Lcg;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn square(size: f64) -> Polyline {
    Polyline::rectangle(p(0.0, 0.0), p(size, size))
}

fn circle(center: Point2, r: f64) -> Polyline {
    let at = |x| PolyVertex::new(p(center.x + x, center.y), 1.0);
    Polyline::with_bulges(vec![at(r), at(-r)], true)
}

fn lines(families: Vec<HatchLine>) -> HatchFill {
    HatchFill::Lines(families)
}

fn plain(angle: f64, spacing: f64) -> HatchFill {
    lines(vec![HatchLine::parallel(Point2::ORIGIN, angle, spacing)])
}

fn total(lines: &[Line]) -> f64 {
    lines.iter().map(|l| l.a.dist(l.b)).sum()
}

#[test]
fn unusable_loops_and_patterns_are_refused() {
    let ok = square(10.0);
    let open = ok.clone().with_closed(false);
    let two = Polyline::new(vec![p(0.0, 0.0), p(1.0, 0.0)], true);
    let flat = Polyline::new(vec![p(0.0, 0.0), p(1.0, 1.0), p(5.0, 5.0)], true);
    let nan = Polyline::new(vec![p(0.0, f64::NAN), p(1.0, 0.0), p(1.0, 1.0)], true);
    for bad in [open, two, flat, nan] {
        assert!(Hatch::new(vec![ok.clone(), bad], HatchFill::Solid).is_err());
    }
    assert!(Hatch::new(Vec::new(), HatchFill::Solid).is_err());
    assert!(Hatch::new(vec![ok.clone()], lines(Vec::new())).is_err());
    assert!(Hatch::new(vec![ok.clone()], plain(0.0, 0.0)).is_err());
    assert!(Hatch::new(vec![ok.clone()], plain(f64::INFINITY, 1.0)).is_err());
    let mut dots = HatchLine::parallel(Point2::ORIGIN, 0.0, 1.0);
    dots.dashes = vec![0.0, 0.0];
    assert!(Hatch::new(vec![ok.clone()], lines(vec![dots.clone()])).is_err());
    // すき間だけの破線は、何も描けない。
    dots.dashes = vec![-1.0, -2.0];
    assert!(Hatch::new(vec![ok.clone()], lines(vec![dots])).is_err());
    // 2 頂点の円と、8 の字は塗れる。
    assert!(Hatch::new(vec![circle(p(0.0, 0.0), 1.0)], HatchFill::Solid).is_ok());
    let bow = Polyline::new(
        vec![p(0.0, 0.0), p(1.0, 1.0), p(1.0, 0.0), p(0.0, 1.0)],
        true,
    );
    assert!(Hatch::new(vec![bow], HatchFill::Solid).is_ok());
}

#[test]
fn lines_skip_the_hole() {
    let hatch = Hatch::new(
        vec![square(10.0), circle(p(5.0, 5.0), 3.0)],
        lines(vec![HatchLine::parallel(p(0.0, 5.0), 0.0, 100.0)]),
    )
    .unwrap();
    let made = hatch.pattern_lines().unwrap();
    assert_eq!(made.len(), 2);
    let xs = made.iter().flat_map(|l| [l.a.x, l.b.x]);
    for (x, want) in xs.zip([0.0, 2.0, 8.0, 10.0]) {
        assert!((x - want).abs() < EPS_LEN, "{x}");
    }
}

#[test]
fn dashes_start_at_the_base_and_shift_by_the_offset() {
    // れんがの縦の目地。1 段ごとに半分ずれる。
    let joints = HatchLine {
        angle: FRAC_PI_2,
        base: Point2::ORIGIN,
        offset: Vec2::new(-2.0, 1.0),
        dashes: vec![1.0, -1.0],
    };
    let hatch = Hatch::new(
        vec![Polyline::rectangle(p(-0.5, 0.0), p(2.5, 4.0))],
        lines(vec![joints]),
    )
    .unwrap();
    let mut made = hatch.pattern_lines().unwrap();
    made.sort_by(|a, b| a.a.x.total_cmp(&b.a.x).then(a.a.y.total_cmp(&b.a.y)));
    let near = |a: Point2, b: Point2| a.dist(b) < EPS_LEN;
    assert_eq!(made.len(), 4);
    assert!(near(made[0].a, p(0.0, 0.0)) && near(made[0].b, p(0.0, 1.0)));
    assert!(near(made[1].a, p(0.0, 2.0)) && near(made[1].b, p(0.0, 3.0)));
    assert!(near(made[2].a, p(2.0, 1.0)) && near(made[2].b, p(2.0, 2.0)));
    assert!(near(made[3].a, p(2.0, 3.0)) && near(made[3].b, p(2.0, 4.0)));
}

/// 模様の基点を通る線も、ほかの線と同じく引く（輪の片側で番号が -0、もう片側で 0 になる）。
#[test]
fn the_line_through_the_base_is_not_skipped() {
    for turn in 0..8 {
        let center = p(0.1, -0.2);
        let hatch = Hatch::new(vec![circle(center, 10.0)], plain(FRAC_PI_4, 3.0)).unwrap();
        let made = hatch.rotated(center, f64::from(turn) * FRAC_PI_4);
        assert_eq!(made.pattern_lines().unwrap().len(), 7, "{turn}");
    }
}

#[test]
fn a_zero_dash_is_a_dot() {
    let mut dots = HatchLine::parallel(p(1.0, 1.0), 0.0, 2.0);
    dots.dashes = vec![0.0, -2.0];
    let hatch = Hatch::new(vec![square(10.0)], lines(vec![dots])).unwrap();
    let made = hatch.pattern_lines().unwrap();
    assert_eq!(made.len(), 25);
    assert!(made.iter().all(|l| l.a == l.b && hatch.is_inside(l.a)));
}

/// 破線の切れ目や線が、ちょうど輪の縁・角に来ても、長さの無いかけら（点に見える）は残さない。
#[test]
fn nothing_is_left_where_a_dash_ends_on_the_edge() {
    let corner = p(30.0, -50.0);
    let joints = HatchLine {
        angle: FRAC_PI_2,
        base: corner,
        offset: Vec2::new(-2.0, 1.0),
        dashes: vec![1.0, -1.0],
    };
    let ring = Polyline::rectangle(corner, p(50.0, -40.0));
    for fill in [
        lines(vec![joints]),
        plain(0.0, 1.0),
        plain(FRAC_PI_4, 1.0),
        plain(-0.3, 0.7),
    ] {
        let hatch = Hatch::new(vec![ring.clone()], fill).unwrap();
        for turn in 0..12 {
            let turned = hatch.rotated(p(1.0, 2.0), f64::from(turn) * PI / 6.0);
            let lines = turned.pattern_lines().unwrap();
            assert!(!lines.is_empty());
            let shortest = lines.iter().map(Line::length).fold(f64::INFINITY, f64::min);
            assert!(shortest > EPS_LEN, "{shortest} {turn}");
        }
    }
}

#[test]
fn too_fine_a_pattern_is_not_built() {
    let fine = |spacing| Hatch::new(vec![square(100.0)], plain(0.0, spacing)).unwrap();
    assert!(fine(0.001).pattern_lines().is_some());
    assert!(fine(0.000_1).pattern_lines().is_none());
    // 見えている所だけなら作れる。
    let view = Aabb::new(p(50.0, 50.0), p(50.1, 50.1));
    let seen = fine(0.000_1).pattern_lines_in(view).unwrap();
    assert!((999..=1002).contains(&seen.len()), "{}", seen.len());
}

/// 線にならないすき間や、輪にかからない束がいくら多くても、いつまでも数えない。
#[test]
fn patterns_that_draw_little_do_not_run_forever() {
    // 線は 1 本ごとに 1 つだけ。残りはすき間。
    let mut gaps = HatchLine::parallel(p(-0.5, 0.0), 0.0, 1.0);
    gaps.dashes = vec![-0.001; 50_000];
    gaps.dashes.push(0.0);
    let build = |families: Vec<HatchLine>| {
        let hatch = Hatch::new(vec![square(10.0)], lines(families)).unwrap();
        hatch.pattern_lines().map(|made| made.len())
    };
    assert_eq!(build(vec![gaps.clone()]), Some(0));
    assert_eq!(build(vec![gaps.clone(); 2_000]), None);
    let away = HatchLine::parallel(p(0.0, 1000.0), 0.0, 5000.0);
    assert_eq!(build(vec![away.clone(); 1_000]), Some(0));
    assert_eq!(build(vec![away; 2_000_000]), None);
}

/// 実線の束の長さの合計 × 間隔は、間隔を詰めると面積に近づく。どの線も塗る所の中にある。
#[test]
fn random_patterns_stay_inside_and_cover_the_area() {
    let mut rng = Lcg::new(127_127);
    let mut checked = 0;
    for round in 0..300 {
        let count = 1 + pick(&mut rng, 3);
        let far = if round % 5 == 0 { 1.0e5 } else { 0.0 };
        let loops: Vec<Polyline> = (0..count)
            .map(|_| random_polyline(&mut rng, true).translated(Vec2::new(far, far)))
            .collect();
        let angle = rng.next_f64(-7.0, 7.0);
        let base = p(rng.next_f64(-500.0, 500.0), rng.next_f64(-500.0, 500.0));
        let spacing = 0.5 * if round % 2 == 0 { 1.0 } else { -1.0 };
        let Ok(hatch) = Hatch::new(
            loops,
            lines(vec![HatchLine::parallel(base, angle, spacing)]),
        ) else {
            continue;
        };
        let made = hatch.pattern_lines().unwrap();
        let covered = total(&made) * 0.5;
        let extent = hatch.bbox().size().len();
        assert!(
            (covered - hatch.area().unwrap()).abs() < 4.0 * extent,
            "{covered}"
        );
        for l in &made {
            let middle = l.a.lerp(l.b, 0.5);
            // 端は輪の線の上、真ん中は中。
            for end in [l.a, l.b] {
                assert!(hatch.dist_to_edge(end) < 1.0 / 1_000_000.0, "{l:?}");
            }
            if hatch.dist_to_edge(middle) > 1.0 / 1_000_000.0 {
                assert!(hatch.is_inside(middle), "{l:?}");
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000, "{checked}");
}

/// 変形してから線を作っても、作った線を変形しても同じ。
#[test]
fn the_pattern_follows_every_transform() {
    let dashed = HatchLine {
        angle: 0.3,
        base: p(1.0, 2.0),
        offset: Vec2::new(0.4, 1.3),
        dashes: vec![1.5, -0.5, 0.0, -0.7],
    };
    let hatch = Hatch::new(
        vec![square(12.0), circle(p(5.0, 6.0), 3.0)],
        lines(vec![
            dashed,
            HatchLine::parallel(p(0.0, 0.5), FRAC_PI_4, 1.0),
        ]),
    )
    .unwrap();
    let center = p(3.0, -2.0);
    let axis = Line::new(p(1.0, 1.0), p(4.0, 9.0));
    let axis_angle = axis.dir().unwrap().angle();
    let reflect = |q: Point2| {
        let along = axis.dir().unwrap();
        let v = q - axis.a;
        axis.a + along * (2.0 * v.dot(along)) - v
    };
    type Moves<'a> = (Hatch, Box<dyn Fn(Point2) -> Point2 + 'a>);
    let cases: [Moves; 5] = [
        (
            hatch.translated(Vec2::new(7.0, -3.0)),
            Box::new(|q| q + Vec2::new(7.0, -3.0)),
        ),
        (
            hatch.rotated(center, 1.1),
            Box::new(move |q| center + (q - center).rotated(1.1)),
        ),
        (
            hatch.scaled(center, 2.5),
            Box::new(move |q| center + (q - center) * 2.5),
        ),
        (
            hatch.scaled(center, -0.5),
            Box::new(move |q| center + (q - center) * -0.5),
        ),
        (hatch.mirrored(reflect, axis_angle), Box::new(reflect)),
    ];
    let before = hatch.pattern_lines().unwrap();
    for (moved, map) in cases {
        let after = moved.pattern_lines().unwrap();
        assert_eq!(after.len(), before.len());
        for l in &before {
            let (a, b) = (map(l.a), map(l.b));
            let is_same = |m: &Line| {
                let ends = |a: Point2, b: Point2| m.a.dist(a) < EPS_LEN && m.b.dist(b) < EPS_LEN;
                ends(a, b) || ends(b, a)
            };
            assert!(after.iter().any(is_same), "{l:?}");
        }
    }
}

#[test]
fn stretching_keeps_the_pattern_until_everything_moves() {
    let hatch = Hatch::new(vec![square(10.0)], plain(FRAC_PI_4, 1.0)).unwrap();
    let delta = Vec2::new(5.0, 0.0);
    let right = hatch.stretched(|q| q.x > 5.0, delta);
    assert_eq!(right.fill, hatch.fill);
    assert!((right.area().unwrap() - 150.0).abs() < EPS_LEN);
    assert_eq!(hatch.stretched(|_| true, delta), hatch.translated(delta));
    // 潰しても残せるが、新しくは作れない。
    let flat = hatch.stretched(|q| q.x > 5.0, Vec2::new(-10.0, 0.0));
    assert!(flat.validate_values().is_ok() && flat.validate().is_err());
}

#[test]
fn angle_and_spacing_can_be_changed() {
    let hatch = Hatch::new(vec![square(10.0)], plain(FRAC_PI_4, 1.0)).unwrap();
    assert_eq!(hatch.pattern().map(|p| p.0), Some(FRAC_PI_4));
    let turned = hatch
        .with_pattern_angle(-PI / 3.0)
        .with_pattern_spacing(2.5);
    let (angle, spacing) = turned.pattern().unwrap();
    assert!((angle + PI / 3.0).abs() < EPS_LEN && (spacing - 2.5).abs() < EPS_LEN);
    assert_eq!(turned.loops, hatch.loops);
}

#[test]
fn distance_is_zero_only_inside() {
    let hatch = Hatch::new(
        vec![square(10.0), circle(p(5.0, 5.0), 3.0)],
        HatchFill::Solid,
    )
    .unwrap();
    assert!(hatch.dist_to(p(1.0, 1.0)) == 0.0);
    assert!((hatch.dist_to(p(5.0, 5.0)) - 3.0).abs() < EPS_LEN);
    assert!((hatch.dist_to(p(-2.0, 5.0)) - 2.0).abs() < EPS_LEN);
}

/// 面で塗る濃さは、線で描いたときに線が占める割合。薄すぎず、塗りつぶしより濃くならない。
#[test]
fn the_face_is_as_dense_as_the_lines() {
    let percent = |fill| {
        Hatch::new(vec![square(10.0)], fill)
            .unwrap()
            .face_percent(1.0)
    };
    assert_eq!(percent(HatchFill::Solid), 50);
    for (spacing, expected) in [(100.0, 25), (3.0, 33), (2.5, 40), (0.5, 50)] {
        assert_eq!(percent(plain(0.0, spacing)), expected, "{spacing}");
    }
    // 破線は、描く分だけ。束を重ねれば、足し合わせる。
    let dashed = HatchLine {
        dashes: vec![3.0, -1.0],
        ..HatchLine::parallel(Point2::ORIGIN, 0.0, 2.5)
    };
    assert_eq!(percent(HatchFill::Lines(vec![dashed.clone()])), 30);
    let cross = HatchLine::parallel(Point2::ORIGIN, FRAC_PI_2, 10.0);
    assert_eq!(percent(HatchFill::Lines(vec![dashed, cross])), 40);
}
