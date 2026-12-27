//! 線分と円弧の区間の並び。どの種類の図形も、切る・伸ばすときはこの形で扱う。

use std::f64::consts::TAU;

use super::meet::{
    along, blades, halves_of_arc, halves_of_circle, is_on, polyline_of, tolerance_around, Blade,
    Carrier,
};
use super::Edge;
use crate::entity::Geometry;
use crate::geom::arc::{Arc, Circle};
use crate::geom::polyline::{PolyVertex, Polyline};
use crate::geom::segment::Segment;
use crate::geom::tolerance::{eq_angle, is_zero_len, len_tolerance, wrap_2pi, EPS_ANGLE};
use crate::geom::{Aabb, Line, Point2, Vec2};

/// 切った後に、元の種類の図形へ戻すための控え。
#[derive(Clone, Copy, Debug)]
enum Source {
    Line,
    Circle(Circle),
    Arc(Arc),
    Polyline,
}

/// 伸ばす端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    First,
    Last,
}

/// 線分と円弧の区間の並び。長さ 0 の区間は含まない。
#[derive(Debug)]
pub(super) struct Path {
    pieces: Vec<Segment>,
    /// 各区間の始まる所（始点からの長さ）と、最後に全長。
    starts: Vec<f64>,
    pub(super) closed: bool,
    /// 同じ所とみなす長さの差。
    pub(super) tol: f64,
    /// これ以下の長さの部分は作らない。円と円弧では、角度の差が無いとみなされて 1 周に読まれる長さより大きい。
    pub(super) least: f64,
    bounds: Aabb,
    source: Source,
}

impl Path {
    /// 長さの無い図形と、線でない図形には無い。
    pub(super) fn of(geom: &Geometry) -> Option<Self> {
        let (pieces, closed, source): (Vec<Segment>, _, _) = match geom {
            Geometry::Line(l) => (vec![Segment::Line(*l)], false, Source::Line),
            Geometry::Circle(c) => (
                halves_of_circle(c.center, c.radius).into(),
                true,
                Source::Circle(*c),
            ),
            Geometry::Arc(a) => (
                halves_of_arc(a).into(),
                eq_angle(a.sweep(), TAU),
                Source::Arc(*a),
            ),
            Geometry::Polyline(p) => (p.segments().collect(), p.closed, Source::Polyline),
            Geometry::Xline(_)
            | Geometry::Text(_)
            | Geometry::Dimension(_)
            | Geometry::Hatch(_)
            | Geometry::Instance(_) => return None,
        };
        let pieces: Vec<Segment> = pieces.into_iter().filter(|s| !s.is_degenerate()).collect();
        if pieces.is_empty() {
            return None;
        }
        let mut starts = vec![0.0];
        let mut total = 0.0;
        for s in &pieces {
            total += s.length();
            starts.push(total);
        }
        let bounds = pieces.iter().fold(Aabb::EMPTY, |b, s| b.union(s.bbox()));
        let tol = tolerance_around(&bounds).max(len_tolerance(total, total));
        // 始点をもう一度指して閉じた部屋や DXF の輪は、開いたポリラインでも切れ目が無い。端として扱うと、
        // 両端の出会いで切れて、クリックした 1 回で全部消える。
        let gap = pieces[0].start().dist(pieces[pieces.len() - 1].end());
        let closed = closed || (matches!(source, Source::Polyline) && gap <= tol);
        let least = match source {
            Source::Circle(Circle { radius, .. }) | Source::Arc(Arc { radius, .. }) => {
                tol.max(2.0 * EPS_ANGLE * radius)
            }
            Source::Line | Source::Polyline => tol,
        };
        Some(Self {
            tol,
            least,
            pieces,
            starts,
            closed,
            bounds,
            source,
        })
    }

    pub(super) fn length(&self) -> f64 {
        self.starts[self.pieces.len()]
    }

