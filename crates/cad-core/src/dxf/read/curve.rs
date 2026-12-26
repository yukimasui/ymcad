//! 自由曲線（`SPLINE`）と楕円（`ELLIPSE`）を、円弧をつないだポリラインにする（ADR-0078 の決定 1）。
//!
//! どちらも、まず**有理ベジエ曲線**の並びに直す。スプラインは節点の区間ごとに 1 本、楕円は 90 度ごとに 1 本で、
//! ここまでは近似ではない。そのあと 1 本ずつ、端の向きがそろう 2 つの円弧（バイアーク）で置き換え、曲線から
//! 離れすぎるところだけ半分に割ってやり直す。端の向きが合うので、つなぎ目に折れが出ない。

use std::f64::consts::{FRAC_PI_2, TAU};

use super::range::is_point_sound;
use super::{parse_f64_pair, Pair};
use crate::entity::Geometry;
use crate::geom::tolerance::{eq_angle, eq_len, is_zero_len, wrap_2pi, CURVE_FIT_RATIO, EPS_REL};
use crate::geom::{Aabb, Arc, ArcSegment, Circle, Line, Point2, PolyVertex, Polyline, Vec2};

/// ベジエ曲線 1 本を半分に割る回数の上限。
///
/// まともな曲線は 5 回も割れば収まる。向きの決まらない尖った点や、丸めの誤差より細かい曲線で、いつまでも
/// 割らないための歯止め。
const MAX_SPLITS: u32 = 10;

/// スプラインの次数の上限。計算の手間が次数の 3 乗で増える。AutoCAD で上げられるのは 25 まで。
const MAX_DEGREE: usize = 25;

/// 曲線が多すぎるときに、差し渡しに対して、離れてよい比（[`Budget`]）。
pub(super) const COARSE_RATIO: f64 = CURVE_FIT_RATIO * 100.0;

/// 曲線との離れを調べる所。外れやすいまん中から見る。
const SAMPLES: [f64; 7] = [0.5, 0.25, 0.75, 0.125, 0.375, 0.625, 0.875];

/// 有理ベジエ曲線。制御点は `(x × 重み, y × 重み, 重み)`。
#[derive(Clone, Debug)]
struct Bezier(Vec<[f64; 3]>);

/// ベジエ曲線 1 本ぶんの制御点の入れ物。
type Controls = [[f64; 3]; MAX_DEGREE + 1];

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn project([x, y, w]: [f64; 3]) -> Point2 {
    Point2::new(x / w, y / w)
}

fn weighted(p: Point2, w: f64) -> [f64; 3] {
    [p.x * w, p.y * w, w]
}

impl Bezier {
    fn start(&self) -> Point2 {
        project(self.0[0])
    }

    fn end(&self) -> Point2 {
        project(self.0[self.0.len() - 1])
    }

    fn point_at(&self, t: f64) -> Point2 {
        // 1 本に何十回も呼ぶので、割っていく計算（次数の 2 乗）はせず、重み（二項係数と `t` の累乗）を順に作って足す。
        let mut sum = [0.0; 3];
        let (mut share, mut done) = (1.0, 0.0);
        let mut left = self.0[1..].iter().map(|_| 1.0).sum::<f64>();
        for point in &self.0 {
            sum = std::array::from_fn(|k| sum[k] * (1.0 - t) + point[k] * share);
            done += 1.0;
            share *= t * left / done;
            left -= 1.0;
        }
        project(sum)
    }

    /// 両端の重みがけた違いなら、同じ形のまま、そろえる。
    ///
    /// 片方の端が重いと、パラメータで等しく取った点が、ほとんどその端に集まる。離れを調べても曲線の大部分を
    /// 見落とし、まん中で割っても先へ進まない。`i` 番目の制御点に `c` の `i` 乗を掛けても、曲線の形は変わらない。
    fn balanced(mut self) -> Self {
        let last = self.0.len() - 1;
        let ratio = self.0[0][2] / self.0[last][2];
        if !(0.5..=2.0).contains(&ratio) {
            let step = ratio.powf(1.0 / self.0[1..].iter().map(|_| 1.0).sum::<f64>());
            let mut scale = 1.0;
            for point in &mut self.0 {
                *point = point.map(|x| x * scale);
                scale *= step;
            }
        }
        self
    }

