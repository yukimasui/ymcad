//! 角の処理（FILLET の角丸め、CHAMFER の面取り、半径 0 で角をつなぐ）。
//!
//! 図形の種類ごとには書かない。相手はどれも「線か円の一部」（[`Edge`]）なので、成り立つ形の候補
//! （[`Corner`]）をぜんぶ求めてから、使う人が指した側のものを 1 つ選ぶ。線分どうし・円弧・円・
//! ポリラインの区間のどの組み合わせも、同じ道を通る（ADR-0081）。
//!
//! 図形（[`crate::entity::Geometry`]）に当てはめる部分は [`shape`]。

mod shape;

pub use shape::{all_corners, between, can_corner, picked_part, within, CornerChange};

use std::f64::consts::TAU;

use super::intersect::Rim;
use super::tolerance::{
    eq_angle, eq_len, gt_len, is_zero_len, wrap_2pi, FARTHEST_CORNER_RATIO, LEANING_RUN,
};
use super::{Arc, Circle, Point2, Segment, Vec2};

/// 角の処理の種類。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CornerKind {
    /// 半径を指定して丸める。`0` なら丸めずに角でつなぐ。
    Fillet {
        /// 半径。
        radius: f64,
    },
    /// 2 つの距離を指定して面取りする。両方 `0` なら角でつなぐ。
    Chamfer {
        /// 1 本目の、角からの距離。
        d1: f64,
        /// 2 本目の、角からの距離。
        d2: f64,
    },
}

impl CornerKind {
    /// 何も挟まずに、角でつなぐか。
    #[must_use]
    pub fn is_sharp(self) -> bool {
        match self {
            Self::Fillet { radius } => is_zero_len(radius),
            Self::Chamfer { d1, d2 } => is_zero_len(d1) && is_zero_len(d2),
        }
    }

    /// 値が有限で 0 以上か。面取りの片方だけが 0 だと、もう 1 本に重なる線ができるので使えない。
    fn is_valid(self) -> bool {
        let ok = |v: f64| v.is_finite() && v >= 0.0;
        match self {
            Self::Fillet { radius } => ok(radius),
            Self::Chamfer { d1, d2 } => ok(d1) && ok(d2) && is_zero_len(d1) == is_zero_len(d2),
        }
    }

    /// 1 本目と 2 本目を入れ替えたときの種類。
    fn swapped(self) -> Self {
        match self {
            Self::Fillet { .. } => self,
            Self::Chamfer { d1, d2 } => Self::Chamfer { d1: d2, d2: d1 },
        }
    }
}

/// 端の無い線か円。接する円の作図（[`super::construct`]）も使う。
#[derive(Clone, Copy, Debug)]
pub(super) enum Carrier {
    /// 通る点と、向き（単位ベクトル）。
    Line(Point2, Vec2),
    /// 中心と半径。
    Circle(Point2, f64),
}

impl Carrier {
    /// 2 つの交点。平行・離れている・同じ中心なら空。接するなら 1 つ。円の計算は、切る処理と同じもの（[`Rim`]）。
    pub(super) fn meet(&self, other: &Self) -> Vec<Point2> {
        match (*self, *other) {
            (Self::Line(p, d), Self::Line(q, e)) => {
                let denom = d.cross(e);
                if is_zero_len(denom) {
                    return Vec::new();
                }
                vec![p + d * ((q - p).cross(e) / denom)]
            }
            (Self::Line(p, d), Self::Circle(c, r)) | (Self::Circle(c, r), Self::Line(p, d)) => {
                let rim = Rim::of_circle(&Circle::new(c, r));
                rim.meet_line(p, d).into_iter().flatten().collect()
            }
            (Self::Circle(a, r), Self::Circle(b, s)) => {
                let rim = Rim::of_circle(&Circle::new(a, r));
                let rims = rim.meet(&Rim::of_circle(&Circle::new(b, s)));
                let found: Vec<Point2> = rims.into_iter().flatten().collect();
                // 原点から遠い 2 円の中心が近いと、丸めのずれが広がり、触れているのに離れて見える。
                if found.is_empty() && self.kisses(other) {
                    return self.contact(other).into_iter().collect();
                }
                found
            }
        }
    }

