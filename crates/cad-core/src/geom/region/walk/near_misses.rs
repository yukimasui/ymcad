//! 囲まれた所の中で、相手のすぐ手前で切れている線の端（ADR-0084 決定 5）。
//!
//! 間仕切りがわずかに届いていないと、2 つの部屋が 1 つの所として見つかる。縁は閉じているので、見つけた形だけでは
//! 気づけない。わざと離して描いた線（開いた扉・家具・短い印）は多いので、**つなげば所が 2 つに分かれる**すき間だけを
//! 選ぶ。
//!
//! 1 回の散歩で歩くのは、つながった線のひとかたまり。散歩を点、短いすき間を線とみなすと、すき間を全部つないだときに
//! 所が分かれるのは、輪ができるとき。片方だけ壁に付いた間仕切りは壁と同じ散歩なので、すき間 1 つで輪になる。両端とも
//! 離れた間仕切りは、2 つで輪になる。

use std::collections::{HashMap, HashSet};

use super::super::links;
use super::super::net::Step;
use super::super::ring::Ring;
use super::super::Gap;
use super::{Finder, Walk};
use crate::geom::tolerance::NEAR_MISS_RATIO;
use crate::geom::{Aabb, Point2, Vec2};

/// 端どうしでつながった線の長さが、すき間とみなす幅のこの倍（囲まれた所の差し渡しの 1/20）より短ければ、間仕切りとは
/// みなさない。短い印や、破線を 1 本ずつ描いたもの。
const LEAST_RUN: f64 = 10.0;

/// 線の向いている先と、すき間の向きの開きの余弦の下限（60 度）。壁に沿って離して引いた線の端は、ほぼ 90 度になる。
const LEAST_AHEAD: f64 = 0.5;

/// 1 つの所で答えるすき間の数の上限。これより多ければ、床の目地のように、わざと離して並べた模様とみなす。
///
/// 6 部屋に分ける間仕切りが、どれも両端とも届いていないとき（または 2 本線で片方が届いていないとき）で 10。
const MOST_GAPS: usize = 12;

/// 短いすき間 1 つ。
struct Bridge {
    /// すき間の両がわの散歩。
    walks: [usize; 2],
    /// 相手も線の端なら、両がわの節の番号。向かい合った 2 つの端のすき間を、両方の端から 2 つに数えないために使う。
    ends: Option<(usize, usize)>,
    gap: Gap,
}

