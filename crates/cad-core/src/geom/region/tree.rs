//! 範囲の重なりと近さで線を絞り込む木。作った後に足すことはできない（外すことはできる）。

use std::cmp::Ordering;

use crate::geom::{Aabb, Point2};

/// 1 つの節にまとめる数。
const FAN: usize = 8;

/// 同じ値なら番号の順。
fn by_key(a: &(f64, usize), b: &(f64, usize)) -> Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
}

/// 小さい順に `size` 個ずつの組に分ける。組の中は並べない（全部を並べるより速い）。
fn into_chunks(items: &mut [(f64, usize)], size: usize) {
    let chunks = items.len().div_ceil(size);
    if chunks < 2 {
        return;
    }
    let middle = chunks / 2 * size;
    items.select_nth_unstable_by(middle, by_key);
    let (below, above) = items.split_at_mut(middle);
    into_chunks(below, size);
    into_chunks(above, size);
}

#[derive(Debug)]
pub(in crate::geom) struct Tree {
    /// 近いものどうしが隣り合うように並べた、範囲と番号。
    items: Vec<(Aabb, usize)>,
    /// `levels[0]` は `items` を [`FAN`] 個ずつ、その先は 1 つ前の段を [`FAN`] 個ずつ包む範囲。最後の段は 1 つ。
    levels: Vec<Vec<Aabb>>,
}

impl Tree {
    /// 範囲はどれも有限であること。
    pub(in crate::geom) fn new(items: Vec<(Aabb, usize)>) -> Self {
        // 縦の帯に分け、帯の中を下から並べる。範囲ごと動かすと遅いので、中心と番号だけを並べ替える。
        let mut order: Vec<(f64, usize)> = items
            .iter()
            .enumerate()
            .map(|(i, (b, _))| (b.center().x, i))
            .collect();
        let strip = FAN * items.len().div_ceil(FAN).isqrt().max(1);
        into_chunks(&mut order, strip);
        for strip in order.chunks_mut(strip) {
            for (key, i) in strip.iter_mut() {
                *key = items[*i].0.center().y;
            }
            // 横に並んだものは高さが同じになるので、左から。
            let x = |i: usize| items[i].0.center().x;
            strip.sort_unstable_by(|a, b| {
                let level = a.0.total_cmp(&b.0);
                level.then_with(|| by_key(&(x(a.1), a.1), &(x(b.1), b.1)))
            });
        }
        let items: Vec<(Aabb, usize)> = order.iter().map(|(_, i)| items[*i]).collect();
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
    pub(in crate::geom) fn nearest(&self, p: Point2, distance: impl FnMut(usize) -> Option<f64>) {
        self.nearest_within(p, f64::INFINITY, distance);
    }

    /// `limit` より近い範囲だけを見る [`Self::nearest`]。
    pub(in crate::geom) fn nearest_within(
        &self,
        p: Point2,
        limit: f64,
        mut distance: impl FnMut(usize) -> Option<f64>,
    ) {
        let Some(top) = self.levels.len().checked_sub(1) else {
            return;
        };
        let mut best = limit;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snap::test_util::Lcg;

    /// 全部を並べてから帯に切るのと、同じ並びになること。
    #[test]
    fn the_order_is_the_same_as_sorting_everything() {
        let mut rng = Lcg::new(5);
        for count in [0, 1, 7, 8, 9, 65, 500, 3000] {
            // 端数の無い座標にして、同じ値をたくさん作る。
            let mut place = || rng.next_f64(-20.0, 20.0).round();
            let point = |_| Point2::new(place(), place());
            let boxes = (0..2 * count).map(point).collect::<Vec<_>>();
            let boxes = boxes.chunks(2).map(|c| Aabb::new(c[0], c[1]));
            let items: Vec<_> = boxes.zip(0..).collect();
            let tree = Tree::new(items.clone());

            let mut sorted = items;
            sorted.sort_by(|a, b| a.0.center().x.total_cmp(&b.0.center().x));
            let strip = FAN * sorted.len().div_ceil(FAN).isqrt().max(1);
            for strip in sorted.chunks_mut(strip) {
                strip.sort_by(|a, b| a.0.center().y.total_cmp(&b.0.center().y));
            }
            assert_eq!(tree.items, sorted, "{count} 個");
        }
    }
}
