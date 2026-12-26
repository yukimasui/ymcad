//! 指した所で切る（BREAK）・端を動かす（LENGTHEN）のテスト。
//!
//! 乱数のテストは、親と同じ細かい折れ線で答え合わせをする。

use super::super::lengthen::{length_of, lengthen, Reach};
use super::super::split::{break_along, break_between, goes_around, split_at};
use super::*;

/// 折れ線の `from`〜`to`（始点からの長さ）が `part` の上にあるか。`to` は 1 周を超えてよい。
fn covers(part: &Geometry, points: &[Point2], at: &[f64], from: f64, to: f64) -> bool {
    let (total, defs) = (at[at.len() - 1], DefinitionTable::new());
    (1..20).all(|i| {
        let s = from + (to - from) * f64::from(i) / 20.0;
        part.dist_to(&defs, at_length(points, at, s.rem_euclid(total))) < SLACK
    })
}

/// 2 点の間だけが消える。閉じた形は短いほうで、`other_side` なら長いほう。
#[test]
fn breaking_agrees_with_fine_polylines() {
    let mut rng = Lcg::new(129);
    let mut compared = 0;
    for round in 0..600 {
        let target = random_shape(&mut rng, false);
        // 行って戻るだけの形は、点から長さが決まらない。
        if matches!(&target, Geometry::Polyline(p) if p.closed && !p.can_close()) {
            continue;
        }
        let points = chain(&target);
        let at = lengths(&points);
        let total = at[at.len() - 1];
        let (s, e) = (rng.next_f64(0.0, total), rng.next_f64(0.0, total));
        let (lo, hi) = (s.min(e), s.max(e));
        // 自分と交わる所のそばでは、点から長さが 1 つに決まらない。
        let marks = rough_cuts(&points, &at, &[], goes_around(&target));
        if marks
            .iter()
            .any(|m| (m - s).abs() < 4.0 || (m - e).abs() < 4.0)
            || [hi - lo, lo, total - hi].iter().any(|d| *d < 4.0)
            || (total - 2.0 * (hi - lo)).abs() < 4.0
        {
            continue;
        }
        let pick = |s| at_length(&points, &at, s);
        let shift = SHIFTS[round % 2];
        let moved = target.translated(shift);
        for other in [false, true] {
            let r = break_between(&moved, pick(s) + shift, pick(e) + shift, other).unwrap();
            let is_inner = !goes_around(&target) || (hi - lo < total * 0.5) != other;
            let removed = if is_inner { (lo, hi) } else { (hi, lo + total) };
            let kept: Vec<(f64, f64)> = match (goes_around(&target), is_inner) {
                (false, _) => vec![(0.0, lo), (hi, total)],
                (true, true) => vec![(hi, lo + total)],
                (true, false) => vec![(lo, hi)],
            };
            let back = shift * -1.0;
            let shown = |g: &Geometry, (from, to): (f64, f64)| {
                let g = g.translated(back);
                assert!((length(&g) - (to - from)).abs() < SLACK, "{round}: {g:?}");
                assert!(covers(&g, &points, &at, from, to), "{round}: {g:?}");
            };
            shown(&r.removed, removed);
            assert!((r.length - (removed.1 - removed.0)).abs() < SLACK);
            // 長さで言っても同じ所が消える。
            let same = break_along(&moved, pick(s) + shift, pick(e) + shift, r.length, other);
            assert!((length(&same.unwrap().removed) - r.length).abs() < 0.000_1);
            assert_eq!(r.kept.len(), kept.len());
            for (g, range) in r.kept.iter().zip(kept) {
                shown(g, range);
            }
        }
        if goes_around(&target) {
            assert!(split_at(&moved, pick(s) + shift).is_err());
        } else {
            let [a, b] = split_at(&moved, pick(s) + shift).unwrap();
            assert!((length(&a) - s).abs() < SLACK && (length(&b) - (total - s)).abs() < SLACK);
            let (first, last) = ends(&moved);
            assert!(ends(&a).0.eq_tol(first) && ends(&b).1.eq_tol(last));
            assert!(ends(&a).1.eq_tol(ends(&b).0));
        }
        compared += 1;
    }
    assert!(compared > 250, "{compared}");
}

