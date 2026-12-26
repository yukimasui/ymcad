//! 囲まれた所を左に見て、線の上を歩く。交点は、通る線の分だけ求める。

use std::collections::HashMap;

use super::ring::Ring;
use super::{join_width, RegionIndex, RegionShape};
use crate::geom::point::{Point2, Vec2};
use crate::geom::tolerance::{wrap_2pi, EPS_LEN};
use crate::geom::trim::meet::{along, is_on, Blade, Carrier};
use crate::geom::{Aabb, PolyVertex, Polyline, Segment};
use std::f64::consts::{PI, TAU};

/// 2 本の線の向きが近く、曲がり具合まで見ないと順番が決まらない角度 [rad]。
const CLOSE: f64 = 0.01;

/// 円弧の断片を 1 つに戻すときの、中心角の上限。ふくらみが大きくなりすぎない所で止める。
const MAX_SWEEP: f64 = 1.5 * PI;

/// 見つかった所。
pub(super) struct Found {
    pub(super) shape: RegionShape,
    /// 外側の輪が通ったつなぎのうち、いちばん長いもの（[`RegionIndex`] の `links` の番号）。
    pub(super) widest_link: Option<usize>,
}

pub(super) enum Outcome {
    Found(Found),
    /// 囲まれていない。
    Open,
    /// 光線の向きが悪くて決められない。
    Unclear,
}

/// 線の上の節（交点か端）。
#[derive(Clone, Copy, Debug)]
struct Cut {
    /// 線の始点からの長さ。
    at: f64,
    node: usize,
    /// ここから戻る向き・進む向きの辺を通った散歩の番号。0 なら通っていない。
    seen: [usize; 2],
}

/// 節から次の節までの、向きのある辺。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Step {
    curve: usize,
    /// 出る節（線の何番目の節か）。
    from: usize,
    forward: bool,
}

enum Walk {
    Closed(Vec<Step>),
    /// 無限の線の先まで続いている。
    Unbounded,
    /// 元の所へ戻らなかった。
    Broken,
}

/// 1 回の散歩でできた輪。
struct Rings {
    outer: Option<(Ring, Option<usize>)>,
    holes: Vec<Ring>,
}

/// 線ごとの、重なりを数える前の節と、重なっていそうな相手。
struct Raw {
    cuts: Vec<(f64, usize)>,
    overlaps: Vec<usize>,
}

pub(super) struct Finder<'a> {
    index: &'a RegionIndex,
    at: Point2,
    links: usize,
    join: f64,
    /// 線の番号 → `raws` / `cuts` の何番目か + 1。0 はまだ。
    raw_slots: Vec<usize>,
    cut_slots: Vec<usize>,
    raws: Vec<Raw>,
    cuts: Vec<Vec<Cut>>,
    nodes: Nodes,
    walks: usize,
}

/// 節の位置。近い点は 1 つの節にまとめる。
struct Nodes {
    join: f64,
    places: Vec<Point2>,
    /// どれかの線を歩いたときに通ったか。
    seen: Vec<bool>,
    cells: HashMap<(u64, u64), Vec<usize>>,
}

impl Nodes {
    fn cell(&self, x: f64, y: f64) -> (u64, u64) {
        let size = 4.0 * self.join;
        // `-0.0` を `0.0` にそろえる。
        let key = |v: f64| ((v / size).floor() + 0.0).to_bits();
        (key(x), key(y))
    }

    /// `p` にある節。無ければ作る。
    fn at(&mut self, p: Point2) -> usize {
        let mut best: Option<(f64, usize)> = None;
        let home = self.cell(p.x, p.y);
        let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
            .map(|(x, y)| self.cell(p.x + x * self.join, p.y + y * self.join));
        for (k, cell) in corners.iter().enumerate() {
            if corners[..k].contains(cell) {
                continue;
            }
            for i in self.cells.get(cell).into_iter().flatten() {
                let d = self.places[*i].dist(p);
                if d <= self.join && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, *i));
                }
            }
        }
        best.map_or_else(
            || {
                self.places.push(p);
                self.seen.push(false);
                let i = self.places.len() - 1;
                self.cells.entry(home).or_default().push(i);
                i
            },
            |(_, i)| i,
        )
    }
}

