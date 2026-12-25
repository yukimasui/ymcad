//! 図形同士の交点計算。
//!
//! すべて **有界な実体**（線分・円弧）の実際の範囲上の交点だけを返す。
//! 無限直線や全周の円としての交点ではないことに注意。
//! 接する場合はほぼ同一の 2 点ではなく、必ず 1 点だけを返す。

use super::arc::{Arc, Circle};
use super::line::Line;
use super::point::{Point2, Vec2};
use super::polyline::Polyline;
use super::segment::{ArcSegment, Segment};
use super::tolerance::{eq_len, gt_len, is_zero_len, len_tolerance, lt_len, EPS_REL};
use super::xline::Xline;
use crate::entity::Geometry;

/// パラメータ `t` が `[0, 1]` にトレランス込みで収まるか（線分・円弧の範囲判定用）。
fn in_unit_range(t: f64) -> bool {
    !lt_len(t, 0.0) && !gt_len(t, 1.0)
}

/// 2 線分の交点。0 個または 1 個。
///
/// 平行（外積がゼロ）な場合は、重なっていても空を返す
/// （無限個の交点は表現できないため）。
#[must_use]
pub fn line_line(a: &Line, b: &Line) -> Vec<Point2> {
    let d1 = a.vector();
    let d2 = b.vector();
    let denom = d1.cross(d2);
    if is_zero_len(denom) {
        return Vec::new();
    }

    let diff = b.a - a.a;
    let t = diff.cross(d2) / denom;
    let u = diff.cross(d1) / denom;

    if in_unit_range(t) && in_unit_range(u) {
        vec![a.point_at(t)]
    } else {
        Vec::new()
    }
}

/// 線分と円の交点。0〜2 個。
#[must_use]
pub fn line_circle(l: &Line, c: &Circle) -> Vec<Point2> {
    if l.is_degenerate() {
        return if is_zero_len(c.dist_to(l.a)) {
            vec![l.a]
        } else {
            Vec::new()
        };
    }

    let d = l.vector();
    let f = l.a - c.center;
    let a_coef = d.dot(d);
    let b_coef = 2.0 * f.dot(d);
    let c_coef = f.dot(f) - c.radius * c.radius;

    let disc = b_coef * b_coef - 4.0 * a_coef * c_coef;
    if lt_len(disc, 0.0) {
        return Vec::new();
    }

    // わずかに負になった丸め誤差を吸収するための数値的な安全策（幾何判定ではない）。
    let sqrt_disc = disc.max(0.0).sqrt();
    let t1 = (-b_coef - sqrt_disc) / (2.0 * a_coef);
    let t2 = (-b_coef + sqrt_disc) / (2.0 * a_coef);

    let mut pts = Vec::new();
    if eq_len(t1, t2) {
        // 接する場合はほぼ同一の 2 点ではなく 1 点だけを返す。
        if in_unit_range(t1) {
            pts.push(l.point_at(t1));
        }
    } else {
        if in_unit_range(t1) {
            pts.push(l.point_at(t1));
        }
        if in_unit_range(t2) {
            pts.push(l.point_at(t2));
        }
    }
    pts
}

/// 線分と円弧の交点。0〜2 個。円との交点のうち円弧の掃引範囲内のものだけを残す。
#[must_use]
pub fn line_arc(l: &Line, a: &Arc) -> Vec<Point2> {
    let c = Circle::new(a.center, a.radius);
    line_circle(l, &c)
        .into_iter()
        .filter(|&p| a.contains_angle((p - a.center).angle()))
        .collect()
}

/// 2 円の交点。0〜2 個。同一円・同心円は無限個の交点になるため空を返す。
#[must_use]
pub fn circle_circle(a: &Circle, b: &Circle) -> Vec<Point2> {
    let d = a.center.dist(b.center);
    if is_zero_len(d) {
        return Vec::new();
    }
    if gt_len(d, a.radius + b.radius) || lt_len(d, (a.radius - b.radius).abs()) {
        return Vec::new();
    }

    let dir = (b.center - a.center) / d;
    let aa = (d * d - b.radius * b.radius + a.radius * a.radius) / (2.0 * d);
    // わずかに負になった丸め誤差を吸収するための数値的な安全策（幾何判定ではない）。
    let h_sq = (a.radius * a.radius - aa * aa).max(0.0);
    let h = h_sq.sqrt();
    let mid = a.center + dir * aa;

    if is_zero_len(h) {
        // 接する場合はほぼ同一の 2 点ではなく 1 点だけを返す。
        vec![mid]
    } else {
        let perp = dir.perp();
        vec![mid + perp * h, mid - perp * h]
    }
}

/// 2 円弧の交点。0〜2 個。互いの掃引範囲内のものだけを残す。
#[must_use]
pub fn arc_arc(a: &Arc, b: &Arc) -> Vec<Point2> {
    let ca = Circle::new(a.center, a.radius);
    let cb = Circle::new(b.center, b.radius);
    circle_circle(&ca, &cb)
        .into_iter()
        .filter(|&p| {
            a.contains_angle((p - a.center).angle()) && b.contains_angle((p - b.center).angle())
        })
        .collect()
}

/// 円と円弧の交点。0〜2 個。円弧の掃引範囲内のものだけを残す。
#[must_use]
pub fn circle_arc(c: &Circle, a: &Arc) -> Vec<Point2> {
    let ca = Circle::new(a.center, a.radius);
    circle_circle(c, &ca)
        .into_iter()
        .filter(|&p| a.contains_angle((p - a.center).angle()))
        .collect()
}

// ---------------------------------------------------------------------------
// 作図線（無限直線）との交点
// ---------------------------------------------------------------------------
//
// 作図線は無限に伸びるので、相手側の範囲だけを見ればよい。
// 実装は「作図線から十分な長さの線分を作って既存の関数へ渡す」形にはしない。
// 十分な長さを決められないうえ、相手が遠方にあると届かないため。
// 代わりに、作図線をパラメータ表現のまま扱う。

/// 作図線と線分の交点。0 個または 1 個。
///
/// 線分の範囲内にある交点だけを返す。平行なら空。
#[must_use]
pub fn xline_line(x: &Xline, l: &Line) -> Vec<Point2> {
    let d = l.vector();
    let denom = x.direction.cross(d);
    if is_zero_len(denom) {
        return Vec::new();
    }
    // x.origin + s * x.direction == l.a + u * d を解く。線分側の u だけ範囲を見る。
    let diff = l.a - x.origin;
    let u = diff.cross(x.direction) / denom;
    if in_unit_range(u) {
        vec![l.point_at(u)]
    } else {
        Vec::new()
    }
}

