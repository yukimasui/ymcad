//! 作図の計算: 3 点を通る円・線や円に接する円・端点と半径（中心角）から決まる円弧・正多角形・傾いた矩形。
//!
//! 図面も画面も知らない純粋な関数だけを置く。解が複数あるときは、使う人が指した所に近いものを返す（ADR-0086）。

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::corner::{polished, Carrier};
use super::tolerance::{eq_len, gt_len, is_zero_len, EPS_REL};
use super::{Arc, ArcSegment, Circle, Point2, Polyline, Segment, Vec2};
use crate::entity::Geometry;

/// 正多角形の辺の数の範囲。これより多いと、円と見分けが付かないのに頂点だけが増える。
pub const POLYGON_SIDES: std::ops::RangeInclusive<u32> = 3..=1024;

// ---- 円 ----------------------------------------------------------------------

/// 3 点を通る円。一直線に並んでいれば（2 点が重なるときも）`None`。
#[must_use]
pub fn circle_through(a: Point2, b: Point2, c: Point2) -> Option<Circle> {
    // 1 点目を原点にして解く。図面の原点から遠い小さな円でも桁が落ちない。
    let (u, v) = (b - a, c - a);
    let cross = u.cross(v);
    let longest = u.len().max(v.len()).max(b.dist(c));
    // いちばん長い辺から残りの 1 点までの高さ。
    if is_zero_len(cross / longest) || longest <= 0.0 {
        return None;
    }
    let to_center = (u.perp() * v.len_sq() - v.perp() * u.len_sq()) * (0.5 / cross);
    Some(Circle::new(a + to_center, to_center.len())).filter(is_usable)
}

/// 接する相手 1 つ。指した線か円と、指した所。
///
/// 線分や円弧の端は見ない。接点は、延ばした先にあってもよい。
#[derive(Clone, Copy, Debug)]
pub struct Contact {
    carrier: Carrier,
    near: Point2,
}

impl Contact {
    /// `at` で指した図形から。ポリラインなら、いちばん近い辺。線か円の一部でなければ `None`。
    #[must_use]
    pub fn of(geom: &Geometry, at: Point2) -> Option<Self> {
        // 線の通る点は、指した所の足元に置く。遠い端点から測ると、交点で桁が落ちる。
        let line =
            |a: Point2, dir: Option<Vec2>| dir.map(|d| Carrier::Line(a + d * (at - a).dot(d), d));
        let circle = |c: Point2, r: f64| (!is_zero_len(r)).then_some(Carrier::Circle(c, r));
        let carrier = match geom {
            Geometry::Line(l) => line(l.a, l.dir()),
            Geometry::Xline(x) => line(x.origin, x.direction.normalized()),
            Geometry::Circle(c) => circle(c.center, c.radius),
            Geometry::Arc(a) => circle(a.center, a.radius),
            Geometry::Polyline(p) => {
                let near = p
                    .segments()
                    .filter(|s| !s.is_degenerate())
                    .min_by(|s, t| s.dist_to(at).total_cmp(&t.dist_to(at)))?;
                match near {
                    Segment::Line(l) => line(l.a, l.dir()),
                    Segment::Arc(a) => circle(a.center(), a.radius()),
                }
            }
            _ => None,
        }?;
        Some(Self { carrier, near: at })
    }

    /// 同じ直線・同じ円の上にあるか。片方に接する円は、いつも両方に接する。
    #[must_use]
    pub fn is_on_same_curve(&self, other: &Self) -> bool {
        match (self.carrier, other.carrier) {
            (Carrier::Line(p, d), Carrier::Line(q, e)) => {
                is_zero_len(d.cross(e)) && is_zero_len(d.cross(q - p))
            }
            (Carrier::Circle(c, r), Carrier::Circle(b, s)) => c.eq_tol(b) && eq_len(r, s),
            _ => false,
        }
    }