impl Finder<'_> {
    /// 行き止まりに着いた辺。
    pub(super) fn dead_ends(&self, steps: &[Step]) -> Vec<Step> {
        let next = steps.iter().cycle().skip(1);
        let turns_back = |(s, next): &(&Step, &Step)| self.back(**s) == Some(**next);
        let ends = steps.iter().zip(next).filter(turns_back);
        ends.map(|(s, _)| *s).collect()
    }

    /// `outer` の中の、つなげば所が分かれるすき間。広い順。[`MOST_GAPS`] より多ければ空。島まで見つけた後に呼ぶ。
    pub(super) fn near_misses(&mut self, outer: &Ring) -> Vec<Gap> {
        #[cfg(test)]
        {
            self.faces.searched += 1;
        }
        let limit = NEAR_MISS_RATIO * outer.bounds.size().len();
        let mut bridges = Vec::new();
        let mut loops = Loops::default();
        // 端の開いた線か。
        let mut loose = HashMap::new();
        for own in 0..self.visited.len() {
            if !self.visited[own] {
                continue;
            }
            let Walk::Closed(rings) = &self.faces.walks[own] else {
                continue;
            };
            // 短い線は何万本もあるので、端を 1 つずつ調べる前に外す。
            if rings.length < LEAST_RUN * limit {
                continue;
            }
            let rings = rings.clone();
            for end in &rings.dead_ends {
                let from_end = self.bridges_from(*end, own, limit, &mut loose);
                if let Some(first) = from_end.first() {
                    loops.add(first);
                }
                // 選ぶすき間は、輪の数より少なくならない。多すぎると分かったら、残りは調べない。
                if loops.count > MOST_GAPS {
                    return Vec::new();
                }
                bridges.push(from_end);
            }
        }
        let mut gaps = choose(&bridges);
        if gaps.len() > MOST_GAPS {
            return Vec::new();
        }
        gaps.sort_by(|a, b| b.width().total_cmp(&a.width()));
        gaps
    }

    /// 散歩 `own` の行き止まり `end` の先にある、短いすき間。相手の散歩ごとに、いちばん狭いもの。狭い順。
    ///
    /// いちばん近いものだけでは足りない。すぐ横に柱があると、その角のほうが、先の壁より近いことがある。
    fn bridges_from(
        &mut self,
        end: Step,
        own: usize,
        limit: f64,
        loose: &mut HashMap<usize, bool>,
    ) -> Vec<Bridge> {
        let lines = self.lines;
        let side = usize::from(end.forward);
        let mut bridges: Vec<Bridge> = Vec::new();
        let (Some(back), Some(node)) = (self.back(end), self.target(end)) else {
            return bridges;
        };
        if !links::runs_for(lines, end.curve, side, LEAST_RUN * limit) {
            return bridges;
        }
        let from = self.net.place(node);
        let ahead = -self.heading(back);
        let is_ahead = |to: Point2, length: f64| ahead.dot(to - from) >= LEAST_AHEAD * length;
        let near = links::near(lines, end.curve, side, limit, &is_ahead);
        if near.is_empty() || self.is_beside(end.curve, limit, loose) {
            return bridges;
        }
        for link in near {
            let gap = link.gap;
            let to = (gap.from - gap.to).normalized();
            let to = to.and_then(|side| self.facing_at(gap, side));
            let Some((to, walk)) = to.and_then(|to| Some((to, self.walk_through(to)?))) else {
                continue;
            };
            let is_here = self.visited.get(walk).is_some_and(|v| *v);
            if !is_here || bridges.iter().any(|b| b.walks[1] == walk) {
                continue;
            }
            let other = self.source(to);
            // 節は、つながる幅の中でまとめてあるので、線の端から少しずれていてよい。
            let is_end = self.net.place(other).dist(gap.to) <= 4.0 * lines.join;
            bridges.push(Bridge {
                walks: [own, walk],
                ends: is_end.then_some((node.min(other), node.max(other))),
                gap,
            });
        }
        bridges
    }

    /// 線 `curve` が、壁のすぐそばに沿っているか。手すりのような線で、つないでも所を細く切り取るだけ。
    ///
    /// 端の開いた線は壁に数えない。二重の線で描いた間仕切りが、両方とも届いていないことがある。
    fn is_beside(&self, curve: usize, limit: f64, loose: &mut HashMap<usize, bool>) -> bool {
        let lines = self.lines;
        let length = lines.curves[curve].length;
        let mut is_loose = |i: usize| {
            let either = || links::is_loose(lines, i, 0) || links::is_loose(lines, i, 1);
            *loose.entry(i).or_insert_with(either)
        };
        [0.25, 0.5, 0.75].iter().all(|t| {
            let p = self.point(curve, t * length);
            let mut is_near = false;
            lines.near(Aabb::new(p, p).expanded(limit), false, |i| {
                // 二重に描かれた線も、そばの線ではない。
                let apart = lines.curves[i].blade.dist_to(p);
                is_near = is_near || (lines.join < apart && apart <= limit && !is_loose(i));
            });
            is_near
        })
    }

    /// すき間の相手の線の、`side` を左に見る辺。
    fn facing_at(&mut self, gap: Gap, side: Vec2) -> Option<Step> {
        let lines = self.lines;
        let mut near = Vec::new();
        let around = Aabb::new(gap.to, gap.to).expanded(lines.join);
        lines.near(around, false, |i| near.push(i));
        near.sort_unstable();
        let mut near = near.into_iter();
        let curve = near.find(|i| lines.curves[*i].blade.dist_to(gap.to) <= lines.join)?;
        self.step_facing(curve, gap.to, side)
    }
}