    /// まん中で割った、前と後ろ。
    fn split(&self) -> (Self, Self) {
        let mut points = self.0.clone();
        let mut front = Vec::with_capacity(points.len());
        let mut back = Vec::with_capacity(points.len());
        front.push(points[0]);
        back.push(points[points.len() - 1]);
        for level in (1..points.len()).rev() {
            for i in 0..level {
                points[i] = mix(points[i], points[i + 1], 0.5);
            }
            front.push(points[0]);
            back.push(points[level - 1]);
        }
        back.reverse();
        (Self(front).balanced(), Self(back).balanced())
    }

    /// 両端での進む向き。端と重なった制御点は飛ばす（端に制御点を重ねて、曲がり方を決める CAD がある）。
    ///
    /// どの制御点も端と重なるほど小さければ `None`。
    fn end_directions(&self) -> Option<(Vec2, Vec2)> {
        let points = || self.0.iter().copied().map(project);
        let (start, end) = (self.start(), self.end());
        let leaving = points().find_map(|p| (p - start).normalized())?;
        let arriving = points().rev().find_map(|p| (end - p).normalized())?;
        Some((leaving, arriving))
    }

    /// 端と端をつなぐ線分と、`tolerance` の内側で重なるか。
    ///
    /// 重みは正なので、曲線は制御点の囲む範囲から出ない。制御点だけを見れば足りる。
    fn is_straight(&self, tolerance: f64) -> bool {
        let chord = Line::new(self.start(), self.end());
        let mut points = self.0.iter().copied().map(project);
        points.all(|p| chord.dist_to(p) <= tolerance)
    }

    /// 端の向き（[`Self::end_directions`]）がそろう 2 つの円弧。大きく曲がりすぎていれば `None`。
    fn biarc(&self, (leaving, arriving): (Vec2, Vec2)) -> Option<[PolyVertex; 2]> {
        let (start, end) = (self.start(), self.end());
        let chord = end - start;
        // 弦から 90 度以上それるものは、割ってから考える。円弧は半円より小さくなる。
        if leaving.dot(chord) <= 0.0 || arriving.dot(chord) <= 0.0 {
            return None;
        }
        // 両端から向きに沿って同じ長さだけ進んだ 2 点を結ぶと、そのまん中がつなぎ目になる。
        let along = chord.dot(leaving + arriving);
        let turn = 2.0 * (1.0 - leaving.dot(arriving)) * chord.len_sq();
        let reach = chord.len_sq() / (along + (along * along + turn).sqrt());
        let joint = (start + leaving * reach).lerp(end - arriving * reach, 0.5);
        let first = ArcSegment::bulge_tangent(start, leaving, joint)?;
        // 後ろの円弧は、終点から逆向きにたどって求める。
        let second = -ArcSegment::bulge_tangent(end, -arriving, joint)?;
        Some([
            PolyVertex::new(start, first),
            PolyVertex::new(joint, second),
        ])
    }

    /// 曲線の上のどの点も、2 つの円弧から `tolerance` より離れないか。
    fn is_near(&self, [a, b]: [PolyVertex; 2], tolerance: f64) -> bool {
        // 調べる所のあいだで少し外れるぶん、厳しく見る。
        let tolerance = 0.9 * tolerance;
        let first = Bow::new(a, b.point);
        let second = Bow::new(b, self.end());
        SAMPLES.iter().all(|&t| {
            let p = self.point_at(t);
            first.distance_to(p) <= tolerance || second.distance_to(p) <= tolerance
        })
    }
}

/// 半円より小さい円弧を、弦のまん中から見たもの。
///
/// 距離を三角関数なしで求めるために使う。[`crate::geom::Segment::dist_to`] では、曲線を読む時間の 8 割がその計算になった。
struct Bow {
    middle: Point2,
    along: Vec2,
    half: f64,
    /// 弦から弧までの高さ。弧が弦の右にあれば正（反時計回り）。
    height: f64,
}

impl Bow {
    fn new(from: PolyVertex, to: Point2) -> Self {
        let chord = to - from.point;
        let len = chord.len();
        Self {
            middle: from.point.lerp(to, 0.5),
            along: chord / len,
            half: len / 2.0,
            height: from.bulge * len / 2.0,
        }
    }

    /// 弧のすぐそばの点までの距離（端を越えていれば、越えた長さと比べて大きいほう）。離れた点では目安。
    ///
    /// 弦の両端と弧の頂点を通る円の式の値を、傾きで割って求める。遠い中心を使わないので、平らな弧でも桁が落ちない。
    fn distance_to(&self, p: Point2) -> f64 {
        let v = p - self.middle;
        let (x, y) = (self.along.dot(v), self.along.cross(v));
        let (half, height) = (self.half * self.half, self.height * self.height);
        let circle = self.height * (v.len_sq() - half) + y * (height - half);
        (circle.abs() / (half + height)).max(x.abs() - self.half)
    }
}

