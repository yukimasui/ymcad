//! 範囲の重なりと近さで線を絞り込む木。作った後に足すことはできない（外すことはできる）。

use crate::geom::{Aabb, Point2};

/// 1 つの節にまとめる数。
const FAN: usize = 8;

#[derive(Debug)]
pub(in crate::geom) struct Tree {
    /// 近いものどうしが隣り合うように並べた、範囲と番号。
    items: Vec<(Aabb, usize)>,
    /// `levels[0]` は `items` を [`FAN`] 個ずつ、その先は 1 つ前の段を [`FAN`] 個ずつ包む範囲。最後の段は 1 つ。
    levels: Vec<Vec<Aabb>>,
}

impl Tree {
    /// 範囲はどれも有限であること。
    pub(in crate::geom) fn new(mut items: Vec<(Aabb, usize)>) -> Self {
        // 縦の帯に分け、帯の中を下から並べる。
        items.sort_by(|a, b| a.0.center().x.total_cmp(&b.0.center().x));
        let strip = FAN * items.len().div_ceil(FAN).isqrt().max(1);
        for strip in items.chunks_mut(strip) {
            strip.sort_by(|a, b| a.0.center().y.total_cmp(&b.0.center().y));
        }
        let wrap = |boxes: &[Aabb]| boxes.iter().fold(Aabb::EMPTY, |all, b| all.union(*b));
        let boxes: Vec<Aabb> = items.iter().map(|(b, _)| *b).collect();
        let mut levels: Vec<Vec<Aabb>> = Vec::new();
        let mut below = boxes;
        while !below.is_empty() {
            let level: Vec<Aabb> = below.chunks(FAN).map(wrap).collect();
            levels.push(level.clone());
            if level.len() == 1 {
                break;
            }
            below = level;
        }
        Self { items, levels }
    }

    /// `reaches` に当てはまる範囲の番号を `f` へ渡す。
    pub(in crate::geom) fn visit(&self, reaches: impl Fn(&Aabb) -> bool, mut f: impl FnMut(usize)) {
        let Some(top) = self.levels.len().checked_sub(1) else {
            return;
        };
        let mut stack = vec![(top, 0)];
        while let Some((level, node)) = stack.pop() {
            if !reaches(&self.levels[level][node]) {
                continue;
            }
            let first = node * FAN;
            if let Some(below) = level.checked_sub(1) {
                let last = (first + FAN).min(self.levels[below].len());
                stack.extend((first..last).map(|i| (below, i)));
            } else {
                let last = (first + FAN).min(self.items.len());
                let near = self.items[first..last].iter().filter(|(b, _)| reaches(b));
                near.for_each(|(_, i)| f(*i));
            }
        }
    }

    /// `reaches` に当てはまる範囲の番号を `wants` へ渡し、真が返ったものを木から外す。
    ///
    /// 同じ所に集まっていても、外したものは二度と見ない。空の範囲は `reaches` に当てはまらないこと。
    pub(in crate::geom) fn take(
        &mut self,
        reaches: impl Fn(&Aabb) -> bool,
        mut wants: impl FnMut(usize) -> bool,
    ) {
        if let Some(top) = self.levels.len().checked_sub(1) {
            self.take_in(top, 0, &reaches, &mut wants);
        }
    }

    fn take_in(
        &mut self,
        level: usize,
        node: usize,
        reaches: &impl Fn(&Aabb) -> bool,
        wants: &mut impl FnMut(usize) -> bool,
    ) {
        if !reaches(&self.levels[level][node]) {
            return;
        }
        let first = node * FAN;
        let mut rest = Aabb::EMPTY;
        if let Some(below) = level.checked_sub(1) {
            for i in first..(first + FAN).min(self.levels[below].len()) {
                self.take_in(below, i, reaches, wants);
                rest = rest.union(self.levels[below][i]);
            }
        } else {
            let last = (first + FAN).min(self.items.len());
            for (b, i) in &mut self.items[first..last] {
                if reaches(b) && wants(*i) {
                    *b = Aabb::EMPTY;
                }
                rest = rest.union(*b);
            }
        }
        self.levels[level][node] = rest;
    }

    /// 近い範囲から順に `distance` へ渡し、いちばん小さい答えを残す。`None` は相手にしない。
    pub(in crate::geom) fn nearest(
        &self,
        p: Point2,
        mut distance: impl FnMut(usize) -> Option<f64>,
    ) {
        let Some(top) = self.levels.len().checked_sub(1) else {
            return;
        };
        let mut best = f64::INFINITY;
        self.nearest_in(top, 0, p, &mut best, &mut distance);
    }

    fn nearest_in(
        &self,
        level: usize,
        node: usize,
        p: Point2,
        best: &mut f64,
        distance: &mut impl FnMut(usize) -> Option<f64>,
    ) {
        let first = node * FAN;
        let Some(below) = level.checked_sub(1) else {
            let last = (first + FAN).min(self.items.len());
            for (b, i) in &self.items[first..last] {
                if to_box(b, p) < *best {
                    *best = distance(*i).map_or(*best, |d| d.min(*best));
                }
            }
            return;
        };
        let last = (first + FAN).min(self.levels[below].len());
        let mut near: Vec<(f64, usize)> = (first..last)
            .map(|i| (to_box(&self.levels[below][i], p), i))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (d, i) in near {
            if d < *best {
                self.nearest_in(below, i, p, best, distance);
            }
        }
    }
}

/// 点から範囲までの距離。中なら 0。
fn to_box(b: &Aabb, p: Point2) -> f64 {
    let x = (b.min.x - p.x).max(p.x - b.max.x).max(0.0);
    let y = (b.min.y - p.y).max(p.y - b.max.y).max(0.0);
    x.hypot(y)
}