    fn moved(&self, by: Vec2) -> Self {
        let carrier = match self.carrier {
            Carrier::Line(p, d) => Carrier::Line(p + by, d),
            Carrier::Circle(c, r) => Carrier::Circle(c + by, r),
        };
        Self {
            carrier,
            near: self.near + by,
        }
    }

    /// 円との接点が、指した所からどれだけ離れているか。接していなければ `None`。
    ///
    /// 中心どうしの距離と半径の和・差を比べる。ほとんどまっすぐな弧の、けた違いに大きな円が相手でも、
    /// 大きさに見合ったずれまでを許せる。
    fn miss(&self, circle: &Circle) -> Option<f64> {
        let (center, own) = (circle.center, circle.radius);
        let foot = self.carrier.foot(center)?;
        let touch = match self.carrier {
            Carrier::Line(..) => eq_len(center.dist(foot), own).then_some(foot),
            Carrier::Circle(c, r) => {
                let gap = center.dist(c);
                if eq_len(gap, r + own) || eq_len(gap, r - own) {
                    Some(foot)
                } else {
                    // 相手を内側に含むときは、反対側で触れる。
                    eq_len(gap, own - r).then(|| c + (c - foot))
                }
            }
        };
        Some(touch?.dist(self.near))
    }
}

/// 2 つに接する半径 `radius` の円のうち、接点が指した所にいちばん近いもの。無ければ `None`。
#[must_use]
pub fn tangent_of_radius(a: &Contact, b: &Contact, radius: f64) -> Option<Circle> {
    if !radius.is_finite() || radius <= 0.0 || is_zero_len(radius) {
        return None;
    }
    let away = a.near.to_vec();
    let (a, b) = (a.moved(-away), b.moved(-away));
    // 交点は、小さいほうの円から測る。ほとんどまっすぐな弧の大きな円から測ると、桁が残らない。
    let size = |c: &Carrier| match c {
        Carrier::Line(..) => 0.0,
        Carrier::Circle(_, r) => *r,
    };
    let mut centers = Vec::new();
    for p in &a.carrier.parallels(radius) {
        for q in &b.carrier.parallels(radius) {
            let (small, large) = if size(p) <= size(q) { (p, q) } else { (q, p) };
            let crossings = small.meet(large).into_iter();
            centers.extend(crossings.map(|c| polished(c, p, q)));
        }
    }
    let circles = centers.into_iter().map(|c| Circle::new(c, radius));
    nearest(circles, &[a, b]).map(|c| c.translated(away))
}

/// 平行な 2 本の線か、中心の同じ 2 つの円に接する円。半径は選べず、場所だけを指した所に合わせる。
/// ほかの組み合わせ（半径を選べる）なら `None`。
#[must_use]
pub fn tangent_of_fixed_radius(a: &Contact, b: &Contact) -> Option<Circle> {
    let [(radius, max), ..] = tangent_radii(a, b)[..] else {
        return None;
    };
    // `eq_len` は、無限大（上限なし）とは何でも等しいとみなす。
    if !max.is_finite() || !eq_len(radius, max) || a.is_on_same_curve(b) {
        return None;
    }
    match (a.carrier, b.carrier) {
        (Carrier::Line(p, d), Carrier::Line(q, _)) => {
            let middle = p + d.perp() * (d.perp().dot(q - p) / 2.0);
            let along = d.dot(a.near.lerp(b.near, 0.5) - middle);
            Some(Circle::new(middle + d * along, radius))
        }
        (Carrier::Circle(c, r), Carrier::Circle(_, s)) => {
            // 同じ側で触れるか（すき間に収まる円）、中心を越えた反対側で触れるか（内側の円を囲む円）。
            let candidates = [a, b].into_iter().flat_map(|picked| {
                let out = (picked.near - c).normalized().unwrap_or(Vec2::X);
                [out, -out].into_iter().flat_map(move |out| {
                    let gap = Circle::new(c + out * ((r + s) / 2.0), (r - s).abs() / 2.0);
                    let around = Circle::new(c + out * ((r - s).abs() / 2.0), (r + s) / 2.0);
                    [gap, around]
                })
            });
            nearest(candidates, &[*a, *b])
        }
        _ => None,
    }
}

