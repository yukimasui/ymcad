//! 囲まれた所を左に見て、線の上を歩く。

mod near_misses;

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::sync::Arc as Shared;

use super::net::{Net, Step};
use super::ring::Ring;
use super::{overlaps, Gap, Lines, RegionShape};
use crate::geom::point::{Point2, Vec2};
use crate::geom::tolerance::{wrap_2pi, EPS_LEN};
use crate::geom::trim::meet::{Blade, Carrier};
use crate::geom::{Aabb, PolyVertex, Polyline, Segment};

/// 2 本の線の向きが近く、曲がり具合まで見ないと順番が決まらない角度 [rad]。
const CLOSE: f64 = 0.01;

/// 円弧の断片を 1 つに戻すときの、中心角の上限。ふくらみが大きくなりすぎない所で止める。
const MAX_SWEEP: f64 = 1.5 * PI;

/// 見つかった所。
pub(super) struct Found {
    pub(super) shape: RegionShape,
    /// 外側の輪が通ったつなぎのうち、いちばん長いもの（[`Lines`] の `links` の番号）。
    pub(super) widest_link: Option<usize>,
}

pub(super) enum Outcome {
    Found(Found),
    /// 囲まれていない。
    Open,
    /// 光線の向きが悪くて決められない。
    Unclear,
    /// 節が多すぎて、途中でやめた。
    TooComplex,
}

/// 歩き終えた散歩。
#[derive(Clone, Debug)]
enum Walk {
    /// 出発した所へ戻った。
    Closed(Shared<Rings>),
    /// 無限の線の先まで続いている。
    Unbounded,
    /// 元の所へ戻らなかった。
    Broken,
    /// 節が多すぎて、途中でやめた。
    TooComplex,
}

/// 1 回の散歩でできた輪。
#[derive(Debug)]
struct Rings {
    /// 外側の輪と、それが通ったいちばん長いつなぎ。
    outer: Option<(Ring, Option<usize>)>,
    holes: Vec<Shared<Ring>>,
    /// 行き止まりに着いた辺。
    dead_ends: Vec<Step>,
    /// 歩いた道のり。
    length: f64,
}

/// 許すすき間 1 つぶんの、歩き終えた散歩。どの辺も、向きごとにちょうど 1 つの散歩に入る。
#[derive(Debug)]
pub(super) struct Faces {
    /// 短いほうから何本のつなぎを線として扱うか。
    pub(super) links: usize,
    /// 辺の通し番号（[`Net::number`]）→ `walks` の何番目か + 1。0 はまだ。
    seen: Vec<usize>,
    walks: Vec<Walk>,
    /// 外側の輪の散歩の番号 → 中の、つなげば所が分かれるすき間。同じ所をカーソルで指す間、探し直さない。
    near_misses: HashMap<usize, Vec<Gap>>,
    /// すき間を探した回数。
    #[cfg(test)]
    pub(super) searched: usize,
}

impl Faces {
    pub(super) fn new(links: usize) -> Self {
        Self {
            links,
            seen: Vec::new(),
            walks: Vec::new(),
            near_misses: HashMap::new(),
            #[cfg(test)]
            searched: 0,
        }
    }
}

pub(super) struct Finder<'a> {
    lines: &'a Lines,
    net: &'a mut Net,
    faces: &'a mut Faces,
    at: Point2,
    /// 今回通った散歩。
    visited: Vec<bool>,
}

impl<'a> Finder<'a> {
    pub(super) fn new(
        lines: &'a Lines,
        net: &'a mut Net,
        faces: &'a mut Faces,
        at: Point2,
    ) -> Self {
        Self {
            visited: vec![false; faces.walks.len()],
            lines,
            net,
            faces,
            at,
        }
    }

