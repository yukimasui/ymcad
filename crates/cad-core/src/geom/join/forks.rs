//! 線の端が 3 つ以上集まる所で、つながる相手が決まるもの。
//!
//! 輪が閉じる所を先に、残りはまっすぐ続く 2 本をつなぐ。輪は、ほかの集まる所を**まっすぐ通り抜けて**戻って
//! くるものも探す（仕切りの当たった所で切れている壁も、1 本の壁として回る）。集まる所を順に片付けると、
//! 通り抜けられるのは先に片付けた所だけになり、並び順で答えが変わる。

use std::collections::HashMap;

use super::reach::Ends;
use super::{merged, reversed};

/// まっすぐ続く相手を探す、1 か所に集まる端の数の上限。2 本ずつ比べる。
const MAX_FORK: usize = 64;

/// まっすぐ進んでたどれる、線の並び。
struct Trail {
    /// 線ごとの、入る端と出る端。
    legs: Vec<(usize, usize)>,
    /// 終わりが始まりへまっすぐ続くか。
    is_loop: bool,
}

/// 同じ所へ戻ってくる、並びの `from..to`。
struct Ring {
    length: f64,
    fork: usize,
    from: usize,
    to: usize,
}

impl Ends<'_> {
    /// 端の集まる所 `forks` の中で、相手が決まるものをつなぐ。
    pub(super) fn tie_forks(&mut self, forks: &[Vec<usize>], near: f64) {
        let mut fork_of = vec![None; self.links.len()];
        for (k, fork) in forks.iter().enumerate() {
            for e in fork {
                fork_of[*e] = Some(k);
            }
        }
        let onward = self.onward(forks, near);
        for trail in self.trails(&onward) {
            self.follow(&trail, &fork_of, near);
        }
    }

    /// まっすぐ（同じ円の上を）続く相手。2 つ以上あるなら決めない。
    fn onward(&self, forks: &[Vec<usize>], near: f64) -> Vec<Option<usize>> {
        let mut found = vec![None; self.links.len()];
        for fork in forks.iter().filter(|f| f.len() <= MAX_FORK) {
            let mut pairs = Vec::new();
            for (k, a) in fork.iter().enumerate() {
                for b in &fork[k + 1..] {
                    if merged(&self.tip(*a), &reversed(&self.tip(*b)), near).is_some() {
                        pairs.push((*a, *b));
                    }
                }
            }
            let count = |e: usize| pairs.iter().filter(|(a, b)| *a == e || *b == e).count();
            for (a, b) in &pairs {
                if count(*a) == 1 && count(*b) == 1 {
                    found[*a] = Some(*b);
                    found[*b] = Some(*a);
                }
            }
        }
        found
    }

    /// 端の空いている線を、`onward` でたどれるだけ並べる。どの線も 1 つの並びにだけ入る。
    fn trails(&self, onward: &[Option<usize>]) -> Vec<Trail> {
        let mut seen = vec![false; self.links.len()];
        let mut trails = Vec::new();
        // 続きの無い端から始める。それで残るのは、終わりの無い並びだけ。
        let dead_ends = (0..onward.len()).filter(|e| onward[*e].is_none());
        for start in dead_ends.chain(0..onward.len()) {
            if seen[start] || self.links[start].is_some() {
                continue;
            }
            let mut legs = Vec::new();
            let mut enter = start;
            let is_loop = loop {
                let exit = self.far[enter];
                (seen[enter], seen[exit]) = (true, true);
                legs.push((enter, exit));
                match onward[exit] {
                    None => break false,
                    Some(next) if next == start => break true,
                    Some(next) => enter = next,
                }
            };
            trails.push(Trail { legs, is_loop });
        }
        trails
    }

    /// 並びの中の輪を閉じ、残りをまっすぐつなぐ。
    fn follow(&mut self, trail: &Trail, fork_of: &[Option<usize>], near: f64) {
        let legs = &trail.legs;
        let n = legs.len();
        let mut used = vec![false; n];
        for ring in self.rings(trail, fork_of, near) {
            if (ring.from..ring.to).any(|k| used[k % n]) {
                continue;
            }
            for k in ring.from..ring.to {
                used[k % n] = true;
                if k > ring.from {
                    self.link(legs[(k - 1) % n].1, legs[k % n].0, 0.0);
                }
            }
            self.link(legs[ring.from % n].0, legs[(ring.to - 1) % n].1, 0.0);
        }
        for k in 1..n + usize::from(trail.is_loop) {
            let (a, b) = (legs[k - 1].1, legs[k % n].0);
            if self.links[a].is_none() && self.links[b].is_none() {
                self.link(a, b, 0.0);
            }
        }
    }

    /// 同じ集まる所へ戻ってくる所。重なり合うものは短いほうを採るので、短い順。
    fn rings(&self, trail: &Trail, fork_of: &[Option<usize>], near: f64) -> Vec<Ring> {
        let legs = &trail.legs;
        let n = legs.len();
        // 終わりの無い並びは 2 周ぶん見て、始めた所をまたぐ輪も見つける。
        let end = if trail.is_loop { 2 * n } else { n };
        let mut last = HashMap::new();
        let mut before = vec![0.0; end + 1];
        let mut rings = Vec::new();
        for k in 0..=end {
            let at = if k < end {
                legs[k % n].0
            } else {
                legs[(k - 1) % n].1
            };
            if k > 0 {
                before[k] = before[k - 1] + self.length[legs[(k - 1) % n].0];
            }
            let Some(fork) = fork_of[at] else {
                continue;
            };
            let Some(from) = last.insert(fork, k) else {
                continue;
            };
            // 全体をちょうど 1 周するものは、まっすぐつなげば閉じる。
            if !trail.is_loop || (from < n && k - from < n) {
                rings.push(Ring {
                    // 足す順で変わる端数で、順番が入れ替わらないように丸める。
                    length: ((before[k] - before[from]) / near).round(),
                    fork,
                    from,
                    to: k,
                });
            }
        }
        rings.sort_by(|a, b| a.length.total_cmp(&b.length).then(a.fork.cmp(&b.fork)));
        rings
    }
}
