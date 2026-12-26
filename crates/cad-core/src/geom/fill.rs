//! 輪で囲んだ所の計算（内外・面積・三角形分け）。塗りと面積の計測で使う。
//!
//! 囲まれた所は**偶奇**で決める。点から外へ引いた半直線が輪を奇数回またぐ所が内側で、輪の中の輪は穴になる。
//! 輪の向き・自分との交わり・輪どうしの重なりは問わない。
//!
//! 三角形分けと面積は、横に切った帯を下から上へたどる（スキャンライン）。頂点の高さと、線が交わる高さで切れば、
//! 帯の中では線の左右の並びが変わらないので、左から 2 本ずつ組にした間が内側になる。耳を切り取る方法のように、
//! 穴を橋でつないだり、交わりを先に取り除いたりしなくてよい。

use std::f64::consts::{PI, TAU};

use super::tolerance::{is_zero_len, CURVE_FIT_RATIO};
use super::{Aabb, ArcSegment, Point2, Polyline, Segment, Vec2};

/// 帯で割る計算の手間（帯ごとの、辺の数の合計）の上限。
///
/// 自分と何百万回も交わる輪では、手間が頂点の数の 3 乗近くまで増える。まともな図面の輪は、頂点が 10 万あっても
/// 届かない。
const MAX_SWEEP_STEPS: usize = 50_000_000;

/// 塗りを割った三角形。どれも反時計回り。
pub type Triangle = [Point2; 3];

/// 塗りを割った台形。左下・右下・右上・左上の順で、下と上の辺は水平。三角形では、下か上の 2 点が同じになる。
pub type Trapezoid = [Point2; 4];

/// 点が、輪で囲んだ所の内側にあるか（偶奇）。円弧の区間も正確に数える。
///
/// 輪の線のちょうど上では、どちらになるかは決まらない。
#[must_use]
pub fn is_inside(loops: &[Polyline], p: Point2) -> bool {
    let row = Rows {
        base: p,
        along: Vec2::new(1.0, 0.0),
        step: 1.0,
    };
    let mut count = 0usize;
    for s in loops.iter().flat_map(Polyline::segments) {
        for piece in Monotone::of(&s, &row) {
            if piece.crosses(0.0) && piece.along_at(0.0, &row) > 0.0 {
                count += 1;
            }
        }
    }
    count % 2 == 1
}

/// 輪の長さの合計（穴の縁も入る）。
#[must_use]
pub fn perimeter(loops: &[Polyline]) -> f64 {
    loops.iter().map(Polyline::length).sum()
}

/// 輪で囲んだ所の面積（偶奇。穴は引き、2 重に囲んだ所は数えない）。いつも 0 以上。
///
/// 円弧の区間は、割った弦の面積に弓形を足すので、交わりが無ければ丸めの誤差しか出ない。
/// 円弧が別の線と交わる所だけは、弦との差の分（全体の 100 万分の 1 ほど）ずれる。
///
/// 輪が複雑すぎれば `None`（[`trapezoids`]）。
#[must_use]
pub fn area(loops: &[Polyline]) -> Option<f64> {
    if let [ring] = loops {
        if let Some(area) = convex_area(ring) {
            return Some(area);
        }
    }
    swept_area(loops)
}

/// へこみの無い輪の面積。そうでなければ `None`。
///
/// 自分と交わらないので、頂点を 1 度たどるだけで求まる。図面の輪は四角と角丸の四角がほとんどなので、
/// たくさん選んだときに効く。
fn convex_area(ring: &Polyline) -> Option<f64> {
    if !ring.closed {
        return None;
    }
    if ring.has_bulge() {
        return convex_curved_area(ring);
    }
    let sides = || {
        let sides = ring.segments().map(|s| s.end() - s.start());
        sides.filter(|side| side.x != 0.0 || side.y != 0.0)
    };
    let mut before = sides().next_back()?;
    let mut goes_right = sides().rfind(|side| side.x != 0.0)?.x > 0.0;
    let mut turns_left = None;
    // 左右の向きが変わった回数。同じ側へ曲がり続けて 1 周する輪では 2 回で、星形のように 2 周すると 4 回になる。
    let mut switches = 0;
    for side in sides() {
        let bend = before.cross(side);
        let is_bent = bend != 0.0;
        if !is_bent && before.dot(side) < 0.0 {
            return None;
        }
        if is_bent && *turns_left.get_or_insert(bend > 0.0) != (bend > 0.0) {
            return None;
        }
        if side.x != 0.0 && (side.x > 0.0) != goes_right {
            goes_right = !goes_right;
            switches += 1;
        }
        before = side;
    }
    let area = ring.area().abs();
    (switches <= 2 && area.is_finite()).then_some(area)
}