    /// 円と線、円と円が、1 点で触れているか。
    fn kisses(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Line(..), Self::Line(..)) => false,
            (Self::Line(p, d), Self::Circle(c, r)) | (Self::Circle(c, r), Self::Line(p, d)) => {
                eq_len(d.cross(c - p).abs(), r)
            }
            (Self::Circle(a, r), Self::Circle(b, s)) => {
                let gap = a.dist(b);
                !is_zero_len(gap) && (self.kisses_outside(other) || eq_len(gap, (r - s).abs()))
            }
        }
    }

    /// 2 円が、互いの外側で触れているか。
    fn kisses_outside(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Circle(a, r), Self::Circle(b, s)) => eq_len(a.dist(b), r + s),
            _ => false,
        }
    }

    /// 触れている 2 円の接点。中心を結ぶ線の上の、小さい円の周りの点。
    fn contact(&self, other: &Self) -> Option<Point2> {
        let (Self::Circle(a, r), Self::Circle(b, s)) = (*self, *other) else {
            return None;
        };
        let (big, small, radius) = if r >= s { (a, b, s) } else { (b, a, r) };
        let away = (small - big).normalized()?;
        let side = if self.kisses_outside(other) {
            -1.0
        } else {
            1.0
        };
        Some(small + away * (radius * side))
    }

    /// `r` だけ離れた点の集まり。両側にあるので 2 つ（円の半径がちょうど `r` なら外側だけ）。
    pub(super) fn parallels(&self, r: f64) -> Vec<Self> {
        match *self {
            Self::Line(p, d) => vec![
                Self::Line(p + d.perp() * r, d),
                Self::Line(p - d.perp() * r, d),
            ],
            Self::Circle(c, own) => [own + r, (own - r).abs()]
                .into_iter()
                .filter(|s| !is_zero_len(*s))
                .map(|s| Self::Circle(c, s))
                .collect(),
        }
    }

    /// `p` にいちばん近い点。円の中心なら `None`。
    pub(super) fn foot(&self, p: Point2) -> Option<Point2> {
        match *self {
            Self::Line(q, d) => Some(q + d * (p - q).dot(d)),
            Self::Circle(c, r) => Some(c + (p - c).normalized()? * r),
        }
    }

    /// `center` を中心とする半径 `r` の円が触れる点。触れていなければ `None`。
    fn touch(&self, center: Point2, r: f64) -> Option<Point2> {
        let near = self.foot(center)?;
        let far = match *self {
            // 半径 `r` の円が、この円を内側に含んで触れるときは、反対側で触れる。
            Self::Circle(c, _) => c + (c - near),
            Self::Line(..) => near,
        };
        [near, far].into_iter().find(|t| eq_len(center.dist(*t), r))
    }

    /// `p` までの符号つきの距離と、それがいちばん増える向き。
    fn reach(&self, p: Point2) -> Option<(f64, Vec2)> {
        match *self {
            Self::Line(q, d) => Some((d.cross(p - q), d.perp())),
            Self::Circle(c, r) => Some((p.dist(c) - r, (p - c).normalized()?)),
        }
    }
}

/// 2 つの集まりの交点を、離れ具合のずれが無くなるように 2 回直す。
///
/// 円の交点は平方根を通るので、触れるすれすれでは桁が半分落ちる。
pub(super) fn polished(mut p: Point2, a: &Carrier, b: &Carrier) -> Point2 {
    for _ in 0..2 {
        let (Some((ea, na)), Some((eb, nb))) = (a.reach(p), b.reach(p)) else {
            break;
        };
        let det = na.cross(nb);
        if is_zero_len(det) {
            break;
        }
        p += (nb.perp() * ea - na.perp() * eb) / det;
    }
    p
}

/// どちらの端を残すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// 始点から切り口まで。
    Start,
    /// 切り口から終点まで。
    End,
}

/// 角を作る相手 1 本。線か円の一部。
#[derive(Clone, Copy, Debug)]
struct Edge {
    carrier: Carrier,
    start: Point2,
    end: Point2,
    /// 始点から終点までの中心角。反時計回りが正。線なら `0`、円ぜんぶなら `None`。
    sweep: Option<f64>,
}

impl Edge {
    /// ポリラインの区間や線分から。長さが無ければ `None`。
    fn of_segment(s: &Segment) -> Option<Self> {
        let (start, end) = (s.start(), s.end());
        let (carrier, sweep) = match s {
            Segment::Line(l) => (Carrier::Line(l.a, l.dir()?), 0.0),
            Segment::Arc(a) => (Carrier::Circle(a.center(), a.radius()), a.sweep()),
        };
        Some(Self {
            carrier,
            start,
            end,
            sweep: Some(sweep),
        })
    }

