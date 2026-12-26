//! 線の上の節（端と交点）。通った線の分だけ求めて、覚えておく。

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::{Curve, Lines, MAX_CUTS};
use crate::geom::point::Point2;
use crate::geom::trim::meet::{is_on, Blade, Carrier};
use crate::geom::{Aabb, Segment};

/// 線の上の節。
#[derive(Clone, Copy, Debug)]
pub(super) struct Cut {
    /// 線の始点からの長さ。
    pub(super) at: f64,
    pub(super) node: usize,
}

/// 節から次の節までの、向きのある辺。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) curve: usize,
    /// 出る節（線の何番目の節か）。
    pub(super) from: usize,
    pub(super) forward: bool,
}

/// 1 本の線の節の並び。始点からの長さの順。
#[derive(Debug)]
struct Row {
    cuts: Vec<Cut>,
    /// これより前に求めた線の節の数。辺に通し番号を付けるのに使う。
    before: usize,
}

/// 線ごとの、重なりを数える前の節と、重なっていそうな相手。
#[derive(Debug)]
struct Raw {
    cuts: Vec<Cut>,
    overlaps: Vec<usize>,
}

/// 求めた節。つなぎとの節も、いつも入れる（許すすき間を変えても作り直さないで済む。使わないつなぎの節は、
/// 線の途中の点が 1 つ増えるだけ）。
#[derive(Debug)]
pub(super) struct Net {
    /// 線の番号 → `raws` / `rows` の何番目か + 1。0 はまだ。
    raw_slots: Vec<usize>,
    row_slots: Vec<usize>,
    raws: Vec<Raw>,
    rows: Vec<Row>,
    size: usize,
    /// 今回の探索では、節がこの数になるまで求める。
    limit: usize,
    /// `limit` を超えて求めたか。
    is_over: bool,
    /// 真になったら、上限を超えたのと同じに扱って途中でやめる。
    pub(super) stop: Option<Arc<AtomicBool>>,
    nodes: Nodes,
    /// 節ごとの、そこから出る辺。
    leaving: Vec<Option<Vec<Step>>>,
}

/// 節の位置。近い点は 1 つの節にまとめる。
#[derive(Debug)]
struct Nodes {
    join: f64,
    places: Vec<Point2>,
    /// 升目ごとの、最後に作った節。
    cells: HashMap<(u64, u64), usize, BuildHasherDefault<Mix>>,
    /// 節ごとの、同じ升目で 1 つ前に作った節。
    before: Vec<Option<usize>>,
}

/// 升目の番号をかき混ぜるだけの、軽いハッシュ。外から来た鍵ではないので、かたよりを狙われる心配は無い。
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u64(&mut self, v: u64) {
        let mixed = (self.0.rotate_left(29) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ (mixed >> 32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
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
        let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
            .map(|(x, y)| self.cell(p.x + x * self.join, p.y + y * self.join));
        for (k, cell) in corners.iter().enumerate() {
            if corners[..k].contains(cell) {
                continue;
            }
            let mut next = self.cells.get(cell).copied();
            while let Some(i) = next {
                let d = self.places[i].dist(p);
                if d <= self.join && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, i));
                }
                next = self.before[i];
            }
        }
        if let Some((_, i)) = best {
            return i;
        }
        self.places.push(p);
        let i = self.places.len() - 1;
        let home = self.cell(p.x, p.y);
        self.before.push(self.cells.insert(home, i));
        i
    }
}

impl Net {
    pub(super) fn new(lines: &Lines) -> Self {
        Self {
            raw_slots: vec![0; lines.curves.len()],
            row_slots: vec![0; lines.curves.len()],
            raws: Vec::new(),
            rows: Vec::new(),
            size: 0,
            limit: MAX_CUTS,
            is_over: false,
            stop: None,
            nodes: Nodes {
                join: lines.join,
                places: Vec::new(),
                cells: HashMap::default(),
                before: Vec::new(),
            },
            leaving: Vec::new(),
        }
    }

    /// 覚えている節の数。
    pub(super) fn size(&self) -> usize {
        self.size
    }

    /// 1 回の探索を始める。
    pub(super) fn start(&mut self) {
        self.is_over = false;
        self.limit = self.size + if self.is_full() { 0 } else { MAX_CUTS };
    }

    /// もう新しい節を求めないほど、たくさん覚えているか。
    pub(super) fn is_full(&self) -> bool {
        self.size > MAX_CUTS
    }