/// [`convex_area`] の、円弧の区間がある輪の版。
///
/// 接線の向きが同じ側へ曲がり続けて、ちょうど 1 周するなら、へこみが無く自分とも交わらない。
fn convex_curved_area(ring: &Polyline) -> Option<f64> {
    let turns_left = ring.vertices.iter().find(|v| v.bulge != 0.0)?.bulge > 0.0;
    // 曲がり続ける側を正にする。
    let inward = |bend: f64| if turns_left { bend } else { -bend };
    let sides = || {
        let sides = ring.segments();
        sides.filter_map(|s| Some((s, s.start_direction()?, s.end_direction()?)))
    };
    let last = sides().next_back()?;
    let (mut before, mut before_length) = (last.2, last.0.length());
    let mut turned = 0.0;
    for (side, from, to) in sides() {
        let bend = inward(before.cross(from));
        // 角丸の継ぎ目は、頂点の座標の丸めでわずかに逆へ曲がる。短いほうの区間の先がずれる長さが無視できるなら、
        // 真っすぐとみなす。
        let length = side.length();
        let is_straight = is_zero_len(bend * length.min(before_length));
        if is_straight && before.dot(from) < 0.0 || !is_straight && bend < 0.0 {
            return None;
        }
        if !is_straight {
            turned += bend.atan2(before.dot(from));
        }
        if let Segment::Arc(a) = &side {
            let sweep = inward(a.sweep());
            if sweep < 0.0 {
                return None;
            }
            turned += sweep;
        }
        (before, before_length) = (to, length);
    }
    let area = ring.area().abs();
    // 閉じた輪なので、1 周か 2 周以上のどちらか。間で分ける。
    (turned < 1.5 * TAU && area.is_finite()).then_some(area)
}

/// [`area`] の、どんな輪でも求まる版。
fn swept_area(loops: &[Polyline]) -> Option<f64> {
    let bounds = bounds_of(loops);
    let origin = bounds.center();
    let max_sagitta = bounds.size().len() * CURVE_FIT_RATIO;
    if !max_sagitta.is_finite() {
        return Some(0.0);
    }
    let mut edges = Vec::new();
    for s in loops.iter().flat_map(Polyline::segments) {
        match s {
            Segment::Line(l) => edges.extend(Edge::new(l.a, l.b, 0.0)),
            Segment::Arc(a) => {
                let points = a.tessellate(max_sagitta);
                // 1 本の弦が水平だと、帯に現れず弓形を足す所が無くなる。浅い弧も 2 本以上に割る。
                let points = match points.len() {
                    0..=2 => vec![a.start(), a.midpoint(), a.end()],
                    _ => points,
                };
                let pieces = f64::from(u32::try_from(points.len() - 1).unwrap_or(u32::MAX));
                let bulge = (a.bulge().atan() / pieces).tan();
                let mut beyond = 0.0;
                for w in points.windows(2) {
                    beyond += Segment::new(w[0], w[1], bulge).area_beyond_chord();
                    if let Some(edge) = Edge::new(w[0], w[1], beyond) {
                        edges.push(edge);
                        beyond = 0.0;
                    }
                }
            }
        }
    }
    let mut total = 0.0;
    sweep(&edges, |from, to, order| {
        for (i, e) in order.iter().enumerate() {
            let e = &edges[*e];
            let height = to - from;
            let mean = 0.5 * (e.x_at(from) + e.x_at(to)) - origin.x;
            let part = mean * height + e.beyond * (height / (e.high.y - e.low.y));
            // 左の縁は引き、右の縁は足す。
            total += if i % 2 == 0 { -part } else { part };
        }
    })?;
    Some(total.max(0.0))
}

