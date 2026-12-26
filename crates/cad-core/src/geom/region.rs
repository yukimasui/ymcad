//! 点を囲む所を探す。塗る・面積を測る・輪をポリラインにする、の共通の土台。
//!
//! # 考え方
//!
//! 図形を線分・円弧・無限の線（[`Blade`]）に割って [`RegionIndex`] に並べておき、点から始めて
//! **要る所だけ**交点を求めながら輪をたどる。図面ぜんぶの交点を先に求めると、線の数の 2 乗になる。
//!
//! 1. 点から光線を出し、最初に当たる線から、囲まれた所をいつも左に見て歩く（交点では、いちばん左へ曲がる）
//! 2. 行きと帰りに 2 回通った線は、はみ出した枝か、島への橋なので捨てる。残りは 1 つの外側の輪と、島の輪になる
//! 3. 外側の輪の中にある図形を左から順に見て、まだ通っていなければ、その外まわりを歩いて島にする
//!
//! 端が開いている所は、下ごしらえで端ごとにいちばん近い相手への線（つなぎ）を 1 本ずつ用意しておき、
//! 許す幅までのものだけを線として扱う。囲まれていない理由（どのすき間か）も、同じつなぎで探す。

mod links;
mod ring;
#[cfg(test)]
mod tests;
mod tree;
mod walk;

use std::fmt;

use super::tolerance::{gt_len, len_tolerance};
use super::trim::meet::{blades, Blade, Carrier};
use super::{Aabb, Point2, Polyline, Segment};
use crate::entity::Geometry;

use links::Link;
use tree::Tree;
use walk::Finder;

/// 線がつながっているとみなす幅（座標の誤差の何倍か）。
///
/// 浅い角度の交点は、どちらの線の上で求めるかで、線に沿った向きに誤差が広がる。輪郭をずらすとき
/// （`offset/outline.rs`）に断片の端どうしをつなぐ幅と同じ。
const JOIN_SLACK: f64 = 1000.0;

/// 光線を出す向き。図面によくある角度を避ける。線の端をかすめて決められないときは次を試す。
const RAYS: [(f64, f64); 4] = [
    (0.927_1, 0.374_8),
    (-0.413_9, 0.910_3),
    (-0.781_7, -0.623_6),
    (0.284_3, -0.958_7),
];

/// 囲まれた所の形。どの輪も閉じていて、反時計回り。
#[derive(Clone, Debug, PartialEq)]
pub struct RegionShape {
    /// 外側の輪。
    pub outer: Polyline,
    /// 中の島（穴）。島の中にある図形は入れない。
    pub holes: Vec<Polyline>,
}

impl RegionShape {
    /// 島を除いた面積。
    #[must_use]
    pub fn area(&self) -> f64 {
        self.outer.area() - self.holes.iter().map(Polyline::area).sum::<f64>()
    }

    /// 外側の輪、島の順の輪。偶奇で塗ると、囲まれた所になる。
    #[must_use]
    pub fn into_loops(self) -> Vec<Polyline> {
        std::iter::once(self.outer).chain(self.holes).collect()
    }
}

/// 線が届いていない所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    /// 届いていない線の端。
    pub from: Point2,
    /// 届くはずだった相手（線の上の点か、ほかの線の端）。
    pub to: Point2,
}

impl Gap {
    /// すき間の幅。
    #[must_use]
    pub fn width(&self) -> f64 {
        self.from.dist(self.to)
    }
}

/// 囲まれた所が決まらない理由。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegionError {
    /// 点が線の上にあり、どちら側か決まらない。
    OnLine,
    /// 囲まれていない。
    Open {
        /// ここをつなげば囲まれる、というすき間。つなぎ方がいくつかあれば、いちばん広いすき間が
        /// いちばん狭くて済むものを選ぶ。どこをつないでも囲まれないなら `None`。
        gap: Option<Gap>,
    },
}

impl fmt::Display for RegionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OnLine => "線の上です。囲まれた所の中を指してください",
            Self::Open { gap: Some(_) } => "囲まれていません。線の間が開いています",
            Self::Open { gap: None } => "囲まれていません",
        })
    }
}

impl std::error::Error for RegionError {}