impl<'a> Finder<'a> {
    pub(super) fn new(index: &'a RegionIndex, at: Point2, links: usize) -> Self {
        let join = join_width(at);
        Self {
            index,
            at,
            links,
            join,
            raw_slots: vec![0; index.curves.len()],
            cut_slots: vec![0; index.curves.len()],
            raws: Vec::new(),
            cuts: Vec::new(),
            nodes: Nodes {
                join,
                places: Vec::new(),
                seen: Vec::new(),
                cells: HashMap::new(),
            },
            walks: 0,
        }
    }

    pub(super) fn run(mut self, ray: Vec2, with_islands: bool) -> Outcome {
        let Some(ray) = ray.normalized() else {
            return Outcome::Unclear;
        };
        let mut holes: Vec<Ring> = Vec::new();
        let mut before = 0.0;
        for (t, curve) in self.hits(ray) {
            let middle = self.at + ray * (0.5 * (before + t));
            // 島の中を通っている間の線は、別の所のもの。
            let is_hidden = t - before <= self.join || holes.iter().any(|h| h.contains(middle));
            before = t;
            if is_hidden {
                continue;
            }
            let Some(start) = self.step_facing(curve, self.at + ray * t, -ray) else {
                return Outcome::Unclear;
            };
            if self.is_seen(start) {
                continue;
            }
            let rings = match self.walk(start) {
                Walk::Closed(steps) => self.rings(&steps),
                Walk::Unbounded => return Outcome::Open,
                Walk::Broken => return Outcome::Unclear,
            };
            holes.extend(rings.holes);
            if let Some((outer, widest_link)) = rings.outer {
                if !outer.contains(self.at) || holes.iter().any(|h| h.contains(self.at)) {
                    return Outcome::Unclear;
                }
                if with_islands {
                    // 光線が当たった島も、この輪の中にある。
                    self.find_islands(&outer, &mut holes);
                }
                let shape = RegionShape {
                    outer: outer.shape,
                    holes: holes.into_iter().map(|h| h.shape).collect(),
                };
                return Outcome::Found(Found { shape, widest_link });
            }
        }
        Outcome::Open
    }

