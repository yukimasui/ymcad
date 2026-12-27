//! 開いた端から、いちばん近い相手へのつなぎ。

use std::cell::{Cell, OnceCell};

use super::{overlaps, Curve, Gap, Lines};
use crate::geom::trim::meet::{along, is_on, Blade};
use crate::geom::{Aabb, Point2, Segment, Vec2};

/// 線を伝って行ける相手は、伝う道のりがつなぎの何倍より長ければ相手にするか。
///
/// はみ出した線の端から、その線が出てきた壁へ戻るつなぎや、角の手前の辺へ近道するつなぎは、
/// 囲まれた所を欠けさせるだけで何も閉じない。
const DETOUR: f64 = 2.5;

/// 1 つの端に届いている線を覚える上限。これより多ければ枝分かれと分かれば足りる。
const FEW: usize = 64;

/// 端から線を伝って戻るときに、たどる本数の上限。
const CHAIN: usize = 64;

/// [`near`] が返すつなぎの数の上限。
const MOST_NEAR: usize = 16;

/// 枝分かれの先へまっすぐ続くとみなす、向きの開きの余弦の下限（およそ 8 度）。
const STRAIGHT: f64 = 0.99;

/// 開いた端 1 つのつなぎ。
#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub(super) gap: Gap,
    pub(super) length: f64,
}

/// 開いた端ごとに 1 本。短い順。
pub(super) fn find(index: &Lines) -> Vec<Link> {
    let around: Vec<[Option<Around>; 2]> = (0..index.curves.len())
        .map(|i| {
            let ends = index.curves[i].ends();
            ends.map_or([None, None], |ends| {
                ends.map(|p| Some(Around::new(index, i, p)))
            })
        })
        .collect();
    let is_loose = |a: &Option<Around>| a.as_ref().is_some_and(Around::is_loose);
    let loose: Vec<[bool; 2]> = around
        .iter()
        .map(|[a, b]| [is_loose(a), is_loose(b)])
        .collect();
    let mut links: Vec<Link> = Vec::new();
    for (i, curve) in index.curves.iter().enumerate() {
        let Blade::Segment(s) = &curve.blade else {
            continue;
        };
        for (side, around) in around[i].iter().enumerate() {
            // 重なった線の端は、代表の 1 本だけから探す。
            if around.as_ref().is_some_and(|a| a.is_loose() && a.leads) {
                let is_loose = |j: usize, side: usize| loose[j][side];
                links.extend(nearest(index, &is_loose, i, s, side));
            }
        }
    }
    links.sort_by(|a, b| a.length.total_cmp(&b.length));
    links
}

/// 線の端に届いている、ほかの線。
///
/// 同じ線が二重に描かれていると、複製も端に届いている。その端がどこかへ続いているかは、届いている線の
/// 数ではなく、端から出る向きが 1 通りより多いかで決まる。
struct Around {
    /// 届いている線。複製も入る。
    touching: Vec<usize>,
    /// 端から自分と違う向きへ出る線。違う向きのものを 2 本まで。同じ所を走るものは、長いほうで代表する。
    ways: Vec<usize>,
    /// 自分と同じ所を走る線の中で、代表か（いちばん長いもの。同じ長さなら番号の若いほう）。
    leads: bool,
}

impl Around {
    /// `i` 番の線の端 `p` のまわり。
    fn new(index: &Lines, i: usize, p: Point2) -> Self {
        let mut around = Self {
            touching: Vec::new(),
            ways: Vec::new(),
            leads: true,
        };
        let is_longer = |a: usize, b: usize| {
            let (la, lb) = (index.curves[a].length, index.curves[b].length);
            la.total_cmp(&lb).then(b.cmp(&a)).is_gt()
        };
        let bounds = Aabb::new(p, p).expanded(index.join);
        // 枝分かれと分かり、覚える分もそろったら、残りは見ない。1 点に何千本も集まる図面がある。
        let is_done = Cell::new(false);
        let reaches = |b: &Aabb| !is_done.get() && overlaps(b, &bounds);
        index.visit(reaches, false, |j| {
            if is_done.get() || j == i || index.curves[j].blade.dist_to(p) > index.join {
                return;
            }
            if around.touching.len() < FEW && !around.touching.contains(&j) {
                around.touching.push(j);
            }
            if runs_along(index, i, j, p) {
                around.leads &= is_longer(i, j);
            } else if let Some(way) = around
                .ways
                .iter_mut()
                .find(|w| **w == j || runs_along(index, **w, j, p))
            {
                if is_longer(j, *way) {
                    *way = j;
                }
            } else if around.ways.len() < 2 {
                around.ways.push(j);
            }
            is_done.set(around.ways.len() == 2 && around.touching.len() == FEW);
        });
        around
    }