    /// 今回の探索で、求める節の上限を超えたか。求めてある節だけで済む間は、超えたことにならない。
    pub(super) fn is_over(&self) -> bool {
        self.is_over
    }

    pub(super) fn place(&self, node: usize) -> Point2 {
        self.nodes.places[node]
    }

    /// 節を求めてある線の、節の並び。
    pub(super) fn known(&self, curve: usize) -> &[Cut] {
        &self.rows[self.row_slots[curve] - 1].cuts
    }

    /// 辺の通し番号。
    pub(super) fn number(&self, step: Step) -> usize {
        let row = &self.rows[self.row_slots[step.curve] - 1];
        2 * (row.before + step.from) + usize::from(step.forward)
    }

    /// 線 `i` の節の並び。まだなら求める。
    pub(super) fn cuts(&mut self, lines: &Lines, i: usize) -> &[Cut] {
        if self.row_slots[i] == 0 {
            let is_stopped = |stop: &Arc<AtomicBool>| stop.load(Ordering::Relaxed);
            self.is_over |= self.size >= self.limit || self.stop.as_ref().is_some_and(is_stopped);
            let cuts = self.sorted_cuts(lines, i);
            let before = self.size;
            self.size += cuts.len();
            self.rows.push(Row { cuts, before });
            self.row_slots[i] = self.rows.len();
        }
        self.known(i)
    }

    fn sorted_cuts(&mut self, lines: &Lines, i: usize) -> Vec<Cut> {
        let curve = &lines.curves[i];
        let own = self.raw(lines, i);
        let mut cuts = self.raws[own].cuts.clone();
        let mut nodes: HashSet<usize> = cuts.iter().map(|c| c.node).collect();
        // 重なっている相手だけが持つ節も入れる。同じ所を走る 2 本の節の並びがそろわないと、
        // 重なった辺が同じ辺だと分からない。
        for k in 0..self.raws[own].overlaps.len() {
            let other = self.raw(lines, self.raws[own].overlaps[k]);
            for cut in &self.raws[other].cuts {
                let p = self.nodes.places[cut.node];
                if curve.blade.dist_to(p) <= lines.join && nodes.insert(cut.node) {
                    cuts.push(Cut {
                        at: curve.along(p),
                        node: cut.node,
                    });
                }
            }
        }
        cuts.sort_by(|a, b| a.at.total_cmp(&b.at));
        let mut sorted: Vec<Cut> = Vec::with_capacity(cuts.len());
        for cut in cuts {
            let mut close = sorted
                .iter()
                .rev()
                .take_while(|c| cut.at - c.at <= 4.0 * lines.join);
            if !close.any(|c| c.node == cut.node) {
                sorted.push(cut);
            }
        }
        sorted
    }

    fn raw(&mut self, lines: &Lines, i: usize) -> usize {
        if let Some(slot) = self.raw_slots[i].checked_sub(1) {
            return slot;
        }
        let curve = &lines.curves[i];
        // 端の点を先に節にする。すぐそばの交点は端にまとまる。
        let ends = curve.ends().map(|ends| ends.map(|p| self.nodes.at(p)));
        let cut = |nodes: &Nodes, node: usize| {
            let at = match ends {
                Some([a, _]) if a == node => 0.0,
                Some([_, b]) if b == node => curve.length,
                _ => curve.along(nodes.places[node]),
            };
            Cut { at, node }
        };
        let own = ends.into_iter().flatten();
        let mut raw = Raw {
            cuts: own.map(|n| cut(&self.nodes, n)).collect(),
            overlaps: Vec::new(),
        };
        for j in lines.near_curve(curve) {
            if j == i {
                continue;
            }
            // 2 本の交点は、どちらの線から求めても同じ点になるように、いつも同じ順で求める。
            let (points, overlap) = meet(lines, i.min(j), i.max(j));
            for p in points.into_iter().flatten() {
                let node = self.nodes.at(p);
                raw.cuts.push(cut(&self.nodes, node));
            }
            if overlap {
                raw.overlaps.push(j);
            }
        }
        self.raws.push(raw);
        self.raw_slots[i] = self.raws.len();
        self.raws.len() - 1
    }

    /// 節から出る辺。つなぎの辺も入れる。
    pub(super) fn leaving(&mut self, lines: &Lines, node: usize) -> &[Step] {
        if self.leaving.len() <= node {
            self.leaving.resize_with(node + 1, || None);
        }
        if self.leaving[node].is_none() {
            self.leaving[node] = Some(self.find_leaving(lines, node));
        }
        self.leaving[node].as_deref().unwrap_or_default()
    }