/// 2 つに接する円の、半径の範囲（両端を含む。上限が無ければ無限大）。範囲の外の半径では接する円が無い。
#[must_use]
pub fn tangent_radii(a: &Contact, b: &Contact) -> Vec<(f64, f64)> {
    let from = |gap: f64| vec![(gap.max(0.0) / 2.0, f64::INFINITY)];
    match (a.carrier, b.carrier) {
        (Carrier::Line(p, d), Carrier::Line(q, e)) => {
            if is_zero_len(d.cross(e)) {
                let half = d.cross(q - p).abs() / 2.0;
                vec![(half, half)]
            } else {
                from(0.0)
            }
        }
        (Carrier::Line(p, d), Carrier::Circle(c, r))
        | (Carrier::Circle(c, r), Carrier::Line(p, d)) => from(d.cross(c - p).abs() - r),
        (Carrier::Circle(c, r), Carrier::Circle(e, s)) => {
            let (apart, inside) = (c.dist(e), (r - s).abs());
            if gt_len(inside, apart) {
                // 片方がもう片方の中にある。すき間に収まる円と、内側の円を囲む円。
                let around = |mid: f64| ((mid - apart) / 2.0, (mid + apart) / 2.0);
                vec![around(inside), around(r + s)]
            } else {
                from(apart - r - s)
            }
        }
    }
}

/// 2 つに接し、`through` を通る円のうち、接点が指した所にいちばん近いもの。無ければ `None`。
#[must_use]
pub fn tangent_through(a: &Contact, b: &Contact, through: Point2) -> Option<Circle> {
    // 点は、半径 0 の円とみなせる。
    let point = Contact {
        carrier: Carrier::Circle(through, 0.0),
        near: through,
    };
    tangent_to_three(a, b, &point)
}

/// 3 つに接する円のうち、接点が指した所にいちばん近いもの。無ければ `None`。
#[must_use]
pub fn tangent_to_three(a: &Contact, b: &Contact, c: &Contact) -> Option<Circle> {
    let away = a.near.to_vec();
    let contacts = [a, b, c].map(|contact| contact.moved(-away));
    let carriers = contacts.map(|contact| contact.carrier);
    // どちらの側で触れるかの組み合わせ。円なら +1 で外側から、-1 で内側から。
    let circles = (0..8u8).flat_map(|bits| {
        let signs = [1, 2, 4].map(|bit| if bits & bit == 0 { 1.0 } else { -1.0 });
        touching(&carriers, signs)
    });
    let circles: Vec<_> = circles
        .map(|c| settled(c, &carriers))
        .filter(is_usable)
        .collect();
    nearest(circles, &contacts).map(|c| c.translated(away))
}

/// 相手のすべてに接している円のうち、接点が指した所にいちばん近いもの。
fn nearest(circles: impl IntoIterator<Item = Circle>, contacts: &[Contact]) -> Option<Circle> {
    circles
        .into_iter()
        .filter_map(|c| {
            let misses: Option<Vec<f64>> = contacts.iter().map(|x| x.miss(&c)).collect();
            Some((misses?.iter().sum::<f64>(), c))
        })
        .min_by(|(m, _), (n, _)| m.total_cmp(n))
        .map(|(_, c)| c)
}

fn is_usable(c: &Circle) -> bool {
    let is_finite = c.center.x.is_finite() && c.center.y.is_finite() && c.radius.is_finite();
    is_finite && c.radius > 0.0 && !c.is_degenerate()
}

/// `dir・中心 + slope × 半径 = level` の形の条件。
#[derive(Clone, Copy)]
struct Plane {
    dir: Vec2,
    slope: f64,
    level: f64,
}