    /// `p` にいちばん近い所。始点からの長さ。
    pub(super) fn locate(&self, p: Point2) -> f64 {
        let nearest = (0..self.pieces.len())
            .map(|i| (i, self.pieces[i].dist_to(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        nearest.map_or(0.0, |(i, _)| self.place(i, p))
    }

    /// `i` 番目の区間の上の点 `p` の、始点からの長さ。
    fn place(&self, i: usize, p: Point2) -> f64 {
        let s = &self.pieces[i];
        self.starts[i] + along(s, p).clamp(0.0, s.length())
    }

    /// `edges` か自分と交わる所。始点からの長さの順。閉じた形の継ぎ目は 0 にそろえる。
    pub(super) fn cuts<'a>(&self, edges: impl IntoIterator<Item = Edge<'a>>) -> Vec<f64> {
        let mut cuts = Vec::new();
        // 左端の順に並べた自分の区間と、そこまでの右端の最大。範囲の重なる区間だけを二分探索で取り出す。
        // 相手どうしは比べない（図面の図形の数の 2 乗になる）。
        let mut own: Vec<(Aabb, usize)> = self
            .pieces
            .iter()
            .enumerate()
            .map(|(i, s)| (s.bbox().expanded(self.tol), i))
            .collect();
        own.sort_by(|a, b| a.0.min.x.total_cmp(&b.0.min.x));
        let mut reach = f64::NEG_INFINITY;
        let reaches: Vec<f64> = own
            .iter()
            .map(|(b, _)| {
                reach = reach.max(b.max.x);
                reach
            })
            .collect();

        for edge in edges {
            if !edge.bounds.intersects(&self.bounds) {
                continue;
            }
            blades(edge.geom, |blade| match blade {
                Blade::Xline(_) => {
                    for i in 0..self.pieces.len() {
                        self.cut_by(i, &blade, &mut cuts);
                    }
                }
                Blade::Segment(s) => {
                    let bounds = s.bbox().expanded(self.tol);
                    let from = reaches.partition_point(|x| *x < bounds.min.x);
                    let near = own[from..].iter();
                    for (b, i) in near.take_while(|(b, _)| b.min.x <= bounds.max.x) {
                        if b.intersects(&bounds) {
                            self.cut_by(*i, &blade, &mut cuts);
                        }
                    }
                }
            });
        }
        for (k, (a, i)) in own.iter().enumerate() {
            let near = own[k + 1..].iter();
            for (b, j) in near.take_while(|(b, _)| b.min.x <= a.max.x) {
                if a.intersects(b) {
                    self.cut_itself(*i, *j, &mut cuts);
                }
            }
        }

        // 角をかすめる線は、角の手前と先の 2 か所で切る。どちらも角と同じ所なら、角で 1 回切ったことにする。
        for cut in &mut cuts {
            *cut = self.snapped(*cut);
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() <= self.least);
        if matches!(self.source, Source::Polyline) {
            self.join_grazes(&mut cuts);
        }
        cuts
    }

    /// 角のすぐそばに切り口が 2 つ以上あり、どれも角までが、全長に比べて無いも同然なら、角で 1 回切ったことにする。
    ///
    /// 分けたままだと、両側を消したときに、見えも選べもしない切れ端だけが残る。片方の辺に対して急な線では、
    /// 1 つが角とちょうど同じ所になる。
    fn join_grazes(&self, cuts: &mut Vec<f64>) {
        let total = self.length();
        for corner in &self.starts[1..self.pieces.len()] {
            if cuts.len() < 2 {
                return;
            }
            let is_near = |c: &f64| is_zero_len((c - corner) / total);
            let from = cuts.partition_point(|c| c < corner && !is_near(c));
            let to = cuts.partition_point(|c| c < corner || is_near(c));
            if to - from > 1 {
                cuts.splice(from..to, [*corner]);
            }
        }
        if self.closed {
            // 閉じた形の継ぎ目では、手前の切り口が並びの終わりに、先の切り口が始めにある。
            let after = cuts.partition_point(|c| is_zero_len(c / total));
            let before = cuts.partition_point(|c| !is_zero_len((total - c) / total));
            if after + (cuts.len() - before) > 1 {
                cuts.truncate(before);
                cuts.splice(..after, [0.0]);
            }
        }
    }

    /// 区間の境目と同じ所とみなせる長さなら、その境目の長さ。閉じた形の終わりは 0。
    pub(super) fn snapped(&self, at: f64) -> f64 {
        if at <= self.least || (self.closed && at >= self.length() - self.least) {
            return 0.0;
        }
        let next = self.starts.partition_point(|s| *s < at);
        let near = [next.checked_sub(1), Some(next)].into_iter().flatten();
        let nearest = near
            .filter_map(|i| self.starts.get(i))
            .min_by(|a, b| (*a - at).abs().total_cmp(&(*b - at).abs()));
        match nearest {
            Some(s) if (s - at).abs() > self.tol => at,
            Some(s) => *s,
            None => at,
        }
    }

    /// `i` 番目の区間が `blade` と交わる所を足す。
    fn cut_by(&self, i: usize, blade: &Blade, cuts: &mut Vec<f64>) {
        let s = &self.pieces[i];
        let Some(hits) = Carrier::of(s).and_then(|c| c.hits(blade, self.tol)) else {
            return;
        };
        let before = cuts.len();
        let on = hits
            .into_iter()
            .flatten()
            .filter(|p| is_on(s, *p, self.tol));
        cuts.extend(on.map(|p| self.place(i, p)));
        if cuts.len() == before {
            // 浅い角度で頂点に触れていると、どちらの区間の範囲からも外れることがある。
            let ends = [(s.start(), self.starts[i]), (s.end(), self.starts[i + 1])];
            let touching = ends
                .into_iter()
                .filter(|(p, _)| blade.dist_to(*p) <= self.tol);
            cuts.extend(touching.map(|(_, at)| at));
        }
    }

    /// 自分の `i` 番目と `j` 番目の区間が交わる所を足す。つなぎ目は交わりに数えない。
    fn cut_itself(&self, i: usize, j: usize, cuts: &mut Vec<f64>) {
        let (i, j) = (i.min(j), i.max(j));
        let (a, b) = (&self.pieces[i], &self.pieces[j]);
        let mut joints = Vec::new();
        if j == i + 1 {
            joints.push(b.start());
        }
        if self.closed && i == 0 && j == self.pieces.len() - 1 {
            joints.push(a.start());
        }
        let (Some(on_a), Some(on_b)) = (Carrier::of(a), Carrier::of(b)) else {
            return;
        };
        let hits = if joints.is_empty() {
            match on_a.hits(&Blade::Segment(*b), self.tol) {
                Some(hits) => hits,
                None => return,
            }
        } else {
            on_a.meet(&on_b)
        };
        for p in hits.into_iter().flatten() {
            if !is_on(a, p, self.tol) || !is_on(b, p, self.tol) {
                continue;
            }
            // 隣の区間とは、つなぎ目で必ず交わる。接している（角丸の）つなぎ目では計算の誤差が大きいので、
            // 点の近さでなく、つなぎ目からそこまで 2 つが重なって走っているかで見分ける。同じ円の続きも同じ。
            let overlaps = |joint: &Point2| {
                let middle = 0.5 * (along(a, p) + along(a, *joint)) / a.length();
                on_b.offset(a.point_at(middle)).abs() <= self.tol
            };
            if !joints.iter().any(overlaps) {
                cuts.extend([self.place(i, p), self.place(j, p)]);
            }
        }
    }

    /// 線分 `stroke` が横切る点。
    pub(super) fn crossed_by(&self, stroke: &Segment) -> Vec<Point2> {
        let bounds = stroke.bbox();
        let near = self.pieces.iter().filter(|s| s.bbox().intersects(&bounds));
        near.flat_map(|s| {
            let hits = Carrier::of(s).and_then(|c| c.hits(&Blade::Segment(*stroke), self.tol));
            let hits = hits.unwrap_or_default().into_iter().flatten();
            hits.filter(|p| is_on(s, *p, self.tol))
        })
        .collect()
    }

    /// 始点からの長さ `from`〜`to` の部分を、元の種類の図形（円は円弧）にする。
    ///
    /// 閉じた形では、`to` が全長を超えてよい（継ぎ目をまたぐ）。
    pub(super) fn section(&self, from: f64, to: f64) -> Geometry {
        let around = |center: Point2, radius: f64, start: f64| {
            let angle = |s: f64| wrap_2pi(start + s / radius);
            Geometry::Arc(Arc::new(center, radius, angle(from), angle(to)))
        };
        match self.source {
            Source::Circle(c) => around(c.center, c.radius, 0.0),
            Source::Arc(a) if self.closed => around(a.center, a.radius, a.start_angle),
            Source::Arc(a) => {
                let mut part = a;
                if from > 0.0 {
                    part.start_angle = a.start_angle + from / a.radius;
                }
                if to < self.length() {
                    part.end_angle = a.start_angle + to / a.radius;
                }
                Geometry::Arc(part)
            }
            Source::Line | Source::Polyline => {
                let parts = self.segments_between(from, to);
                match (self.source, &parts[..]) {
                    (Source::Line, [Segment::Line(l)]) => Geometry::Line(*l),
                    _ => Geometry::Polyline(open_polyline(&parts)),
                }
            }
        }
    }

    fn segments_between(&self, from: f64, to: f64) -> Vec<Segment> {
        let count = self.pieces.len();
        let laps = if self.closed { 2 } else { 1 };
        let mut parts = Vec::new();
        let mut before = 0.0;
        for _ in 0..laps {
            for (i, s) in self.pieces.iter().enumerate() {
                let (start, end) = (before + self.starts[i], before + self.starts[i + 1]);
                let (lo, hi) = (from.max(start), to.min(end));
                // 切る所は頂点にそろえてある（[`Self::snapped`]）ので、残る端数は区間 1 つより短い区間だけ。
                // 許容誤差より短い区間も、まるごと入るなら落とさない。
                let is_whole = (lo, hi) == (start, end);
                if hi - lo <= self.tol && !is_whole {
                    continue;
                }
                let length = s.length();
                // 頂点のすぐそばで切れたら、頂点そのものにする（元の座標を 1 ビットも動かさない）。
                let t0 = if lo - start <= self.tol {
                    0.0
                } else {
                    (lo - start) / length
                };
                let t1 = if end - hi <= self.tol {
                    1.0
                } else {
                    (hi - start) / length
                };
                parts.push(part_of(s, t0, t1));
            }
            before += self.starts[count];
        }
        parts
    }

    /// `end` の側を、次に交わる所まで伸ばした図形と、増えた部分。届く相手が無ければ `None`。
    pub(super) fn extended<'a>(
        &self,
        end: End,
        edges: impl IntoIterator<Item = Edge<'a>>,
    ) -> Option<(Geometry, Geometry)> {
        let (own, tip) = self.tip(end);
        let carrier = Carrier::of(&tip)?;
        let limit = self.room_ahead(&tip);
        let circle = match &tip {
            Segment::Line(_) => None,
            Segment::Arc(a) => {
                let radius = a.radius();
                let reach = radius + len_tolerance(radius, radius);
                let half = Vec2::new(reach, reach);
                Some(Aabb::new(a.center() - half, a.center() + half))
            }
        };

        let mut best: Option<(f64, Point2)> = None;
        let mut consider = |blade: &Blade, tol: f64| {
            let hits = carrier.hits(blade, tol).unwrap_or_default();
            for p in hits.into_iter().flatten() {
                let ahead = ahead_of(&tip, p);
                let least = tol.max(self.least);
                let is_reachable = ahead > least && ahead < limit - least;
                if is_reachable && best.is_none_or(|(d, _)| ahead < d) {
                    best = Some((ahead, p));
                }
            }
        };
        for (_, s) in self.pieces.iter().enumerate().filter(|(i, _)| *i != own) {
            if !matches!(self.source, Source::Arc(_)) {
                consider(&Blade::Segment(*s), self.tol);
            }
        }
        for edge in edges {
            if carrier.may_reach(&edge.bounds, circle, self.tol) {
                blades(edge.geom, |blade| {
                    let tol = match &blade {
                        Blade::Segment(s) => tolerance_around(&s.bbox()).max(self.tol),
                        Blade::Xline(_) => self.tol,
                    };
                    consider(&blade, tol);
                });
            }
        }
        let (ahead, to) = best?;
        self.grown_to(end, to, ahead)
    }

    /// `end` の側の区間の番号と、伸びる向きを区間の終わりの側にそろえたその区間。
    pub(super) fn tip(&self, end: End) -> (usize, Segment) {
        match end {
            End::First => (0, reversed(&self.pieces[0])),
            End::Last => {
                let last = self.pieces.len() - 1;
                (last, self.pieces[last])
            }
        }
    }

    /// 端の区間 `tip` を、もう片方の端に重なるまでに伸ばせる長さ。直線なら限りが無い。
    pub(super) fn room_ahead(&self, tip: &Segment) -> f64 {
        match tip {
            Segment::Line(_) => f64::INFINITY,
            Segment::Arc(a) => {
                let drawn = match self.source {
                    Source::Arc(_) => self.length(),
                    _ => a.length(),
                };
                TAU * a.radius() - drawn
            }
        }
    }

    /// 端の区間のほかの区間で、`p` にいちばん近い所。始点からの長さと、`p` からの距離。
    pub(super) fn locate_beside(&self, own: usize, p: Point2) -> Option<(f64, f64)> {
        (0..self.pieces.len())
            .filter(|i| *i != own && !matches!(self.source, Source::Arc(_)))
            .map(|i| (i, self.pieces[i].dist_to(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, dist)| (self.place(i, p), dist))
    }

    /// `end` の側を、載っている線の上の `to` まで `ahead` だけ伸ばした図形と、増えた部分。
    pub(super) fn grown_to(
        &self,
        end: End,
        to: Point2,
        ahead: f64,
    ) -> Option<(Geometry, Geometry)> {
        let (own, tip) = self.tip(end);
        Some(match self.source {
            Source::Circle(_) => return None,
            Source::Line => {
                let line = |a, b| Geometry::Line(Line::new(a, b));
                match end {
                    End::First => (line(to, self.pieces[0].end()), line(tip.end(), to)),
                    End::Last => (line(tip.start(), to), line(tip.end(), to)),
                }
            }
            Source::Arc(a) => {
                let turn = ahead / a.radius;
                let arc = |from, to| Geometry::Arc(Arc::new(a.center, a.radius, from, to));
                match end {
                    End::First => {
                        let from = a.start_angle - turn;
                        (arc(from, a.end_angle), arc(from, a.start_angle))
                    }
                    End::Last => {
                        let to = a.end_angle + turn;
                        (arc(a.start_angle, to), arc(a.end_angle, to))
                    }
                }
            }
            Source::Polyline => {
                let (grown, added) = grown(&tip, to, ahead);
                let mut pieces = self.pieces.clone();
                pieces[own] = match end {
                    End::First => reversed(&grown),
                    End::Last => grown,
                };
                (
                    Geometry::Polyline(open_polyline(&pieces)),
                    polyline_of(&added),
                )
            }
        })
    }
}

/// 区間の終わりから先へ、載っている線の上を `p` まで進む長さ。後ろにあるなら、直線では負、円では回り込む長さ。
pub(super) fn ahead_of(s: &Segment, p: Point2) -> f64 {
    match s {
        Segment::Line(l) => l.dir().map_or(0.0, |dir| (p - l.b).dot(dir)),
        Segment::Arc(a) => {
            let ahead = (a.closest_param(p) - 1.0) * a.length();
            if ahead < 0.0 {
                ahead + TAU * a.radius()
            } else {
                ahead
            }
        }
    }
}

/// 区間を `to` まで `ahead` だけ伸ばした形と、増えた部分。
fn grown(s: &Segment, to: Point2, ahead: f64) -> (Segment, Segment) {
    match s {
        Segment::Line(l) => (Segment::new(l.a, to, 0.0), Segment::new(l.b, to, 0.0)),
        Segment::Arc(a) => {
            let turn = (ahead / a.radius()).copysign(a.bulge());
            (
                Segment::new(a.start(), to, ((a.sweep() + turn) / 4.0).tan()),
                Segment::new(a.end(), to, (turn / 4.0).tan()),
            )
        }
    }
}

pub(in crate::geom) fn reversed(s: &Segment) -> Segment {
    Segment::new(s.end(), s.start(), -bulge_of(s))
}

fn bulge_of(s: &Segment) -> f64 {
    match s {
        Segment::Line(_) => 0.0,
        Segment::Arc(a) => a.bulge(),
    }
}

/// `point` から先が、`s` と同じふくらみの頂点。
pub(super) fn vertex(point: Point2, s: &Segment) -> PolyVertex {
    PolyVertex::new(point, bulge_of(s))
}

/// 区間の `t0`〜`t1`（どちらも 0〜1）の部分。
fn part_of(s: &Segment, t0: f64, t1: f64) -> Segment {
    if (t0, t1) == (0.0, 1.0) {
        return *s;
    }
    let bulge = (bulge_of(s).atan() * (t1 - t0)).tan();
    Segment::new(s.point_at(t0), s.point_at(t1), bulge)
}

/// 続いた区間を、開いたポリラインにする。
pub(in crate::geom) fn open_polyline(parts: &[Segment]) -> Polyline {
    let last = parts.last().map(|s| PolyVertex::from(s.end()));
    let vertices = parts.iter().map(|s| vertex(s.start(), s)).chain(last);
    Polyline::with_bulges(vertices.collect(), false)
}