/// 図面全体で、曲線の近似に使う頂点の数。
///
/// 楕円 1 つは、ファイルでは 40 バイト、近似すると 100 頂点（2.4 KB）になる。歯止めが無いと、小さなファイルでメモリを
/// 使い切る。
pub(super) struct Budget {
    /// ここまでに使った数。
    used: usize,
    /// この数を超えたら、残りの曲線は粗くする。
    fine: usize,
    /// この数を超える曲線は、読まない。
    most: usize,
    /// 最後に [`Self::start`] を呼んだ後で、粗くした・読まなかった曲線があるか。
    pub is_coarse: bool,
    pub is_over: bool,
}

impl Budget {
    pub(super) fn new(fine: usize, most: usize) -> Self {
        Self {
            used: 0,
            fine,
            most,
            is_coarse: false,
            is_over: false,
        }
    }

    /// 次の図形を読み始める。
    pub(super) fn start(&mut self) {
        (self.is_coarse, self.is_over) = (false, false);
    }
}

/// 曲線を、円弧と線分の区間に置き換えていく。
struct Fitter {
    /// 曲線から離れてよい距離。
    tolerance: f64,
    /// 頂点の数の上限。超えたら、途中でやめる。
    most: usize,
    /// 終点を除いた、ここまでの頂点。
    vertices: Vec<PolyVertex>,
}

impl Fitter {
    fn push(&mut self, vertex: PolyVertex, end: Point2) {
        // 長さの無い区間は作らない。
        if vertex.point.dist(end) > 0.0 {
            self.vertices.push(vertex);
        }
    }

    /// `curve` を足す。`splits` は、ここまでに割った回数。
    fn add(&mut self, curve: &Bezier, splits: u32) {
        if self.vertices.len() > self.most {
            return;
        }
        let end = curve.end();
        let directions = curve.end_directions();
        // 見て分からないほど平らか、点とみなす幅より小さければ、直線の区間にする。小さすぎるものは、割っても
        // 円弧の向きが決まらない。
        let Some(directions) = directions.filter(|_| !curve.is_straight(self.tolerance / 100.0))
        else {
            self.push(PolyVertex::from(curve.start()), end);
            return;
        };
        let arcs = curve.biarc(directions);
        // 割る回数を使い切ったら、離れていても、直線よりは近い。
        let is_last = splits == MAX_SPLITS;
        if let Some(arcs) = arcs.filter(|a| is_last || curve.is_near(*a, self.tolerance)) {
            self.push(arcs[0], arcs[1].point);
            self.push(arcs[1], end);
            return;
        }
        if is_last {
            self.push(PolyVertex::from(curve.start()), end);
            return;
        }
        let (front, back) = curve.split();
        self.add(&front, splits + 1);
        self.add(&back, splits + 1);
    }
}

/// つながったベジエ曲線の並びを、1 本のポリラインか線分にする。点に潰れているか、頂点が多すぎれば `None`。
fn fit(curves: &[Bezier], budget: &mut Budget) -> Option<Geometry> {
    let on_curve = |c: &Bezier| [0.0, 0.25, 0.5, 0.75, 1.0].map(|t| c.point_at(t));
    let size = Aabb::from_points(curves.iter().flat_map(on_curve))
        .size()
        .len();
    if is_zero_len(size) {
        return None;
    }
    let is_coarse = budget.used > budget.fine;
    let ratio = if is_coarse {
        COARSE_RATIO
    } else {
        CURVE_FIT_RATIO
    };
    let mut fitter = Fitter {
        tolerance: size * ratio,
        most: budget.most.saturating_sub(budget.used),
        vertices: Vec::with_capacity(2 * curves.len() + 1),
    };
    for curve in curves {
        fitter.add(curve, 0);
    }
    // 途中でやめた曲線のぶんも数える。数えないと、大きすぎる曲線が並んだときに、毎回上限まで計算する。
    budget.used += fitter.vertices.len();
    if fitter.vertices.len() > fitter.most {
        budget.is_over = true;
        return None;
    }
    budget.is_coarse |= is_coarse;
    let end = curves.last()?.end();
    let start = fitter.vertices.first()?.point;
    // 始点へ戻る曲線は、終点を繰り返さずに閉じる。
    let mut shape = Polyline::with_bulges(fitter.vertices, true);
    if shape.can_close() && start.dist(end) <= fitter.tolerance {
        return Some(Geometry::Polyline(shape));
    }
    if shape.vertices.len() == 1 && !shape.has_bulge() {
        return Some(Geometry::Line(Line::new(start, end)));
    }
    shape.vertices.push(PolyVertex::from(end));
    shape.closed = false;
    Some(Geometry::Polyline(shape))
}