/// 作図線と円の交点。0〜2 個。接する場合は 1 個。
#[must_use]
pub fn xline_circle(x: &Xline, c: &Circle) -> Vec<Point2> {
    // 中心から直線への垂線の足を基準に、半弦長を求める。
    let foot = x.closest_point(c.center);
    let dist = c.center.dist(foot);
    if gt_len(dist, c.radius) {
        return Vec::new();
    }
    if eq_len(dist, c.radius) {
        return vec![foot];
    }
    let half_chord = (c.radius * c.radius - dist * dist).max(0.0).sqrt();
    if is_zero_len(half_chord) {
        return vec![foot];
    }
    vec![
        foot + x.direction * half_chord,
        foot - x.direction * half_chord,
    ]
}

/// 作図線と円弧の交点。円弧の掃引範囲にある交点だけを返す。
#[must_use]
pub fn xline_arc(x: &Xline, a: &Arc) -> Vec<Point2> {
    let circle = Circle::new(a.center, a.radius);
    xline_circle(x, &circle)
        .into_iter()
        .filter(|p| a.contains_angle((*p - a.center).angle()))
        .collect()
}

/// 作図線同士の交点。0 個または 1 個。平行なら空。
#[must_use]
pub fn xline_xline(a: &Xline, b: &Xline) -> Vec<Point2> {
    let denom = a.direction.cross(b.direction);
    if is_zero_len(denom) {
        return Vec::new();
    }
    let s = (b.origin - a.origin).cross(b.direction) / denom;
    vec![a.point_at(s)]
}

// ---------------------------------------------------------------------------
// ポリラインの円弧の区間との交点
// ---------------------------------------------------------------------------
//
// 円弧の区間は、平らになるほど半径がいくらでも大きくなる。`Arc`（中心・半径・角度）へ直して
// 上の関数へ渡すと、中心が遠すぎて交点が大きくずれる（[`super::segment`] の説明を参照）。
// そこで、中心と半径を求めない形の円の式のまま解く。

/// 円周を、`origin` からの変位 `q` の 2 次式 `α|q|² + β·q + γ = 0` で表したもの。
///
/// `|β|² − 4αγ = 1` になるように正規化してある（円周の上で式の傾きが 1 になり、
/// 値が円周までの符号つき距離とほぼ同じになる）。`α` は曲率の半分なので、
/// 平らな弧では 0 に近づくだけで、どの係数も有限のまま精度が落ちない。
#[derive(Clone, Copy, Debug)]
pub(super) struct Rim {
    origin: Point2,
    alpha: f64,
    beta: Vec2,
    gamma: f64,
    /// この係数を作った長さ（円なら半径、弧なら弦長）。丸め誤差の大きさの目安。
    size: f64,
}

impl Rim {
    pub(super) fn of_circle(c: &Circle) -> Self {
        Self {
            origin: c.center,
            alpha: 0.5 / c.radius,
            beta: Vec2::ZERO,
            gamma: -0.5 * c.radius,
            size: c.radius,
        }
    }

    pub(super) fn of_segment(a: &ArcSegment) -> Self {
        let (sin, cos) = a.half_sin_cos();
        let chord = a.chord().vector();
        let length = chord.len();
        Self {
            origin: a.chord().midpoint(),
            alpha: sin / length,
            beta: chord.perp() * (-cos / length),
            gamma: -0.25 * sin * length,
            size: length,
        }
    }

    /// 円周からの（ほぼ）符号つき距離。`q` は `origin` からの変位。
    fn at(&self, q: Vec2) -> f64 {
        self.alpha * q.len_sq() + self.beta.dot(q) + self.gamma
    }

    /// 円周から `p` までの、ほぼ符号つきの距離（近いほど正確）。
    pub(super) fn offset(&self, p: Point2) -> f64 {
        self.at(p - self.origin)
    }

    /// 同じ円周を、別の点を原点にして表し直す。
    fn seen_from(&self, origin: Point2) -> Self {
        let shift = origin - self.origin;
        Self {
            origin,
            alpha: self.alpha,
            beta: self.beta + shift * (2.0 * self.alpha),
            gamma: self.at(shift),
            size: self.size,
        }
    }

    /// 点 `through` を通り単位ベクトル `dir` を向く直線との交点。直線に沿った順に 0〜2 個。
    /// 接する場合は 1 個。
    pub(super) fn meet_line(&self, through: Point2, dir: Vec2) -> [Option<Point2>; 2] {
        // 原点から直線へ下ろした足を基準にする。`through` が遠くにあっても桁落ちしない。
        let foot = dir.perp() * dir.cross(through - self.origin);
        // 足からの距離 t について `α t² + 2h t + g = 0`。
        let h = 0.5 * self.beta.dot(dir);
        let g = self.at(foot);
        let disc = h * h - self.alpha * g;

        // 直線が円の内側へ食い込む深さ（半径 − 中心から直線までの距離）。負なら離れている。
        // 半径も中心までの距離も桁違いに大きくなりうるので、差を取らずに求める。
        let lean = (dir.cross(self.beta) + 2.0 * self.alpha * dir.cross(foot)).abs();
        let depth = 2.0 * disc / (self.alpha.abs() * (1.0 + lean));
        let tolerance = len_tolerance(self.size, foot.len());

        let on = |t: f64| Some(self.origin + foot + dir * t);
        if depth < -tolerance {
            [None, None]
        } else if depth <= tolerance {
            // 接する場合はほぼ同一の 2 点ではなく、中心から下ろした足の 1 点だけを返す。
            [on(-h / self.alpha), None]
        } else {
            // 2 つの根の片方は、そのまま解くと桁落ちする（平らな弧では `α` がほぼ 0）。
            // 桁落ちしないほうを先に求め、もう片方は根の積から出す。
            let q = -(h + disc.sqrt().copysign(h));
            let (t, u) = (q / self.alpha, g / q);
            [on(t.min(u)), on(t.max(u))]
        }
    }