impl Plane {
    /// 係数の大きさを 1 にそろえる。どの円でも成り立つ・成り立たない条件（係数が 0）なら `None`。
    fn new(dir: Vec2, slope: f64, level: f64) -> Option<Self> {
        let size = dir.len().hypot(slope);
        (!is_zero_len(size)).then(|| Self {
            dir: dir / size,
            slope: slope / size,
            level: level / size,
        })
    }

    /// 2 つの条件の両方を満たす（中心, 半径）の線。通る点と向き。
    fn meet(&self, other: &Self) -> Option<((Vec2, f64), (Vec2, f64))> {
        // 係数を 3 つの数の組とみなした外積。
        let cross = |a: (Vec2, f64), b: (Vec2, f64)| {
            let dir = Vec2::new(a.0.y * b.1 - a.1 * b.0.y, a.1 * b.0.x - a.0.x * b.1);
            (dir, a.0.cross(b.0))
        };
        let (n, m) = ((self.dir, self.slope), (other.dir, other.slope));
        let along = cross(n, m);
        let size = along.0.len_sq() + along.1 * along.1;
        if is_zero_len(size) {
            return None;
        }
        let (p, q) = (cross(m, along), cross(along, n));
        let mix = |a: f64, b: f64| (self.level * a + other.level * b) / size;
        let at = Vec2::new(mix(p.0.x, q.0.x), mix(p.0.y, q.0.y));
        Some(((at, mix(p.1, q.1)), along))
    }
}

/// 触れる側 `signs` を決めたときの、3 つに接する円（半径が負になるものも混ざる）。
fn touching(carriers: &[Carrier; 3], signs: [f64; 3]) -> Vec<Circle> {
    let circle = |i: usize| match carriers[i] {
        Carrier::Circle(c, r) => Some((c, r * signs[i])),
        Carrier::Line(..) => None,
    };
    // 円が 1 つでもあれば、その中心を原点にして、ほかの円との差を取る（2 乗の項が消える）。
    let base = (0..3).find_map(|i| circle(i).map(|(c, r)| (i, c, r)));
    let (skipped, origin, own) = base.unwrap_or((3, Point2::ORIGIN, 0.0));
    let planes = (0..3).filter(|i| *i != skipped).map(|i| match carriers[i] {
        Carrier::Line(p, d) => Plane::new(d.perp(), -signs[i], d.perp().dot(p - origin)),
        Carrier::Circle(c, r) => {
            let (to, r) = (c - origin, r * signs[i]);
            Plane::new(to, r - own, (to.len_sq() - (r - own) * (r + own)) / 2.0)
        }
    });
    let Some(planes) = planes.collect::<Option<Vec<_>>>() else {
        return Vec::new();
    };
    let Some(((at, r), (along, grow))) = planes[0].meet(&planes[1]) else {
        return Vec::new();
    };
    let steps = if let Some(last) = planes.get(2) {
        let rate = last.dir.dot(along) + last.slope * grow;
        let rest = last.level - last.dir.dot(at) - last.slope * r;
        vec![rest / rate]
    } else {
        // `|中心| = 半径 + own` を、線の上で解く。
        let reach = r + own;
        let a = along.len_sq() - grow * grow;
        let b = at.dot(along) - reach * grow;
        let c = at.len_sq() - reach * reach;
        let size = b * b + a.abs() * (at.len_sq() + reach * reach);
        let inside = b * b - a * c;
        if inside < -EPS_REL * size {
            return Vec::new();
        }
        // 桁の落ちないほうの式で 2 つとも出す。
        let q = -(b + inside.max(0.0).sqrt().copysign(b));
        vec![q / a, c / q]
    };
    let made = |t: f64| Circle::new(origin + at + along * t, r + grow * t);
    steps.into_iter().map(made).filter(is_usable).collect()
}