    fn of_arc(a: &Arc) -> Self {
        Self {
            carrier: Carrier::Circle(a.center, a.radius),
            start: a.start_point(),
            end: a.end_point(),
            sweep: Some(a.sweep()),
        }
    }

    /// 円ぜんぶ。切らないので、端は使わない。
    fn of_circle(c: &Circle) -> Self {
        Self {
            carrier: Carrier::Circle(c.center, c.radius),
            start: c.center,
            end: c.center,
            sweep: None,
        }
    }

    fn is_straight(&self) -> bool {
        matches!(self.carrier, Carrier::Line(..))
    }

    fn moved(&self, by: Vec2) -> Self {
        Self {
            carrier: match self.carrier {
                Carrier::Line(p, d) => Carrier::Line(p + by, d),
                Carrier::Circle(c, r) => Carrier::Circle(c + by, r),
            },
            start: self.start + by,
            end: self.end + by,
            sweep: self.sweep,
        }
    }

    fn length(&self) -> f64 {
        match self.carrier {
            Carrier::Line(..) => self.start.dist(self.end),
            Carrier::Circle(_, r) => r * self.sweep.map_or(TAU, f64::abs),
        }
    }

    /// 始点から `p` まで、たどる向きに測った長さ。始点の手前なら負、終点の先なら [`Self::length`] より大きい。
    ///
    /// 円弧の外の円周は、近いほうの端の続きとみなす。
    fn along(&self, p: Point2) -> f64 {
        match (self.carrier, self.sweep) {
            (Carrier::Line(q, d), _) => (p - q).dot(d) - (self.start - q).dot(d),
            (Carrier::Circle(..), None) => 0.0,
            (Carrier::Circle(c, r), Some(sweep)) => {
                let turn = (p - c).angle() - (self.start - c).angle();
                let angle = wrap_2pi(turn * sweep.signum());
                let outside = TAU - sweep.abs();
                let before_start = angle > sweep.abs() + outside / 2.0;
                r * if before_start { angle - TAU } else { angle }
            }
        }
    }

    /// `p` で、始点から終点へたどる向き。
    fn heading(&self, p: Point2) -> Vec2 {
        match self.carrier {
            Carrier::Line(_, d) => d,
            Carrier::Circle(c, _) => (p - c).perp() * self.sweep.unwrap_or(1.0).signum(),
        }
    }

    /// `at` で切って `keep` の側を残したときの長さ。
    fn kept(&self, keep: Keep, at: Point2) -> f64 {
        match keep {
            _ if self.sweep.is_none() => self.length(),
            Keep::Start => self.along(at),
            Keep::End => self.length() - self.along(at),
        }
    }

    /// 長さ `length` ぶんのふくらみ。
    fn bulge(&self, length: f64) -> f64 {
        match self.carrier {
            Carrier::Line(..) => 0.0,
            Carrier::Circle(_, r) => (length / r / 4.0).tan() * self.sweep.unwrap_or(1.0).signum(),
        }
    }
}

/// 1 本の切り口。延長するときも同じ（元の端より先で切る）。
#[derive(Clone, Copy, Debug)]
struct Cut {
    keep: Keep,
    at: Point2,
}

/// 2 本の間に挟むもの。1 本目の切り口から 2 本目の切り口へ。
#[derive(Clone, Copy, Debug)]
enum Join {
    /// 何も挟まない（切り口が同じ点）。
    Sharp,
    /// 面取りの線。
    Straight,
    /// 角丸めの弧。
    Round {
        center: Point2,
        radius: f64,
        bulge: f64,
    },
}

impl Join {
    fn bulge(self) -> f64 {
        match self {
            Self::Round { bulge, .. } => bulge,
            Self::Sharp | Self::Straight => 0.0,
        }
    }
}

/// 角の形 1 つ。
#[derive(Clone, Copy, Debug)]
struct Corner {
    first: Cut,
    second: Cut,
    join: Join,
}