/// 値を読む。読めない値は NaN にして、その図形だけを読まずに数える（[`super::range`]）。読まないで済んで
/// いた種類の図形なので、値 1 つのために、開けていたファイルを開けなくしない。
pub(super) fn number(p: Pair<'_>) -> f64 {
    parse_f64_pair(p).unwrap_or(f64::NAN)
}

/// 点を、x の組から始めて足す。y の組が無ければ 0 のまま。
pub(super) fn add_point(points: &mut Vec<Point2>, p: Pair<'_>, is_x: bool) {
    if is_x {
        points.push(Point2::new(number(p), 0.0));
    } else if let Some(last) = points.last_mut() {
        last.y = number(p);
    }
}

/// `SPLINE` を読む。形が決まらない（節点の数が合わない・減っている、重みが 0 以下など）なら `None`。
///
/// 面の向き（210）は、平らな曲線がどの面にあるかを言うだけで、座標はワールド座標のまま。
pub(super) fn spline(attrs: &[Pair<'_>], budget: &mut Budget) -> Option<Geometry> {
    let mut flags = 0;
    let mut degree = 3;
    let mut knots = Vec::new();
    let mut weights = Vec::new();
    let (mut controls, mut through) = (Vec::new(), Vec::new());
    let (mut leaving, mut arriving) = (Vec::new(), Vec::new());
    for &p in attrs {
        match p.code {
            70 => flags = p.value.parse().ok()?,
            71 => degree = p.value.parse().ok()?,
            40 => knots.push(number(p)),
            41 => weights.push(number(p)),
            10 | 20 => add_point(&mut controls, p, p.code == 10),
            11 | 21 => add_point(&mut through, p, p.code == 11),
            12 | 22 => add_point(&mut leaving, p, p.code == 12),
            13 | 23 => add_point(&mut arriving, p, p.code == 13),
            _ => {}
        }
    }
    let spline = BSpline {
        degree,
        knots,
        weights,
        controls,
    };
    let curves = spline.beziers().or_else(|| {
        // 制御点が無い（または使えない）なら、通過点から作る。
        let is_closed = flags & 1 != 0;
        if is_closed && through.first() != through.last() {
            through.extend(through.first().copied());
        }
        let direction = |v: &[Point2]| v.first().and_then(|v| v.to_vec().normalized());
        curves_through(&through, direction(&leaving), direction(&arriving))
    })?;
    fit(&curves, budget)
}

/// 非一様有理 B スプライン。
struct BSpline {
    degree: usize,
    knots: Vec<f64>,
    /// 制御点の重み。空なら、どれも 1。
    weights: Vec<f64>,
    controls: Vec<Point2>,
}

impl BSpline {
    /// 節点の区間ごとのベジエ曲線。値が合わなければ `None`。
    fn beziers(&self) -> Option<Vec<Bezier>> {
        let Self {
            degree,
            knots,
            weights,
            controls,
        } = self;
        let (degree, count) = (*degree, controls.len());
        let is_ordered = knots.windows(2).all(|pair| pair[0] <= pair[1]);
        if !(1..=MAX_DEGREE).contains(&degree)
            || count <= degree
            || knots.len() != count + degree + 1
            || !(is_ordered && knots.iter().all(|k| k.is_finite()))
            || !controls.iter().all(|p| is_point_sound(*p))
        {
            return None;
        }
        let heaviest = weights.iter().copied().fold(0.0, f64::max);
        // 比がけた違いだと、軽いほうが丸めで消える。0 以下と NaN もここで外れる。
        let are_sound = weights.iter().all(|w| *w > heaviest * EPS_REL);
        if !weights.is_empty() && !(weights.len() == count && heaviest.is_finite() && are_sound) {
            return None;
        }
        let points: Vec<[f64; 3]> = controls
            .iter()
            .enumerate()
            .map(|(i, p)| weighted(*p, weights.get(i).map_or(1.0, |w| w / heaviest)))
            .collect();

        // 曲線があるのは、端の `degree` 個ずつを除いた節点のあいだだけ（端が固定でないものと、一周するもの）。
        let mut curves: Vec<Bezier> = Vec::new();
        for span in degree..count {
            let (from, to) = (knots[span], knots[span + 1]);
            if from >= to {
                continue;
            }
            let step = |d: &mut Controls, level: usize, at: f64| {
                for j in (level..=degree).rev() {
                    let low = knots[span - degree + j];
                    let high = knots[span + 1 + j - level];
                    d[j] = mix(d[j - 1], d[j], (at - low) / (high - low));
                }
            };
            // ベジエの `i` 番目の制御点は、区間の始まりを `degree - i` 回・終わりを `i` 回使った極形式の値。
            // 終わりを使うところまでは、1 つ前の制御点と同じ計算になる。
            let mut ends: Controls = [[0.0; 3]; MAX_DEGREE + 1];
            ends[..=degree].copy_from_slice(&points[span - degree..=span]);
            let mut curve = Vec::with_capacity(degree + 1);
            for i in 0..=degree {
                if i > 0 {
                    step(&mut ends, i, to);
                }
                let mut d = ends;
                for level in i + 1..=degree {
                    step(&mut d, level, from);
                }
                curve.push(d[degree]);
            }
            let curve = Bezier(curve).balanced();
            // 節点が次数より多く重なると、曲線はそこで切れる。1 本の線にならない。
            let before = curves.last().map(Bezier::end);
            if before.is_some_and(|end| !end.eq_tol(curve.start())) {
                return None;
            }
            curves.push(curve);
        }
        (!curves.is_empty()).then_some(curves)
    }
}

/// 点を順に通る 3 次の曲線。向きと曲がり方が、どの点でもつながる。
///
/// ほかの CAD と同じく、点の間隔を点と点の距離で決め、端の向きが無ければ、端で曲がりが 0 になるようにする。
fn curves_through(
    points: &[Point2],
    leaving: Option<Vec2>,
    arriving: Option<Vec2>,
) -> Option<Vec<Bezier>> {
    if !points.iter().all(|p| is_point_sound(*p)) {
        return None;
    }
    let mut points = points.to_vec();
    points.dedup_by(|a, b| a.eq_tol(*b));
    let steps: Vec<f64> = points.windows(2).map(|p| p[0].dist(p[1])).collect();
    let last = steps.len().checked_sub(1)?;
    // どの点でも曲がり方がつながる、という連立方程式を、上から順に消していく。未知数は各点での速さ `v`。
    // 1 行は `below·v[i-1] + diagonal·v[i] + above·v[i+1] = value`。
    let slope = |i: usize| (points[i + 1] - points[i]) * (3.0 / steps[i]);
    let mut rows: Vec<(f64, Vec2)> = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let (below, diagonal, above, value) = match (i, leaving, arriving) {
            (0, Some(direction), _) => (0.0, 1.0, 0.0, direction),
            (0, None, _) => (0.0, 2.0, 1.0, slope(0)),
            (i, _, Some(direction)) if i > last => (0.0, 1.0, 0.0, direction),
            (i, _, None) if i > last => (1.0, 2.0, 0.0, slope(last)),
            _ => {
                let (before, after) = (1.0 / steps[i - 1], 1.0 / steps[i]);
                let value = slope(i - 1) * before + slope(i) * after;
                (before, 2.0 * (before + after), after, value)
            }
        };
        let (above_before, value_before) = rows.last().copied().unwrap_or((0.0, Vec2::ZERO));
        let pivot = diagonal - below * above_before;
        rows.push((above / pivot, (value - value_before * below) / pivot));
    }
    let mut speeds = vec![Vec2::ZERO; points.len()];
    let mut next = Vec2::ZERO;
    for (speed, (above, value)) in speeds.iter_mut().zip(&rows).rev() {
        next = *value - next * *above;
        *speed = next;
    }
    let curve = |i: usize| {
        let third = steps[i] / 3.0;
        let (a, b) = (points[i], points[i + 1]);
        let controls = [a, a + speeds[i] * third, b - speeds[i + 1] * third, b];
        Bezier(controls.map(|p| weighted(p, 1.0)).to_vec())
    };
    Some((0..steps.len()).map(curve).collect())
}

