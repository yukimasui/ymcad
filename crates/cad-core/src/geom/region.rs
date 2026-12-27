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
mod net;
mod ring;
#[cfg(test)]
mod tests;
pub(super) mod tree;
mod walk;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::tolerance::{gt_len, len_tolerance};
use super::trim::meet::{along, blades, Blade, Carrier};
use super::{Aabb, Point2, Polyline, Segment, Vec2};
use crate::entity::Geometry;

use links::Link;
use net::Net;
use tree::Tree;
use walk::{Faces, Finder};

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
    /// 中にある、相手のすぐ手前で切れている線の端。広い順。
    ///
    /// ここがつながっていれば、この所は 2 つに分かれている。わざと離して描いたものかもしれないので、形は変えない。
    pub near_misses: Vec<Gap>,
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
    /// 交わる線が多すぎて、途中でやめた。
    TooComplex,
}

impl fmt::Display for RegionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OnLine => "線の上です。囲まれた所の中を指してください",
            Self::Open { gap: Some(_) } => "囲まれていません。線の間が開いています",
            Self::Open { gap: None } => "囲まれていません",
            Self::TooComplex => "図形が多すぎて探せません",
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

    /// いちばん左の点。無限の線には無い。
    fn leftmost(&self, join: f64) -> Option<Point2> {
        let [a, b] = self.ends()?;
        let end = if a.x <= b.x { a } else { b };
        Some(match &self.blade {
            // 円弧の途中が、左へいちばん張り出している。
            Blade::Segment(Segment::Arc(arc)) if self.bounds.min.x < end.x - join => {
                arc.closest_point(arc.center() - Vec2::new(2.0 * arc.radius(), 0.0))
            }
            _ => end,
        })
    }

    /// 始点から `p` にいちばん近い所までの長さ。
    fn along(&self, p: Point2) -> f64 {
        match &self.blade {
            Blade::Segment(s) => along(s, p).clamp(0.0, self.length),
            Blade::Xline(x) => x.param_at(p),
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
/// 画面の側で `Document::revision()` をキーに持つ（`Document` には入れない）。求めた交点と輪は覚えておくので、
/// 同じ図面で続けて探すと速くなる。
#[derive(Debug)]
pub struct RegionIndex {
    lines: Lines,
    /// 開いた端のつなぎを求めたか。要るまで求めない。
    is_linked: bool,
    net: Net,
    /// 直前に使った、許すすき間での輪。
    faces: Faces,
    /// 覚えた節を全部忘れた回数。
    #[cfg(test)]
    forgotten: usize,
}

/// 1 回の探索で求める節の数の上限（長い線が 1 万本交わる図面では、全部で数千万になる）。超えたらあきらめる。
///
/// 覚えている節がこれより多ければ、足りない節が出てきたときに、全部忘れてから求め直す。
const MAX_CUTS: usize = 2_000_000;

/// 並べた線。
#[derive(Debug)]
struct Lines {
    /// 図形の線、続けて短い順のつなぎ。
    curves: Vec<Curve>,
    /// `curves` のうち、図形の線の数。
    drawn: usize,
    tree: Tree,
    /// 無限の線の番号。範囲で絞れないので、いつも調べる。
    xlines: Vec<usize>,
    /// 端のある線の、いちばん左の点と番号。左から順。
    by_left: Vec<(Point2, usize)>,
    /// `curves[drawn..]` に対応するつなぎ。
    links: Vec<Link>,
    link_tree: Tree,
    /// 線がつながっているとみなす幅。
    join: f64,
}

/// 線が 1 本も無いもの。
impl Default for RegionIndex {
    fn default() -> Self {
        Self::new([])
    }
}

impl RegionIndex {
    /// 見えている図形から作る。文字・寸法のように線でないものは入れない。
    ///
    /// コンポーネントの配置は、中身に展開してから渡す（定義を引かないので、そのままでは線にならない）。
    #[must_use]
    pub fn new<'a>(geoms: impl IntoIterator<Item = &'a Geometry>) -> Self {
        Self::of(Lines::new(geoms))
    }

    /// 別のスレッドで作るときの [`Self::new`]。`at` があれば、そこを囲む所を 1 度探しておく（求めた交点が
    /// 残るので、次に近くを探すのが速い）。`stop` が真になったら、途中でやめて `None` を返す。
    #[must_use]
    pub fn new_unless<'a>(
        stop: &Arc<AtomicBool>,
        geoms: impl IntoIterator<Item = &'a Geometry>,
        at: Option<Point2>,
        gap: f64,
    ) -> Option<Self> {
        let is_stopped = || stop.load(Ordering::Relaxed);
        let mut index = Self::of(Lines::new_unless(&is_stopped, geoms)?);
        if let Some(at) = at {
            index.net.stop = Some(Arc::clone(stop));
            index.preview(at, gap);
            index.net.stop = None;
        }
        (!is_stopped()).then_some(index)
    }

    /// `geom` が、索引の中で何本の線になるか。索引を作る前に、多すぎないかを確かめるのに使う。
    #[must_use]
    pub fn lines_in(geom: &Geometry) -> usize {
        let mut count = 0;
        blades(geom, |blade| {
            count += halves(blade).into_iter().flatten().count();
        });
        count
    }

    fn of(lines: Lines) -> Self {
        Self {
            net: Net::new(&lines),
            faces: Faces::new(0),
            is_linked: false,
            #[cfg(test)]
            forgotten: 0,
            lines,
        }
    }

    /// `at` を囲む、いちばん小さい所。幅 `gap` までのすき間は、直線でつないだものとして扱う。
    ///
    /// # Errors
    ///
    /// 点が線の上にあるとき・囲まれていないとき。
    pub fn find(&mut self, at: Point2, gap: f64) -> Result<RegionShape, RegionError> {
        if !(at.x.is_finite() && at.y.is_finite()) {
            return Err(RegionError::Open { gap: None });
        }
        if self.lines.is_on_line(at) {
            return Err(RegionError::OnLine);
        }
        match self.search(at, gap) {
            Search::Found(shape) => return Ok(shape),
            Search::TooComplex => return Err(RegionError::TooComplex),
            Search::Open => {}
        }
        self.link();
        Err(RegionError::Open {
            gap: self.leak(at, self.links_within(gap)),
        })
    }

    /// [`Self::find`] と同じ所。囲まれていないときに理由（すき間）を探さないので、カーソルを動かす間に向く。
    pub fn preview(&mut self, at: Point2, gap: f64) -> Option<RegionShape> {
        if !(at.x.is_finite() && at.y.is_finite()) || self.lines.is_on_line(at) {
            return None;
        }
        match self.search(at, gap) {
            Search::Found(shape) => Some(shape),
            Search::Open | Search::TooComplex => None,
        }
    }

    fn search(&mut self, at: Point2, gap: f64) -> Search {
        if gap > 0.0 {
            self.link();
        }
        let links = self.links_within(gap);
        if self.faces.links != links {
            self.faces = Faces::new(links);
        }
        let was_full = self.net.is_full();
        let found = enclosing(&self.lines, &mut self.net, &mut self.faces, at, true);
        if !(was_full && self.net.is_over()) {
            return found.into();
        }
        self.forget();
        enclosing(&self.lines, &mut self.net, &mut self.faces, at, true).into()
    }

    /// 幅 `gap` までのつなぎの数。
    fn links_within(&self, gap: f64) -> usize {
        // `NaN` は 0 とみなす。
        let gap = gap.max(0.0);
        self.lines.links.partition_point(|l| !gt_len(l.length, gap))
    }

    fn forget(&mut self) {
        #[cfg(test)]
        {
            self.forgotten += 1;
        }
        self.net = Net::new(&self.lines);
        self.faces = Faces::new(self.faces.links);
    }

    /// 開いた端のつなぎを、まだなら求める。
    fn link(&mut self) {
        if !self.is_linked {
            self.is_linked = true;
            let links = links::find(&self.lines);
            if !links.is_empty() {
                self.lines.add_links(links);
                self.forget();
            }
        }
    }

    /// つなげば囲まれるすき間のうち、いちばん狭くて済むもの。`links` 本では囲まれないと分かっている。
    ///
    /// つなぐほど囲まれやすくなるので、囲まれる最少の本数を二分探索する。途中であきらめたら `None`。
    fn leak(&mut self, at: Point2, links: usize) -> Option<Gap> {
        if self.net.is_full() {
            self.forget();
        }
        let (mut open, mut closed) = (links, self.lines.links.len());
        let mut count = closed;
        while open < closed {
            let mut faces = Faces::new(count);
            match enclosing(&self.lines, &mut self.net, &mut faces, at, false) {
                walk::Outcome::Found(found) => {
                    // 輪が通ったつなぎまでで足りる。
                    let used = found.widest_link.map_or(count, |used| used + 1);
                    closed = used.clamp(open + 1, count);
                }
                walk::Outcome::TooComplex => return None,
                walk::Outcome::Open | walk::Outcome::Unclear => {
                    if count == closed {
                        return None;
                    }
                    open = count;
                }
            }
            if closed - open == 1 {
                return Some(self.lines.links[open].gap);
            }
            count = open.midpoint(closed);
        }
        None
    }
}

