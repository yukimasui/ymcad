//! どの端とどの端をつなぐか。
//!
//! 端には番号を付ける。`2 * i` が `i` 番目の線の始まり、`2 * i + 1` が終わり。`端 ^ 1` は同じ線の反対の端。

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::overlap::{doubles_back, tree_of};
use super::{around, merged, reversed, Strand};
use crate::geom::{Gap, Point2};

/// 開いた線が閉じかけているとみなす、すき間の長さに対する割合。
///
/// 許すすき間の中でも、線の長さの半分より離れた両端はつながない（まっすぐな線 1 本が、行って戻る形に
/// なる）。離れている所として知らせるのは、この割合まで。コの字の口まで「離れている」と言わない。
const NEARLY_CLOSED: f64 = 0.05;

/// まっすぐ続く相手を探す、1 か所に集まる端の数の上限。2 本ずつ比べる。
const MAX_FORK: usize = 64;

/// 線の端と、つないだ所。
#[derive(Debug)]
pub(super) struct Ends<'a> {
    strands: &'a [Strand],
    at: Vec<Point2>,
    links: Vec<Option<usize>>,
    /// つないだ後の 1 本の、反対の端。端に出ている番号だけが正しい。
    far: Vec<usize>,
    /// つないだ後の 1 本の長さ。端に出ている番号だけが正しい。
    length: Vec<f64>,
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
        Self {
            strands,
            links: vec![None; at.len()],
            far: (0..at.len()).map(|e| e ^ 1).collect(),
            length: strands.iter().flat_map(|s| [s.length(); 2]).collect(),
            at,
        }
    }

    pub(super) fn tie(mut self, near: f64, gap: f64) -> Ties {
        let forks = self.tie_touching(near);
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

    /// 触れている端をつなぐ。どれとつなぐか決まらない所の端の組を返す。
    fn tie_touching(&mut self, near: f64) -> Vec<Vec<usize>> {
        let tree = tree_of(self.at.iter().copied().enumerate());
        let mut taken = vec![false; self.at.len()];
        let mut forks = Vec::new();
        for first in 0..self.at.len() {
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
                _ => forks.push(met),
            }
        }
        // 閉じた線のつなぎ目に、別の線の端が触れているだけなら、輪のほうは閉じられる。
        for fork in &forks {
            for e in fork {
                let other = self.far[*e];
                let is_open = self.links[*e].is_none() && self.links[other].is_none();
                if is_open && *e < other && fork.contains(&other) {
                    self.link(*e, other, 0.0);
                }
            }
            self.go_straight(fork, near);
        }
        forks
    }

    /// 線が集まる所でも、まっすぐ（同じ円の上を）続く 2 本はつなぐ。壁の途中に別の壁が当たっている所で
    /// 切れた線が、1 本に戻る。
    fn go_straight(&mut self, fork: &[usize], near: f64) {
        if fork.len() > MAX_FORK {
            return;
        }
        for (k, a) in fork.iter().enumerate() {
            for b in &fork[k + 1..] {
                let is_free = self.links[*a].is_none() && self.links[*b].is_none();
                let tip = |e: usize| self.strands[e / 2].tip(e % 2);
                if is_free && merged(&tip(*a), &reversed(&tip(*b)), near).is_some() {
                    self.link(*a, *b, 0.0);
                }
            }
        }
    }

    fn turns_back(&self, a: usize, b: usize, near: f64) -> bool {
        let tip = |e: usize| self.strands[e / 2].tip(e % 2);
        doubles_back(&tip(a), &reversed(&tip(b)), near)
    }

    fn link(&mut self, a: usize, b: usize, width: f64) {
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

    /// 端 `a` と `b` をつないでよいか。
    fn may_link(&self, a: usize, b: usize, width: f64) -> bool {
        a != b && self.links[b].is_none() && (self.far[a] != b || width < 0.5 * self.length[a])
    }

    /// 離れた端を、近いものどうしからつなぐ。`gap` より先は、つないだとしたらの続きを `apart` に数えるだけ。
    ///
    /// 近い順なので、`gap` をいちばん広いすき間にして呼び直しても、同じ順につながる。
    fn tie_apart(&mut self, in_fork: &[bool], gap: f64, ties: &mut Ties) {
        let is_live = |links: &[Option<usize>], e: usize| links[e].is_none() && !in_fork[e];
        let mut live: Vec<usize> = (0..self.at.len())
            .filter(|e| is_live(&self.links, *e))
            .collect();
        let mut tree = tree_of(live.iter().map(|e| (*e, self.at[*e])));
        let mut queue: BinaryHeap<Reverse<(u64, usize, usize)>> = BinaryHeap::new();
        let mut waiting: Vec<usize> = live.clone();
        let mut held = None;
        let mut left = live.len();
        loop {
            for e in waiting.drain(..) {
                let mut best: Option<(f64, usize)> = None;
                tree.nearest(self.at[e], |other| {
                    let width = self.at[e].dist(self.at[other]);
                    if !self.may_link(e, other, width) {
                        return None;
                    }
                    if best.is_none_or(|(d, _)| width < d) {
                        best = Some((width, other));
                    }
                    Some(width)
                });
                if let Some((width, other)) = best {
                    // 0 以上の数は、ビットの並びの順が大きさの順と同じ。
                    queue.push(Reverse((width.to_bits(), e, other)));
                }
            }
            let Some(Reverse((width, a, b))) = queue.pop() else {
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
            if width <= gap {
                ties.bridged.push(between);
            } else {
                held.get_or_insert_with(|| self.links.clone());
                let closes = self.far[a] == b;
                if !closes || width <= NEARLY_CLOSED * self.length[a] {
                    ties.apart.push(between);
                }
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