/// 点を順に通る曲線。端では、隣の点へまっすぐ向かう。点が足りないか、値が壊れていれば `None`。
pub(super) fn through(points: &[Point2], budget: &mut Budget) -> Option<Geometry> {
    let mut steps = points.windows(2).filter_map(|w| (w[1] - w[0]).normalized());
    let leaving = steps.next();
    let arriving = steps.next_back().or(leaving);
    fit(&curves_through(points, leaving, arriving)?, budget)
}

/// `ELLIPSE` を読む。値が壊れているか、点に潰れていれば `None`。
///
/// 中心・長軸・面の向きはワールド座標なので、傾いた面の楕円も、上から見た形がそのまま決まる。短軸は、面の向きと
/// 長軸のどちらにも直角で、長さは比（40）で決まる。面が裏を向いていれば、時計回りになる。
pub(super) fn ellipse(attrs: &[Pair<'_>], budget: &mut Budget) -> Option<Geometry> {
    let (mut center, mut major, mut normal) = (Point2::ORIGIN, [0.0; 3], [0.0, 0.0, 1.0]);
    let (mut short_side, mut from, mut to) = (1.0, 0.0, TAU);
    for &p in attrs {
        match p.code {
            10 => center.x = number(p),
            20 => center.y = number(p),
            11 => major[0] = number(p),
            21 => major[1] = number(p),
            31 => major[2] = number(p),
            40 => short_side = number(p),
            41 => from = number(p),
            42 => to = number(p),
            210 => normal[0] = number(p),
            220 => normal[1] = number(p),
            230 => normal[2] = number(p),
            _ => {}
        }
    }
    let [nx, ny, nz] = unit(normal);
    let u = Vec2::new(major[0], major[1]);
    let v = Vec2::new(ny * major[2] - nz * major[1], nz * major[0] - nx * major[2]) * short_side;
    elliptical(center, u, v, (from, to), budget)
}

/// `center + u cos t + v sin t` の、`t` が始まりから終わりまでの弧。`u` と `v` は直交していなくてもよい（上から見た、
/// 傾いた面の楕円）。点に潰れているか、角度が壊れていれば `None`。
pub(super) fn elliptical(
    center: Point2,
    u: Vec2,
    v: Vec2,
    (from, to): (f64, f64),
    budget: &mut Budget,
) -> Option<Geometry> {
    // 数でない値は、いくら割っても曲線に合わず、頂点も増えない（頂点の数の上限でも止まらない）。
    let ends = [center, center + u, center + v];
    if !(to - from).is_finite() || !ends.iter().all(|p| is_point_sound(*p)) {
        return None;
    }

    // 1 周は、桁を落として書かれる（`6.283185`）ので、曲線の許す幅と同じだけ大目に見る。
    let turn = to - from;
    let is_whole = eq_angle(turn, 0.0) || turn.abs() >= TAU * (1.0 - CURVE_FIT_RATIO);
    let turn = if is_whole { TAU } else { wrap_2pi(turn) };
    let offset = |angle: f64| u * angle.cos() + v * angle.sin();
    let (long, short) = (u.len(), v.len());
    let is_circle =
        !is_zero_len(long) && eq_len(short / long, 1.0) && is_zero_len(u.dot(v) / (long * long));
    if is_circle && is_whole {
        return Some(Geometry::Circle(Circle::new(center, long)));
    }
    if is_circle {
        let [mut start, mut end] = [from, from + turn].map(|angle| offset(angle).angle());
        if u.cross(v) < 0.0 {
            std::mem::swap(&mut start, &mut end);
        }
        return Some(Geometry::Arc(Arc::new(center, long, start, end)));
    }

    // 90 度までの楕円の弧は、2 次の有理ベジエ曲線 1 本で、ちょうど表せる。まん中の制御点は、両端の接線の交点。
    let count = (1..4).find(|n| turn <= FRAC_PI_2 * f64::from(*n));
    let count = count.unwrap_or(4);
    let half = turn / f64::from(count) / 2.0;
    let quarter = |n: u32| {
        let angle = |halves: u32| from + half * f64::from(halves);
        Bezier(vec![
            weighted(center + offset(angle(2 * n)), 1.0),
            weighted(center + offset(angle(2 * n + 1)) / half.cos(), half.cos()),
            weighted(center + offset(angle(2 * n + 2)), 1.0),
        ])
    };
    fit(&(0..count).map(quarter).collect::<Vec<_>>(), budget)
}

/// 長さを 1 にそろえた、面の向き。向きが無ければ上（既定の向き）。
fn unit(normal: [f64; 3]) -> [f64; 3] {
    let len = normal.iter().map(|n| n * n).sum::<f64>().sqrt();
    if len.is_finite() && !is_zero_len(len) {
        normal.map(|n| n / len)
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[cfg(test)]
mod tests;