/// 探した結果。
enum Search {
    Found(RegionShape),
    Open,
    TooComplex,
}

impl From<walk::Outcome> for Search {
    fn from(outcome: walk::Outcome) -> Self {
        match outcome {
            walk::Outcome::Found(found) => Self::Found(found.shape),
            walk::Outcome::Open | walk::Outcome::Unclear => Self::Open,
            walk::Outcome::TooComplex => Self::TooComplex,
        }
    }
}

/// `at` を囲む所。`faces` の許すすき間で探す。
fn enclosing(
    lines: &Lines,
    net: &mut Net,
    faces: &mut Faces,
    at: Point2,
    with_islands: bool,
) -> walk::Outcome {
    net.start();
    for (x, y) in RAYS {
        let outcome = Finder::new(lines, net, faces, at).run(Vec2::new(x, y), with_islands);
        if !matches!(outcome, walk::Outcome::Unclear) {
            return outcome;
        }
    }
    walk::Outcome::Unclear
}

impl Lines {
    fn new<'a>(geoms: impl IntoIterator<Item = &'a Geometry>) -> Self {
        Self::new_unless(&|| false, geoms).expect("やめる合図は出ない")
    }

    /// `is_stopped` が真になったら、途中でやめて `None` を返す。
    fn new_unless<'a>(
        is_stopped: &dyn Fn() -> bool,
        geoms: impl IntoIterator<Item = &'a Geometry>,
    ) -> Option<Self> {
        let mut curves = Vec::new();
        for geom in geoms {
            if is_stopped() {
                return None;
            }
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
        let join = join_width(&curves);
        // 点に潰れた線は、どことも交わらない。
        curves.retain(|c| c.length > join);

        let drawn = curves.len();
        let mut by_left: Vec<(Point2, usize)> = curves
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((c.leftmost(join)?, i)))
            .collect();
        by_left.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x).then(a.1.cmp(&b.1)));
        if is_stopped() {
            return None;
        }
        Some(Self {
            tree: Tree::new(boxes(&curves, 0)),
            xlines: (0..drawn).filter(|i| curves[*i].ends().is_none()).collect(),
            curves,
            drawn,
            by_left,
            links: Vec::new(),
            link_tree: Tree::new(Vec::new()),
            join,
        })
    }

    /// 短い順に並んだつなぎを、線に加える。
    fn add_links(&mut self, links: Vec<Link>) {
        let line = |l: &Link| {
            let s = Segment::new(l.gap.from, l.gap.to, 0.0);
            Curve::new(Blade::Segment(s), usize::MAX).map(|c| (*l, c))
        };
        let (links, added): (Vec<Link>, Vec<Curve>) = links.iter().filter_map(line).unzip();
        self.links = links;
        self.link_tree = Tree::new(boxes(&added, self.drawn));
        self.curves.extend(added);
    }

    fn is_on_line(&self, p: Point2) -> bool {
        let mut is_on = false;
        self.near(Aabb::new(p, p).expanded(self.join), false, |i| {
            is_on = is_on || self.curves[i].blade.dist_to(p) <= self.join;
        });
        is_on
    }

    /// `bounds` に重なる線の番号を `f` へ渡す。同じ番号を何度も渡すことがある。
    fn near(&self, bounds: Aabb, with_links: bool, f: impl FnMut(usize)) {
        self.visit(|b| overlaps(b, &bounds), with_links, f);
    }

    /// 線 `curve` に触れているかもしれない線の番号。自分も入る。
    fn near_curve(&self, curve: &Curve) -> Vec<usize> {
        let bounds = curve.bounds.expanded(self.join);
        let reaches =
            |b: &Aabb| overlaps(b, &bounds) && curve.carrier.may_reach(b, None, self.join);
        let mut found = Vec::new();
        self.visit(reaches, true, |i| found.push(i));
        found.sort_unstable();
        found.dedup();
        found
    }

    fn visit(&self, reaches: impl Fn(&Aabb) -> bool, with_links: bool, mut f: impl FnMut(usize)) {
        self.xlines.iter().for_each(|i| f(*i));
        self.tree.visit(&reaches, &mut f);
        if with_links {
            self.link_tree.visit(&reaches, &mut f);
        }
    }
}

