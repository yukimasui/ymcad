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
use crate::geom::{Aabb, Vec2};

/// 端どうしでつながった線の長さが、すき間とみなす幅のこの倍（囲まれた所の差し渡しの 1/20）より短ければ、間仕切りとは
/// みなさない。短い印や、破線を 1 本ずつ描いたもの。
const LEAST_RUN: f64 = 10.0;

/// 線の向いている先と、すき間の向きの開きの余弦の下限（60 度）。壁に沿って離して引いた線の端は、ほぼ 90 度になる。
const LEAST_AHEAD: f64 = 0.5;

/// 短いすき間 1 つ。
struct Bridge {
    /// すき間の両がわの散歩。
    walks: [usize; 2],
    gap: Gap,
}

/// 1 回探す間に覚えておくこと。
#[derive(Default)]
struct Seen {
    /// すき間のある端の、節の番号の組。向かい合った 2 つの端のすき間を、両方の端から 2 つに数えない。
    ends: HashSet<(usize, usize)>,
    /// 端の開いた線か。
    loose: HashMap<usize, bool>,
}

impl Finder<'_> {
    /// 行き止まりに着いた辺。
    pub(super) fn dead_ends(&self, steps: &[Step]) -> Vec<Step> {
        let next = steps.iter().cycle().skip(1);
        let turns_back = |(s, next): &(&Step, &Step)| self.back(**s) == Some(**next);
        let ends = steps.iter().zip(next).filter(turns_back);
        ends.map(|(s, _)| *s).collect()
    }

    /// `outer` の中の、つなげば所が分かれるすき間。広い順。島まで見つけた後に呼ぶ。
    pub(super) fn near_misses(&mut self, outer: &Ring) -> Vec<Gap> {
        let limit = NEAR_MISS_RATIO * outer.bounds.size().len();
        let mut bridges = Vec::new();
        let mut seen = Seen::default();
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
                bridges.extend(self.bridge_from(*end, own, limit, &mut seen));
            }
        }
        let mut gaps = on_loops(bridges);
        gaps.sort_by(|a, b| b.width().total_cmp(&a.width()));
        gaps
    }

    /// 散歩 `own` の行き止まり `end` の先にある、短いすき間。
    fn bridge_from(
        &mut self,
        end: Step,
        own: usize,
        limit: f64,
        seen: &mut Seen,
    ) -> Option<Bridge> {
        let lines = self.lines;
        let side = usize::from(end.forward);
        if links::run_length(lines, end.curve, side) < LEAST_RUN * limit {
            return None;
        }
        let gap = links::near(lines, end.curve, side, limit)?.gap;
        let across = (gap.to - gap.from).normalized()?;
        let ahead = -self.heading(self.back(end)?);
        if ahead.dot(across) < LEAST_AHEAD || self.is_beside(end.curve, limit, &mut seen.loose) {
            return None;
        }
        let to = self.facing_at(gap, -across)?;
        let nodes = (self.target(end)?, self.source(to));
        // 節は、つながる幅の中でまとめてあるので、線の端から少しずれていてよい。
        let is_end = self.net.place(nodes.1).dist(gap.to) <= 4.0 * lines.join;
        if is_end
            && !seen
                .ends
                .insert((nodes.0.min(nodes.1), nodes.0.max(nodes.1)))
        {
            return None;
        }
        let walks = [own, self.walk_through(to)?];
        self.visited.get(walks[1]).filter(|v| **v)?;
        Some(Bridge { walks, gap })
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

/// 輪の上にあるすき間。先が行き止まりになるものを、無くなるまで外す。
fn on_loops(bridges: Vec<Bridge>) -> Vec<Gap> {
    let mut at: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, bridge) in bridges.iter().enumerate() {
        for walk in bridge.walks {
            at.entry(walk).or_default().push(i);
        }
    }
    let mut ways: HashMap<usize, usize> = at.iter().map(|(w, all)| (*w, all.len())).collect();
    let mut dead: Vec<usize> = ways
        .iter()
        .filter(|(_, n)| **n == 1)
        .map(|(w, _)| *w)
        .collect();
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
    let kept = bridges.into_iter().zip(is_kept).filter(|(_, kept)| *kept);
    kept.map(|(b, _)| b.gap).collect()
}