    /// 光線が当たる所。近い順の、点からの長さと線の番号。
    fn hits(&self, ray: Vec2) -> Vec<(f64, usize)> {
        let index = self.index;
        let along_ray = Carrier::Line {
            through: self.at,
            dir: ray,
        };
        let mut hits = Vec::new();
        let mut meet = |i: usize| {
            let found = along_ray.hits(&index.curves[i].blade, EPS_LEN);
            let found = found.into_iter().flatten().flatten();
            hits.extend(
                found
                    .map(|p| ((p - self.at).dot(ray), i))
                    .filter(|(t, _)| *t > 0.0),
            );
        };
        // 範囲の 4 隅が光線の両側に分かれ、しかも前にあるか。
        let is_ahead = |b: &Aabb| {
            let half = b.size() * 0.5;
            let to = b.center() - self.at;
            ray.cross(to).abs() <= ray.x.abs() * half.y + ray.y.abs() * half.x + self.join
                && ray.dot(to) + ray.x.abs() * half.x + ray.y.abs() * half.y >= 0.0
        };
        index.xlines.iter().for_each(|i| meet(*i));
        index.tree.visit(is_ahead, &mut meet);
        if self.links > 0 {
            let limit = index.drawn + self.links;
            index.link_tree.visit(is_ahead, |i| {
                if i < limit {
                    meet(i);
                }
            });
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        hits
    }

    /// 線 `curve` の上の点 `p` にある辺を、`side` の側を左に見る向きで返す。
    fn step_facing(&mut self, curve: usize, p: Point2, side: Vec2) -> Option<Step> {
        let slot = self.cuts_of(curve);
        let at = match &self.index.curves[curve].blade {
            Blade::Segment(s) => along(s, p),
            Blade::Xline(x) => x.param_at(p),
        };
        let near = 4.0 * self.join;
        let cuts = &self.cuts[slot];
        if let Some(cut) = cuts.iter().find(|c| (c.at - at).abs() <= near) {
            let node = cut.node;
            return self.first_clockwise(node, side, None);
        }
        let turn = self.direction(curve, at).cross(side);
        if turn.abs() <= CLOSE {
            return None;
        }
        let forward = turn > 0.0;
        // 無限の線の端の先では、出る節が無い。ある側の節から逆向きに見て、同じ散歩に乗る。
        let after = cuts.partition_point(|c| c.at < at);
        let from = if forward {
            after.checked_sub(1)
        } else {
            Some(after)
        };
        let from = from.filter(|k| *k < cuts.len())?;
        Some(Step {
            curve,
            from,
            forward,
        })
    }

    /// 線 `curve` の、始点から `at` の所で進む向き（単位ベクトル）。
    fn direction(&self, curve: usize, at: f64) -> Vec2 {
        let c = &self.index.curves[curve];
        match &c.blade {
            Blade::Segment(Segment::Arc(a)) => {
                a.start_direction().rotated(a.sweep() * at / c.length)
            }
            Blade::Segment(Segment::Line(l)) => l.vector() / c.length,
            Blade::Xline(x) => x.direction,
        }
    }

    fn point(&self, curve: usize, at: f64) -> Point2 {
        let c = &self.index.curves[curve];
        match &c.blade {
            Blade::Segment(s) => s.point_at(at / c.length),
            Blade::Xline(x) => x.point_at(at),
        }
    }

    // --- 節 ---------------------------------------------------------------

    fn raw_of(&mut self, i: usize) -> usize {
        if let Some(slot) = self.raw_slots[i].checked_sub(1) {
            return slot;
        }
        let index = self.index;
        let curve = &index.curves[i];
        let mut near = Vec::new();
        index.near(curve.bounds.expanded(self.join), self.links, |j| {
            if j != i {
                near.push(j);
            }
        });
        // 端の点を先に節にする。すぐそばの交点は端にまとまる。
        let ends = curve.ends().map(|ends| ends.map(|p| self.nodes.at(p)));
        let place = |nodes: &Nodes, node: usize| match (&curve.blade, ends) {
            (_, Some([a, _])) if a == node => 0.0,
            (_, Some([_, b])) if b == node => curve.length,
            (Blade::Segment(s), _) => along(s, nodes.places[node]).clamp(0.0, curve.length),
            (Blade::Xline(x), _) => x.param_at(nodes.places[node]),
        };
        let mut raw = Raw {
            cuts: Vec::new(),
            overlaps: Vec::new(),
        };
        let own = ends.into_iter().flatten();
        raw.cuts.extend(own.map(|n| (place(&self.nodes, n), n)));
        for j in near {
            // 2 本の交点は、どちらの線から求めても同じ点になるように、いつも同じ順で求める。
            let (points, overlap) = self.meet(i.min(j), i.max(j));
            for p in points.into_iter().flatten() {
                let node = self.nodes.at(p);
                raw.cuts.push((place(&self.nodes, node), node));
            }
            if overlap {
                raw.overlaps.push(j);
            }
        }
        self.raws.push(raw);
        self.raw_slots[i] = self.raws.len();
        self.raws.len() - 1
    }

    /// 2 本の線が出会う点（端が触れる所と交点）と、重なって走っているかもしれないか。
    fn meet(&self, i: usize, j: usize) -> ([Option<Point2>; 6], bool) {
        let (a, b) = (&self.index.curves[i], &self.index.curves[j]);
        let mut points = [None; 6];
        let touching = |c: &super::Curve, other: &super::Curve| {
            c.ends().map_or([None; 2], |ends| {
                ends.map(|p| (other.blade.dist_to(p) <= self.join).then_some(p))
            })
        };
        points[..2].copy_from_slice(&touching(a, b));
        points[2..4].copy_from_slice(&touching(b, a));
        let touches = points.iter().flatten().count();
        let Some(hits) = a.carrier.hits(&b.blade, self.join) else {
            return (points, true);
        };
        let is_within = |c: &super::Curve, p: Point2| match &c.blade {
            Blade::Segment(s) => is_on(s, p, self.join),
            Blade::Xline(_) => true,
        };
        for (k, hit) in hits.into_iter().enumerate() {
            points[4 + k] = hit.filter(|p| is_within(a, *p) && is_within(b, *p));
        }
        (points, touches >= 2)
    }

    /// 線 `i` の節の並び（`cuts` の番号）。始点からの長さの順。
    fn cuts_of(&mut self, i: usize) -> usize {
        if let Some(slot) = self.cut_slots[i].checked_sub(1) {
            return slot;
        }
        let own = self.raw_of(i);
        let mut cuts = self.raws[own].cuts.clone();
        // 重なっている相手だけが持つ節も入れる。同じ所を走る 2 本の節の並びがそろわないと、
        // 重なった辺が同じ辺だと分からない。
        for k in 0..self.raws[own].overlaps.len() {
            let j = self.raws[own].overlaps[k];
            let other = self.raw_of(j);
            let blade = &self.index.curves[i].blade;
            for (_, node) in &self.raws[other].cuts {
                let p = self.nodes.places[*node];
                if blade.dist_to(p) <= self.join && !cuts.iter().any(|(_, n)| n == node) {
                    let at = match blade {
                        Blade::Segment(s) => along(s, p).clamp(0.0, self.index.curves[i].length),
                        Blade::Xline(x) => x.param_at(p),
                    };
                    cuts.push((at, *node));
                }
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sorted: Vec<Cut> = Vec::with_capacity(cuts.len());
        let near = 4.0 * self.join;
        for (at, node) in cuts {
            let mut close = sorted.iter().rev().take_while(|c| at - c.at <= near);
            if !close.any(|c| c.node == node) {
                sorted.push(Cut {
                    at,
                    node,
                    seen: [0; 2],
                });
            }
        }
        self.cuts.push(sorted);
        self.cut_slots[i] = self.cuts.len();
        self.cuts.len() - 1
    }

    // --- 辺 ---------------------------------------------------------------

    fn slot(&self, step: Step) -> usize {
        // 辺は、節を求めた線からしか作らない。
        self.cut_slots[step.curve] - 1
    }

    /// 着く節。無限の線の先なら `None`。
    fn target(&self, step: Step) -> Option<usize> {
        self.arrival(step)
            .map(|k| self.cuts[self.slot(step)][k].node)
    }

    /// 着く節が、線の何番目の節か。
    fn arrival(&self, step: Step) -> Option<usize> {
        if step.forward {
            Some(step.from + 1).filter(|k| *k < self.cuts[self.slot(step)].len())
        } else {
            step.from.checked_sub(1)
        }
    }

    /// 出る所と着く所の、線の始点からの長さ。
    fn span(&self, step: Step) -> (f64, f64) {
        let cuts = &self.cuts[self.slot(step)];
        let from = cuts[step.from].at;
        let to = self.arrival(step).map_or_else(
            || {
                if step.forward {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            },
            |k| cuts[k].at,
        );
        (from, to)
    }

    /// 同じ辺を逆に進むもの。無限の線の先には無い。
    fn back(&self, step: Step) -> Option<Step> {
        self.arrival(step).map(|from| Step {
            curve: step.curve,
            from,
            forward: !step.forward,
        })
    }

    /// 辺を通った散歩の番号。
    fn seen(&self, step: Step) -> usize {
        self.cuts[self.slot(step)][step.from].seen[usize::from(step.forward)]
    }

    fn is_seen(&self, step: Step) -> bool {
        self.seen(step) != 0
    }

    /// 節から出る辺を `out` に集める。
    fn leaving(&mut self, node: usize) -> Vec<Step> {
        let p = self.nodes.places[node];
        let near = 4.0 * self.join;
        let mut curves = Vec::new();
        let around = Aabb::new(p, p).expanded(2.0 * self.join);
        self.index.near(around, self.links, |i| curves.push(i));
        let mut found = Vec::new();
        for curve in curves {
            let slot = self.cuts_of(curve);
            let c = &self.index.curves[curve];
            let at = match &c.blade {
                Blade::Segment(s) => along(s, p).clamp(0.0, c.length),
                Blade::Xline(x) => x.param_at(p),
            };
            let cuts = &self.cuts[slot];
            let first = cuts.partition_point(|c| c.at < at - near);
            let close = cuts[first..].iter().take_while(|c| c.at <= at + near);
            let Some(k) = close.clone().position(|c| c.node == node) else {
                continue;
            };
            let from = first + k;
            let is_endless = c.ends().is_none();
            if is_endless || from + 1 < cuts.len() {
                found.push(Step {
                    curve,
                    from,
                    forward: true,
                });
            }
            if is_endless || from > 0 {
                found.push(Step {
                    curve,
                    from,
                    forward: false,
                });
            }
        }
        found
    }

    /// 出る所での向き。
    fn heading(&self, step: Step) -> Vec2 {
        let d = self.direction(step.curve, self.span(step).0);
        if step.forward {
            d
        } else {
            -d
        }
    }

    /// 出る所から長さ `reach` だけ進んだ所への変位。
    fn chord(&self, step: Step, reach: f64) -> Vec2 {
        let from = self.span(step).0;
        let to = if step.forward {
            from + reach
        } else {
            from - reach
        };
        self.point(step.curve, to) - self.point(step.curve, from)
    }

    /// 2 つの辺を見分ける長さ。短いほうの半分。
    fn reach(&self, a: Step, b: Step) -> f64 {
        let length = |s| {
            let (from, to) = self.span(s);
            (to - from).abs()
        };
        let short = length(a).min(length(b));
        if short.is_finite() {
            0.5 * short
        } else {
            1.0
        }
    }

    /// 同じ所を走る 2 本の線の、重なった辺か。
    fn is_same(&self, a: Step, b: Step) -> bool {
        if a.curve == b.curve {
            return a == b;
        }
        let (Some(to), Some(other)) = (self.target(a), self.target(b)) else {
            return false;
        };
        if to != other {
            return false;
        }
        let (from, to) = self.span(a);
        let middle = self.point(a.curve, 0.5 * (from + to));
        self.index.curves[b.curve].blade.dist_to(middle) <= self.join
    }

    /// 節で、向き `side`（`twin` があれば、その辺）から時計回りに最初の辺。
    ///
    /// 重なった辺は番号のいちばん小さい線で代表する。`twin` しか無ければ `twin` を返す（行き止まりで折り返す）。
    fn first_clockwise(&mut self, node: usize, side: Vec2, twin: Option<Step>) -> Option<Step> {
        let steps = self.leaving(node);
        let facing = side.angle();
        let mut best: Option<(f64, Step)> = None;
        for step in &steps {
            if twin.is_some_and(|t| t == *step || self.is_same(t, *step)) {
                continue;
            }
            let mut turn = wrap_2pi(facing - self.heading(*step).angle());
            if let Some(t) = twin.filter(|_| turn <= CLOSE || turn >= TAU - CLOSE) {
                // 来た辺とほとんど同じ向き。どちら側へ離れていくかで、いちばん近いか、いちばん遠いかになる。
                let reach = self.reach(t, *step);
                let is_right = self.chord(*step, reach).cross(self.chord(t, reach)) > 0.0;
                turn = if is_right { 0.0 } else { TAU };
            }
            let is_first = best.is_none_or(|(first, other)| {
                if (turn - first).abs() > CLOSE {
                    return turn < first;
                }
                let reach = self.reach(*step, other);
                self.chord(other, reach).cross(self.chord(*step, reach)) > 0.0
            });
            if is_first {
                best = Some((turn, *step));
            }
        }
        let Some((_, best)) = best else {
            return twin;
        };
        steps
            .into_iter()
            .filter(|s| self.is_same(best, *s))
            .min_by_key(|s| s.curve)
    }

    // --- 散歩 -------------------------------------------------------------

    fn walk(&mut self, start: Step) -> Walk {
        self.walks += 1;
        let mut steps = Vec::new();
        let mut step = start;
        loop {
            let Some(twin) = self.back(step) else {
                return Walk::Unbounded;
            };
            let (slot, walk) = (self.slot(step), self.walks);
            let cut = &mut self.cuts[slot][step.from];
            let seen = &mut cut.seen[usize::from(step.forward)];
            if *seen != 0 {
                return if step == start && !steps.is_empty() {
                    Walk::Closed(steps)
                } else {
                    Walk::Broken
                };
            }
            *seen = walk;
            self.nodes.seen[cut.node] = true;
            steps.push(step);
            let node = self.cuts[slot][twin.from].node;
            let side = self.heading(twin);
            match self.first_clockwise(node, side, Some(twin)) {
                Some(next) => step = next,
                None => return Walk::Broken,
            }
        }
    }

    /// 散歩を輪に分ける。行きと帰りに通った辺は、輪の辺ではない。
    fn rings(&self, steps: &[Step]) -> Rings {
        let mut rings = Rings {
            outer: None,
            holes: Vec::new(),
        };
        let is_edge = |s: &&Step| {
            let back = self.back(**s).map(|b| self.seen(b));
            back != Some(self.walks)
        };
        // 同じ節へ戻ったら、そこまでを 1 つの輪として外す。1 点で触れている島も、これで分かれる。
        let mut open: Vec<Step> = Vec::new();
        let mut place: HashMap<usize, usize> = HashMap::new();
        for step in steps.iter().filter(is_edge) {
            let node = self.cuts[self.slot(*step)][step.from].node;
            place.insert(node, open.len());
            open.push(*step);
            let Some(first) = self.target(*step).and_then(|n| place.get(&n).copied()) else {
                continue;
            };
            let ring: Vec<Step> = open.drain(first..).collect();
            for s in &ring {
                place.remove(&self.cuts[self.slot(*s)][s.from].node);
            }
            let Some(shape) = self.polyline(&ring) else {
                continue;
            };
            if shape.area() > 0.0 {
                let links = ring.iter().map(|s| s.curve);
                let widest = links.filter_map(|c| c.checked_sub(self.index.drawn)).max();
                rings.outer = Some((Ring::new(shape), widest));
            } else {
                rings.holes.push(Ring::new(shape.reversed()));
            }
        }
        rings
    }

    /// 続いた辺を閉じたポリラインにする。同じ線の続きは 1 本にまとめる。広がりの無いものは `None`。
    fn polyline(&self, steps: &[Step]) -> Option<Polyline> {
        struct Side {
            whole: usize,
            start: Point2,
            /// 中心角の 1/4。直線は 0。
            quarter: f64,
            is_line: bool,
        }
        let mut sides: Vec<Side> = Vec::with_capacity(steps.len());
        for step in steps {
            let curve = &self.index.curves[step.curve];
            let (from, to) = self.span(*step);
            let (quarter, is_line) = match &curve.blade {
                Blade::Segment(Segment::Arc(a)) => {
                    (a.bulge().atan() * (to - from) / curve.length, false)
                }
                _ => (0.0, true),
            };
            let node = self.cuts[self.slot(*step)][step.from].node;
            sides.push(Side {
                whole: curve.whole,
                start: self.nodes.places[node],
                quarter,
                is_line,
            });
        }
        // 1 つの線は、輪の中で同じ向きに続けて出てくるときだけまとめられる。
        let joins = |a: &Side, b: &Side| {
            let same = a.whole == b.whole && a.whole != usize::MAX && a.is_line == b.is_line;
            let same_way = a.is_line || (a.quarter > 0.0) == (b.quarter > 0.0);
            same && same_way && 4.0 * (a.quarter + b.quarter).abs() <= MAX_SWEEP
        };
        // 途中から始まった線を 2 つに分けないように、線の変わり目から数え始める。
        if let Some(first) = (1..sides.len()).find(|k| !joins(&sides[k - 1], &sides[*k])) {
            sides.rotate_left(first);
        }
        let mut merged: Vec<Side> = Vec::with_capacity(sides.len());
        for side in sides {
            match merged.last_mut() {
                Some(last) if joins(last, &side) => last.quarter += side.quarter,
                _ => merged.push(side),
            }
        }
        let vertices = merged
            .iter()
            .map(|s| PolyVertex::new(s.start, s.quarter.tan()))
            .collect();
        let shape = Polyline::with_bulges(vertices, true);
        let is_flat = shape.area().abs() <= self.join * shape.length();
        (shape.can_close() && !is_flat).then_some(shape)
    }

    // --- 島 ---------------------------------------------------------------

    /// `outer` の中にある、まだ見ていない島を足す。
    ///
    /// 左端の順に見る。ほかの島の中にある線より、その島のほうが必ず左にあるので、線の左端が見つけた島の
    /// 中になければ、いま探している所に面している。
    fn find_islands(&mut self, outer: &Ring, holes: &mut Vec<Ring>) {
        let index = self.index;
        let b = outer.bounds;
        let first = index.by_left.partition_point(|(x, _)| *x < b.min.x);
        // 左から見ていくので、右端を過ぎた島はもう見なくてよい。
        let mut open: Vec<usize> = (0..holes.len()).collect();
        for (x, i) in &index.by_left[first..] {
            if *x > b.max.x {
                break;
            }
            let bounds = &index.curves[*i].bounds;
            if bounds.max.x > b.max.x || bounds.min.y < b.min.y || bounds.max.y > b.max.y {
                continue;
            }
            let leftmost = self.leftmost(*i);
            open.retain(|k| holes[*k].bounds.max.x >= leftmost.x);
            if open.iter().any(|k| holes[*k].contains(leftmost)) || !outer.contains(leftmost) {
                continue;
            }
            self.cuts_of(*i);
            let node = self.nodes.at(leftmost);
            if self.nodes.seen[node] {
                continue;
            }
            let left = Vec2::new(-1.0, 0.0);
            let Some(start) = self.step_facing(*i, leftmost, left) else {
                continue;
            };
            // 外側の輪の内がわだけを通った線も、もう見た線。
            let back = self.back(start);
            if self.is_seen(start) || back.is_some_and(|b| self.is_seen(b)) {
                continue;
            }
            if let Walk::Closed(steps) = self.walk(start) {
                for hole in self.rings(&steps).holes {
                    open.push(holes.len());
                    holes.push(hole);
                }
            }
        }
    }

    /// 線のいちばん左の点。
    fn leftmost(&self, i: usize) -> Point2 {
        let curve = &self.index.curves[i];
        let Some([a, b]) = curve.ends() else {
            return self.at;
        };
        let end = if a.x <= b.x { a } else { b };
        if curve.bounds.min.x < end.x - self.join {
            // 円弧の途中が、左へいちばん張り出している。
            if let Blade::Segment(Segment::Arc(arc)) = &curve.blade {
                return arc.closest_point(arc.center() - Vec2::new(2.0 * arc.radius(), 0.0));
            }
        }
        end
    }
}
