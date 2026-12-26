use cad_core::geom::{Line, Polyline};

use super::*;
use cad_core::Geometry;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn filled(pattern: HatchPattern, angle: f64, spacing: f64) -> Hatch {
    let ring = Polyline::rectangle(p(-50.0, -50.0), p(50.0, 50.0));
    Hatch::new(vec![ring], pattern.fill(angle, spacing)).expect("塗りになる")
}

/// どの模様も塗りになり、線があり、選んだ角度と間隔がそのまま図形の値になる。
#[test]
fn every_pattern_makes_a_fill_with_the_asked_angle_and_spacing() {
    for pattern in HatchPattern::ALL {
        let hatch = filled(pattern, 0.3, 7.0);
        let lines = hatch.pattern_lines().expect("線にできる");
        assert_eq!(
            lines.is_empty(),
            pattern == HatchPattern::Solid,
            "{pattern:?}"
        );
        if let Some((angle, spacing)) = hatch.pattern() {
            assert!(eq_angle(angle, 0.3) && eq_len(spacing, 7.0), "{pattern:?}");
        }
    }
}

/// 動かす・回す・大きさを変えるの後も、どの模様か分かる。表に無い模様は分からない。
#[test]
fn a_pattern_is_recognised_after_moving_and_turning() {
    for pattern in HatchPattern::ALL {
        let hatch = filled(pattern, pattern.first_angle(), 3.0);
        assert_eq!(HatchPattern::of(&hatch), Some(pattern));
        let moved = hatch.translated(Vec2::new(13.0, -7.0));
        let moved = moved.scaled(p(3.0, 4.0), 2.5);
        assert_eq!(HatchPattern::of(&moved), Some(pattern), "動かした");
        let turned = moved.rotated(p(1.0, 2.0), 0.4);
        let is_kept = |found| match pattern {
            // 向きだけが違う模様どうし。中途半端な向きなら、表の先のもの。
            HatchPattern::Rows => found == HatchPattern::Slant,
            HatchPattern::Grid => found == HatchPattern::Diamond,
            _ => found == pattern,
        };
        let found = HatchPattern::of(&turned).expect("分かる");
        assert!(is_kept(found), "{pattern:?} → {found:?}");
        let quarter = moved.rotated(p(1.0, 2.0), FRAC_PI_2);
        assert_eq!(HatchPattern::of(&quarter), Some(pattern), "直角に回した");
        assert_eq!(pattern.line_count(), pattern.unit_lines().len());
        let axis = Line::new(p(0.0, 0.0), p(0.0, 1.0));
        let Geometry::Hatch(mirrored) = Geometry::Hatch(moved).mirrored(&axis) else {
            panic!("塗りのまま");
        };
        let is_lost = matches!(pattern, HatchPattern::Insulation | HatchPattern::Gravel);
        assert_eq!(
            HatchPattern::of(&mirrored).is_none(),
            is_lost,
            "{pattern:?}"
        );
    }
    let odd = HatchFill::Lines(vec![HatchLine {
        dashes: vec![0.3, -5.0],
        ..HatchLine::parallel(Point2::ORIGIN, 0.0, 1.0)
    }]);
    let ring = Polyline::rectangle(p(0.0, 0.0), p(5.0, 5.0));
    let odd = Hatch::new(vec![ring], odd).expect("塗りになる");
    assert_eq!(HatchPattern::of(&odd), None);
}

/// `lines` のうち、`area` に全部入っている線。端の小さい順、向きをそろえて並べる。
fn inside(lines: &[Line], min: Point2, max: Point2, shift: Vec2) -> Vec<[i64; 4]> {
    let area = cad_core::geom::Aabb::new(min, max);
    #[allow(clippy::cast_possible_truncation)]
    let rounded = |v: f64| (v * 1000.0).round() as i64;
    let mut out: Vec<_> = lines
        .iter()
        .map(|l| (l.a + shift, l.b + shift))
        .filter(|(a, b)| area.contains(*a) && area.contains(*b))
        .map(|(a, b)| {
            let (a, b) = ([rounded(a.x), rounded(a.y)], [rounded(b.x), rounded(b.y)]);
            let (a, b) = if a <= b { (a, b) } else { (b, a) };
            [a[0], a[1], b[0], b[1]]
        })
        .collect();
    out.sort_unstable();
    out
}