/// 輪で囲んだ所を三角形に割る（偶奇）。円弧の区間は、弧から `max_sagitta` より離れない折れ線にする。
///
/// 三角形は重ならない。隣り合う三角形が共有する縁は、同じ 2 点か、同じ高さの水平線なので、
/// 画面に描いても継ぎ目に隙間が出ない。
///
/// 輪が複雑すぎれば `None`（[`trapezoids`]）。
#[must_use]
pub fn triangles(loops: &[Polyline], max_sagitta: f64) -> Option<Vec<Triangle>> {
    let rings: Vec<Vec<Point2>> = loops.iter().map(|l| l.tessellate(max_sagitta)).collect();
    triangles_of_rings(&rings)
}

/// [`triangles`] の、直線だけの輪の版。輪の最後の点と先頭の点はつながっているとみなす。
#[must_use]
pub fn triangles_of_rings(rings: &[Vec<Point2>]) -> Option<Vec<Triangle>> {
    let halves = |[a, b, c, d]: Trapezoid| {
        let lower = (b.x > a.x).then_some([a, b, c]);
        let upper = (c.x > d.x).then_some([a, c, d]);
        lower.into_iter().chain(upper)
    };
    Some(trapezoids(rings)?.into_iter().flat_map(halves).collect())
}

/// 直線だけの輪で囲んだ所を、台形に割る（[`triangles_of_rings`] の、三角形に割る前の形）。
///
/// 自分や互いとの交わりが多すぎて、割るのに時間がかかりすぎる輪は `None`。
#[must_use]
pub fn trapezoids(rings: &[Vec<Point2>]) -> Option<Vec<Trapezoid>> {
    let edges: Vec<Edge> = rings
        .iter()
        .flat_map(|ring| {
            let next = ring.iter().cycle().skip(1);
            ring.iter().zip(next)
        })
        .filter_map(|(a, b)| Edge::new(*a, *b, 0.0))
        .collect();
    let mut out = Vec::new();
    // 左の縁 → いま伸ばしている台形の、右の縁と下の高さ。同じ 2 本の間が続く限り、帯をまたいで 1 つにまとめる。
    let mut open: Vec<Option<(usize, f64, usize)>> = vec![None; edges.len()];
    let mut lefts: Vec<usize> = Vec::new();
    let mut next_lefts: Vec<usize> = Vec::new();
    let mut turn = 0;
    let mut top = f64::NEG_INFINITY;
    sweep(&edges, |from, to, order| {
        turn += 1;
        next_lefts.clear();
        for &[left, right] in order.as_chunks().0 {
            next_lefts.push(left);
            open[left] = match open[left] {
                Some((r, start, _)) if r == right => Some((r, start, turn)),
                before => {
                    if let Some((r, start, _)) = before {
                        push_trapezoid(&mut out, &edges[left], &edges[r], start, from);
                    }
                    Some((right, from, turn))
                }
            };
        }
        for left in &lefts {
            if let Some((r, start, seen)) = open[*left] {
                if seen != turn {
                    push_trapezoid(&mut out, &edges[*left], &edges[r], start, from);
                    open[*left] = None;
                }
            }
        }
        std::mem::swap(&mut lefts, &mut next_lefts);
        top = to;
    })?;
    for left in lefts {
        if let Some((r, start, _)) = open[left] {
            push_trapezoid(&mut out, &edges[left], &edges[r], start, top);
        }
    }
    Some(out)
}

/// 輪を全部包む範囲。
pub(crate) fn bounds_of(loops: &[Polyline]) -> Aabb {
    loops
        .iter()
        .fold(Aabb::EMPTY, |bounds, l| bounds.union(l.bbox()))
}