    /// 2 つの円周の交点。0〜2 個。同じ円・同心円は無限個か 0 個なので空を返す。
    pub(super) fn meet(&self, other: &Self) -> [Option<Point2>; 2] {
        // 小さいほう（曲率の大きいほう）の円の上で解く。ほぼ直線の弧と小さな円なら、
        // 「直線と円の交点」とほとんど同じ計算になり、精度が落ちない。
        let (small, big) = if self.alpha.abs() >= other.alpha.abs() {
            (self, other)
        } else {
            (other, self)
        };
        let big = big.seen_from(small.origin);
        // 2 次の項を消すと、2 つの交点を通る直線 `normal·q + offset = 0` が残る。
        let (n1, n2) = (big.beta * small.alpha, small.beta * big.alpha);
        let normal = n1 - n2;
        let offset = small.alpha * big.gamma - big.alpha * small.gamma;
        let length = normal.len();
        // 長さは「中心どうしの距離 × 2|α1 α2|」。中心が重なっているか、
        // 引き算で桁が残らないほど同じ円に近ければ、交点は決まらない。
        let centers = length / (2.0 * (small.alpha * big.alpha).abs());
        if is_zero_len(centers) || length <= EPS_REL * (n1.len() + n2.len()) {
            return [None, None];
        }
        let unit = normal / length;
        let through = small.origin - unit * (offset / length);
        let small = Self {
            size: small.size.max(big.size),
            ..*small
        };
        small.meet_line(through, unit.perp())
    }
}

/// 円周の上の点 `p` が、円弧の区間の範囲に（両端を含めて）入っているか。
fn is_within(a: &ArcSegment, p: Point2) -> bool {
    in_unit_range(a.closest_param(p))
}

/// 線分と円弧の区間の交点。0〜2 個。
#[must_use]
pub fn line_arc_segment(l: &Line, a: &ArcSegment) -> Vec<Point2> {
    let Some(dir) = l.dir() else {
        return if is_zero_len(a.dist_to(l.a)) {
            vec![l.a]
        } else {
            Vec::new()
        };
    };
    Rim::of_segment(a)
        .meet_line(l.a, dir)
        .into_iter()
        .flatten()
        .filter(|p| in_unit_range(l.closest_param(*p)) && is_within(a, *p))
        .collect()
}

/// 作図線と円弧の区間の交点。0〜2 個。
#[must_use]
pub fn xline_arc_segment(x: &Xline, a: &ArcSegment) -> Vec<Point2> {
    Rim::of_segment(a)
        .meet_line(x.origin, x.direction)
        .into_iter()
        .flatten()
        .filter(|p| is_within(a, *p))
        .collect()
}

/// 円と円弧の区間の交点。0〜2 個。
#[must_use]
pub fn circle_arc_segment(c: &Circle, a: &ArcSegment) -> Vec<Point2> {
    if c.is_degenerate() {
        return Vec::new();
    }
    Rim::of_circle(c)
        .meet(&Rim::of_segment(a))
        .into_iter()
        .flatten()
        .filter(|p| is_within(a, *p))
        .collect()
}

/// 円弧と円弧の区間の交点。0〜2 個。
#[must_use]
pub fn arc_arc_segment(arc: &Arc, a: &ArcSegment) -> Vec<Point2> {
    circle_arc_segment(&Circle::new(arc.center, arc.radius), a)
        .into_iter()
        .filter(|p| arc.contains_angle((*p - arc.center).angle()))
        .collect()
}

/// 円弧の区間どうしの交点。0〜2 個。
#[must_use]
pub fn arc_segments(a: &ArcSegment, b: &ArcSegment) -> Vec<Point2> {
    Rim::of_segment(a)
        .meet(&Rim::of_segment(b))
        .into_iter()
        .flatten()
        .filter(|p| is_within(a, *p) && is_within(b, *p))
        .collect()
}

/// 線分とポリラインの交点。区間の順に並ぶ（隣り合う区間のつなぎ目では同じ点が 2 回出る）。
#[must_use]
pub fn line_polyline(l: &Line, p: &Polyline) -> Vec<Point2> {
    p.segments()
        .flat_map(|s| match s {
            Segment::Line(seg) => line_line(l, &seg),
            Segment::Arc(arc) => line_arc_segment(l, &arc),
        })
        .collect()
}