/// 砂利の石は、縦にも横にも同じ形で繰り返し、どの石の輪も閉じている。
#[test]
fn stones_repeat_and_close() {
    let hatch = filled(HatchPattern::Gravel, 0.0, 10.0);
    let lines = hatch.pattern_lines().expect("線にできる");
    // 1 回りぶん（先頭の辺の始まりが (0.1, 0.1)）。どの辺も、はみ出さずに入る。
    let (min, max) = (p(-0.5, -0.5), p(9.5, 9.5));
    let here = inside(&lines, min, max, Vec2::ZERO);
    let edges: usize = STONES.iter().map(|s| s.len()).sum();
    assert_eq!(here.len(), edges, "{here:?}");
    for shift in [Vec2::new(10.0, 0.0), Vec2::new(0.0, -10.0)] {
        assert_eq!(inside(&lines, min, max, shift), here);
    }
    let mut ends: Vec<_> = here
        .iter()
        .flat_map(|[a, b, c, d]| [[*a, *b], [*c, *d]])
        .collect();
    ends.sort_unstable();
    assert!(ends.as_chunks().0.iter().all(|[a, b]| a == b), "{ends:?}");
}

/// れんがの縦の目地は、1 段ごとに半分ずれる。
#[test]
fn bricks_are_staggered() {
    let hatch = filled(HatchPattern::Bricks, 0.0, 2.0);
    let lines = hatch.pattern_lines().expect("線にできる");
    let joints = |low: f64| {
        let uprights = lines.iter().filter(|l| eq_len(l.a.x, l.b.x));
        let of_row = uprights.filter(|l| eq_len(l.a.y.min(l.b.y), low));
        let mut at: Vec<_> = of_row
            .map(|l| l.a.x)
            .filter(|x| (0.0..9.9).contains(x))
            .collect();
        at.sort_by(f64::total_cmp);
        at
    };
    let same =
        |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| eq_len(*a, *b));
    assert!(same(&joints(0.0), &[0.0, 5.0]), "{:?}", joints(0.0));
    assert!(same(&joints(2.0), &[2.5, 7.5]), "{:?}", joints(2.0));
}

/// 間隔は、はじめは表示に合わせる。塗った後は同じ値を使い、読めなくなる大きさの表示でだけ選び直す。
/// 欄で決めた値は、いつもそのまま。
#[test]
fn the_spacing_follows_the_view_until_it_is_used() {
    let mut s = HatchSettings::default();
    assert!(eq_len(s.spacing_now(1.0), 10.0));
    assert!(eq_len(s.spacing_now(100.0), 1000.0));
    s.keep_spacing(1.0);
    assert!(eq_len(s.spacing_now(0.5), 10.0), "少し拡大しても同じ");
    assert!(eq_len(s.spacing_now(100.0), 1000.0), "塗りつぶしに見える");
    s.set_spacing(3.0);
    assert!(eq_len(s.spacing_now(100.0), 3.0));

    s.angle = Some(1.0);
    s.pick(HatchPattern::Slant);
    assert_eq!(s.angle, Some(1.0), "同じ模様を押しても変わらない");
    s.pick(HatchPattern::Gravel);
    assert_eq!(s.angle, None, "絵のとおりの向き");
    assert!(eq_len(s.spacing_now(1.0), 10.0), "石は大きめ");
    s.pick(HatchPattern::Solid);
    assert_eq!(s.fill_now(1.0), HatchFill::Solid);
}

/// 差し替えても、輪はそのまま。
#[test]
fn replacing_keeps_the_loops() {
    let solid = filled(HatchPattern::Solid, 0.0, 1.0);
    let bricks = HatchPattern::Bricks.replacing(&solid, 2.0);
    assert_eq!(bricks.loops, solid.loops);
    assert_eq!(HatchPattern::of(&bricks), Some(HatchPattern::Bricks));
    assert!(bricks.pattern().is_some_and(|(_, s)| eq_len(s, 15.0)));
    let turned = bricks.with_pattern_angle(1.0).with_pattern_spacing(20.0);
    let slant = HatchPattern::Slant.replacing(&turned, 2.0);
    let (angle, spacing) = slant.pattern().expect("模様がある");
    assert!(eq_angle(angle, FRAC_PI_4) && eq_len(spacing, 20.0));
}