/// 候補の中からどれを選ぶか。
#[derive(Clone, Copy, Debug)]
enum Choice {
    /// 指した所。指した側が残るもののうち、切り口が指した所にいちばん近いもの。
    Picks(Point2, Point2),
    /// ポリラインの続いた 2 区間。前の区間は始点の側、後の区間は終点の側を残し、延長しない。
    Joint,
    /// ポリラインの離れた 2 区間。残す側は [`Self::Joint`] と同じで、延長してよい。
    Across,
    /// 開いたポリラインの両端の辺。[`Self::Across`] に加えて、平行なら半円でつなぐ。
    Close,
}

/// 2 本の角。成り立つものが無ければ `None`。
///
/// `allowed` … 残せる側を、さらに絞る条件。
fn solve(
    a: &Edge,
    b: &Edge,
    kind: CornerKind,
    choice: Choice,
    allowed: &dyn Fn(&Corner) -> bool,
) -> Option<Corner> {
    if !kind.is_valid() {
        return None;
    }
    // 1 本目の始点を原点にして解く。図面の原点から遠い小さな形でも桁が落ちない。
    let away = a.start.to_vec();
    let (a, b) = (a.moved(-away), b.moved(-away));
    let crossings = crossings(&a, &b);
    let mut found = candidates(&a, &b, kind, &crossings);
    // 平行な 2 本。ポリラインの途中の丸い所まで作り直さないように、端どうしをつなぐときだけ。
    let joins_ends = matches!(choice, Choice::Picks(..) | Choice::Close);
    if joins_ends && matches!(kind, CornerKind::Fillet { .. }) && crossings.is_empty() {
        found.extend(half_circles(&a, &b));
    }

    let cost = |c: &Corner| match choice {
        Choice::Picks(p, q) => c.first.at.dist(p - away) + c.second.at.dist(q - away),
        _ => c.first.at.dist(a.end) + c.second.at.dist(b.start),
    };
    let both_straight = a.is_straight() && b.is_straight();
    let fits = |c: &Corner| {
        let (first, second) = (
            a.kept(c.first.keep, c.first.at),
            b.kept(c.second.keep, c.second.at),
        );
        match choice {
            Choice::Picks(p, q) => {
                // 角でつなぐときは、その交点そのもの。ほかは、どの交点の角かまでは分からない。
                let own = [c.first.at];
                let corners: &[Point2] = match c.join {
                    Join::Sharp => &own,
                    _ => &crossings,
                };
                let sides = |x: &Point2| {
                    holds(&a, c.first.keep, *x, p - away) && holds(&b, c.second.keep, *x, q - away)
                };
                // 平行な 2 本の半円では、2 本目がほとんど消えるときだけ、指した側が残るかを見る。重なりが
                // ごく短いと、短い切れ端だけが残って、指した側が消える。
                let is_kept = || {
                    let is_much = !both_straight || second * 100.0 > b.length();
                    is_much || holds(&b, c.second.keep, c.second.at, q - away)
                };
                let is_picked = if corners.is_empty() {
                    is_kept()
                } else {
                    corners.iter().any(sides)
                };
                gt_len(first, 0.0) && gt_len(second, 0.0) && is_picked
            }
            _ => {
                let ordered = c.first.keep == Keep::Start && c.second.keep == Keep::End;
                let within = !gt_len(first, a.length()) && !gt_len(second, b.length());
                ordered
                    && !gt_len(0.0, first)
                    && !gt_len(0.0, second)
                    && (within || !matches!(choice, Choice::Joint))
            }
        }
    };
    // 切り口どうしが同じ点になる形は、挟むものの長さが無い。弧なら 1 周する円になってしまう。
    let has_length = |c: &Corner| match c.join {
        Join::Sharp => true,
        Join::Straight => !(c.first.at + away).eq_tol(c.second.at + away),
        // 弧の図形は、角度の差が無いと 1 周とみなされる。丸めの誤差の分、2 倍の余裕をみる。
        Join::Round { bulge, .. } => {
            !(c.first.at + away).eq_tol(c.second.at + away) && !eq_angle(bulge.atan() * 2.0, 0.0)
        }
    };
    let best = found
        .into_iter()
        .filter(|c| allowed(c) && has_length(c) && fits(c))
        .min_by(|x, y| cost(x).total_cmp(&cost(y)))?;
    let back = |cut: Cut| Cut {
        at: cut.at + away,
        ..cut
    };
    Some(Corner {
        first: back(best.first),
        second: back(best.second),
        join: match best.join {
            Join::Round {
                center,
                radius,
                bulge,
            } => Join::Round {
                center: center + away,
                radius,
                bulge,
            },
            other => other,
        },
    })
}