#[test]
fn breaking_past_an_end_drops_that_end() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    let r = break_between(&target, p(4.0, 0.0), p(30.0, 2.0), false).unwrap();
    assert_eq!(r.kept, [line(0.0, 0.0, 4.0, 0.0)]);
    assert_eq!(r.removed, line(4.0, 0.0, 10.0, 0.0));
}

/// 長さで言うと、指したほうへその長さだけ消える。端を超えるなら、黙って短くせずに断る。
#[test]
fn breaking_by_a_length_goes_toward_the_cursor() {
    let wall = line(0.0, 0.0, 10.0, 0.0);
    let cut = |x, length| break_along(&wall, p(4.0, 0.0), p(x, 1.0), length, false);
    assert_eq!(cut(9.0, 3.0).unwrap().removed, line(4.0, 0.0, 7.0, 0.0));
    assert_eq!(cut(1.0, 3.0).unwrap().removed, line(1.0, 0.0, 4.0, 0.0));
    assert_eq!(cut(1.0, 5.0), Err(super::super::split::PAST_END));
    assert!(cut(9.0, 0.0).is_err() && cut(9.0, f64::NAN).is_err());

    let around = circle(0.0, 0.0, 10.0);
    for (other, far) in [(false, p(0.0, 10.0)), (true, p(0.0, -10.0))] {
        let cut = break_along(&around, p(10.0, 0.0), p(8.0, 8.0), 15.0 * PI, other).unwrap();
        // 4 分の 3 周消えて、`far` を通る。残りは通らない。
        assert!(cut.removed.dist_to(&DefinitionTable::new(), far) < SLACK);
        assert!(eq_len(length(&cut.kept[0]), 5.0 * PI));
    }
}

#[test]
fn a_break_that_does_nothing_or_too_much_is_refused() {
    let target = line(0.0, 0.0, 10.0, 0.0);
    for (a, b) in [(4.0, 4.0), (-5.0, 15.0), (12.0, 15.0)] {
        assert!(break_between(&target, p(a, 0.0), p(b, 0.0), false).is_err());
    }
    assert!(split_at(&target, p(-1.0, 0.0)).is_err());
    let endless = Geometry::Xline(Xline::at_angle(p(0.0, 0.0), 0.0));
    let why = break_between(&endless, p(0.0, 0.0), p(1.0, 0.0), false).unwrap_err();
    assert!(why.to_string().contains("片側だけ"), "{why}");
}

/// 閉じたポリラインの頂点から頂点まで。継ぎ目をまたいでも、座標は元のまま。
#[test]
fn breaking_a_rectangle_at_its_corners_keeps_the_corners() {
    let rect = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(20.0, 10.0)));
    let r = break_between(&rect, p(0.0, 10.0), p(20.0, 0.0), false);
    // 半周ちょうどなら、1 点目から描いた向きへ進むほう。
    let Geometry::Polyline(kept) = &r.unwrap().kept[0] else {
        panic!("ポリライン")
    };
    let points: Vec<Point2> = kept.points().collect();
    assert_eq!(points, [p(20.0, 0.0), p(20.0, 10.0), p(0.0, 10.0)]);
}

