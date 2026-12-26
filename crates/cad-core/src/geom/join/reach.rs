//! どの端とどの端をつなぐか。
//!
//! 端には番号を付ける。`2 * i` が `i` 番目の線の始まり、`2 * i + 1` が終わり。`端 ^ 1` は同じ線の反対の端。

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::overlap::{doubles_back, tree_of};
use super::{around, reversed, Allowance, Strand};
use crate::geom::{Gap, Point2, Segment};

/// わずかに離れているとみなす、すき間の、つないだ後の長さに対する割合。
///
/// 2 本の線なら、どちらも短いほうの長さとして数えるので、短いほうの 1/10 まで。描き損じや丸めのすき間は、線の
/// 長さの 1/100 も無い。いっぽう仕切りの先と隣の壁の先、扉の開口は、短いほうの線の 1/10 より広いのがふつう。
/// これより広い所は、数えも案内もせず、幅を決めて許したときだけつなぐ（ADR-0087）。
const SLIGHT: f64 = 0.05;

/// 線の端と、つないだ所。
#[derive(Debug)]
pub(super) struct Ends<'a> {
    strands: &'a [Strand],
    at: Vec<Point2>,
    /// 端を、左下から並べた順位。同じくらい良い相手は、番号でなくこれで決める。番号は図形の並び順で変わる。
    rank: Vec<usize>,
    pub(super) links: Vec<Option<usize>>,
    /// つないだ後の 1 本の、反対の端。端に出ている番号だけが正しい。
    pub(super) far: Vec<usize>,
    /// つないだ後の 1 本の長さ。端に出ている番号だけが正しい。
    pub(super) length: Vec<f64>,
}

/// どの端とどの端がつながったか。
#[derive(Debug, Default)]
pub(super) struct Ties {
    pub(super) links: Vec<Option<usize>>,
    pub(super) bridged: Vec<Gap>,
    pub(super) apart: Vec<Gap>,
    pub(super) forks: Vec<Point2>,
}

impl<'a> Ends<'a> {
    pub(super) fn new(strands: &'a [Strand]) -> Self {
        let at: Vec<Point2> = strands.iter().flat_map(Strand::ends).collect();
        let mut order: Vec<usize> = (0..at.len()).collect();
        order.sort_by(|a, b| {
            let (p, q) = (at[*a], at[*b]);
            p.x.total_cmp(&q.x).then(p.y.total_cmp(&q.y))
        });
        let mut rank = vec![0; at.len()];
        for (k, e) in order.into_iter().enumerate() {
            rank[e] = k;
        }
        Self {
            rank,
            strands,
            links: vec![None; at.len()],
            far: (0..at.len()).map(|e| e ^ 1).collect(),
            length: strands.iter().flat_map(|s| [s.length(); 2]).collect(),
            at,
        }
    }

    pub(super) fn tie(mut self, near: f64, gap: Allowance) -> Ties {
        let forks = self.tie_touching(near);
        self.tie_forks(&forks, near);
        let in_fork: Vec<bool> = {
            let mut marked = vec![false; self.at.len()];
            for e in forks.iter().flatten() {
                marked[*e] = true;
            }
            marked
        };
        let mut ties = Ties {
            forks: forks
                .iter()
                .filter(|f| f.iter().any(|e| self.links[*e].is_none()))
                .map(|f| self.at[f[0]])
                .collect(),
            ..Ties::default()
        };
        self.tie_apart(&in_fork, gap, &mut ties);
        ties
    }

    /// 番号を、順位の順に並べる。
    fn in_rank_order(&self, mut ends: Vec<usize>) -> Vec<usize> {
        ends.sort_unstable_by_key(|e| self.rank[*e]);
        ends
    }

    /// 端 `e` を終わりにした、端の区間。
    pub(super) fn tip(&self, e: usize) -> Segment {
        self.strands[e / 2].tip(e % 2)
    }

    /// 端がちょうど 2 つ触れている所をつなぐ。それより多く集まる所の端の組を返す。組も、組の中も、順位の順。
    fn tie_touching(&mut self, near: f64) -> Vec<Vec<usize>> {
        let tree = tree_of(self.at.iter().copied().enumerate());
        let mut taken = vec![false; self.at.len()];
        let mut forks = Vec::new();
        for first in self.in_rank_order((0..self.at.len()).collect()) {
            if taken[first] {
                continue;
            }
            let here = around(self.at[first], near);
            let mut met = Vec::new();
            tree.visit(
                |b| b.intersects(&here),
                |e| {
                    if !taken[e] && self.at[e].dist(self.at[first]) <= near {
                        taken[e] = true;
                        met.push(e);
                    }
                },
            );
            match met[..] {
                [_] => {}
                [a, b] if !self.turns_back(a, b, near) => self.link(a, b, 0.0),
                _ => forks.push(self.in_rank_order(met)),
            }
        }
        forks
    }