    pub(super) fn run(mut self, ray: Vec2, with_islands: bool) -> Outcome {
        let Some(ray) = ray.normalized() else {
            return Outcome::Unclear;
        };
        let mut holes: Vec<Shared<Ring>> = Vec::new();
        let mut before = 0.0;
        for (t, curve) in self.hits(ray) {
            let middle = self.at + ray * (0.5 * (before + t));
            // 島の中を通っている間の線は、別の所のもの。
            let is_hidden =
                t - before <= self.lines.join || holes.iter().any(|h| h.contains(middle));
            before = t;
            if is_hidden {
                continue;
            }
            let start = self.step_facing(curve, self.at + ray * t, -ray);
            if self.net.is_over() {
                return Outcome::TooComplex;
            }
            let Some(start) = start else {
                return Outcome::Unclear;
            };
            if self.is_visited(start) {
                continue;
            }
            let rings = match self.walk(start) {
                Walk::Closed(rings) => rings,
                Walk::Unbounded => return Outcome::Open,
                Walk::Broken => return Outcome::Unclear,
                Walk::TooComplex => return Outcome::TooComplex,
            };
            holes.extend(rings.holes.iter().cloned());
            if let Some((outer, widest_link)) = &rings.outer {
                if !outer.contains(self.at) || holes.iter().any(|h| h.contains(self.at)) {
                    return Outcome::Unclear;
                }
                let mut near_misses = Vec::new();
                if with_islands {
                    // 光線が当たった島も、この輪の中にある。
                    if !self.find_islands(outer, &mut holes) {
                        return Outcome::TooComplex;
                    }
                    let of = self.walk_through(start);
                    near_misses = match of.and_then(|of| self.faces.near_misses.get(&of)) {
                        Some(known) => known.clone(),
                        None => self.near_misses(outer),
                    };
                    if let Some(of) = of {
                        let known = self.faces.near_misses.entry(of);
                        known.or_insert_with(|| near_misses.clone());
                    }
                }
                let shape = RegionShape {
                    outer: outer.shape.clone(),
                    holes: holes.iter().map(|h| h.shape.clone()).collect(),
                    near_misses,
                };
                return Outcome::Found(Found {
                    shape,
                    widest_link: *widest_link,
                });
            }
        }
        Outcome::Open
    }

    /// 線を、いま使っているか。長すぎるつなぎは使わない。
    fn is_active(&self, curve: usize) -> bool {
        curve < self.lines.drawn + self.faces.links
    }