/// 3 つの相手との離れ具合のずれが無くなるように、中心と半径を 3 回直す。
fn settled(mut found: Circle, carriers: &[Carrier; 3]) -> Circle {
    for _ in 0..3 {
        let planes = carriers.iter().map(|carrier| {
            // 中心がこの向きに動くと離れる。離れ具合は、半径の ±1 倍に決まった長さを足したもの。
            let (out, dist, slope, fixed) = match *carrier {
                Carrier::Line(p, d) => {
                    let dist = d.perp().dot(found.center - p);
                    (d.perp() * 1f64.copysign(dist), dist.abs(), 1.0, 0.0)
                }
                Carrier::Circle(c, r) => {
                    let out = found.center - c;
                    let dist = out.len();
                    let cases = [(1.0, r), (1.0, -r), (-1.0, r)];
                    let gap =
                        |(slope, fixed): &(f64, f64)| (dist - slope * found.radius - fixed).abs();
                    let case = cases.into_iter().min_by(|x, y| gap(x).total_cmp(&gap(y)));
                    let (slope, fixed) = case.unwrap_or(cases[0]);
                    (out.normalized()?, dist, slope, fixed)
                }
            };
            Plane::new(out, -slope, fixed + slope * found.radius - dist)
        });
        let Some(planes) = planes.collect::<Option<Vec<_>>>() else {
            break;
        };
        let Some(((at, r), (along, grow))) = planes[0].meet(&planes[1]) else {
            break;
        };
        let rate = planes[2].dir.dot(along) + planes[2].slope * grow;
        // 2 つの解が重なる所（線の上の点を通る円など）。直しようがないので、そのまま確かめる。
        if is_zero_len(rate) {
            break;
        }
        let t = (planes[2].level - planes[2].dir.dot(at) - planes[2].slope * r) / rate;
        found = Circle::new(found.center + at + along * t, found.radius + r + grow * t);
    }
    found
}

// ---- 円弧 ----------------------------------------------------------------------

/// `start` から `end` への、半径 `radius` の円弧のふくらみ。4 つあるうち、`toward` にいちばん近い弧。
/// `toward` が無ければ、反時計回りの短いほう。両端が遠すぎて届かなければ `None`。
#[must_use]
pub fn bulge_of_radius(
    start: Point2,
    end: Point2,
    radius: f64,
    toward: Option<Point2>,
) -> Option<f64> {
    let half = start.dist(end) / 2.0;
    if is_zero_len(half) || !radius.is_finite() || gt_len(half, radius) {
        return None;
    }
    let deep = radius + ((radius - half) * (radius + half)).max(0.0).sqrt();
    // 短い弧のふくらみは、長い弧の逆数。
    let (minor, major) = (half / deep, deep / half);
    nearest_bulge(start, end, &[minor, -minor, major, -major], toward)
}

/// `start` から `end` への、中心角 `angle` [rad] の円弧のふくらみ。`toward` のある側へふくらむ。
/// `toward` が無ければ反時計回り。中心角が 0 以下か 1 周以上なら `None`。
#[must_use]
pub fn bulge_of_angle(
    start: Point2,
    end: Point2,
    angle: f64,
    toward: Option<Point2>,
) -> Option<f64> {
    let bulge = (angle / 4.0).tan();
    if start.eq_tol(end) || !(angle > 0.0 && angle < TAU) || !bulge.is_finite() {
        return None;
    }
    let right = |p: Point2| (end - start).cross(p - start) <= 0.0;
    Some(if toward.is_none_or(right) {
        bulge
    } else {
        -bulge
    })
}

/// `bulges`（空でない）のうち、弧が `toward` にいちばん近いもの。
fn nearest_bulge(
    start: Point2,
    end: Point2,
    bulges: &[f64],
    toward: Option<Point2>,
) -> Option<f64> {
    let Some(toward) = toward else {
        return bulges.first().copied();
    };
    let dist = |bulge: &f64| Segment::new(start, end, *bulge).dist_to(toward);
    let nearer = |a: &&f64, b: &&f64| dist(a).total_cmp(&dist(b));
    bulges.iter().min_by(nearer).copied()
}

