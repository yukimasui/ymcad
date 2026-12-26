//! でたらめな図面で、答えを別の数え方と突き合わせる。
//!
//! 囲まれた所は「点から、線を横切らずに行ける範囲」なので、次の 3 つがそろえば正しい。
//!
//! - 輪の中に点が入っている
//! - 輪のどの辺も、図形の線の上にある
//! - 輪の内側を分ける線が無い。内側に残った線（行き止まりの枝と橋）と輪は、つないでも**輪を作らない**
//!
//! 最後の 1 つは、全部の組の交点で切った断片を、輪を 1 点に縮めたグラフに 1 本ずつ足して数える。
//! 歩いて探す側とは、交点の求め方も考え方も別にしてある。

use super::{arc, circle, line, p, rect};
use crate::entity::Geometry;
use crate::geom::intersect::{arc_segments, line_arc_segment, line_line};
use crate::geom::region::{Gap, RegionError, RegionIndex, RegionShape};
use crate::geom::test_util::{pick, random_bulge};
use crate::geom::{Point2, PolyVertex, Polyline, Segment, Vec2, Xline};
use crate::snap::test_util::Lcg;

/// 同じ所とみなす幅。
const SAME: f64 = 0.000_01;

/// 図形をすべて包む枠の、半分の大きさ。
const FRAME: f64 = 500.0;

/// 無限の線の代わりにする線分の、片側の長さ。ほとんど平行な 2 本は、図形からずっと遠くで交わる。
const FAR: f64 = 40.0 * FRAME;

/// 交点を求めるための線。
fn pieces(geoms: &[Geometry]) -> Vec<Segment> {
    let mut found = Vec::new();
    let mut add_arc = |center: Point2, radius: f64, from: f64, sweep: f64| {
        let at = |k: u32| center + Vec2::polar(from + sweep * f64::from(k) / 3.0, radius);
        found.extend((0..3).map(|k| Segment::new(at(k), at(k + 1), (sweep / 12.0).tan())));
    };
    for g in geoms {
        match g {
            Geometry::Circle(c) => add_arc(c.center, c.radius, 0.3, std::f64::consts::TAU),
            Geometry::Arc(a) => add_arc(a.center, a.radius, a.start_angle, a.sweep()),
            _ => {}
        }
    }
    for g in geoms {
        match g {
            Geometry::Line(l) => found.push(Segment::Line(*l)),
            Geometry::Polyline(p) => found.extend(p.segments()),
            Geometry::Xline(x) => {
                found.push(Segment::new(x.point_at(-FAR), x.point_at(FAR), 0.0));
            }
            _ => {}
        }
    }
    found.retain(|s| s.length() > SAME);
    found
}

fn crossings(a: &Segment, b: &Segment) -> Vec<Point2> {
    let mut found = match (a, b) {
        (Segment::Line(a), Segment::Line(b)) => line_line(a, b),
        (Segment::Line(l), Segment::Arc(c)) | (Segment::Arc(c), Segment::Line(l)) => {
            line_arc_segment(l, c)
        }
        (Segment::Arc(a), Segment::Arc(b)) => arc_segments(a, b),
    };
    let ends = [(a, b), (b, a)];
    for (s, other) in ends {
        found.extend(
            [s.start(), s.end()]
                .into_iter()
                .filter(|p| other.dist_to(*p) <= SAME),
        );
    }
    found
}

/// 区間に沿った、`p` までの割合。
fn param(s: &Segment, p: Point2) -> f64 {
    match s {
        Segment::Line(l) => (p - l.a).dot(l.vector()) / l.vector().len_sq(),
        Segment::Arc(a) => a.closest_param(p),
    }
}

/// 折れ線に割って偶奇で数える。
fn is_inside(points: &[Point2], p: Point2) -> bool {
    let mut inside = false;
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    inside
}

struct Groups(Vec<usize>);

impl Groups {
    fn root(&self, mut i: usize) -> usize {
        while self.0[i] != i {
            i = self.0[i];
        }
        i
    }

    /// 2 つをつなぐ。もうつながっていたら偽。
    fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a] = b;
        a != b
    }
}