/// 作図線とポリラインの交点。区間の順に並ぶ（隣り合う区間のつなぎ目では同じ点が 2 回出る）。
#[must_use]
pub fn xline_polyline(x: &Xline, p: &Polyline) -> Vec<Point2> {
    p.segments()
        .flat_map(|s| match s {
            Segment::Line(seg) => xline_line(x, &seg),
            Segment::Arc(arc) => xline_arc_segment(x, &arc),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// パラメータつきの交点 — TRIM / EXTEND 用
// ---------------------------------------------------------------------------
//
// 上の関数群は交点の座標しか返さない。TRIM は「線分のどちら側を切るか」を、
// EXTEND は「どちらへ伸ばすか」を決める必要があり、そのためには
// **対象図形上のどこで交わったか**をパラメータで知る必要がある。

/// 線分 `target` 上での交点パラメータ（`0.0` が始点、`1.0` が終点）。
///
/// `cutter` は有界な実体として扱う（線分なら線分の範囲内でのみ交わる）。
/// 結果は昇順に並ぶ。
#[must_use]
pub fn line_params_against(target: &Line, cutter: &Geometry) -> Vec<f64> {
    let mut params: Vec<f64> = intersections_with(target, cutter)
        .into_iter()
        .map(|p| target.closest_param(p))
        .filter(|t| in_unit_range(*t))
        .collect();
    params.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    params.dedup_by(|a, b| eq_len(*a, *b));
    params
}

/// 線分を **無限直線として延長したとき** の交点パラメータ。
///
/// EXTEND が「伸ばした先で何と交わるか」を知るために使う。
/// `0.0` が始点、`1.0` が終点なので、`t > 1.0` は終点側、`t < 0.0` は始点側の延長。
///
/// 相手（`cutter`）は有界な実体のまま扱う。伸ばすのは対象だけで、
/// 相手まで無限に延ばしてしまうと AutoCAD の挙動と食い違う。
#[must_use]
pub fn line_params_extended(target: &Line, cutter: &Geometry) -> Vec<f64> {
    let Some(dir) = target.dir() else {
        return Vec::new();
    };
    let Some(infinite) = Xline::new(target.a, dir) else {
        return Vec::new();
    };
    let length = target.length();
    if is_zero_len(length) {
        return Vec::new();
    }

    let hits = match cutter {
        Geometry::Line(l) => xline_line(&infinite, l),
        Geometry::Circle(c) => xline_circle(&infinite, c),
        Geometry::Arc(a) => xline_arc(&infinite, a),
        Geometry::Xline(x) => xline_xline(&infinite, x),
        Geometry::Polyline(p) => xline_polyline(&infinite, p),
        // 字の線は、切ったり伸ばしたりする相手にならない。
        Geometry::Text(_) => Vec::new(),
        // インスタンスは**呼び出し側が事前に展開する**約束
        // （`command::edit_geometry::cutters_except` を参照）。
        // ここで定義を引けるようにすると、交点計算が図面の状態に依存してしまう。
        Geometry::Instance(_) => Vec::new(),
    };

    // 無限直線のパラメータ（距離）を、線分のパラメータ（0..1）へ直す。
    let mut params: Vec<f64> = hits
        .into_iter()
        .map(|p| infinite.param_at(p) / length)
        .collect();
    params.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    params.dedup_by(|a, b| eq_len(*a, *b));
    params
}

/// 線分と任意の図形の交点（どちらも有界な範囲で）。
fn intersections_with(target: &Line, cutter: &Geometry) -> Vec<Point2> {
    match cutter {
        Geometry::Line(l) => line_line(target, l),
        Geometry::Circle(c) => line_circle(target, c),
        Geometry::Arc(a) => line_arc(target, a),
        Geometry::Xline(x) => xline_line(x, target),
        Geometry::Polyline(p) => line_polyline(target, p),
        Geometry::Text(_) => Vec::new(),
        // 上と同じ。インスタンスは呼び出し側が展開してから渡す。
        Geometry::Instance(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::point::Point2;
    use std::f64::consts::PI;

    #[test]
    fn line_line_crossing() {
        let a = Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 10.0));
        let b = Line::new(Point2::new(0.0, 10.0), Point2::new(10.0, 0.0));
        let pts = line_line(&a, &b);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].eq_tol(Point2::new(5.0, 5.0)));
    }

    #[test]
    fn line_line_parallel_no_intersection() {
        let a = Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0));
        let b = Line::new(Point2::new(0.0, 1.0), Point2::new(10.0, 1.0));
        assert!(line_line(&a, &b).is_empty());
    }

    #[test]
    fn line_line_segments_not_reaching_each_other() {
        // 延長すれば交わるが、線分としては交わらないケース。
        let a = Line::new(Point2::new(0.0, 0.0), Point2::new(1.0, 1.0));
        let b = Line::new(Point2::new(0.0, 10.0), Point2::new(1.0, 9.0));
        assert!(line_line(&a, &b).is_empty());
    }

    #[test]
    fn line_line_touching_at_endpoint() {
        let a = Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0));
        let b = Line::new(Point2::new(10.0, 0.0), Point2::new(10.0, 10.0));
        let pts = line_line(&a, &b);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].eq_tol(Point2::new(10.0, 0.0)));
    }

    #[test]
    fn line_circle_two_points() {
        let l = Line::new(Point2::new(-10.0, 0.0), Point2::new(10.0, 0.0));
        let c = Circle::new(Point2::ORIGIN, 5.0);
        let pts = line_circle(&l, &c);
        assert_eq!(pts.len(), 2);
    }

    #[test]
    fn line_circle_tangent_single_point() {
        let l = Line::new(Point2::new(-10.0, 5.0), Point2::new(10.0, 5.0));
        let c = Circle::new(Point2::ORIGIN, 5.0);
        let pts = line_circle(&l, &c);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].eq_tol(Point2::new(0.0, 5.0)));
    }

    #[test]
    fn line_circle_no_intersection() {
        let l = Line::new(Point2::new(-10.0, 100.0), Point2::new(10.0, 100.0));
        let c = Circle::new(Point2::ORIGIN, 5.0);
        assert!(line_circle(&l, &c).is_empty());
    }

    #[test]
    fn line_circle_segment_too_short_to_reach() {
        // 直線としては円と交わるが、線分の範囲には届かないケース。
        let l = Line::new(Point2::new(-10.0, 0.0), Point2::new(-6.0, 0.0));
        let c = Circle::new(Point2::ORIGIN, 5.0);
        assert!(line_circle(&l, &c).is_empty());
    }

    #[test]
    fn line_circle_degenerate_line_on_circumference() {
        let l = Line::new(Point2::new(5.0, 0.0), Point2::new(5.0, 0.0));
        let c = Circle::new(Point2::ORIGIN, 5.0);
        let pts = line_circle(&l, &c);
        assert_eq!(pts.len(), 1);
    }

    #[test]
    fn line_arc_filters_by_sweep() {
        // 上半円の円弧。水平線分は円の左右 2 点と交わるが、円弧上にあるのは上側の点だけ。
        let a = Arc::new(Point2::ORIGIN, 5.0, 0.0, PI);
        let l = Line::new(Point2::new(-10.0, 0.0), Point2::new(10.0, 0.0));
        let pts = line_arc(&l, &a);
        assert_eq!(pts.len(), 2);
        for p in &pts {
            assert!(eq_len(p.y.abs(), 0.0));
        }
    }

    #[test]
    fn line_arc_quarter_circle_one_point() {
        let a = Arc::new(Point2::ORIGIN, 5.0, 0.0, std::f64::consts::FRAC_PI_2);
        let l = Line::new(Point2::new(-10.0, 3.0), Point2::new(10.0, 3.0));
        let pts = line_arc(&l, &a);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].x > 0.0);
    }

    /// 円弧の端でちょうど終わる線分は、始点でも終点でも交わる（TRIM の境界になる）。
    ///
    /// 線分はかすめる向きを避け、円の内側と外側の両方から端へ引く。
    #[test]
    fn a_line_ending_at_an_arc_end_meets_it_there() {
        let mut rng = Lcg::new(12042);
        let mut missed = [0, 0];
        for _ in 0..4000 {
            let a = Arc::new(
                p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0)),
                rng.next_f64(1.0, 100.0),
                rng.next_f64(-PI, PI),
                rng.next_f64(-PI, PI),
            );
            let reach = a.radius * rng.next_f64(0.0, 0.8);
            let inside = a.center + Vec2::polar(rng.next_f64(-PI, PI), reach);
            for (end, missed) in [a.start_point(), a.end_point()]
                .into_iter()
                .zip(&mut missed)
            {
                for from in [inside, end + (end - inside)] {
                    let hits = line_arc(&Line::new(from, end), &a);
                    if !hits.iter().any(|h| h.eq_tol(end)) {
                        *missed += 1;
                    }
                }
            }
        }
        assert_eq!(missed, [0, 0], "見落とした数（始点、終点）");
    }

    #[test]
    fn circle_circle_two_points() {
        let a = Circle::new(Point2::new(-1.0, 0.0), 2.0);
        let b = Circle::new(Point2::new(1.0, 0.0), 2.0);
        let pts = circle_circle(&a, &b);
        assert_eq!(pts.len(), 2);
    }

    #[test]
    fn circle_circle_external_tangent() {
        let a = Circle::new(Point2::new(0.0, 0.0), 3.0);
        let b = Circle::new(Point2::new(6.0, 0.0), 3.0);
        let pts = circle_circle(&a, &b);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].eq_tol(Point2::new(3.0, 0.0)));
    }

    #[test]
    fn circle_circle_internal_tangent() {
        let a = Circle::new(Point2::new(0.0, 0.0), 5.0);
        let b = Circle::new(Point2::new(2.0, 0.0), 3.0);
        let pts = circle_circle(&a, &b);
        assert_eq!(pts.len(), 1);
        assert!(pts[0].eq_tol(Point2::new(5.0, 0.0)));
    }

    #[test]
    fn circle_circle_too_far_apart() {
        let a = Circle::new(Point2::new(0.0, 0.0), 1.0);
        let b = Circle::new(Point2::new(100.0, 0.0), 1.0);
        assert!(circle_circle(&a, &b).is_empty());
    }

    #[test]
    fn circle_circle_one_inside_other() {
        let a = Circle::new(Point2::new(0.0, 0.0), 10.0);
        let b = Circle::new(Point2::new(0.0, 0.0), 1.0);
        assert!(circle_circle(&a, &b).is_empty());
    }

    #[test]
    fn circle_circle_identical_is_empty() {
        let a = Circle::new(Point2::new(1.0, 2.0), 5.0);
        let b = a;
        assert!(circle_circle(&a, &b).is_empty());
    }

    #[test]
    fn circle_circle_concentric_different_radius_is_empty() {
        let a = Circle::new(Point2::ORIGIN, 5.0);
        let b = Circle::new(Point2::ORIGIN, 3.0);
        assert!(circle_circle(&a, &b).is_empty());
    }

    #[test]
    fn arc_arc_filters_both_sweeps() {
        let a = Arc::new(Point2::new(-1.0, 0.0), 2.0, 0.0, PI);
        let b = Arc::new(Point2::new(1.0, 0.0), 2.0, 0.0, PI);
        let pts = arc_arc(&a, &b);
        // 円同士は上下 2 点で交わるが、両方とも上半円弧なので残るのは上側の 1 点だけ。
        assert_eq!(pts.len(), 1);
        assert!(pts[0].y > 0.0);
    }

    #[test]
    fn circle_arc_filters_by_sweep() {
        // 上半円の円弧。もう一方の円とは左右対称な 2 点で交わりうるが、
        // 円弧の掃引範囲（上半分）に入るのは 1 点だけ。
        let a = Arc::new(Point2::new(-1.0, 0.0), 2.0, 0.0, PI);
        let other = Circle::new(Point2::new(1.0, 0.0), 2.0);
        let pts = circle_arc(&other, &a);
        assert_eq!(pts.len(), 1);
        for p in &pts {
            assert!(a.contains_angle((*p - a.center).angle()));
            assert!(p.y > 0.0);
        }
    }

    #[test]
    fn large_and_small_scale_intersections() {
        let a = Line::new(Point2::new(-1e6, 0.0), Point2::new(1e6, 0.0));
        let c = Circle::new(Point2::ORIGIN, 1e5);
        let pts = line_circle(&a, &c);
        assert_eq!(pts.len(), 2);

        let a2 = Line::new(Point2::new(-0.000_001, 0.0), Point2::new(0.000_001, 0.0));
        let c2 = Circle::new(Point2::ORIGIN, 0.000_000_1);
        let pts2 = line_circle(&a2, &c2);
        assert_eq!(pts2.len(), 2);
    }

    // ---- 作図線との交点 ----

    fn xl(ox: f64, oy: f64, dx: f64, dy: f64) -> Xline {
        Xline::new(Point2::new(ox, oy), crate::geom::Vec2::new(dx, dy)).unwrap()
    }

    #[test]
    fn xline_crosses_a_segment_within_its_extent() {
        let x = xl(0.0, 0.0, 0.0, 1.0); // Y 軸
        let l = Line::new(Point2::new(-5.0, 3.0), Point2::new(5.0, 3.0));
        let hits = xline_line(&x, &l);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].eq_tol(Point2::new(0.0, 3.0)), "{:?}", hits[0]);
    }

    /// 線分の範囲外で交わる場合は拾わないこと（作図線は無限でも相手は有限）。
    #[test]
    fn xline_misses_a_segment_that_ends_before_it() {
        let x = xl(0.0, 0.0, 0.0, 1.0);
        let l = Line::new(Point2::new(2.0, 3.0), Point2::new(5.0, 3.0));
        assert!(xline_line(&x, &l).is_empty());
    }

    #[test]
    fn xline_parallel_to_a_segment_yields_nothing() {
        let x = xl(0.0, 0.0, 1.0, 0.0);
        let l = Line::new(Point2::new(-5.0, 3.0), Point2::new(5.0, 3.0));
        assert!(xline_line(&x, &l).is_empty());
    }

    /// 作図線は無限なので、線分がはるか遠くにあっても交点を拾えること。
    #[test]
    fn xline_reaches_a_far_away_segment() {
        let x = xl(0.0, 0.0, 1.0, 0.0);
        let l = Line::new(Point2::new(1e6, -5.0), Point2::new(1e6, 5.0));
        let hits = xline_line(&x, &l);
        assert_eq!(hits.len(), 1);
        assert!(eq_len(hits[0].x, 1e6), "{:?}", hits[0]);
    }

    #[test]
    fn xline_crosses_a_circle_at_two_points() {
        let x = xl(0.0, 0.0, 1.0, 0.0);
        let c = Circle::new(Point2::ORIGIN, 5.0);
        let hits = xline_circle(&x, &c);
        assert_eq!(hits.len(), 2);
        let xs: Vec<f64> = hits.iter().map(|p| p.x).collect();
        assert!(xs.iter().any(|v| eq_len(*v, 5.0)));
        assert!(xs.iter().any(|v| eq_len(*v, -5.0)));
    }

    #[test]
    fn xline_tangent_to_a_circle_yields_one_point() {
        let x = xl(0.0, 5.0, 1.0, 0.0);
        let c = Circle::new(Point2::ORIGIN, 5.0);
        let hits = xline_circle(&x, &c);
        assert_eq!(hits.len(), 1, "接するので 1 点だけ: {hits:?}");
        assert!(hits[0].eq_tol(Point2::new(0.0, 5.0)));
    }

    #[test]
    fn xline_missing_a_circle_yields_nothing() {
        let x = xl(0.0, 10.0, 1.0, 0.0);
        assert!(xline_circle(&x, &Circle::new(Point2::ORIGIN, 5.0)).is_empty());
    }

    /// 円弧では掃引の外にある交点を落とすこと。
    #[test]
    fn xline_arc_keeps_only_points_within_the_sweep() {
        use std::f64::consts::PI;
        // 上半円だけの円弧。
        let a = Arc::new(Point2::ORIGIN, 5.0, 0.0, PI);
        let x = xl(0.0, 0.0, 1.0, 0.0); // X 軸: 円とは (5,0) と (-5,0) で交わる
        let hits = xline_arc(&x, &a);
        // 端点はどちらも掃引に含まれる。
        assert_eq!(hits.len(), 2, "{hits:?}");

        // Y 軸は上半円の頂点だけで交わる。
        let y = xl(0.0, 0.0, 0.0, 1.0);
        let hits = xline_arc(&y, &a);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].eq_tol(Point2::new(0.0, 5.0)));
    }

    #[test]
    fn two_xlines_cross_once() {
        let a = xl(0.0, 0.0, 1.0, 0.0);
        let b = xl(3.0, 0.0, 0.0, 1.0);
        let hits = xline_xline(&a, &b);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].eq_tol(Point2::new(3.0, 0.0)), "{:?}", hits[0]);
    }

    #[test]
    fn parallel_xlines_yield_nothing() {
        let a = xl(0.0, 0.0, 1.0, 0.0);
        let b = xl(0.0, 5.0, 1.0, 0.0);
        assert!(xline_xline(&a, &b).is_empty());
        // 完全に重なっていても、無限個の交点は表現できないので空。
        let c = xl(10.0, 0.0, 1.0, 0.0);
        assert!(xline_xline(&a, &c).is_empty());
    }

    // ---- ポリラインの円弧の区間 --------------------------------------------------

    use crate::geom::test_util::{folded, random_bulge, random_polyline, FOLD_DEPTH};
    use crate::geom::tolerance::EPS_LEN;
    use crate::geom::PolyVertex;
    use crate::snap::test_util::Lcg;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn arc_segment(start: Point2, end: Point2, bulge: f64) -> ArcSegment {
        match Segment::new(start, end, bulge) {
            Segment::Arc(a) => a,
            Segment::Line(_) => panic!("円弧の区間になるはず: {start:?} → {end:?}、{bulge}"),
        }
    }

    /// 原点を中心にした半径 5 の円の下半分（反時計回り）。
    fn lower_half() -> ArcSegment {
        arc_segment(p(-5.0, 0.0), p(5.0, 0.0), 1.0)
    }

    /// 順序を問わず同じ点の集まりか。
    fn assert_points(actual: &[Point2], expected: &[Point2], what: &str) {
        assert_eq!(
            actual.len(),
            expected.len(),
            "{what}: {actual:?}（{expected:?} のはず）"
        );
        for e in expected {
            assert!(
                actual.iter().any(|a| a.eq_tol(*e)),
                "{what}: {e:?} が無い（{actual:?}）"
            );
        }
    }

    /// 弧のある側の交点だけを返す。円周の反対側（弧の無い側）は数えない。
    #[test]
    fn arc_segments_are_hit_only_where_the_arc_is() {
        let a = lower_half();
        let vertical = Line::new(p(0.0, -10.0), p(0.0, 10.0));
        assert_points(
            &line_arc_segment(&vertical, &a),
            &[p(0.0, -5.0)],
            "縦の線分",
        );
        let low = Line::new(p(-10.0, -3.0), p(10.0, -3.0));
        let hits = line_arc_segment(&low, &a);
        assert_points(&hits, &[p(-4.0, -3.0), p(4.0, -3.0)], "弧を横切る線分");
        assert!(hits[0].x < hits[1].x, "線分に沿った順に並ぶ");
        let high = Line::new(p(-10.0, 3.0), p(10.0, 3.0));
        assert_points(&line_arc_segment(&high, &a), &[], "弧の無い側");
        // 線分が途中で終わっていれば、届いたところまで。
        let short = Line::new(p(-10.0, -3.0), p(0.0, -3.0));
        assert_points(&line_arc_segment(&short, &a), &[p(-4.0, -3.0)], "短い線分");

        let x = Xline::new(p(100.0, -3.0), Vec2::new(-2.0, 0.0)).expect("非ゼロ");
        assert_points(
            &xline_arc_segment(&x, &a),
            &[p(-4.0, -3.0), p(4.0, -3.0)],
            "作図線",
        );
        // 同じ大きさの円をずらす。円周どうしは (2.5, ±4.33) で交わる。
        let c = Circle::new(p(5.0, 0.0), 5.0);
        let y = 18.75_f64.sqrt();
        assert_points(&circle_arc_segment(&c, &a), &[p(2.5, -y)], "円");
        let upper = Arc::new(p(5.0, 0.0), 5.0, 0.0, PI);
        assert_points(&arc_arc_segment(&upper, &a), &[], "相手の円弧が無い側");
        let lower = Arc::new(p(5.0, 0.0), 5.0, PI, 0.0);
        assert_points(&arc_arc_segment(&lower, &a), &[p(2.5, -y)], "円弧");
        let other = arc_segment(p(0.0, 0.0), p(10.0, 0.0), 1.0);
        assert_points(&arc_segments(&a, &other), &[p(2.5, -y)], "円弧の区間どうし");
        assert_points(&arc_segments(&other, &a), &[p(2.5, -y)], "入れ替えても同じ");
    }

    /// 端点で触れるだけの相手も 1 点で当たる。
    #[test]
    fn arc_segments_are_hit_at_their_ends() {
        let a = lower_half();
        let through_start = Line::new(p(-6.0, 1.0), p(-4.0, -1.0));
        assert_points(
            &line_arc_segment(&through_start, &a),
            &[p(-5.0, 0.0)],
            "始点を通る線分",
        );
        let to_end = Line::new(p(5.0, 0.0), p(9.0, 3.0));
        assert_points(
            &line_arc_segment(&to_end, &a),
            &[p(5.0, 0.0)],
            "終点から出る線分",
        );
        // 退化した線分は、点が弧の上にあるかだけを見る。
        let on = Line::new(p(0.0, -5.0), p(0.0, -5.0));
        assert_points(&line_arc_segment(&on, &a), &[p(0.0, -5.0)], "弧の上の点");
        let off = Line::new(p(0.0, 5.0), p(0.0, 5.0));
        assert_points(&line_arc_segment(&off, &a), &[], "弧の無い側の点");
    }

    /// 接するときは 1 点だけ。わずかに離れれば 0、食い込めば 2 点。
    #[test]
    fn tangent_arc_segments_touch_once() {
        let a = lower_half();
        let level = |y: f64| Line::new(p(-10.0, y), p(10.0, y));
        assert_points(&line_arc_segment(&level(-5.0), &a), &[p(0.0, -5.0)], "接線");
        assert!(line_arc_segment(&level(-5.0 - 1000.0 * EPS_LEN), &a).is_empty());
        assert_eq!(
            line_arc_segment(&level(-5.0 + 1000.0 * EPS_LEN), &a).len(),
            2
        );
        for (center, radius, what) in [
            (p(0.0, -8.0), 3.0, "外接"),
            (p(0.0, -3.0), 2.0, "内接"),
            (p(0.0, 2.0), 7.0, "弧を包む円に内接"),
        ] {
            let hits = circle_arc_segment(&Circle::new(center, radius), &a);
            assert_points(&hits, &[p(0.0, -5.0)], what);
        }
        // 滑らかにつながる 2 本（四分円と四分円の S 字）は、つなぎ目で接する。
        let first = arc_segment(p(-10.0, 0.0), p(0.0, 0.0), 0.4);
        let second = arc_segment(p(0.0, 0.0), p(10.0, 0.0), -0.4);
        assert_points(
            &arc_segments(&first, &second),
            &[p(0.0, 0.0)],
            "S 字のつなぎ目",
        );
    }

    /// 同じ円の上の弧・同心の弧は、交点が無限個か 0 個なので空。
    #[test]
    fn overlapping_and_concentric_arc_segments_have_no_points() {
        let a = lower_half();
        assert!(arc_segments(&a, &a).is_empty());
        assert!(circle_arc_segment(&Circle::new(Point2::ORIGIN, 5.0), &a).is_empty());
        assert!(circle_arc_segment(&Circle::new(Point2::ORIGIN, 3.0), &a).is_empty());
        assert!(circle_arc_segment(&Circle::new(Point2::ORIGIN, 0.0), &a).is_empty());
    }

    /// ほとんど直線の弧との交点も、弦との交点からサジッタより離れない。
    ///
    /// 弦長 1000・サジッタがトレランスちょうどの弧は半径が 10 の 14 乗あり、
    /// 中心と半径で解くと交点が 0.01 の桁でずれるか、消える。
    #[test]
    fn nearly_flat_arc_segments_are_hit_like_their_chord() {
        for chord in [1.0, 1000.0, 1.0e6] {
            let (start, end) = (p(-7.0, 3.0), p(-7.0 + 0.8 * chord, 3.0 + 0.6 * chord));
            let line = Line::new(start, end);
            let normal = Vec2::new(-0.6, 0.8);
            for bulge in [2.002 * EPS_LEN / chord, -2.002 * EPS_LEN / chord] {
                let a = arc_segment(start, end, bulge);
                for along in [0.0, 0.1, 0.5, 0.77, 1.0] {
                    let at = line.point_at(along);
                    let what = format!("弦長 {chord}、ふくらみ {bulge}、{along}");
                    let slack = 4.0 * EPS_LEN + chord * f64::EPSILON * 8.0;
                    let near = |hits: Vec<Point2>, kind: &str| {
                        assert_eq!(hits.len(), 1, "{what} {kind}: {hits:?}");
                        assert!(hits[0].dist(at) <= slack, "{what} {kind}: {:?}", hits[0]);
                    };
                    let slanted = Vec2::new(0.8, 0.6) * 0.5 + normal;
                    near(
                        line_arc_segment(&Line::new(at - slanted, at + slanted), &a),
                        "線分",
                    );
                    let x = Xline::new(at + slanted * 1000.0, slanted).expect("非ゼロ");
                    near(xline_arc_segment(&x, &a), "作図線");
                    // 中心が弧の法線の上にある円は、弧と直角でなく接しも離れもしない位置に置く。
                    let c = Circle::new(at + Vec2::new(0.8, 0.6) * 3.0, 3.0);
                    let hits = circle_arc_segment(&c, &a);
                    assert!(
                        hits.iter().any(|h| h.dist(at) <= slack),
                        "{what} 円: {hits:?}"
                    );
                    // 平らな弧どうし。相手は、弧の中点がちょうど `at` へ来るように置く。
                    let lift = slanted.perp() * (0.001 / chord);
                    let b = arc_segment(at - slanted + lift, at + slanted + lift, 0.001 / chord);
                    near(arc_segments(&a, &b), "弧どうし");
                }
            }
        }
    }

    /// 円弧の交点 `exact` と、折れ線に割って線分だけで求めた交点 `rough` が同じ場所を指すか。
    ///
    /// 折れ線は弧の内側を通るので、かするように交わる所では折れ線のほうだけ交わらないことがある。
    /// そのとき円弧の側の 2 点は `near` より近くに並ぶ。
    fn assert_same_places(exact: &[Point2], rough: &[Point2], near: f64, what: &str) {
        for r in rough {
            assert!(
                exact.iter().any(|e| e.dist(*r) < near),
                "{what}: 折れ線は {r:?} で交わるのに見つからない（{exact:?}）"
            );
        }
        for (i, e) in exact.iter().enumerate() {
            let grazing = exact
                .iter()
                .enumerate()
                .any(|(j, o)| i != j && o.dist(*e) < near);
            assert!(
                grazing || rough.iter().any(|r| r.dist(*e) < near),
                "{what}: {e:?} は折れ線では交わらない（{rough:?}）"
            );
        }
    }

    /// 乱数のポリラインと線分・作図線の交点を、折れ線に割ったものと突き合わせる。
    #[test]
    fn random_polylines_meet_lines_where_the_folded_line_does() {
        let mut rng = Lcg::new(12021);
        let mut found = 0;
        for i in 0..150 {
            let poly = random_polyline(&mut rng, i % 2 == 0);
            let fold = folded(&poly, FOLD_DEPTH);
            for _ in 0..4 {
                let mut point = || p(rng.next_f64(-120.0, 120.0), rng.next_f64(-120.0, 120.0));
                let l = Line::new(point(), point());
                let what = format!("{i} 回目 {poly:?} と {l:?}");

                let hits = line_polyline(&l, &poly);
                for h in &hits {
                    assert!(l.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 線分から離れた");
                    assert!(poly.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 弧から離れた");
                }
                assert_same_places(&hits, &line_polyline(&l, &fold), 0.1, &what);
                found += hits.len();

                let x = Xline::new(l.a, l.vector()).expect("非ゼロ");
                let hits = xline_polyline(&x, &poly);
                for h in &hits {
                    assert!(x.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 作図線から離れた");
                    assert!(poly.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 弧から離れた");
                }
                assert_same_places(&hits, &xline_polyline(&x, &fold), 0.1, &what);
                found += hits.len();
            }
        }
        assert!(
            found > 1000,
            "交点が {found} 個しか無く、確かめられていない"
        );
    }

    /// 乱数の円弧の区間と円・円弧・円弧の区間の交点を、折れ線に割ったものと突き合わせる。
    #[test]
    fn random_arc_segments_meet_circles_where_the_folded_line_does() {
        let mut rng = Lcg::new(12022);
        let mut found = 0;
        let random_segment = |rng: &mut Lcg| loop {
            let a = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let b = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let bulge = random_bulge(rng);
            if let Segment::Arc(s) = Segment::new(a, b, bulge) {
                return s;
            }
        };
        for i in 0..200 {
            let a = random_segment(&mut rng);
            let single = Polyline::with_bulges(
                vec![
                    PolyVertex::new(a.start(), a.bulge()),
                    PolyVertex::from(a.end()),
                ],
                false,
            );
            let pieces: Vec<Line> = folded(&single, FOLD_DEPTH)
                .segments()
                .map(|s| Line::new(s.start(), s.end()))
                .collect();
            let near_the_arc = |hits: &[Point2], what: &str| {
                for h in hits {
                    assert!(
                        a.dist_to(*h) <= 10.0 * EPS_LEN,
                        "{what}: 弧から離れた {h:?}"
                    );
                }
            };

            let center = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let c = Circle::new(center, rng.next_f64(1.0, 150.0));
            let what = format!("{i} 回目 {a:?} と {c:?}");
            let hits = circle_arc_segment(&c, &a);
            near_the_arc(&hits, &what);
            for h in &hits {
                assert!(c.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 円から離れた");
            }
            let rough: Vec<Point2> = pieces.iter().flat_map(|l| line_circle(l, &c)).collect();
            assert_same_places(&hits, &rough, 0.1, &what);
            found += hits.len();

            let start = rng.next_f64(0.0, 6.0);
            let entity = Arc::new(center, c.radius, start, start + rng.next_f64(0.5, 6.0));
            let what = format!("{i} 回目 {a:?} と {entity:?}");
            let hits = arc_arc_segment(&entity, &a);
            near_the_arc(&hits, &what);
            let rough: Vec<Point2> = pieces.iter().flat_map(|l| line_arc(l, &entity)).collect();
            assert_same_places(&hits, &rough, 0.1, &what);

            // 円弧の区間どうし。相手の側は、上のテストで確かめた線分との交点を使う。
            let b = random_segment(&mut rng);
            let what = format!("{i} 回目 {a:?} と {b:?}");
            let hits = arc_segments(&a, &b);
            near_the_arc(&hits, &what);
            for h in &hits {
                assert!(b.dist_to(*h) <= 10.0 * EPS_LEN, "{what}: 相手から離れた");
            }
            let rough: Vec<Point2> = pieces
                .iter()
                .flat_map(|l| line_arc_segment(l, &b))
                .collect();
            assert_same_places(&hits, &rough, 0.1, &what);
            found += hits.len();
        }
        assert!(found > 100, "交点が {found} 個しか無く、確かめられていない");
    }

    /// TRIM / EXTEND が使うパラメータ。角丸の四角形の丸い角に当たる。
    #[test]
    fn line_params_see_the_arcs_of_a_polyline() {
        // 幅・高さ 20、右上の角だけ半径 5 の四分円。
        let q = (PI / 8.0).tan();
        let rounded = Geometry::Polyline(Polyline::with_bulges(
            vec![
                PolyVertex::from(p(0.0, 0.0)),
                PolyVertex::from(p(20.0, 0.0)),
                PolyVertex::new(p(20.0, 15.0), q),
                PolyVertex::from(p(15.0, 20.0)),
                PolyVertex::from(p(0.0, 20.0)),
            ],
            true,
        ));
        // 角の弧の中心 (15, 15) を通る 45 度の線。弧とは 15 + 5/√2 で交わる。
        let corner = 15.0 + 5.0 / 2.0_f64.sqrt();
        let target = Line::new(p(10.0, 10.0), p(30.0, 30.0));
        let params = line_params_against(&target, &rounded);
        assert_eq!(params.len(), 1, "{params:?}");
        assert!(target.point_at(params[0]).eq_tol(p(corner, corner)));
        // 手前で終わっている線分を伸ばすと、同じ弧に届く。
        let short = Line::new(p(10.0, 10.0), p(12.0, 12.0));
        assert!(line_params_against(&short, &rounded).is_empty());
        let params = line_params_extended(&short, &rounded);
        let last = params.last().copied().expect("届くはず");
        assert!(last > 1.0 && short.point_at(last).eq_tol(p(corner, corner)));
    }
}