    fn turns_back(&self, a: usize, b: usize, near: f64) -> bool {
        doubles_back(&self.tip(a), &reversed(&self.tip(b)), near)
    }

    pub(super) fn link(&mut self, a: usize, b: usize, width: f64) {
        self.links[a] = Some(b);
        self.links[b] = Some(a);
        let (from, to) = (self.far[a], self.far[b]);
        if from == b {
            return;
        }
        let length = self.length[a] + self.length[b] + width;
        self.far[from] = to;
        self.far[to] = from;
        self.length[from] = length;
        self.length[to] = length;
    }

    /// 端 `a` と `b` をつないでよいか。両端の離れた線 1 本を閉じると、行って戻る形になる。
    fn may_link(&self, a: usize, b: usize, width: f64) -> bool {
        a != b && self.links[b].is_none() && (self.far[a] != b || width < 0.5 * self.length[a])
    }

    /// 離れた端を、近いものどうしからつなぐ。`gap` より先は、つないだとしたらの続きを `apart` に数えるだけ。
    ///
    /// 近い順なので、許す幅を `apart` のいちばん広い所まで広げて呼び直しても、同じ順につながる。
    fn tie_apart(&mut self, in_fork: &[bool], gap: Allowance, ties: &mut Ties) {
        let is_live = |links: &[Option<usize>], e: usize| links[e].is_none() && !in_fork[e];
        let mut live: Vec<usize> = (0..self.at.len())
            .filter(|e| is_live(&self.links, *e))
            .collect();
        // 木の中の並びも、図形の並び順によらなくなる。同じ幅の相手が 2 つあれば、木で先に見るほうにする。
        live = self.in_rank_order(live);
        // わずかに離れているかは、触れている所をつないだだけの長さで決める。途中の長さで決めると、つなぐ順で変わる。
        let (first_far, first_length) = (self.far.clone(), self.length.clone());
        let slight = |a: usize, b: usize| {
            let whole = if first_far[a] == b {
                first_length[a]
            } else {
                2.0 * first_length[a].min(first_length[b])
            };
            SLIGHT * whole
        };
        let mut tree = tree_of(live.iter().map(|e| (*e, self.at[*e])));
        let mut queue: BinaryHeap<Reverse<(u64, usize, usize, usize)>> = BinaryHeap::new();
        let mut waiting: Vec<usize> = live.clone();
        let mut held = None;
        let mut left = live.len();
        loop {
            for e in waiting.drain(..) {
                // これより遠くに相手はいない。
                let limit = gap.any.max(2.0 * SLIGHT * first_length[e]);
                let mut best: Option<(f64, usize)> = None;
                tree.nearest(self.at[e], |other| {
                    let width = self.at[e].dist(self.at[other]);
                    let is_partner =
                        self.may_link(e, other, width) && width <= gap.any.max(slight(e, other));
                    if is_partner && best.is_none_or(|(least, _)| width < least) {
                        best = Some((width, other));
                    }
                    // ちょうどの幅の相手も含める。
                    Some(best.map_or(limit, |(least, _)| least).next_up())
                });
                if let Some((width, other)) = best {
                    // 0 以上の数は、ビットの並びの順が大きさの順と同じ。
                    queue.push(Reverse((width.to_bits(), self.rank[e], e, other)));
                }
            }
            let Some(Reverse((width, _, a, b))) = queue.pop() else {
                break;
            };
            let width = f64::from_bits(width);
            if self.links[a].is_some() {
                continue;
            }
            if !self.may_link(a, b, width) {
                waiting.push(a);
                continue;
            }
            let between = Gap {
                from: self.at[a],
                to: self.at[b],
            };
            if width <= gap.slight {
                ties.bridged.push(between);
            } else {
                held.get_or_insert_with(|| self.links.clone());
                ties.apart.push(between);
            }
            self.link(a, b, width);
            left -= 2;
            if left * 2 < live.len() {
                live.retain(|e| is_live(&self.links, *e));
                tree = tree_of(live.iter().map(|e| (*e, self.at[*e])));
            }
        }
        ties.links = held.unwrap_or_else(|| std::mem::take(&mut self.links));
    }
}