fn push_trapezoid(out: &mut Vec<Trapezoid>, left: &Edge, right: &Edge, from: f64, to: f64) {
    let [a, b] = [left, right].map(|e| Point2::new(e.x_at(from), from));
    let [d, c] = [left, right].map(|e| Point2::new(e.x_at(to), to));
    if b.x > a.x || c.x > d.x {
        out.push([a, b, c, d]);
    }
}

/// 上向きにそろえた、水平でない辺。
#[derive(Clone, Copy, Debug)]
struct Edge {
    low: Point2,
    high: Point2,
    /// 辺の右へ、弦からふくらむ面積（左なら負）。面積だけで使う。
    beyond: f64,
}

impl Edge {
    /// `beyond` は、`a` から `b` へ進むときの右へのふくらみ。水平な辺は帯の中を通らないので `None`。
    fn new(a: Point2, b: Point2, beyond: f64) -> Option<Self> {
        if !(a.x.is_finite() && b.x.is_finite() && (b.y - a.y).is_finite()) {
            return None;
        }
        match a.y.total_cmp(&b.y) {
            _ if a.y == b.y => None,
            std::cmp::Ordering::Greater => Some(Self {
                low: b,
                high: a,
                beyond: -beyond,
            }),
            _ => Some(Self {
                low: a,
                high: b,
                beyond,
            }),
        }
    }

    /// 高さ `y` での横の位置。両端では頂点とビット単位で一致する。
    fn x_at(&self, y: f64) -> f64 {
        if y <= self.low.y {
            self.low.x
        } else if y >= self.high.y {
            self.high.x
        } else {
            let t = (y - self.low.y) / (self.high.y - self.low.y);
            self.low.x + (self.high.x - self.low.x) * t
        }
    }
}

/// 下から上へ、帯（下の高さ・上の高さ・左から並べた辺の番号）を順に渡す。帯の中で辺は交わらない。
///
/// 手間が [`MAX_SWEEP_STEPS`] を超えたら、途中でやめて `None`。
fn sweep(edges: &[Edge], mut visit: impl FnMut(f64, f64, &[usize])) -> Option<()> {
    let mut steps_left = MAX_SWEEP_STEPS;
    let mut heights: Vec<f64> = edges.iter().flat_map(|e| [e.low.y, e.high.y]).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup();
    let mut waiting: Vec<usize> = (0..edges.len()).collect();
    waiting.sort_by(|a, b| edges[*a].low.y.total_cmp(&edges[*b].low.y));
    let mut waiting = waiting.into_iter().peekable();

    // (下での位置、上での位置、辺)
    let mut active: Vec<(f64, f64, usize)> = Vec::new();
    let mut order: Vec<usize> = Vec::new();
    let mut cuts: Vec<f64> = Vec::new();
    for w in heights.windows(2) {
        let (from, to) = (w[0], w[1]);
        active.retain(|(_, _, e)| edges[*e].high.y > from);
        while let Some(e) = waiting.next_if(|e| edges[*e].low.y <= from) {
            active.push((0.0, 0.0, e));
        }
        steps_left = steps_left.checked_sub(active.len())?;
        for (x0, x1, e) in &mut active {
            (*x0, *x1) = (edges[*e].x_at(from), edges[*e].x_at(to));
        }
        active.sort_by(|a, b| {
            let by_x = a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
            by_x.then(a.2.cmp(&b.2))
        });

        if active.windows(2).all(|w| w[0].1 <= w[1].1) {
            order.clear();
            order.extend(active.iter().map(|a| a.2));
            visit(from, to, &order);
            continue;
        }
        // 端のすぐそばで交わって切る高さが残らないときも、下での並びは使えないので並べ直す。
        cuts.clear();
        find_crossings(&active, from, to, steps_left / active.len(), &mut cuts)?;
        steps_left -= cuts.len() * active.len();
        cuts.push(to);
        cuts.sort_by(f64::total_cmp);
        let mut start = from;
        for end in &cuts {
            if *end <= start {
                continue;
            }
            // 切り分けた帯の真ん中では、交わる所から離れているので並びがはっきりする。
            let t = (start + (end - start) * 0.5 - from) / (to - from);
            active.sort_by(|a, b| {
                let at = |a: &(f64, f64, usize)| a.0 + (a.1 - a.0) * t;
                at(a).total_cmp(&at(b)).then(a.2.cmp(&b.2))
            });
            order.clear();
            order.extend(active.iter().map(|a| a.2));
            visit(start, *end, &order);
            start = *end;
        }
    }
    Some(())
}