/// 割った線 1 本。円弧は半周まで。
#[derive(Clone, Copy, Debug)]
struct Curve {
    blade: Blade,
    carrier: Carrier,
    /// 無限の線では無限大。
    length: f64,
    bounds: Aabb,
    /// 同じ円弧を割ったものどうしで同じ番号。輪にするときに 1 つへ戻す。
    whole: usize,
}

impl Curve {
    /// 長さ 0 の線には無い。
    fn new(blade: Blade, whole: usize) -> Option<Self> {
        let (carrier, length, bounds) = match &blade {
            Blade::Segment(s) => (Carrier::of(s)?, s.length(), s.bbox()),
            Blade::Xline(x) => (
                Carrier::Line {
                    through: x.origin,
                    dir: x.direction,
                },
                f64::INFINITY,
                Aabb::UNBOUNDED,
            ),
        };
        Some(Self {
            blade,
            carrier,
            length,
            bounds,
            whole,
        })
    }

    /// 両端。無限の線には無い。
    fn ends(&self) -> Option<[Point2; 2]> {
        match &self.blade {
            Blade::Segment(s) => Some([s.start(), s.end()]),
            Blade::Xline(_) => None,
        }
    }

    fn closest_point(&self, p: Point2) -> Point2 {
        match &self.blade {
            Blade::Segment(s) => s.closest_point(p),
            Blade::Xline(x) => x.closest_point(p),
        }
    }
}

/// 囲まれた所を探すための下ごしらえ。図面が変わったときだけ作り直す。
///
/// 画面の側で `Document::revision()` をキーに持つ（`Document` には入れない）。
#[derive(Debug)]
pub struct RegionIndex {
    /// 図形の線、続けて短い順のつなぎ。
    curves: Vec<Curve>,
    /// `curves` のうち、図形の線の数。
    drawn: usize,
    tree: Tree,
    /// 無限の線の番号。範囲で絞れないので、いつも調べる。
    xlines: Vec<usize>,
    /// 左端の順に並べた、端のある線。
    by_left: Vec<(f64, usize)>,
    /// `curves[drawn..]` に対応するつなぎ。
    links: Vec<Link>,
    link_tree: Tree,
}