/// 2 本を延ばした線と円の交点。直線どうしで、遠すぎる所で交わるものは、平行とみなして空。
fn crossings(a: &Edge, b: &Edge) -> Vec<Point2> {
    let mut found = a.carrier.meet(&b.carrier);
    if let (Carrier::Line(_, d), Carrier::Line(_, e)) = (a.carrier, b.carrier) {
        let limit = FARTHEST_CORNER_RATIO * (a.length() + b.length());
        let beyond = |edge: &Edge, x: Point2| {
            let at = edge.along(x);
            (-at).max(at - edge.length())
        };
        let is_leaning = d.cross(e).abs() * LEANING_RUN > 1.0;
        found.retain(|x| is_leaning || (beyond(a, *x) <= limit && beyond(b, *x) <= limit));
    }
    found
}

/// 角 `corner` から見て、`pick` が残る側にあるか。ちょうど角を指していれば、どちらの側でもよい。
fn holds(edge: &Edge, keep: Keep, corner: Point2, pick: Point2) -> bool {
    if edge.sweep.is_none() {
        return true;
    }
    let (corner, pick) = (edge.along(corner), edge.along(pick));
    match keep {
        Keep::Start => !gt_len(pick, corner),
        Keep::End => !gt_len(corner, pick),
    }
}

/// 成り立つ角の形ぜんぶ。`crossings` … 2 本を延ばした線と円の交点。
fn candidates(a: &Edge, b: &Edge, kind: CornerKind, crossings: &[Point2]) -> Vec<Corner> {
    const KEEPS: [(Keep, Keep); 4] = [
        (Keep::Start, Keep::Start),
        (Keep::Start, Keep::End),
        (Keep::End, Keep::Start),
        (Keep::End, Keep::End),
    ];
    let quarters = |x: Point2, f: &dyn Fn(Vec2, Vec2) -> Option<(f64, f64, Join)>| {
        let made = KEEPS.iter().filter_map(|&(first, second)| {
            // 角から残る側への向き。
            let out = |e: &Edge, keep| match keep {
                Keep::Start => -e.heading(x),
                Keep::End => e.heading(x),
            };
            let (u, v) = (out(a, first), out(b, second));
            let (back1, back2, join) = f(u, v)?;
            let cut = |keep, at| Cut { keep, at };
            Some(Corner {
                first: cut(first, x + u * back1),
                second: cut(second, x + v * back2),
                join,
            })
        });
        made.collect::<Vec<_>>()
    };

    if kind.is_sharp() {
        return crossings
            .iter()
            .flat_map(|x| quarters(*x, &|_, _| Some((0.0, 0.0, Join::Sharp))))
            .collect();
    }
    let straight = a.is_straight() && b.is_straight();
    match (kind, crossings) {
        (CornerKind::Chamfer { d1, d2 }, [x]) if straight => {
            quarters(*x, &|_, _| Some((d1, d2, Join::Straight)))
        }
        (CornerKind::Chamfer { .. }, _) => Vec::new(),
        (CornerKind::Fillet { radius }, [x]) if straight => quarters(*x, &|u, v| {
            // 角の半分の正接。`acos` を通さないので、鋭い角でも平らな角でも桁が落ちない。
            // `1 + u·v` は、ほぼまっすぐな 2 本で桁が落ちるので、和の長さから求める。
            let half = u.cross(v).abs() / ((u + v).len_sq() / 2.0);
            let back = radius / half;
            let turn = (-u).cross(v).atan2((-u).dot(v));
            let center = *x + u * back + u.perp() * radius.copysign(u.cross(v));
            back.is_finite().then_some((
                back,
                back,
                Join::Round {
                    center,
                    radius,
                    bulge: (turn / 4.0).tan(),
                },
            ))
        }),
        (CornerKind::Fillet { .. }, _) if straight => Vec::new(),
        (CornerKind::Fillet { radius }, _) => tangent_arcs(a, b, radius),
    }
}

/// 平行な 2 本の線の並び方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beside {
    /// 平行な線ではない。
    Neither,
    /// 一直線に並んでいる。
    InLine,
    /// 離れていて、横から見て重なる所が無い。
    Apart,
    /// 離れていて、重なる所がある。
    Overlapping,
}