/// 下での並びが上で入れ替わる辺の組について、交わる高さを集める。組が `limit` を超えたら `None`。
fn find_crossings(
    active: &[(f64, f64, usize)],
    from: f64,
    to: f64,
    limit: usize,
    cuts: &mut Vec<f64>,
) -> Option<()> {
    let mut left = limit;
    // 上での並びへ 1 つずつ挿し込む。追い越した相手とだけ交わる。
    let mut above: Vec<(f64, f64)> = Vec::with_capacity(active.len());
    for (x0, x1, _) in active {
        let mut at = above.len();
        while at > 0 && above[at - 1].1 > *x1 {
            at -= 1;
            left = left.checked_sub(1)?;
            let (gap0, gap1) = (x0 - above[at].0, above[at].1 - x1);
            let y = from + (to - from) * (gap0 / (gap0 + gap1));
            if y > from && y < to {
                cuts.push(y);
            }
        }
        above.insert(at, (*x0, *x1));
    }
    Some(())
}

/// 等しい間隔で並んだ平行な直線の束。`k` 番目の直線は `base` から法線の向きへ `k × step` 離れている。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rows {
    pub base: Point2,
    /// 直線の向き（単位ベクトル）。
    pub along: Vec2,
    /// 法線（`along` を反時計回りに 90 度回した向き）への間隔。負でもよい。0 ではいけない。
    pub step: f64,
}

/// 輪が直線の束をまたぐ所。
pub(crate) struct Crossing {
    /// 直線の番号（整数）。
    pub row: f64,
    /// 直線に沿った、`base` の足からの位置。
    pub at: f64,
}

impl Rows {
    /// `p` の、直線の番号で測った位置。
    pub(crate) fn row_of(&self, p: Point2) -> f64 {
        (p - self.base).dot(self.along.perp()) / self.step
    }

    /// 輪が `rows` の範囲の直線をまたぐ所を、直線ごとに並べて返す。1 本の直線には、いつも偶数個ある。
    ///
    /// `limit` 個を超えるか、番号が整数で数えられないほど大きいときは `None`。
    pub(crate) fn crossings(
        &self,
        loops: &[Polyline],
        rows: (f64, f64),
        limit: usize,
    ) -> Option<Vec<Crossing>> {
        /// ここまでの整数は、f64 で 1 つずつ数えられる。
        const COUNTABLE: f64 = 1.0 / f64::EPSILON;
        let mut out = Vec::new();
        for s in loops.iter().flat_map(Polyline::segments) {
            for piece in Monotone::of(&s, self) {
                let (first, end) = piece.rows();
                let (row, end) = (first.max(rows.0.ceil()), end.min(rows.1.floor() + 1.0));
                // -0 と 0 は同じ直線。下の並べ替えでは別のものになるので、そろえる。
                let mut row = row + 0.0;
                if row >= end {
                    continue;
                }
                if !(row.abs() < COUNTABLE && end.abs() < COUNTABLE) {
                    return None;
                }
                while row < end {
                    if out.len() == limit {
                        return None;
                    }
                    let at = piece.along_at(row, self);
                    out.push(Crossing { row, at });
                    row += 1.0;
                }
            }
        }
        out.sort_by(|a, b| a.row.total_cmp(&b.row).then(a.at.total_cmp(&b.at)));
        Some(out)
    }
}