    fn find_leaving(&mut self, lines: &Lines, node: usize) -> Vec<Step> {
        let p = self.nodes.places[node];
        let near = 4.0 * lines.join;
        let mut curves = Vec::new();
        let around = Aabb::new(p, p).expanded(2.0 * lines.join);
        // 節は、まとめた点から `join` までずれている。求めていない線の節をここで求めるのは重いので、先に絞る。
        lines.near(around, true, |i| {
            if lines.curves[i].blade.dist_to(p) <= 2.0 * lines.join {
                curves.push(i);
            }
        });
        curves.sort_unstable();
        curves.dedup();
        let mut found = Vec::new();
        for curve in curves {
            let c = &lines.curves[curve];
            let at = c.along(p);
            let cuts = self.cuts(lines, curve);
            let first = cuts.partition_point(|c| c.at < at - near);
            let mut close = cuts[first..].iter().take_while(|c| c.at <= at + near);
            let Some(k) = close.position(|c| c.node == node) else {
                continue;
            };
            let from = first + k;
            let is_endless = c.ends().is_none();
            let mut add = |forward| {
                found.push(Step {
                    curve,
                    from,
                    forward,
                });
            };
            if is_endless || from + 1 < cuts.len() {
                add(true);
            }
            if is_endless || from > 0 {
                add(false);
            }
        }
        found
    }
}

/// 2 本の線が出会う点（端が触れる所と交点）と、重なって走っているかもしれないか。
fn meet(lines: &Lines, i: usize, j: usize) -> ([Option<Point2>; 6], bool) {
    let (a, b) = (&lines.curves[i], &lines.curves[j]);
    let join = lines.join;
    let mut points = [None; 6];
    if is_aside(a, b, join) || is_aside(b, a, join) {
        return (points, false);
    }
    let touching = |c: &Curve, other: &Curve| {
        c.ends().map_or([None; 2], |ends| {
            ends.map(|p| (other.blade.dist_to(p) <= join).then_some(p))
        })
    };
    points[..2].copy_from_slice(&touching(a, b));
    points[2..4].copy_from_slice(&touching(b, a));
    let touches = points.iter().flatten().count();
    let Some(hits) = a.carrier.hits(&b.blade, join) else {
        return (points, true);
    };
    let is_within = |c: &Curve, p: Point2| match &c.blade {
        Blade::Segment(s) => is_on(s, p, join),
        Blade::Xline(_) => true,
    };
    for (k, hit) in hits.into_iter().enumerate() {
        points[4 + k] = hit.filter(|p| is_within(a, *p) && is_within(b, *p));
    }
    if points == [None; 6] {
        points[4] = nearly_tangent(a, b, join).or_else(|| nearly_tangent(b, a, join));
    }
    (points, touches >= 2)
}

/// 円弧 `a` が `b` に接するつもりで、`join` までの幅だけ離れている所。座標を丸めた図面で起きる。
fn nearly_tangent(a: &Curve, b: &Curve, join: f64) -> Option<Point2> {
    let Blade::Segment(Segment::Arc(arc)) = &a.blade else {
        return None;
    };
    let (center, radius) = (arc.center(), arc.radius());
    // 接する点は、`a` の中心から `b` の直線へ下ろした足か、2 つの中心を通る線の上にある。
    let away = match &b.carrier {
        Carrier::Line { through, dir } => dir.perp() * dir.cross(center - *through),
        Carrier::Rim(_) => match &b.blade {
            Blade::Segment(Segment::Arc(other)) => center - other.center(),
            _ => return None,
        },
    };
    let away = away.normalized()? * radius;
    [center - away, center + away].into_iter().find(|p| {
        let is_near = |c: &Curve| c.blade.dist_to(*p) <= join;
        is_near(a) && is_near(b)
    })
}

/// 線分 `b` が、`a` の載っている直線の片側だけにあるか。触れていれば偽。
fn is_aside(a: &Curve, b: &Curve, join: f64) -> bool {
    let (Carrier::Line { .. }, Carrier::Line { .. }, Some(ends)) =
        (&a.carrier, &b.carrier, b.ends())
    else {
        return false;
    };
    let [from, to] = ends.map(|p| a.carrier.offset(p));
    from.abs() > join && to.abs() > join && (from > 0.0) == (to > 0.0)
}