/// 図面 `geoms` で、点 `at` を囲む所が `shape` で正しいか。
fn check(geoms: &[Geometry], at: Point2, shape: &RegionShape) -> Result<(), String> {
    let size = shape.outer.bbox().size();
    if size.x.max(size.y) > 0.5 * FAR {
        return Ok(()); // 確かめる側の線が届かない。
    }
    let lines = pieces(geoms);
    let rings: Vec<&Polyline> = std::iter::once(&shape.outer).chain(&shape.holes).collect();
    let folded: Vec<Vec<Point2>> = rings.iter().map(|r| r.tessellate(SAME)).collect();
    let is_in_region =
        |p: Point2| is_inside(&folded[0], p) && !folded[1..].iter().any(|h| is_inside(h, p));
    if !is_in_region(at) {
        return Err("点が輪の中に無い".into());
    }
    for s in rings.iter().flat_map(|r| r.segments()) {
        for k in 0..=8 {
            let p = s.point_at(f64::from(k) / 8.0);
            if !lines.iter().any(|l| l.dist_to(p) <= SAME) {
                return Err(format!("輪の {p:?} が線の上に無い"));
            }
        }
    }
    for (k, hole) in rings.iter().enumerate().skip(1) {
        for s in hole.segments() {
            let m = s.midpoint();
            let others = rings.iter().enumerate().filter(|(j, _)| *j != k);
            for (j, other) in others {
                if other.dist_to(m) > SAME && is_inside(&folded[j], m) != (j == 0) {
                    return Err("島が外側の輪からはみ出すか、ほかの島と重なっている".into());
                }
            }
        }
    }

    // 節: 先頭の `rings.len()` 個は輪を 1 点に縮めたもの、その後は線の交わる点。
    let mut places: Vec<Point2> = Vec::new();
    let mut groups = Groups((0..rings.len()).collect());
    let on_rings = |p: Point2| -> Vec<usize> {
        let all = 0..rings.len();
        all.filter(|k| rings[*k].dist_to(p) <= SAME).collect()
    };
    let mut touches: Vec<Point2> = Vec::new();
    let mut edges: Vec<(Point2, Point2, Point2)> = Vec::new();
    for (i, s) in lines.iter().enumerate() {
        let mut cuts = vec![(0.0, s.start()), (1.0, s.end())];
        for (j, other) in lines.iter().enumerate() {
            if i != j {
                cuts.extend(crossings(s, other).into_iter().map(|p| (param(s, p), p)));
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, p) in &cuts {
            let on = on_rings(*p);
            if on.len() > 1 && !touches.iter().any(|t| t.dist(*p) <= 3.0 * SAME) {
                touches.push(*p);
                for k in &on[1..] {
                    if !groups.join(on[0], *k) {
                        return Err(format!("輪どうしが 2 か所で触れて、中を分けている {p:?}"));
                    }
                }
            }
        }
        for pair in cuts.windows(2) {
            let ((t0, a), (t1, b)) = (pair[0], pair[1]);
            if (t1 - t0) * s.length() <= 3.0 * SAME {
                continue;
            }
            let middle = s.point_at(0.5 * (t0 + t1));
            let is_new = !edges.iter().any(|(_, _, m)| m.dist(middle) <= 3.0 * SAME);
            if is_new && on_rings(middle).is_empty() && is_in_region(middle) {
                edges.push((a, b, middle));
            }
        }
    }
    for (a, b, middle) in edges {
        let mut node = |p: Point2| {
            if let Some(k) = on_rings(p).first() {
                return *k;
            }
            let known = places.iter().position(|q| q.dist(p) <= 3.0 * SAME);
            rings.len()
                + known.unwrap_or_else(|| {
                    places.push(p);
                    groups.0.push(groups.0.len());
                    places.len() - 1
                })
        };
        let (a, b) = (node(a), node(b));
        if !groups.join(a, b) {
            return Err(format!("{middle:?} を通る線が、中を分けている"));
        }
    }
    Ok(())
}

/// ばらついた図形。`grid` なら座標を整数にそろえる（重なり・T 字・1 点に集まる線・接する円が増える）。
fn random_geometry(rng: &mut Lcg, grid: bool) -> Geometry {
    const SIZE: u32 = 12;
    let number = |rng: &mut Lcg, low: u32| {
        if grid {
            f64::from(low + pick(rng, SIZE))
        } else {
            rng.next_f64(f64::from(low), f64::from(low + SIZE))
        }
    };
    let point = |rng: &mut Lcg| p(number(rng, 0), number(rng, 0));
    match pick(rng, 12) {
        0..=4 => loop {
            let (a, b) = (point(rng), point(rng));
            if a.dist(b) > 0.1 {
                return line(a.x, a.y, b.x, b.y);
            }
        },
        5 | 6 => {
            let c = point(rng);
            circle(c.x, c.y, 0.5 * number(rng, 1))
        }
        7 | 8 => {
            let (c, turn) = (point(rng), |rng: &mut Lcg| 30.0 * f64::from(pick(rng, 12)));
            let (from, to) = (turn(rng), turn(rng));
            arc(c.x, c.y, 0.5 * number(rng, 1), from, to + 7.5)
        }
        9 => {
            let (a, b) = (point(rng), point(rng));
            rect(a.x, a.y, b.x + 0.5, b.y + 0.5)
        }
        10 => {
            let vertices = (0..3 + pick(rng, 3))
                .map(|_| {
                    let round = pick(rng, 2) == 0;
                    let bulge = random_bulge(rng);
                    // 半周と、わずかに膨らんだだけの線は、揃った座標のほうで混ぜる。
                    let bulge = if grid { bulge.clamp(-1.0, 1.0) } else { bulge };
                    PolyVertex::new(point(rng), if round { bulge } else { 0.0 })
                })
                .collect();
            Geometry::Polyline(Polyline::with_bulges(vertices, pick(rng, 2) == 0))
        }
        _ => loop {
            if let Some(x) = Xline::through(point(rng), point(rng)) {
                return Geometry::Xline(x);
            }
        },
    }
}

#[derive(Debug, Default)]
struct Tally {
    found: u32,
    with_holes: u32,
    open: u32,
    leaks: u32,
    bridged: u32,
    on_line: u32,
}

/// `count` 枚の図面で、それぞれ 6 点ずつ確かめる。
fn run(seed: u32, count: u32) -> Tally {
    let mut rng = Lcg::new(seed);
    let mut tally = Tally::default();
    for round in 0..count {
        let grid = round % 2 == 0;
        let figures = 3 + pick(&mut rng, 16);
        let mut geoms: Vec<Geometry> = (0..figures)
            .map(|_| random_geometry(&mut rng, grid))
            .collect();
        geoms.retain(|g| g.validate().is_ok());
        let mut index = RegionIndex::new(&geoms);
        let mut framed = geoms.clone();
        framed.push(rect(-FRAME, -FRAME, FRAME, FRAME));
        let mut framed_index = RegionIndex::new(&framed);
        // 回して離しても、同じ答えになる。交点の誤差が変わるので、1 点に集まる線や接する円の扱いも試せる。
        let (angle, by) = (
            rng.next_f64(0.0, 6.3),
            Vec2::new(rng.next_f64(-5000.0, 5000.0), rng.next_f64(-5000.0, 5000.0)),
        );
        let turned = geoms.iter().map(|g| g.rotated(Point2::ORIGIN, angle));
        let turned: Vec<Geometry> = turned.map(|g| g.translated(by)).collect();
        let mut turned_index = RegionIndex::new(&turned);
        for _ in 0..6 {
            let at = p(rng.next_f64(-1.0, 13.0), rng.next_f64(-1.0, 13.0));
            let fail = |why: String| panic!("種 {seed} の {round} 枚目、{at:?}: {why}\n{geoms:?}");
            let answer = index.find(at, 0.0);
            // すき間を許すと、つなぎも線になる。その後で同じ所を探しても、覚えた輪が混ざらない。
            let gap = rng.next_f64(0.0, 1.5);
            if let Ok(shape) = index.find(at, gap) {
                tally.bridged += 1;
                let links = index.lines.links.iter().filter(|l| l.length <= gap);
                let ties = links.map(|l| line(l.gap.from.x, l.gap.from.y, l.gap.to.x, l.gap.to.y));
                let tied: Vec<Geometry> = geoms.iter().cloned().chain(ties).collect();
                check(&tied, at, &shape).unwrap_or_else(fail);
            }
            let again = index.find(at, 0.0);
            let area = |a: &Result<RegionShape, _>| a.as_ref().map_or(0.0, RegionShape::area);
            if again.is_ok() != answer.is_ok() || (area(&again) - area(&answer)).abs() > SAME {
                fail(format!("もう一度探すと {again:?}"));
            }
            let turned_at = Point2::ORIGIN + at.to_vec().rotated(angle) + by;
            let turned_answer = turned_index.find(turned_at, 0.0);
            let is_same = match (&answer, &turned_answer) {
                (Ok(a), Ok(b)) => {
                    let gap = (a.area() - b.area()).abs();
                    gap <= SAME * a.outer.length() && a.holes.len() == b.holes.len()
                }
                (Err(RegionError::Open { gap: a }), Err(RegionError::Open { gap: b })) => {
                    let width = |g: &Option<Gap>| g.map_or(-1.0, |g| g.width());
                    // そろえた座標では、同じ近さの相手がいくつもあって、どれになるか決まらない。
                    grid || (width(a) - width(b)).abs() <= SAME
                }
                (a, b) => a == b,
            };
            if !is_same {
                fail(format!(
                    "{angle} 回して {by:?} 離すと {answer:?} が {turned_answer:?} に変わる"
                ));
            }
            match answer {
                Ok(shape) => {
                    tally.found += 1;
                    tally.with_holes += u32::from(!shape.holes.is_empty());
                    check(&geoms, at, &shape).unwrap_or_else(fail);
                }
                Err(RegionError::Open { gap }) => {
                    tally.open += 1;
                    // まわりを枠で囲めば、枠まで届く所として見つかる。
                    match framed_index.find(at, 0.0) {
                        Ok(shape) => {
                            check(&framed, at, &shape).unwrap_or_else(fail);
                            let b = shape.outer.bbox();
                            let far = [-b.min.x, -b.min.y, b.max.x, b.max.y];
                            if !far.iter().any(|d| *d >= FRAME - SAME) {
                                fail(format!("囲まれている {shape:?}"));
                            }
                        }
                        Err(e) => fail(format!("枠があっても {e:?}")),
                    }
                    if let Some(gap) = gap {
                        tally.leaks += 1;
                        // 答えたすき間の幅を許せば囲まれ、少しでも狭ければ囲まれない。
                        if index.find(at, gap.width()).is_err() {
                            fail(format!("{gap:?} を許しても囲まれない"));
                        }
                        if index.find(at, gap.width() - SAME).is_ok() {
                            fail(format!("{gap:?} より狭いすき間で囲まれる"));
                        }
                    }
                }
                Err(RegionError::OnLine) => tally.on_line += 1,
                Err(RegionError::TooComplex) => panic!("この図面で多すぎるはずはない"),
            }
        }
    }
    tally
}

#[test]
fn random_drawings_agree_with_another_way_of_counting() {
    let tally = run(20_261_226, 200);
    assert!(
        tally.found > 300 && tally.with_holes > 10 && tally.open > 100 && tally.leaks > 20,
        "{tally:?}"
    );
}

/// 件数を増やした版。`cargo test --release -p cad-core -- --ignored many_random_regions --nocapture`
#[test]
#[ignore = "時間がかかる"]
fn many_random_regions() {
    for seed in (1..=8).rev() {
        println!("{:?}", run(seed * 7919, 5000));
    }
}

/// 速さを測る。`cargo test --release -p cad-core -- --ignored time_to_find --nocapture`
#[test]
#[ignore = "速さを測るだけ"]
fn time_to_find() {
    for (name, geoms) in large_drawings() {
        let start = std::time::Instant::now();
        let mut index = RegionIndex::new(&geoms);
        let built = start.elapsed();
        let mut rng = Lcg::new(7);
        let mut times = Vec::new();
        let mut reason = std::time::Duration::ZERO;
        let (mut found, mut holes) = (0, 0);
        for _ in 0..200 {
            let at = p(rng.next_f64(0.0, 1000.0), rng.next_f64(0.0, 1000.0));
            let start = std::time::Instant::now();
            let answer = index.preview(at, 0.0);
            times.push(start.elapsed());
            if let Some(shape) = answer {
                found += 1;
                holes = holes.max(shape.holes.len());
            } else {
                let start = std::time::Instant::now();
                let _ = index.find(at, 0.0);
                reason = reason.max(start.elapsed());
            }
        }
        let frame = std::time::Duration::from_millis(16);
        let slow: Vec<usize> = (0..200).filter(|k| times[*k] > frame).collect();
        times.sort();
        println!(
            "{name}: 線 {} 本・つなぎ {}・下ごしらえ {built:?}・中央 {:?}・最大 {:?}・囲まれた {found}/200・島は最大 {holes}・16ms を超えた回 {slow:?}・理由を探すと最大 {reason:?}",
            index.lines.drawn,
            index.lines.links.len(),
            times[100],
            times[199]
        );
    }
}

/// 1000 × 1000 の中の、線 1 万本ほどの図面。
fn large_drawings() -> Vec<(&'static str, Vec<Geometry>)> {
    let mut rng = Lcg::new(1);
    let mut at = |low: f64, high: f64| rng.next_f64(low, high);
    let mut walls = Vec::new();
    for k in 0..=70 {
        let k = f64::from(k) * 1000.0 / 70.0;
        for n in 0..70 {
            let n = f64::from(n) * 1000.0 / 70.0;
            walls.push(line(n, k, n + 1000.0 / 70.0, k));
            walls.push(line(k, n, k, n + 1000.0 / 70.0));
        }
    }
    let frame = || rect(0.0, 0.0, 1000.0, 1000.0);
    let mut short = vec![frame()];
    let mut long = vec![frame()];
    let mut circles = vec![frame()];
    let mut lines = vec![frame()];
    for _ in 0..10_000 {
        let (x, y) = (at(0.0, 1000.0), at(0.0, 1000.0));
        lines.push(line(x, y, x + at(-3.0, 3.0), y + at(-3.0, 3.0)));
        short.push(line(x, y, x + at(-30.0, 30.0), y + at(-30.0, 30.0)));
        long.push(line(x, y, at(0.0, 1000.0), at(0.0, 1000.0)));
    }
    for _ in 0..5000 {
        circles.push(circle(at(5.0, 995.0), at(5.0, 995.0), at(0.5, 4.0)));
    }
    let mut leaky = short.clone();
    leaky.remove(0);
    // 枠と格子の間を指すと、1500 × 1500 の交点を全部たどることになる。
    let mut grid = vec![frame()];
    for k in 0..1500 {
        let k = 150.0 + f64::from(k) * 700.0 / 1500.0;
        grid.push(line(150.0, k, 850.0, k));
        grid.push(line(k, 150.0, k, 850.0));
    }
    // どの部屋も角が開いている。
    let open_rooms = walls.iter().map(|w| match w {
        Geometry::Line(l) => {
            let a = l.a.lerp(l.b, 0.02);
            line(a.x, a.y, l.b.x, l.b.y)
        }
        other => other.clone(),
    });
    let open_rooms: Vec<Geometry> = open_rooms.collect();
    let twice: Vec<Geometry> = open_rooms.iter().chain(&open_rooms).cloned().collect();
    vec![
        ("枠の中に 1500 × 1500 の格子", grid),
        ("角が開いた格子", open_rooms),
        ("角が開いた格子を二重に", twice),
        ("格子", walls),
        ("枠の中に散らばる短い線", lines),
        ("枠の中で交わる線", short),
        ("枠の中に円 5000 個", circles),
        ("枠の中を横切る長い線", long),
        ("枠の無い交わる線", leaky),
    ]
}