/// すき間を 1 つずつ足していったときの、輪の数。
#[derive(Default)]
struct Loops {
    /// 散歩 → つながった散歩。無ければ、それが代表。
    joined: HashMap<usize, usize>,
    /// もう足した、2 つの端の間のすき間。
    known: HashSet<(usize, usize)>,
    count: usize,
}

impl Loops {
    fn add(&mut self, bridge: &Bridge) {
        if bridge.ends.is_some_and(|ends| !self.known.insert(ends)) {
            return;
        }
        let [a, b] = bridge.walks.map(|walk| self.root(walk));
        if a == b {
            self.count += 1;
        } else {
            self.joined.insert(a, b);
        }
    }

    fn root(&mut self, walk: usize) -> usize {
        let mut root = walk;
        while let Some(next) = self.joined.get(&root) {
            root = *next;
        }
        // 次から近道する。
        if root != walk {
            self.joined.insert(walk, root);
        }
        root
    }
}

/// 端ごとに 1 つまで選んだ、輪の上にあるすき間。`ends` … 端ごとの、すき間の候補。狭い順。
///
/// まず、どの端もいちばん狭いものを試す。それで輪にならない端だけ、ほかの候補も試す。
fn choose(ends: &[Vec<Bridge>]) -> Vec<Gap> {
    let mut chosen: Vec<&Bridge> = ends.iter().filter_map(|b| b.first()).collect();
    let mut kept = on_loops(&chosen);
    let has_more = ends.iter().any(|b| b.len() > 1);
    if has_more && kept.contains(&false) {
        let mut was_kept = kept.iter();
        let tried = ends.iter().filter(|b| !b.is_empty()).map(|all| {
            let is_kept = was_kept.next().is_some_and(|k| *k);
            if is_kept {
                &all[..1]
            } else {
                &all[..]
            }
        });
        let tried: Vec<&[Bridge]> = tried.collect();
        let pool: Vec<&Bridge> = tried.iter().copied().flatten().collect();
        let mut on_loop = on_loops(&pool).into_iter();
        let narrowest = tried.iter().filter_map(|all| {
            let on_loop: Vec<bool> = on_loop.by_ref().take(all.len()).collect();
            all.iter().zip(on_loop).find(|(_, k)| *k).map(|(b, _)| b)
        });
        chosen = narrowest.collect();
        kept = on_loops(&chosen);
    }
    let mut told = HashSet::new();
    let kept = chosen.into_iter().zip(kept).filter(|(_, kept)| *kept);
    let once = kept.filter(|(b, _)| b.ends.is_none_or(|e| told.insert(e)));
    once.map(|(b, _)| b.gap).collect()
}

/// それぞれのすき間が、輪の上にあるか。先が行き止まりになるものを、無くなるまで外す。同じ 2 つの端の間のものは、
/// 1 つとみなす。
fn on_loops(bridges: &[&Bridge]) -> Vec<bool> {
    let mut first: HashMap<(usize, usize), usize> = HashMap::new();
    let same: Vec<usize> = bridges
        .iter()
        .enumerate()
        .map(|(i, b)| b.ends.map_or(i, |e| *first.entry(e).or_insert(i)))
        .collect();
    let mut at: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, bridge) in bridges.iter().enumerate().filter(|(i, _)| same[*i] == *i) {
        for walk in bridge.walks {
            at.entry(walk).or_default().push(i);
        }
    }
    let mut ways: HashMap<usize, usize> = at.iter().map(|(w, all)| (*w, all.len())).collect();
    let single = ways.iter().filter(|(_, n)| **n == 1);
    let mut dead: Vec<usize> = single.map(|(w, _)| *w).collect();
    let mut is_kept = vec![true; bridges.len()];
    while let Some(walk) = dead.pop() {
        let Some(last) = at[&walk].iter().copied().find(|i| is_kept[*i]) else {
            continue;
        };
        is_kept[last] = false;
        for walk in bridges[last].walks {
            let left = ways.entry(walk).or_default();
            *left -= 1;
            if *left == 1 {
                dead.push(walk);
            }
        }
    }
    same.into_iter().map(|i| is_kept[i]).collect()
}