/// 線を包む範囲と番号（`first` から）。無限の線には無い。
///
/// 斜めの長い線は、いくつかに分けて包む。1 つの範囲で包むと、図面のほとんどに重なって絞り込めない。
fn boxes(curves: &[Curve], first: usize) -> Vec<(Aabb, usize)> {
    let mut all = Aabb::EMPTY;
    let mut spare = 0.0;
    let mut count = 0.0;
    for c in curves.iter().filter(|c| c.ends().is_some()) {
        all = all.union(c.bounds);
        spare += thinness(&c.bounds);
        count += 1.0;
    }
    // 線が同じ間隔で散らばっているとしたときの間隔の 4 倍。ただし、分けた数が線の数の 8 倍ほどに収まるように。
    let spacing = (all.width().max(0.0) * all.height().max(0.0) / count).sqrt();
    let size = (4.0 * spacing).max(spare / (8.0 * count));
    let mut found = Vec::with_capacity(curves.len());
    for (i, c) in curves.iter().enumerate() {
        let Blade::Segment(s) = &c.blade else {
            continue;
        };
        let mut parts = 1_u32;
        while size > 0.0 && f64::from(parts) * size < thinness(&c.bounds) && parts < MAX_PARTS {
            parts *= 2;
        }
        if parts == 1 {
            found.push((c.bounds, first + i));
            continue;
        }
        let at = |k: u32| s.point_at(f64::from(k) / f64::from(parts));
        let bulge = match s {
            Segment::Line(_) => 0.0,
            Segment::Arc(a) => (a.bulge().atan() / f64::from(parts)).tan(),
        };
        let part = |k: u32| Segment::new(at(k), at(k + 1), bulge).bbox();
        found.extend((0..parts).map(|k| (part(k), first + i)));
    }
    found
}

/// 1 本の線を分けて包む数の上限。
const MAX_PARTS: u32 = 256;

/// 範囲の短いほうの辺。横か縦の線では 0。
fn thinness(b: &Aabb) -> f64 {
    b.width().min(b.height())
}

/// 線がつながっているとみなす幅。
fn join_width(curves: &[Curve]) -> f64 {
    let starts = curves.iter().filter_map(Curve::ends).map(|[a, _]| a);
    join_width_around(starts)
}

/// `points` のあたりで、線の端がつながっているとみなす幅。
#[must_use]
pub fn join_width_around(points: impl Iterator<Item = Point2>) -> f64 {
    // 遠い座標では、与えられた点そのものが丸められている。1 つだけ桁違いに遠い図形があっても、ほかの所の
    // 答えが粗くならないように、大きいほうから 1 割は見ない。
    let mut far: Vec<f64> = points.map(|p| p.x.abs().max(p.y.abs())).collect();
    let nth = far.len() * 9 / 10;
    let far = if far.is_empty() {
        0.0
    } else {
        *far.select_nth_unstable_by(nth, f64::total_cmp).1
    };
    JOIN_SLACK * len_tolerance(0.0, 0.0).max(16.0 * f64::EPSILON * far)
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