/// 足した長さだけ、指した側の端が動く。もう片方の端と、元の線の通る所は変わらない。
#[test]
fn lengthening_moves_only_the_picked_end() {
    let mut rng = Lcg::new(1290);
    let (mut grown, mut shrunk) = (0, 0);
    for round in 0..600 {
        let target = random_shape(&mut rng, false);
        let Some(total) = length_of(&target) else {
            continue;
        };
        let (first, last) = ends(&target);
        let at_last = round % 2 == 0;
        let pick = if at_last { last } else { first };
        let by = rng.next_f64(-0.9 * total, 40.0);
        let Ok(r) = lengthen(&target, pick, Reach::By(by)) else {
            // 1 周を超える円弧だけ。
            assert!(by > 0.0 && !matches!(target, Geometry::Line(_)), "{round}");
            continue;
        };
        assert!((length(&r.geom) - (total + by)).abs() < 0.000_1, "{round}");
        assert!((r.length - (total + by)).abs() < 0.000_1);
        let now = ends(&r.geom);
        let fixed = if at_last {
            (now.0, first)
        } else {
            (now.1, last)
        };
        assert!(fixed.0.dist(fixed.1) < 0.000_01, "{round}");

        let (points, defs) = (chain(&target), DefinitionTable::new());
        let at = lengths(&points);
        if by > 0.0 {
            grown += 1;
            assert!(points.iter().all(|p| r.geom.dist_to(&defs, *p) < SLACK));
            assert!((length(r.added.as_ref().unwrap()) - by).abs() < 0.000_1);
        } else {
            shrunk += 1;
            let kept = if at_last {
                (0.0, total + by)
            } else {
                (-by, total)
            };
            assert!(covers(&r.geom, &points, &at, kept.0, kept.1), "{round}");
            assert!((length(r.removed.as_ref().unwrap()) + by).abs() < 0.000_1);
        }
        // 全体の長さで言っても、行き先の点で言っても同じ。
        let by_total = lengthen(&target, pick, Reach::Total(total + by)).unwrap();
        assert!((by_total.by - by).abs() < 0.000_1);
        let tip = if at_last { now.1 } else { now.0 };
        let crosses = !rough_cuts(&points, &at, &[], false).is_empty();
        if !crosses && (by > 0.0 || matches!(target, Geometry::Line(_) | Geometry::Arc(_))) {
            let to = Reach::To {
                point: tip,
                near: 0.0,
            };
            let there = lengthen(&target, pick, to).unwrap();
            assert!((there.by - by).abs() < 0.001, "{round}: {} {by}", there.by);
        }
    }
    assert!(grown > 80 && shrunk > 200, "{grown} {shrunk}");
}

/// ポリラインでは、手前の辺を指せばそこまで縮み、離れた所なら端の辺の中で縮む。
#[test]
fn dragging_back_along_a_polyline() {
    let points = vec![p(0.0, 0.0), p(20.0, 0.0), p(20.0, 10.0)];
    let target = Geometry::Polyline(Polyline::new(points, false));
    let to = |x, y| {
        let reach = Reach::To {
            point: p(x, y),
            near: 1.0,
        };
        lengthen(&target, p(20.0, 9.0), reach).map(|r| r.by)
    };
    assert!(eq_len(to(23.0, 14.0).unwrap(), 4.0));
    assert!(eq_len(to(12.0, 6.0).unwrap(), -4.0));
    assert!(eq_len(to(12.0, 0.5).unwrap(), -18.0));
    // 端のすぐ先でも、端に貼り付かない。
    assert!(eq_len(to(20.3, 10.4).unwrap(), 0.4));
    assert!(to(20.0, 10.0).is_err());
}

/// 縮めすぎ・1 周・端の無い形は断る。
#[test]
fn impossible_lengths_are_refused() {
    let short = line(0.0, 0.0, 10.0, 0.0);
    for reach in [
        Reach::By(-10.0),
        Reach::Total(0.0),
        Reach::Total(-3.0),
        Reach::By(0.0),
    ] {
        assert!(lengthen(&short, p(9.0, 0.0), reach).is_err(), "{reach:?}");
    }
    let arc = Geometry::Arc(Arc::new(p(0.0, 0.0), 10.0, 0.0, PI));
    assert!(lengthen(&arc, p(-10.0, 0.0), Reach::By(9.99 * PI)).is_ok());
    assert!(lengthen(&arc, p(-10.0, 0.0), Reach::By(10.0 * PI)).is_err());
    assert!(lengthen(&circle(0.0, 0.0, 5.0), p(5.0, 0.0), Reach::By(1.0)).is_err());
}