impl RegionIndex {
    /// 見えている図形から作る。文字・寸法のように線でないものは入れない。
    ///
    /// コンポーネントの配置は、中身に展開してから渡す（定義を引かないので、そのままでは線にならない）。
    #[must_use]
    pub fn new<'a>(geoms: impl IntoIterator<Item = &'a Geometry>) -> Self {
        let mut curves = Vec::new();
        for geom in geoms {
            let whole = curves.len();
            let is_round = matches!(geom, Geometry::Arc(_) | Geometry::Circle(_));
            blades(geom, |blade| {
                // 円と円弧は 2 つの区間で 1 本。ポリラインの円弧は区間ごとに 1 本。
                let whole = if is_round { whole } else { curves.len() };
                for part in halves(blade).into_iter().flatten() {
                    curves.extend(Curve::new(part, whole));
                }
            });
        }
        // 点に潰れた線は、どことも交わらない。
        curves.retain(|c| c.ends().is_none_or(|[a, _]| c.length > join_width(a)));

        let drawn = curves.len();
        let is_bounded = |c: &Curve| c.length.is_finite();
        let boxes = |curves: &[Curve], first: usize| -> Vec<(Aabb, usize)> {
            let numbered = curves.iter().enumerate();
            numbered
                .filter(|(_, c)| is_bounded(c))
                .map(|(i, c)| (c.bounds, first + i))
                .collect()
        };
        let tree = Tree::new(boxes(&curves, 0));
        let xlines = (0..drawn).filter(|i| !is_bounded(&curves[*i])).collect();
        let mut by_left: Vec<(f64, usize)> = boxes(&curves, 0)
            .into_iter()
            .map(|(b, i)| (b.min.x, i))
            .collect();
        by_left.sort_by(|a, b| a.0.total_cmp(&b.0));

        let mut index = Self {
            curves,
            drawn,
            tree,
            xlines,
            by_left,
            links: Vec::new(),
            link_tree: Tree::new(Vec::new()),
        };
        index.links = links::find(&index);
        let first = index.curves.len();
        let lines = index.links.iter().map(|l| {
            let s = Segment::new(l.gap.from, l.gap.to, 0.0);
            Curve::new(Blade::Segment(s), usize::MAX)
        });
        let lines: Vec<Curve> = lines.flatten().collect();
        index.link_tree = Tree::new(boxes(&lines, first));
        index.curves.extend(lines);
        index
    }

    /// `at` を囲む、いちばん小さい所。幅 `gap` までのすき間は、直線でつないだものとして扱う。
    ///
    /// # Errors
    ///
    /// 点が線の上にあるとき・囲まれていないとき。
    pub fn find(&self, at: Point2, gap: f64) -> Result<RegionShape, RegionError> {
        if !(at.x.is_finite() && at.y.is_finite()) {
            return Err(RegionError::Open { gap: None });
        }
        let links = self.links.partition_point(|l| !gt_len(l.length, gap));
        if self.is_on_line(at) {
            return Err(RegionError::OnLine);
        }
        match self.enclosing(at, links, true) {
            Some(found) => Ok(found.shape),
            None => Err(RegionError::Open {
                gap: self.leak(at, links),
            }),
        }
    }

    fn is_on_line(&self, p: Point2) -> bool {
        let join = join_width(p);
        let mut is_on = false;
        self.near(Aabb::new(p, p).expanded(join), 0, |i| {
            is_on = is_on || self.curves[i].blade.dist_to(p) <= join;
        });
        is_on
    }

    /// 短いほうから `links` 本のつなぎを線として扱ったときの、`at` を囲む所。
    fn enclosing(&self, at: Point2, links: usize, with_islands: bool) -> Option<walk::Found> {
        for (x, y) in RAYS {
            match Finder::new(self, at, links).run(super::Vec2::new(x, y), with_islands) {
                walk::Outcome::Found(found) => return Some(found),
                walk::Outcome::Open => return None,
                walk::Outcome::Unclear => {}
            }
        }
        None
    }

    /// つなげば囲まれるすき間のうち、いちばん狭くて済むもの。`links` 本では囲まれないと分かっている。
    ///
    /// ぜんぶつないで囲まれたら、輪が通ったいちばん広いつなぎを外してもう一度、を囲まれなくなるまで繰り返す。
    fn leak(&self, at: Point2, links: usize) -> Option<Gap> {
        let mut widest = None;
        let mut count = self.links.len();
        while count > links {
            let Some(used) = self
                .enclosing(at, count, false)
                .and_then(|found| found.widest_link)
            else {
                break;
            };
            if used < links || used >= count {
                break;
            }
            widest = Some(self.links[used].gap);
            count = used;
        }
        widest
    }

    /// `bounds` に重なる線の番号を `f` へ渡す。つなぎは短いほうから `links` 本だけ。
    fn near(&self, bounds: Aabb, links: usize, mut f: impl FnMut(usize)) {
        let is_near = |b: &Aabb| overlaps(b, &bounds);
        self.xlines.iter().for_each(|i| f(*i));
        self.tree.visit(is_near, &mut f);
        if links > 0 {
            let limit = self.drawn + links;
            self.link_tree.visit(is_near, |i| {
                if i < limit {
                    f(i);
                }
            });
        }
    }
}

/// 点の近くで、線がつながっているとみなす幅。
fn join_width(p: Point2) -> f64 {
    // 遠い座標では、与えられた点そのものが丸められている。
    let rounding = 16.0 * f64::EPSILON * p.x.abs().max(p.y.abs());
    JOIN_SLACK * len_tolerance(0.0, 0.0).max(rounding)
}

/// 半周より長い円弧は 2 つに割る。交点で切った断片の両端が、いつも離れているようにする。
fn halves(blade: Blade) -> [Option<Blade>; 2] {
    match blade {
        Blade::Segment(Segment::Arc(a)) if a.bulge().abs() > 1.0 => {
            let bulge = (0.5 * a.bulge().atan()).tan();
            [(a.start(), a.midpoint()), (a.midpoint(), a.end())]
                .map(|(from, to)| Some(Blade::Segment(Segment::new(from, to, bulge))))
        }
        _ => [Some(blade), None],
    }
}

fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y
}