    /// 光線が当たる所。近い順の、点からの長さと線の番号。
    fn hits(&self, ray: Vec2) -> Vec<(f64, usize)> {
        let lines = self.lines;
        let along_ray = Carrier::Line {
            through: self.at,
            dir: ray,
        };
        // 範囲が光線に重なるか。
        let is_ahead = |b: &Aabb| {
            let half = b.size() * 0.5;
            let to = b.center() - self.at;
            let aside = ray.x.abs() * half.y + ray.y.abs() * half.x + lines.join;
            let ahead = ray.x.abs() * half.x + ray.y.abs() * half.y;
            ray.cross(to).abs() <= aside && ray.dot(to) + ahead >= 0.0
        };
        let mut near = Vec::new();
        lines.visit(is_ahead, self.faces.links > 0, |i| near.push(i));
        near.sort_unstable();
        near.dedup();
        let mut hits = Vec::new();
        for i in near.into_iter().filter(|i| self.is_active(*i)) {
            let found = along_ray.hits(&lines.curves[i].blade, EPS_LEN);
            let found = found.into_iter().flatten().flatten();
            let far = found.map(|p| ((p - self.at).dot(ray), i));
            hits.extend(far.filter(|(t, _)| *t > 0.0));
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        hits
    }

    /// 線 `curve` の上の点 `p` にある辺を、`side` の側を左に見る向きで返す。
    fn step_facing(&mut self, curve: usize, p: Point2, side: Vec2) -> Option<Step> {
        let at = self.lines.curves[curve].along(p);
        let near = 4.0 * self.lines.join;
        let turn = self.direction(curve, at).cross(side);
        let cuts = self.net.cuts(self.lines, curve);
        let after = cuts.partition_point(|c| c.at < at);
        let around = [after.checked_sub(1), Some(after)].into_iter().flatten();
        let close = around.filter_map(|k| cuts.get(k));
        if let Some(cut) = close.into_iter().find(|c| (c.at - at).abs() <= near) {
            let node = cut.node;
            return self.first_clockwise(node, side, None);
        }
        if turn.abs() <= CLOSE {
            return None;
        }
        let forward = turn > 0.0;
        // 無限の線の端の先では、出る節が無い。
        let from = if forward {
            after.checked_sub(1)
        } else {
            Some(after).filter(|k| *k < cuts.len())
        };
        let step = Step {
            curve,
            from: from?,
            forward,
        };
        // 重なった線のどれに当たっても、代表の辺から歩き始める。
        let same = self.leaving(self.source(step)).into_iter();
        same.filter(|s| self.is_same(step, *s))
            .min_by_key(|s| s.curve)
    }

    // --- 辺 ---------------------------------------------------------------

    /// 線 `curve` の、始点から `at` の所で進む向き（単位ベクトル）。
    fn direction(&self, curve: usize, at: f64) -> Vec2 {
        let c = &self.lines.curves[curve];
        match &c.blade {
            Blade::Segment(Segment::Arc(a)) => {
                a.start_direction().rotated(a.sweep() * at / c.length)
            }
            Blade::Segment(Segment::Line(l)) => l.vector() / c.length,
            Blade::Xline(x) => x.direction,
        }
    }

    fn point(&self, curve: usize, at: f64) -> Point2 {
        let c = &self.lines.curves[curve];
        match &c.blade {
            Blade::Segment(s) => s.point_at(at / c.length),
            Blade::Xline(x) => x.point_at(at),
        }
    }

    /// 出る節。
    fn source(&self, step: Step) -> usize {
        self.net.known(step.curve)[step.from].node
    }

    /// 着く節。無限の線の先なら `None`。
    fn target(&self, step: Step) -> Option<usize> {
        self.back(step).map(|b| self.source(b))
    }

    /// 同じ辺を逆に進むもの。無限の線の先には無い。
    fn back(&self, step: Step) -> Option<Step> {
        let from = if step.forward {
            Some(step.from + 1).filter(|k| *k < self.net.known(step.curve).len())
        } else {
            step.from.checked_sub(1)
        };
        from.map(|from| Step {
            curve: step.curve,
            from,
            forward: !step.forward,
        })
    }

    /// 出る所と着く所の、線の始点からの長さ。
    fn span(&self, step: Step) -> (f64, f64) {
        let cuts = self.net.known(step.curve);
        let endless = if step.forward {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        };
        let to = self.back(step).map_or(endless, |b| cuts[b.from].at);
        (cuts[step.from].at, to)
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

    fn length(&self, step: Step) -> f64 {
        let (from, to) = self.span(step);
        (to - from).abs()
    }

    /// 2 つの辺を見分ける長さ。短いほうの半分。
    fn reach(&self, a: Step, b: Step) -> f64 {
        let short = self.length(a).min(self.length(b));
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
        self.lines.curves[b.curve].blade.dist_to(middle) <= self.lines.join
    }

    /// 節から出る、いま使っている辺。
    fn leaving(&mut self, node: usize) -> Vec<Step> {
        let limit = self.lines.drawn + self.faces.links;
        let steps = self.net.leaving(self.lines, node);
        let active = steps.iter().filter(|s| s.curve < limit);
        active.copied().collect()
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

    /// 辺を通った散歩の番号。まだなら `None`。
    fn walk_through(&self, step: Step) -> Option<usize> {
        let number = self.net.number(step);
        self.faces.seen.get(number).and_then(|w| w.checked_sub(1))
    }

    fn is_visited(&self, step: Step) -> bool {
        self.walk_through(step).is_some_and(|w| self.visited[w])
    }

    /// 辺 `start` から歩く。前に歩いた所なら、そのときの答え。
    fn walk(&mut self, start: Step) -> Walk {
        if let Some(known) = self.walk_through(start) {
            self.visited[known] = true;
            return self.faces.walks[known].clone();
        }
        let own = self.faces.walks.len();
        let walk = self.new_walk(start, own);
        self.faces.walks.push(walk.clone());
        self.visited.push(true);
        walk
    }

    fn new_walk(&mut self, start: Step, own: usize) -> Walk {
        let mut steps = Vec::new();
        let walk = self.follow(start, own, &mut steps);
        if matches!(walk, Walk::Broken) {
            // 途中の辺は、別の所を囲む散歩のものかもしれない。
            for step in steps {
                let number = self.net.number(step);
                self.faces.seen[number] = 0;
            }
        }
        walk
    }

    /// 辺 `start` から歩き、通った辺を `steps` に入れて `own` の印を付ける。
    fn follow(&mut self, start: Step, own: usize, steps: &mut Vec<Step>) -> Walk {
        let mut step = start;
        loop {
            if self.net.is_over() {
                return Walk::TooComplex;
            }
            let Some(twin) = self.back(step) else {
                return Walk::Unbounded;
            };
            if let Some(known) = self.walk_through(step) {
                if known != own {
                    // 終わりまで歩けなかった散歩に、途中から乗った。
                    return match &self.faces.walks[known] {
                        Walk::Unbounded => Walk::Unbounded,
                        Walk::TooComplex => Walk::TooComplex,
                        Walk::Closed(_) | Walk::Broken => Walk::Broken,
                    };
                }
                return if step == start {
                    Walk::Closed(Shared::new(self.rings(steps, own)))
                } else {
                    Walk::Broken
                };
            }
            let number = self.net.number(step);
            if self.faces.seen.len() <= number {
                self.faces.seen.resize(self.net.size() * 2, 0);
            }
            self.faces.seen[number] = own + 1;
            steps.push(step);
            let node = self.source(twin);
            let side = self.heading(twin);
            match self.first_clockwise(node, side, Some(twin)) {
                Some(next) => step = next,
                None => return Walk::Broken,
            }
        }
    }

    /// 散歩 `own` を輪に分ける。行きと帰りに通った辺は、輪の辺ではない。
    fn rings(&self, steps: &[Step], own: usize) -> Rings {
        let mut rings = Rings {
            outer: None,
            holes: Vec::new(),
            dead_ends: self.dead_ends(steps),
            length: steps.iter().map(|s| self.length(*s)).sum(),
        };
        let is_edge = |s: &&Step| self.back(**s).and_then(|b| self.walk_through(b)) != Some(own);
        // 同じ節へ戻ったら、そこまでを 1 つの輪として外す。1 点で触れている島も、これで分かれる。
        let mut open: Vec<Step> = Vec::new();
        let mut place: HashMap<usize, usize> = HashMap::new();
        for step in steps.iter().filter(is_edge) {
            place.insert(self.source(*step), open.len());
            open.push(*step);
            let Some(first) = self.target(*step).and_then(|n| place.get(&n).copied()) else {
                continue;
            };
            let ring: Vec<Step> = open.drain(first..).collect();
            for s in &ring {
                place.remove(&self.source(*s));
            }
            let Some(shape) = self.polyline(&ring) else {
                continue;
            };
            if shape.area() > 0.0 {
                let links = ring.iter().map(|s| s.curve);
                let widest = links.filter_map(|c| c.checked_sub(self.lines.drawn)).max();
                rings.outer = Some((Ring::new(shape), widest));
            } else {
                rings.holes.push(Shared::new(Ring::new(shape.reversed())));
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
        }
        let mut sides: Vec<Side> = Vec::with_capacity(steps.len());
        for step in steps {
            let curve = &self.lines.curves[step.curve];
            let (from, to) = self.span(*step);
            sides.push(Side {
                whole: curve.whole,
                start: self.net.place(self.source(*step)),
                quarter: match &curve.blade {
                    Blade::Segment(Segment::Arc(a)) => {
                        a.bulge().atan() * (to - from) / curve.length
                    }
                    _ => 0.0,
                },
            });
        }
        let joins = |a: &Side, b: &Side| {
            let is_same = a.whole == b.whole && a.whole != usize::MAX;
            is_same && 4.0 * (a.quarter + b.quarter).abs() <= MAX_SWEEP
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
        let is_flat = shape.area().abs() <= self.lines.join * shape.length();
        (shape.can_close() && !is_flat).then_some(shape)
    }

    // --- 島 ---------------------------------------------------------------

    /// `outer` の中にある、まだ見ていない島を足す。節が多すぎて途中でやめたら偽。
    ///
    /// 左端の順に見る。ほかの島の中にある線より、その島のほうが必ず左にあるので、線の左端が見つけた島の
    /// 中になければ、いま探している所に面している。
    fn find_islands(&mut self, outer: &Ring, holes: &mut Vec<Shared<Ring>>) -> bool {
        let lines = self.lines;
        let b = outer.bounds;
        let first = lines.by_left.partition_point(|(p, _)| p.x < b.min.x);
        // 左から見ていくので、右端を過ぎた島はもう見なくてよい。
        let mut open: Vec<Shared<Ring>> = holes.clone();
        for (leftmost, i) in &lines.by_left[first..] {
            if self.net.is_over() {
                return false;
            }
            if leftmost.x > b.max.x {
                break;
            }
            let bounds = &lines.curves[*i].bounds;
            let is_out = bounds.max.x > b.max.x || bounds.min.y < b.min.y || bounds.max.y > b.max.y;
            if is_out || !overlaps(bounds, &b) {
                continue;
            }
            open.retain(|h| h.bounds.max.x >= leftmost.x);
            if open.iter().any(|h| h.contains(*leftmost)) || !outer.contains(*leftmost) {
                continue;
            }
            let left = Vec2::new(-1.0, 0.0);
            let Some(start) = self.step_facing(*i, *leftmost, left) else {
                continue;
            };
            // 左端で、もう見た輪に触れている。その輪の内がわか、もう見た島の続き。
            let node = self.source(start);
            let is_known = self.is_visited(start)
                || self.back(start).is_some_and(|b| self.is_visited(b))
                || (self.net.place(node).dist(*leftmost) <= 4.0 * lines.join
                    && self.leaving(node).into_iter().any(|s| self.is_visited(s)));
            if is_known {
                continue;
            }
            match self.walk(start) {
                Walk::Closed(rings) => {
                    holes.extend(rings.holes.iter().cloned());
                    open.extend(rings.holes.iter().cloned());
                }
                // 島を抜かずに答えない。前に断った所なら、節を求め直さずにここで分かる。
                Walk::TooComplex => return false,
                Walk::Unbounded | Walk::Broken => {}
            }
        }
        !self.net.is_over()
    }
}