fn beside(a: &Edge, b: &Edge) -> Beside {
    if !a.is_straight() || !b.is_straight() || !crossings(a, b).is_empty() {
        return Beside::Neither;
    }
    // ほぼ一直線の 2 本は、向きの誤差だけで少し離れて見える。長さに比べて離れているときだけ。
    let gap = a.carrier.foot(b.start).map_or(0.0, |p| p.dist(b.start));
    if is_zero_len(gap / (a.length() + b.length())) {
        return Beside::InLine;
    }
    let (from, to) = (a.along(b.start), a.along(b.end));
    let shared = from.max(to).min(a.length()) - from.min(to).max(0.0);
    if shared > 0.0 && !is_zero_len(shared) {
        Beside::Overlapping
    } else {
        Beside::Apart
    }
}

/// 平行な 2 本の線の端をつなぐ半円。半径は間隔の半分（ADR-0081 決定 5）。
///
/// 1 本目は切らず、2 本目を 1 本目の端にそろえる。横に並んでいる 2 本（[`beside`]）でなければ空。
fn half_circles(a: &Edge, b: &Edge) -> Vec<Corner> {
    if beside(a, b) != Beside::Overlapping {
        return Vec::new();
    }
    let at_end = |keep| {
        let (at, out) = match keep {
            Keep::Start => (a.end, a.heading(a.end)),
            Keep::End => (a.start, -a.heading(a.start)),
        };
        let across = b.carrier.foot(at)?;
        let center = at.lerp(across, 0.5);
        let radius = at.dist(across) / 2.0;
        let half = Corner {
            first: Cut { keep, at },
            second: Cut {
                keep: if b.heading(across).dot(out) > 0.0 {
                    Keep::Start
                } else {
                    Keep::End
                },
                at: across,
            },
            join: Join::Round {
                center,
                radius,
                // ちょうど半周。外へふくらむ回り方。
                bulge: 1.0_f64.copysign((at - center).perp().dot(out)),
            },
        };
        Some(half)
    };
    [Keep::Start, Keep::End]
        .into_iter()
        .filter_map(at_end)
        .collect()
}

/// 2 本に触れる半径 `r` の弧ぜんぶ。どれも半周以下。
///
/// 中心は、どちらからも `r` だけ離れた点（多くて 8 つ）。
fn tangent_arcs(a: &Edge, b: &Edge, r: f64) -> Vec<Corner> {
    let mut found = Vec::new();
    let touching = a.carrier.kisses(&b.carrier);
    for pa in a.carrier.parallels(r) {
        for pb in b.carrier.parallels(r) {
            // もう触れている 2 本では、触れている点そのものも答えになる（長さの無い弧）。平方根を
            // 通るので、丸めの誤差が 1 億倍ほどに広がり、ごく短い弧に見える。弧の中心は 2 本に垂直な
            // 線の上にあるので、2 つの接点は同じ点か、直径の両端のどちらかになる。
            let double = touching && pa.kisses(&pb);
            for center in pa.meet(&pb) {
                let center = polished(center, &pa, &pb);
                let touch = |e: &Edge| e.carrier.touch(center, r);
                let (Some(t1), Some(t2)) = (touch(a), touch(b)) else {
                    continue;
                };
                let (u, v) = (t1 - center, t2 - center);
                let turn = u.cross(v).atan2(u.dot(v));
                if (double && t1.dist(t2) < r) || !turn.is_finite() {
                    continue;
                }
                // ちょうど半周なら、どちら回りでも同じ長さ。
                let half_turn = eq_len(t1.dist(t2), 2.0 * r);
                let turns = [Some(turn), half_turn.then_some(-turn)];
                found.extend(turns.into_iter().flatten().map(|turn| {
                    // 弧へ入る向きと、弧から出る向き。滑らかにつながる側を残す。
                    let into = u.perp() * turn.signum();
                    let out = v.perp() * turn.signum();
                    let first = if into.dot(a.heading(t1)) > 0.0 {
                        Keep::Start
                    } else {
                        Keep::End
                    };
                    let second = if out.dot(b.heading(t2)) > 0.0 {
                        Keep::End
                    } else {
                        Keep::Start
                    };
                    Corner {
                        first: Cut {
                            keep: first,
                            at: t1,
                        },
                        second: Cut {
                            keep: second,
                            at: t2,
                        },
                        join: Join::Round {
                            center,
                            radius: r,
                            bulge: (turn / 4.0).tan(),
                        },
                    }
                }));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