/// ふくらみから、円弧の図形。まっすぐとみなすほど平らなら `None`。
#[must_use]
pub fn arc_of_bulge(start: Point2, end: Point2, bulge: f64) -> Option<Arc> {
    match Segment::new(start, end, bulge) {
        Segment::Arc(a) => ArcSegment::to_arc(&a),
        Segment::Line(_) => None,
    }
}

/// `center` を中心に、`start` から回る円弧。`sweep` [rad] は中心角で、負なら時計回り。
///
/// `start` が中心と重なるときと、中心角が 0・1 周以上のときは `None`。
#[must_use]
pub fn arc_about(center: Point2, start: Point2, sweep: f64) -> Option<Arc> {
    let radius = center.dist(start);
    if is_zero_len(radius) || is_zero_len(radius * sweep) || sweep.abs() >= TAU {
        return None;
    }
    let from = (start - center).angle();
    let (from, to) = if sweep > 0.0 {
        (from, from + sweep)
    } else {
        (from + sweep, from)
    };
    let arc = Arc::new(center, radius, from, to);
    // 1 周にごく近い・ごく短い弧は、円弧の図形では 1 周と読まれる。
    eq_len(arc.sweep() * radius, sweep.abs() * radius).then_some(arc)
}

// ---- 多角形・矩形 ----------------------------------------------------------------

/// `center` から `corner` までを半径とする円に内接する正多角形。1 つの角が `corner` に来る。
#[must_use]
pub fn polygon_inscribed(center: Point2, corner: Point2, sides: u32) -> Polyline {
    let arm = corner - center;
    let at = |i: u32| center + arm.rotated(TAU * f64::from(i) / f64::from(sides));
    let rest = (1..sides).map(at);
    Polyline::new(std::iter::once(corner).chain(rest).collect(), true)
}

/// `center` から `middle` までを半径とする円に外接する正多角形。1 つの辺の真ん中が `middle` に来る。
#[must_use]
pub fn polygon_circumscribed(center: Point2, middle: Point2, sides: u32) -> Polyline {
    let arm = middle - center;
    let half = arm.perp() * (PI / f64::from(sides)).tan();
    polygon_inscribed(center, middle + half, sides)
}

/// 辺 `a` → `b` を持つ正多角形。`a` から `b` へ進む左側にできる。
#[must_use]
pub fn polygon_on_edge(a: Point2, b: Point2, sides: u32) -> Polyline {
    let half = (b - a) / 2.0;
    let center = a + half + half.perp() / (PI / f64::from(sides)).tan();
    let mut made = polygon_inscribed(center, a, sides);
    // 指した点そのものを頂点にする（計算の丸めを残さない）。
    made.vertices[1].point = b;
    made
}

/// 下の辺が水平な正多角形の、`radius` の向き。内接なら角、外接なら辺の真ん中へのベクトル。
#[must_use]
pub fn upright_arm(radius: f64, sides: u32, circumscribed: bool) -> Vec2 {
    if circumscribed {
        Vec2::new(0.0, -radius)
    } else {
        Vec2::polar(PI / f64::from(sides) - FRAC_PI_2, radius)
    }
}

/// 辺 `a` → `b` を持ち、進む左側へ `height`（負なら右側へ）伸びる矩形。角は半径 `radius` で丸める。
///
/// 辺の長さか高さが 0 のときと、丸めきれないときは `None`。
#[must_use]
pub fn rectangle_on_edge(a: Point2, b: Point2, height: f64, radius: f64) -> Option<Polyline> {
    let along = (b - a).normalized()?;
    if is_zero_len(height) {
        return None;
    }
    let far = Point2::new(a.dist(b), height);
    let flat = Polyline::rounded_rectangle(Point2::ORIGIN, far, radius)?;
    let mut made = flat.map_points(|p| a + along * p.x + along.perp() * p.y);
    if is_zero_len(radius) {
        made.vertices[1].point = b;
    }
    Some(made)
}

#[cfg(test)]
mod tests;