    /// どこへも続いていない端か。
    fn is_loose(&self) -> bool {
        self.ways.is_empty()
    }
}

/// `p` に端がある 2 本の線が、`p` から同じ所を走るか。
fn runs_along(index: &Lines, i: usize, j: usize, p: Point2) -> bool {
    let (a, b) = (&index.curves[i], &index.curves[j]);
    let starts_here = |c: &Curve| {
        let ends = c.ends();
        ends.is_some_and(|ends| ends.iter().any(|e| e.dist(p) <= index.join))
    };
    let (short, long) = if a.length <= b.length { (a, b) } else { (b, a) };
    let Blade::Segment(s) = &short.blade else {
        return false;
    };
    // 端のほかに 2 か所で重なれば、同じ直線か同じ円の上にある。
    let on_long = |at: &Point2| long.blade.dist_to(*at) <= index.join;
    starts_here(a) && starts_here(b) && [s.start(), s.midpoint(), s.end()].iter().all(on_long)
}

/// 開いていると分かっている `own` 番の線の `side` 側（0 = 始点）の端から、幅 `limit` までのつなぎを、相手の線ごとに。
/// 近いものから [`MOST_NEAR`] 本まで、短い順。図面の線だけを見る。`is_ahead` … 相手の点と幅から、相手にしてよいか。
pub(super) fn near(
    index: &Lines,
    own: usize,
    side: usize,
    limit: f64,
    is_ahead: &dyn Fn(Point2, f64) -> bool,
) -> Vec<Link> {
    let Blade::Segment(s) = &index.curves[own].blade else {
        return Vec::new();
    };
    let is_loose = |j: usize, side: usize| is_loose(index, j, side);
    let end = OpenEnd::new(index, &is_loose, own, s, side);
    let mut found: Vec<Link> = Vec::new();
    let mut consider = |j: usize| {
        let link = end.link_to(j, |to, length| length <= limit && is_ahead(to, length))?;
        let after = found.partition_point(|l| l.length <= link.length);
        found.insert(after, link);
        found.truncate(MOST_NEAR);
        // そろったら、いちばん遠いものより先は見ない。
        found.get(MOST_NEAR - 1).map(|l| l.length)
    };
    index.xlines.iter().for_each(|j| {
        consider(*j);
    });
    index.tree.nearest_within(end.from, limit, consider);
    found
}

/// `i` 番の線の `side` 側（0 = 始点）の端に、ほかの線が届いていないか。
pub(super) fn is_loose(index: &Lines, i: usize, side: usize) -> bool {
    let ends = index.curves[i].ends();
    ends.is_some_and(|ends| Around::new(index, i, ends[side]).is_loose())
}

/// `own` 番の線の `side` 側の端から反対へ、端どうしでつながっている線をたどった長さが、`least` 以上あるか。
///
/// 枝分かれの先は、まっすぐ続く線だけをたどる。T 字の所で線を分けて描いた間仕切りを、短い線とみなさないように。
pub(super) fn runs_for(index: &Lines, own: usize, side: usize, least: f64) -> bool {
    let (mut at, mut side) = (own, 1 - side);
    let mut path = 0.0;
    for _ in 0..CHAIN {
        path += index.curves[at].length;
        if path >= least {
            return true;
        }
        match onward(index, at, side) {
            Some((next, entered)) if next != own => (at, side) = (next, 1 - entered),
            _ => return false,
        }
    }
    false
}

/// `i` 番の線の `side` 側の端から続く線と、その入った側。1 本だけなら折れていてもよい。枝分かれなら、まっすぐ続く線の
/// うち、いちばん長いもの。
fn onward(index: &Lines, i: usize, side: usize) -> Option<(usize, usize)> {
    let joint = index.curves[i].ends()?[side];
    let entry = |j: usize| {
        let ends = index.curves[j].ends()?;
        let side = ends.iter().position(|e| e.dist(joint) <= index.join)?;
        Some((j, side))
    };
    let around = Around::new(index, i, joint);
    if let Some(only) = Some(&around.ways).filter(|w| w.len() == 1) {
        if let Some(found) = entry(only[0]) {
            return Some(found);
        }
    }
    let into = leaving(index, i, side)?;
    let goes_on = |(j, side): &(usize, usize)| {
        leaving(index, *j, *side).is_some_and(|out| -out.dot(into) >= STRAIGHT)
    };
    let next = around.touching.iter().filter_map(|j| entry(*j));
    let length = |j: usize| index.curves[j].length;
    next.filter(goes_on)
        .max_by(|a, b| length(a.0).total_cmp(&length(b.0)))
}

