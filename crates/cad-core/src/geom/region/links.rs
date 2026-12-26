//! 開いた端から、いちばん近い相手へのつなぎ。

use super::{Curve, Gap, Lines};
use crate::geom::trim::meet::{along, is_on, Blade};
use crate::geom::{Aabb, Point2, Segment};

/// 線を伝って行ける相手は、伝う道のりがつなぎの何倍より長ければ相手にするか。
///
/// はみ出した線の端から、その線が出てきた壁へ戻るつなぎや、角の手前の辺へ近道するつなぎは、
/// 囲まれた所を欠けさせるだけで何も閉じない。
const DETOUR: f64 = 2.5;

/// 端から線を伝って戻るときに、たどる本数の上限。
const CHAIN: usize = 64;

/// 開いた端 1 つのつなぎ。
#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub(super) gap: Gap,
    pub(super) length: f64,
}

/// 開いた端ごとに 1 本。短い順。
pub(super) fn find(index: &Lines) -> Vec<Link> {
    let loose: Vec<[bool; 2]> = index
        .curves
        .iter()
        .enumerate()
        .map(|(i, c)| {
            c.ends()
                .map_or([false; 2], |ends| ends.map(|p| is_loose(index, i, p)))
        })
        .collect();
    let mut links: Vec<Link> = Vec::new();
    for (i, curve) in index.curves.iter().enumerate() {
        let Blade::Segment(s) = &curve.blade else {
            continue;
        };
        for side in 0..2 {
            if loose[i][side] {
                links.extend(nearest(index, &loose, i, s, side));
            }
        }
    }
    links.sort_by(|a, b| a.length.total_cmp(&b.length));
    links
}

/// `i` 番の線の端 `p` に、ほかの線がどれも届いていないか。
fn is_loose(index: &Lines, i: usize, p: Point2) -> bool {
    touching(index, i, p, 1).is_empty()
}

/// `p` に届いている、`i` 番でない線。`limit` 本まで。
fn touching(index: &Lines, i: usize, p: Point2, limit: usize) -> Vec<usize> {
    let join = index.join;
    let mut found = Vec::new();
    index.near(Aabb::new(p, p).expanded(join), false, |j| {
        if j != i
            && found.len() < limit
            && !found.contains(&j)
            && index.curves[j].blade.dist_to(p) <= join
        {
            found.push(j);
        }
    });
    found
}

fn nearest(
    index: &Lines,
    loose: &[[bool; 2]],
    own: usize,
    s: &Segment,
    side: usize,
) -> Option<Link> {
    let from = [s.start(), s.end()][side];
    let join = index.join;
    let chain = chain(index, own, 1 - side);
    let mut best: Option<Link> = None;
    let mut consider = |j: usize| {
        if j == own {
            return None;
        }
        let other = &index.curves[j];
        let to = other.closest_point(from);
        let length = from.dist(to);
        let is_loose_end = other.ends().is_some_and(|ends| {
            let ends = ends.iter().zip(loose[j]);
            ends.into_iter().any(|(e, l)| l && e.dist(to) <= join)
        });
        if !is_loose_end {
            // 円と円弧は 2 つに割ってある。片方だけを見ると、割る所の向きで答えが変わる。
            let parts = (j.saturating_sub(1)..index.drawn.min(j + 2))
                .filter(|k| index.curves[*k].whole == other.whole);
            let is_nearer = |k: usize| index.curves[k].closest_point(from).dist(from) < length;
            if parts.clone().any(is_nearer) {
                return None;
            }
            let detour = parts
                .map(|k| {
                    let by_chain = chain
                        .iter()
                        .filter(|(c, _, _)| *c == k)
                        .map(|(_, entry, path)| path + entry.dist(to));
                    by_chain.fold(over_crossing(s, from, &index.curves[k], to, join), f64::min)
                })
                .fold(f64::INFINITY, f64::min);
            if detour < DETOUR * length {
                return None;
            }
        }
        if best.is_none_or(|b| length < b.length) {
            best = Some(Link {
                gap: Gap { from, to },
                length,
            });
        }
        Some(length)
    };
    index.xlines.iter().for_each(|j| {
        consider(*j);
    });
    index.tree.nearest(from, consider);
    best.filter(|b| b.length > join)
}

/// 端 `from` から線 `s` を戻り、`other` との交点で乗り換えて `to` へ行く道のり。交わらなければ無限大。
fn over_crossing(s: &Segment, from: Point2, other: &Curve, to: Point2, join: f64) -> f64 {
    let Some(hits) = other.carrier.hits(&Blade::Segment(*s), join) else {
        return 0.0;
    };
    let on_both = |p: &Point2| match &other.blade {
        Blade::Segment(o) => is_on(o, *p, join) && is_on(s, *p, join),
        Blade::Xline(_) => is_on(s, *p, join),
    };
    hits.into_iter()
        .flatten()
        .filter(on_both)
        .map(|p| (along(s, p) - along(s, from)).abs() + p.dist(to))
        .fold(f64::INFINITY, f64::min)
}

/// `own` 番の線の `side` 側（0 = 始点）の端から、端どうしで 1 本ずつつながっている線をたどったもの。
/// 線の番号・入った所・そこまでの道のり。枝分かれで終わる（枝分かれした先の線は入れる）。
fn chain(index: &Lines, own: usize, side: usize) -> Vec<(usize, Point2, f64)> {
    let mut found = Vec::new();
    let (mut at, mut side) = (own, side);
    let mut path = 0.0;
    for _ in 0..CHAIN {
        let curve = &index.curves[at];
        let Some(ends) = curve.ends() else { break };
        let joint = ends[side];
        path += curve.length;
        let next = touching(index, at, joint, FEW);
        found.extend(next.iter().map(|j| (*j, joint, path)));
        let [only] = next[..] else { break };
        let Some(entered) = index.curves[only]
            .ends()
            .and_then(|ends| ends.iter().position(|e| e.dist(joint) <= index.join))
        else {
            break;
        };
        if only == own {
            break;
        }
        (at, side) = (only, 1 - entered);
    }
    found
}

/// 1 か所に集まる線を数える上限。これより多ければ枝分かれと分かれば足りる。
const FEW: usize = 8;