/// 区間のうち、直線の束に対して一方向へ進む部分。
///
/// またぐ直線は、始めと終わりの番号の**半開区間**で決める。つながった輪では、同じ頂点の番号がビット単位で
/// 同じになるので、どの直線でもまたぐ回数が必ず偶数になる。交点を計算してから数えると、頂点や接する所で
/// 丸めの誤差により 1 つ増えたり減ったりして、線が輪の外まで伸びる。
struct Monotone<'a> {
    from: f64,
    to: f64,
    shape: &'a Segment,
}

impl<'a> Monotone<'a> {
    fn of(shape: &'a Segment, rows: &Rows) -> impl Iterator<Item = Self> {
        // 始め・終わりと、円弧のいちばん高い所・低い所。円弧は 1 周に満たないので、折り返しは 2 つまで。
        let mut turns = [rows.row_of(shape.start()); 4];
        let mut count = 1;
        if let Segment::Arc(a) = shape {
            let start = a.start_direction();
            let angle = start.dot(rows.along.perp()).atan2(start.dot(rows.along));
            let sweep = a.sweep();
            let step = sweep.signum();
            let mut level = if step > 0.0 {
                (angle / PI).floor() + 1.0
            } else {
                (angle / PI).ceil() - 1.0
            };
            while (level * PI - angle).abs() < sweep.abs() && count < 3 {
                turns[count] = rows.row_of(a.point_at((level * PI - angle) / sweep));
                count += 1;
                level += step;
            }
        }
        turns[count] = rows.row_of(shape.end());
        (0..count).map(move |i| Self {
            from: turns[i],
            to: turns[i + 1],
            shape,
        })
    }

    /// またぐ直線の番号の範囲（終わりは含まない）。
    fn rows(&self) -> (f64, f64) {
        (self.from.min(self.to).ceil(), self.from.max(self.to).ceil())
    }

    fn crosses(&self, row: f64) -> bool {
        let (first, end) = self.rows();
        first <= row && row < end
    }

    /// `row` 番の直線をまたぐ所の、直線に沿った位置。
    fn along_at(&self, row: f64, rows: &Rows) -> f64 {
        match self.shape {
            Segment::Line(l) => {
                let [a, b] = [l.a, l.b].map(|p| (p - rows.base).dot(rows.along));
                a + (b - a) * ((row - self.from) / (self.to - self.from))
            }
            Segment::Arc(a) => {
                let is_rising = (self.to > self.from) == (rows.step > 0.0);
                // 反時計回りに上がるのは、円の右側。
                let is_right = is_rising == (a.bulge() > 0.0);
                arc_along(a, rows, row * rows.step, is_right)
            }
        }
    }
}

/// 円弧を含む円と、法線の向きに `height` 離れた直線との交点の、直線に沿った位置。2 つのうち右か左を選ぶ。
///
/// 弦の中点を原点、弦を x 軸に取ると、円は `b(x² + y² − c²/4) + c(b² − 1)/2 · y = 0`（b はふくらみ、c は弦長）。
/// 中心も半径も使わないので、ごく平らな円弧でも桁落ちせず、b が 0 に近づくと弦の式になる。
fn arc_along(arc: &ArcSegment, rows: &Rows, height: f64, is_right: bool) -> f64 {
    let (start, end) = (arc.start(), arc.end());
    let middle = start.lerp(end, 0.5) - rows.base;
    let normal = rows.along.perp();
    let chord = end - start;
    let length = chord.len();
    let up = chord.perp() / length;
    let bulge = arc.bulge();
    let lean = 0.5 * length * (bulge * bulge - 1.0);
    let w = height - middle.dot(normal);
    // `bulge · s² + b1 · s + c0 = 0`
    let b1 = lean * rows.along.dot(up);
    let c0 = bulge * (w * w - 0.25 * length * length) + lean * w * normal.dot(up);
    let root = (b1 * b1 - 4.0 * bulge * c0).max(0.0).sqrt();
    let q = -0.5 * (b1 + root.copysign(b1));
    let s = if q == 0.0 {
        0.0
    } else {
        let (s, t) = (q / bulge, c0 / q);
        if is_right {
            s.max(t)
        } else {
            s.min(t)
        }
    };
    middle.dot(rows.along) + s
}

#[cfg(test)]
mod tests;