/// `i` 番の線の `side` 側の端から、線の中へ進む向き。
fn leaving(index: &Lines, i: usize, side: usize) -> Option<Vec2> {
    let Blade::Segment(s) = &index.curves[i].blade else {
        return None;
    };
    match side {
        0 => s.start_direction(),
        _ => s.end_direction().map(|d| -d),
    }
}

fn nearest(
    index: &Lines,
    is_loose: &dyn Fn(usize, usize) -> bool,
    own: usize,
    s: &Segment,
    side: usize,
) -> Option<Link> {
    let end = OpenEnd::new(index, is_loose, own, s, side);
    let mut best: Option<Link> = None;
    let mut consider = |j: usize| {
        let link = end.link_to(j, |_, _| true)?;
        if best.is_none_or(|b| link.length < b.length) {
            best = Some(link);
        }
        Some(link.length)
    };
    index.xlines.iter().for_each(|j| {
        consider(*j);
    });
    index.tree.nearest(end.from, consider);
    best
}

/// どこへも続いていない端。
struct OpenEnd<'a> {
    index: &'a Lines,
    is_loose: &'a dyn Fn(usize, usize) -> bool,
    own: usize,
    s: &'a Segment,
    side: usize,
    from: Point2,
    /// 端から線を伝って行ける相手（[`chain`]）。近くに何も無い端では、たどらない。
    chain: OnceCell<Vec<(usize, Point2, f64)>>,
}

impl<'a> OpenEnd<'a> {
    fn new(
        index: &'a Lines,
        is_loose: &'a dyn Fn(usize, usize) -> bool,
        own: usize,
        s: &'a Segment,
        side: usize,
    ) -> Self {
        Self {
            index,
            is_loose,
            own,
            s,
            side,
            from: [s.start(), s.end()][side],
            chain: OnceCell::new(),
        }
    }

    /// `j` 番の線へのつなぎ。相手にならなければ `None`。
    ///
    /// `accepts` … 相手の点と幅から、相手にしてよいか。残りの調べは重いので、先に聞く。
    fn link_to(&self, j: usize, accepts: impl Fn(Point2, f64) -> bool) -> Option<Link> {
        let (index, from, join) = (self.index, self.from, self.index.join);
        if j == self.own {
            return None;
        }
        let other = &index.curves[j];
        let to = other.closest_point(from);
        let length = from.dist(to);
        if length <= join || !accepts(to, length) {
            // 自分と同じ所を走る線か、相手にしない線。
            return None;
        }
        let is_loose_end = other.ends().is_some_and(|ends| {
            let mut ends = ends.iter().enumerate();
            ends.any(|(side, e)| e.dist(to) <= join && (self.is_loose)(j, side))
        });
        if !is_loose_end {
            // 円と円弧は 2 つに割ってある。片方だけを見ると、割る所の向きで答えが変わる。
            let parts = (j.saturating_sub(1)..index.drawn.min(j + 2))
                .filter(|k| index.curves[*k].whole == other.whole);
            let is_nearer = |k: usize| index.curves[k].closest_point(from).dist(from) < length;
            if parts.clone().any(is_nearer) {
                return None;
            }
            let chain = self
                .chain
                .get_or_init(|| chain(index, self.own, 1 - self.side));
            let detour = parts
                .map(|k| {
                    let by_chain = chain
                        .iter()
                        .filter(|(c, _, _)| *c == k)
                        .map(|(_, entry, path)| path + entry.dist(to));
                    let crossing = over_crossing(self.s, from, &index.curves[k], to, join);
                    by_chain.fold(crossing, f64::min)
                })
                .fold(f64::INFINITY, f64::min);
            if detour < DETOUR * length {
                return None;
            }
        }
        let gap = Gap { from, to };
        Some(Link { gap, length })
    }
}

/// 端 `from` から線 `s` を戻り、`other` との交点で乗り換えて `to` へ行く道のり。交わらなければ無限大。
fn over_crossing(s: &Segment, from: Point2, other: &Curve, to: Point2, join: f64) -> f64 {
    let Some(hits) = other.carrier.hits(&Blade::Segment(*s), join) else {
        // 同じ直線か円の上にある。離れていれば、`s` を戻っても `to` へは行けない。
        return if is_on(s, to, join) {
            (along(s, to) - along(s, from)).abs()
        } else {
            f64::INFINITY
        };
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
        let next = Around::new(index, at, joint);
        found.extend(next.touching.iter().map(|j| (*j, joint, path)));
        let [only] = next.ways[..] else { break };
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
