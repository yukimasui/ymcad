//! ポリラインの区間 — 線分か、円弧。
//!
//! # ふくらみ（bulge）
//!
//! 円弧の区間は DXF と同じ「ふくらみ」で表す。ふくらみは**中心角の 1/4 の tan** で、
//! 正なら始点から終点へ反時計回り、負なら時計回り、`0` なら直線。
//! `±1` が半円、絶対値が 1 より大きければ優弧（180 度を超える弧）。
//! 弦から弧のいちばん遠い点までの高さ（サジッタ）は `|ふくらみ| × 弦長 / 2` になる。
//!
//! # 中心と半径を経由しない理由
//!
//! ふくらみが 0 へ近づくと、半径は `弦長 / (4 × ふくらみ)` で無限大へ向かう。
//! たとえば弦長 1000 でサジッタがトレランスちょうどの円弧の半径は 10 の 14 乗になり、
//! `中心 + 半径 × (cos, sin)` で点を求めると丸め誤差だけで 0.01 ずれる。
//! ほとんど直線のはずの区間が、目に見えて歪んだり途切れたりする。
//!
//! そこで [`ArcSegment`] は**始点・終点・ふくらみ**だけを持ち、点・長さ・距離・境界ボックス・
//! 交点は**弦を基準にした式**で求める。端点は頂点とビット単位で一致し、ふくらみを 0 へ
//! 近づけると結果は弦（線分）の値へ連続してつながる。
//!
//! 直線とみなす境目は**サジッタがトレランス以下**（[`Segment::new`]）。境目での形の差は
//! サジッタそのものなので、[`super::tolerance::EPS_LEN`] より大きくは飛ばない。

use super::aabb::Aabb;
use super::arc::{tessellation_segment_count, Arc};
use super::line::Line;
use super::point::{Point2, Vec2};
use super::tolerance::{gt_len, is_zero_len};
use std::f64::consts::FRAC_PI_2;

/// ポリラインの 1 区間。始点から終点への向きを持つ。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    /// 直線の区間（退化して長さ 0 のこともある）。
    Line(Line),
    /// 円弧の区間。直線とみなせるほど平らなものは [`Self::Line`] になる。
    Arc(ArcSegment),
}

impl Segment {
    /// 始点・終点・ふくらみから区間を作る。
    ///
    /// サジッタ（弦から弧までの高さ）がトレランス内でゼロなら直線にする。
    /// 弦長 0 の区間もサジッタが 0 なので、退化した線分になる。
    #[must_use]
    pub fn new(start: Point2, end: Point2, bulge: f64) -> Self {
        // ほとんどの区間は直線なので、弦長（平方根）を求める前に抜ける。
        if bulge == 0.0 {
            return Self::Line(Line::new(start, end));
        }
        let arc = ArcSegment { start, end, bulge };
        // `NaN` は比較が偽になるので直線側へ落ちる。無限大は `is_finite` で弾く。
        if bulge.is_finite() && gt_len(arc.sagitta(), 0.0) {
            Self::Arc(arc)
        } else {
            Self::Line(Line::new(start, end))
        }
    }

    /// 始点。
    #[inline]
    #[must_use]
    pub fn start(&self) -> Point2 {
        match self {
            Self::Line(l) => l.a,
            Self::Arc(a) => a.start,
        }
    }

    /// 終点。
    #[inline]
    #[must_use]
    pub fn end(&self) -> Point2 {
        match self {
            Self::Line(l) => l.b,
            Self::Arc(a) => a.end,
        }
    }

    /// 区間の中点。円弧なら**弧の上**の中点（弦の中点ではない）。
    #[inline]
    #[must_use]
    pub fn midpoint(&self) -> Point2 {
        match self {
            Self::Line(l) => l.midpoint(),
            Self::Arc(a) => a.midpoint(),
        }
    }

    /// 区間に沿ったパラメータ `t`（`0` で始点、`1` で終点）上の点。
    #[inline]
    #[must_use]
    pub fn point_at(&self, t: f64) -> Point2 {
        match self {
            Self::Line(l) => l.point_at(t),
            Self::Arc(a) => a.point_at(t),
        }
    }

    /// パラメータ `from`〜`to` の部分。端は与えた点にする（沿って求め直した点とのずれを残さない）。
    /// 端の外まで延ばすのにも使う。
    pub(super) fn part(&self, from: (f64, Point2), to: (f64, Point2)) -> Self {
        let bulge = match self {
            Self::Line(_) => 0.0,
            Self::Arc(a) => (a.bulge.atan() * (to.0 - from.0)).tan(),
        };
        Self::new(from.1, to.1, bulge)
    }

    /// 終点での進む向き（単位ベクトル）。円弧なら接線の向き。長さ 0 の区間には無い。
    #[must_use]
    pub fn end_direction(&self) -> Option<Vec2> {
        match self {
            Self::Line(l) => l.dir(),
            Self::Arc(a) => Some(a.end_direction()),
        }
    }

    /// 始点での進む向き（単位ベクトル）。円弧なら接線の向き。長さ 0 の区間には無い。
    #[must_use]
    pub fn start_direction(&self) -> Option<Vec2> {
        match self {
            Self::Line(l) => l.dir(),
            Self::Arc(a) => Some(a.start_direction()),
        }
    }

    /// 区間の長さ。
    #[inline]
    #[must_use]
    pub fn length(&self) -> f64 {
        match self {
            Self::Line(l) => l.length(),
            Self::Arc(a) => a.length(),
        }
    }

    /// 長さがトレランス内でゼロとみなせるか。
    #[inline]
    #[must_use]
    pub fn is_degenerate(&self) -> bool {
        match self {
            Self::Line(l) => l.is_degenerate(),
            // サジッタがトレランスより大きい = 必ず広がりを持つ（[`Self::new`]）。
            Self::Arc(_) => false,
        }
    }

    /// 区間を包む境界ボックス。
    #[inline]
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        match self {
            Self::Line(l) => l.bbox(),
            Self::Arc(a) => a.bbox(),
        }
    }

    /// 点 `p` から区間への最近傍点。
    #[inline]
    #[must_use]
    pub fn closest_point(&self, p: Point2) -> Point2 {
        match self {
            Self::Line(l) => l.closest_point(p),
            Self::Arc(a) => a.closest_point(p),
        }
    }

    /// 点 `p` から区間への距離。
    #[inline]
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        match self {
            Self::Line(l) => l.dist_to(p),
            Self::Arc(a) => a.dist_to(p),
        }
    }

    /// 弦（始点から終点への線分）と区間に挟まれた面積。**向きつき**で、反時計回りの円弧が正。
    ///
    /// 直線の区間は 0。[`super::polyline::Polyline::area`] が頂点を結んだ多角形の面積に足す。
    #[inline]
    #[must_use]
    pub fn area_beyond_chord(&self) -> f64 {
        match self {
            Self::Line(_) => 0.0,
            Self::Arc(a) => a.area_beyond_chord(),
        }
    }

    /// [`Self::area_beyond_chord`] の面積の、弦の中点まわりの 1 次モーメント（面積 × 弦の中点から重心への
    /// 変位）。直線の区間は 0。[`super::polyline::Polyline::centroid`] が使う。
    #[must_use]
    pub(super) fn moment_beyond_chord(&self) -> Vec2 {
        match self {
            Self::Line(_) => Vec2::ZERO,
            Self::Arc(a) => a.moment_beyond_chord(),
        }
    }
}

/// 弓形の面積とモーメントで、ふくらみの絶対値がこれより小さければ級数を使う。級数の打ち切り誤差と
/// 桁落ちが、どちらも f64 の精度の近くに収まる境目（トレランスではない）。
const SERIES_LIMIT: f64 = 0.05;

/// 円弧の区間。始点から終点へ向きを持つ。
///
/// [`Segment::new`] だけが作る。フィールドを公開しないのは、
/// 「ふくらみが有限で、サジッタがトレランスより大きい」を型で保つため
/// （破れると中心や半径が `NaN`・無限大になる）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcSegment {
    start: Point2,
    end: Point2,
    bulge: f64,
}

impl ArcSegment {
    /// 始点。
    #[inline]
    #[must_use]
    pub fn start(&self) -> Point2 {
        self.start
    }

    /// 終点。
    #[inline]
    #[must_use]
    pub fn end(&self) -> Point2 {
        self.end
    }

    /// ふくらみ（中心角の 1/4 の tan）。正なら始点から終点へ反時計回り。
    #[inline]
    #[must_use]
    pub fn bulge(&self) -> f64 {
        self.bulge
    }

    /// 始点から終点への弦。
    #[inline]
    #[must_use]
    pub fn chord(&self) -> Line {
        Line::new(self.start, self.end)
    }

    /// 始点から終点への変位。
    #[inline]
    fn vector(&self) -> Vec2 {
        self.end - self.start
    }

    /// 弦の中点。以下の式はすべてここを原点にして立てる。
    #[inline]
    fn chord_midpoint(&self) -> Point2 {
        self.start.lerp(self.end, 0.5)
    }

    /// 弦から弧のいちばん遠い点までの高さ。
    #[inline]
    #[must_use]
    pub fn sagitta(&self) -> f64 {
        self.vector().len() * self.bulge.abs() * 0.5
    }

    /// 中心角 [rad]。反時計回りが正。値域は `(-2π, 2π)`。
    #[inline]
    #[must_use]
    pub fn sweep(&self) -> f64 {
        2.0 * self.half_sweep()
    }

    /// 中心角の半分 [rad]。反時計回りが正。
    #[inline]
    fn half_sweep(&self) -> f64 {
        2.0 * self.bulge.atan()
    }

    /// 中心角の半分の `(sin, cos)`。
    ///
    /// `half_sweep().sin_cos()` と同じ値だが、角度を経由せずふくらみから直に求める。
    /// 半円（`±1`）で cos がちょうど 0 になり、中心が弦の中点とビット単位で一致する。
    /// 絶対値が 1 を超えるときは逆数で計算し、とても大きなふくらみの 2 乗があふれないようにする。
    pub(super) fn half_sin_cos(&self) -> (f64, f64) {
        if self.bulge.abs() <= 1.0 {
            let sq = self.bulge * self.bulge;
            (2.0 * self.bulge / (1.0 + sq), (1.0 - sq) / (1.0 + sq))
        } else {
            let inv = 1.0 / self.bulge;
            let sq = inv * inv;
            (2.0 * inv / (1.0 + sq), (sq - 1.0) / (1.0 + sq))
        }
    }

    /// 半径。
    #[must_use]
    pub fn radius(&self) -> f64 {
        let (sin, _) = self.half_sin_cos();
        self.vector().len() / (2.0 * sin.abs())
    }

    /// 中心。平らな円弧ほど遠くなり、座標の精度も落ちる（モジュールの説明を参照）。
    #[must_use]
    pub fn center(&self) -> Point2 {
        let (sin, cos) = self.half_sin_cos();
        self.chord_midpoint() + self.vector().perp() * (cos / (2.0 * sin))
    }

    /// 弧の中点（弦からいちばん遠い点）。
    #[inline]
    #[must_use]
    pub fn midpoint(&self) -> Point2 {
        self.chord_midpoint() - self.vector().perp() * (self.bulge * 0.5)
    }

    /// 弧に沿ったパラメータ `t`（`0` で始点、`1` で終点）上の点。
    ///
    /// 始点からの弦（接線と弦のなす角が、見込む中心角の半分になる）で求める。
    /// 中心も半径も使わないので、平らな円弧でも桁落ちしない。近いほうの端点から測ることで、
    /// `t = 0` と `t = 1` は頂点とビット単位で一致する。
    #[must_use]
    pub fn point_at(&self, t: f64) -> Point2 {
        self.point_with(t, self.half_sweep(), self.half_sin_cos().0)
    }

    /// [`Self::point_at`] の、中心角の半分 `half` とその `sin` を渡す版。同じ弧の点をたくさん求めるのに使う。
    fn point_with(&self, t: f64, half: f64, sin: f64) -> Point2 {
        let v = self.vector();
        if t <= 0.5 {
            self.start + v.rotated((t - 1.0) * half) * ((t * half).sin() / sin)
        } else {
            let rest = 1.0 - t;
            self.end - v.rotated(t * half) * ((rest * half).sin() / sin)
        }
    }

    /// 始点での接線の向き（単位ベクトル）。弦の向きを、中心角の半分だけ戻したもの。
    #[must_use]
    pub fn start_direction(&self) -> Vec2 {
        let (sin, cos) = self.half_sin_cos();
        let v = self.vector();
        (v * cos - v.perp() * sin) / v.len()
    }

    /// 終点での接線の向き（単位ベクトル）。弦の向きを、中心角の半分だけ回したもの。
    #[must_use]
    pub fn end_direction(&self) -> Vec2 {
        let (sin, cos) = self.half_sin_cos();
        let v = self.vector();
        (v * cos + v.perp() * sin) / v.len()
    }

    /// 弧の長さ。
    #[must_use]
    pub fn length(&self) -> f64 {
        let (sin, _) = self.half_sin_cos();
        self.vector().len() * self.half_sweep() / sin
    }

    /// 弦と弧に挟まれた面積（弓形）。向きつきで、反時計回りが正。
    ///
    /// 弓形の面積は `弦長² × (θ − sin θ) / (8 sin²(θ/2))`（θ は中心角）。
    /// 分子は θ が小さいと桁落ちするので、平らな円弧はふくらみの級数で求める。
    #[must_use]
    pub fn area_beyond_chord(&self) -> f64 {
        self.vector().len_sq() * self.area_ratio()
    }

    /// 弓形の面積の、弦長の 2 乗に対する比。
    fn area_ratio(&self) -> f64 {
        let b = self.bulge;
        if b.abs() < SERIES_LIMIT {
            let sq = b * b;
            b * (1.0 / 3.0
                + sq * (1.0 / 15.0 - sq * (1.0 / 105.0 - sq * (1.0 / 315.0 - sq / 693.0))))
        } else {
            let (sin, cos) = self.half_sin_cos();
            (self.half_sweep() - sin * cos) / (4.0 * sin * sin)
        }
    }

    /// 弓形の面積（向きつき）× 弦の中点から弓形の重心への変位。
    ///
    /// 円の中心まわりの弓形のモーメントは、中心角によらず `弦長³ / 12`。そこから、弦の中点と中心の
    /// ずれのぶんを引く。平らな円弧では大きな値どうしの引き算になるので、面積と同じく級数で求める。
    /// 時計回りの弧は、面積の向きと重心の側がどちらも逆になるので、式は同じになる。
    fn moment_beyond_chord(&self) -> Vec2 {
        let b = self.bulge;
        let ratio = if b.abs() < SERIES_LIMIT {
            let sq = b * b;
            sq * (1.0 / 15.0 + sq * (2.0 / 105.0 - sq * (1.0 / 315.0 - sq * 4.0 / 3465.0)))
        } else {
            let (sin, cos) = self.half_sin_cos();
            1.0 / 12.0 - self.area_ratio() * cos / (2.0 * sin)
        };
        let v = self.vector();
        v.perp() * -(v.len_sq() * ratio)
    }

    /// 弧を包む境界ボックス。
    ///
    /// 端点に加えて、接線が軸に平行になる点（象限の点）が弧の途中にあれば含める。
    /// 接線の向きは弦の向きを中心に `±中心角/2` の範囲を一定の速さで動くので、
    /// 90 度の倍数になる `t` がそのまま求まる。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        let half = self.half_sweep();
        let chord_angle = self.vector().angle();
        let from = chord_angle - half;
        let (lo, hi) = if half > 0.0 {
            (from, chord_angle + half)
        } else {
            (chord_angle + half, from)
        };

        let mut b = Aabb::new(self.start, self.end);
        let mut quadrant = (lo / FRAC_PI_2).ceil();
        while quadrant * FRAC_PI_2 <= hi {
            let t = (quadrant * FRAC_PI_2 - from) / (2.0 * half);
            b = b.union_point(self.point_at(t.clamp(0.0, 1.0)));
            quadrant += 1.0;
        }
        b
    }

    /// 点 `p` から弧（を含む円周全体）への最近傍パラメータ。**クランプしない。**
    ///
    /// `0..=1` なら弧の上、外なら弧の外で、負なら始点に、1 より大きければ終点に近い。
    /// 弧の中点の向きから測るので、弧の外側の円周もちょうど半分ずつ両端へ振り分けられる。
    /// `p` が中心と一致するときはどの点も等距離なので、中点の `0.5` を返す（`NaN` にしない）。
    #[must_use]
    pub fn closest_param(&self, p: Point2) -> f64 {
        let (sin, cos) = self.half_sin_cos();
        let v = self.vector();
        let q = p - self.chord_midpoint();
        // 中心から見た「弧の中点の向き」と「p の向き」のなす角。中心の座標を `2 sin(θ/2)` 倍して
        // 分母を払ってあるので、平らな円弧で中心が無限遠へ行っても値は有限のまま残る。
        let offset = (2.0 * sin * v.dot(q)).atan2(cos * v.len_sq() - 2.0 * sin * v.cross(q));
        0.5 + offset / self.sweep()
    }

    /// 点 `p` から弧への最近傍点。
    #[inline]
    #[must_use]
    pub fn closest_point(&self, p: Point2) -> Point2 {
        self.point_at(self.closest_param(p).clamp(0.0, 1.0))
    }

    /// 点 `p` から弧への距離。
    #[inline]
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        p.dist(self.closest_point(p))
    }

    /// 真の円弧との誤差（サジッタ）が `max_sagitta` 以下になる折れ線近似。
    ///
    /// 始点と終点を両方含み、**どちらも頂点とビット単位で一致する**
    /// （前後の区間との間に隙間ができない）。
    #[must_use]
    pub fn tessellate(&self, max_sagitta: f64) -> Vec<Point2> {
        let n = tessellation_segment_count(self.radius(), self.sweep().abs(), max_sagitta);
        let (half, (sin, _)) = (self.half_sweep(), self.half_sin_cos());
        (0..=n)
            .map(|i| self.point_with(f64::from(i) / f64::from(n), half, sin))
            .collect()
    }

    /// 円弧の図形（中心・半径・角度）へ直す。分解で使う。
    ///
    /// 平らすぎて、中心・半径・角度に直すと**弦よりも元の形から離れる**ときは `None`。
    /// 呼び出し側は弦（[`Self::chord`]）を使うとよい（離れるのは高々サジッタ）。
    #[must_use]
    pub fn to_arc(&self) -> Option<Arc> {
        let center = self.center();
        // `Arc` は常に反時計回りなので、時計回りの区間は両端を入れ替える（ADR-0020 と同じ考え方）。
        let (from, to) = if self.bulge > 0.0 {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        };
        let arc = Arc::new(
            center,
            self.radius(),
            (from - center).angle(),
            (to - center).angle(),
        );
        let gap = arc
            .start_point()
            .dist(from)
            .max(arc.end_point().dist(to))
            .max(arc.mid_point().dist(self.midpoint()));
        // ずれは角度の丸めから来るので、測った 3 点のあいだではこの数倍になりうる。
        (4.0 * gap <= self.sagitta()).then_some(arc)
    }

    /// `start` から `end` へ、`through` を通る円弧のふくらみ。
    ///
    /// 3 点が一直線に並び、`through` が両端のあいだに無いときは円弧が無いので `None`
    /// （あいだにあれば直線の `0.0`）。`through` が端点と重なるときも `None`。
    #[must_use]
    pub fn bulge_through(start: Point2, through: Point2, end: Point2) -> Option<f64> {
        let u = start - through;
        let v = end - through;
        // 円周角 ψ（through から両端を見込む角）と中心角 θ の関係 `ψ = π − θ/2` から、
        // ふくらみ `tan(θ/4)` は `cot(ψ/2)` になる。桁落ちしないほうの式を選ぶ。
        let (cross, dot) = (u.cross(v), u.dot(v));
        let len = (u.len_sq() * v.len_sq()).sqrt();
        let bulge = if dot <= 0.0 {
            -cross / (len - dot)
        } else if is_zero_len(2.0 * cross) {
            // 両端の外側で一直線に並ぶ。丸めで残った傾きから途方もなく大きな円を作らない
            // （境目は [`Arc::from_3_points`] と同じ）。
            return None;
        } else {
            -(len + dot) / cross
        };
        bulge.is_finite().then_some(bulge)
    }

    /// `start` から `direction`（単位ベクトル）の向きに出て、`end` へ着く円弧のふくらみ。
    ///
    /// 前の区間の終わりの向き（[`Segment::end_direction`]）を渡すと、折れずにつながる。
    /// `end` が真正面なら直線の `0.0`。真後ろのときは（どんなに大きな円でも届かず）円弧が無いので
    /// `None`。`start` と重なるときも `None`。
    #[must_use]
    pub fn bulge_tangent(start: Point2, direction: Vec2, end: Point2) -> Option<f64> {
        let v = end - start;
        // 接線と弦のなす角は中心角の半分なので、ふくらみ `tan(θ/4)` はそのまた半分の tan になる。
        // [`Self::bulge_through`] と同じく、桁落ちしないほうの式を選ぶ。
        let (cross, dot, len) = (direction.cross(v), direction.dot(v), v.len());
        let bulge = if dot > 0.0 {
            cross / (len + dot)
        } else if is_zero_len(cross) {
            // 真後ろ。丸めで残った傾きから途方もなく大きな円を作らない。
            return None;
        } else {
            (len - dot) / cross
        };
        bulge.is_finite().then_some(bulge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::test_util::{fold_error, folded, random_bulge, FOLD_DEPTH};
    use crate::geom::tolerance::{eq_len, is_zero_len, EPS_LEN};
    use crate::geom::{PolyVertex, Polyline};
    use crate::snap::test_util::Lcg;
    use std::f64::consts::{PI, TAU};

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    /// 円弧になるはずの区間。
    fn arc(start: Point2, end: Point2, bulge: f64) -> ArcSegment {
        match Segment::new(start, end, bulge) {
            Segment::Arc(a) => a,
            Segment::Line(_) => panic!("円弧の区間になるはず: {start:?} → {end:?}、{bulge}"),
        }
    }

    /// 中心角 `degrees` のふくらみ。
    fn bulge_of(degrees: f64) -> f64 {
        (degrees.to_radians() / 4.0).tan()
    }

    /// 半円（ふくらみ 1）。左から右へ反時計回りなので、進行方向の右 = 下へふくらむ。
    #[test]
    fn a_positive_semicircle_bulges_to_the_right_of_travel() {
        let a = arc(p(0.0, 0.0), p(10.0, 0.0), 1.0);
        assert_eq!(a.center(), p(5.0, 0.0), "半円の中心は弦の中点");
        assert!(eq_len(a.radius(), 5.0));
        assert!(eq_len(a.sweep(), PI));
        assert!(eq_len(a.sagitta(), 5.0));
        assert!(a.midpoint().eq_tol(p(5.0, -5.0)));
        assert!(eq_len(a.length(), 5.0 * PI));
        assert!(eq_len(a.area_beyond_chord(), 12.5 * PI));
        let b = a.bbox();
        assert!(b.min.eq_tol(p(0.0, -5.0)) && b.max.eq_tol(p(10.0, 0.0)));
    }

    /// 負のふくらみは反対側へ、面積の符号も逆。
    #[test]
    fn a_negative_semicircle_bulges_to_the_left_of_travel() {
        let a = arc(p(0.0, 0.0), p(10.0, 0.0), -1.0);
        assert!(eq_len(a.sweep(), -PI));
        assert!(a.midpoint().eq_tol(p(5.0, 5.0)));
        assert!(eq_len(a.length(), 5.0 * PI), "長さは正");
        assert!(eq_len(a.area_beyond_chord(), -12.5 * PI));
        let b = a.bbox();
        assert!(b.min.eq_tol(p(0.0, 0.0)) && b.max.eq_tol(p(10.0, 5.0)));
    }

    /// 四分円・優弧（270 度）・ほぼ 1 周。原点を中心にした円の上で、手で分かる値と比べる。
    #[test]
    fn arcs_of_a_known_circle_match_by_hand() {
        let on = |deg: f64| Point2::ORIGIN + Vec2::polar(deg.to_radians(), 10.0);
        for (from, sweep) in [
            (0.0, 90.0),
            (0.0, -90.0),
            (30.0, 60.0),
            (0.0, 270.0),
            (200.0, -270.0),
            (45.0, 359.0),
            (10.0, -359.0),
        ] {
            let a = arc(on(from), on(from + sweep), bulge_of(sweep));
            let what = format!("{from} 度から {sweep} 度");
            assert!(
                a.center().eq_tol(Point2::ORIGIN),
                "{what}: 中心 {:?}",
                a.center()
            );
            assert!(eq_len(a.radius(), 10.0), "{what}: 半径");
            assert!(eq_len(a.sweep(), sweep.to_radians()), "{what}: 中心角");
            assert!(
                eq_len(a.length(), 10.0 * sweep.abs().to_radians()),
                "{what}: 長さ"
            );
            let theta = sweep.to_radians();
            assert!(
                eq_len(a.area_beyond_chord(), 50.0 * (theta - theta.sin())),
                "{what}: 弓形の面積"
            );
            for i in 0..=8 {
                let t = f64::from(i) / 8.0;
                let expected = on(from + sweep * t);
                assert!(a.point_at(t).eq_tol(expected), "{what}: t = {t}");
                assert!(eq_len(a.closest_param(expected), t), "{what}: t = {t} の逆");
            }
            assert!(a.midpoint().eq_tol(on(from + sweep / 2.0)), "{what}: 中点");
        }
    }

    /// 両端は頂点とビット単位で一致する（前後の区間と隙間ができない）。
    #[test]
    fn the_ends_are_bit_identical_to_the_vertices() {
        let mut rng = Lcg::new(12001);
        for _ in 0..200 {
            let (a, b) = (
                p(rng.next_f64(-1e6, 1e6), rng.next_f64(-1e6, 1e6)),
                p(rng.next_f64(-1e6, 1e6), rng.next_f64(-1e6, 1e6)),
            );
            let Segment::Arc(s) = Segment::new(a, b, random_bulge(&mut rng)) else {
                continue;
            };
            assert_eq!(s.point_at(0.0), a);
            assert_eq!(s.point_at(1.0), b);
            let points = s.tessellate(1.0);
            assert_eq!(points.first(), Some(&a));
            assert_eq!(points.last(), Some(&b));
        }
    }

    /// 弧から離れた点までの距離。弧の範囲の外なら近いほうの端点まで。
    #[test]
    fn distance_is_measured_to_the_arc_not_to_the_circle() {
        // 下半分の半円（中心 (5, 0)、半径 5）。
        let a = arc(p(0.0, 0.0), p(10.0, 0.0), 1.0);
        assert!(eq_len(a.dist_to(p(5.0, -8.0)), 3.0), "外側");
        assert!(eq_len(a.dist_to(p(5.0, -2.0)), 3.0), "内側");
        assert!(eq_len(a.dist_to(p(5.0, 0.0)), 5.0), "中心");
        // 円の反対側（上）には弧が無い。(5, 5) から近い端点までは √50。
        assert!(
            eq_len(a.dist_to(p(5.0, 5.0)), 50.0_f64.sqrt()),
            "弧の無い側"
        );
        assert_eq!(a.closest_point(p(3.0, 4.0)), p(0.0, 0.0), "始点側");
        assert_eq!(a.closest_point(p(7.0, 4.0)), p(10.0, 0.0), "終点側");
    }

    /// 直線・弦長 0・有限でないふくらみは線分になる。
    #[test]
    fn flat_or_broken_segments_are_lines() {
        let (a, b) = (p(0.0, 0.0), p(10.0, 0.0));
        for bulge in [0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(Segment::new(a, b, bulge), Segment::Line(Line::new(a, b)));
        }
        let point = Segment::new(a, a, 1.0);
        assert_eq!(point, Segment::Line(Line::new(a, a)));
        assert!(point.is_degenerate());
    }

    /// サジッタがトレランスを超えるかどうかの境目で、形が飛ばない。
    ///
    /// 弦長 1000 でサジッタがトレランスちょうどの弧は半径が 10 の 14 乗あり、
    /// 中心と半径を経由すると 0.01 の桁でずれる。
    #[test]
    fn the_shape_does_not_jump_at_the_straight_threshold() {
        for chord in [1.0, 1000.0, 1.0e6] {
            for angle in [0.0, 0.3, 2.0, 4.5] {
                let start = p(12.0, -7.0);
                let v = Vec2::polar(angle, chord);
                let end = start + v;
                let line = Line::new(start, end);
                let limit = 2.0 * EPS_LEN / chord;
                assert!(matches!(
                    Segment::new(start, end, limit * 0.999),
                    Segment::Line(_)
                ));
                for sign in [1.0, -1.0] {
                    let a = arc(start, end, sign * limit * 1.001);
                    // 座標の丸めぶんだけ余裕を見る。
                    let slack = 2.0 * EPS_LEN + chord * f64::EPSILON * 8.0;
                    let close = |x: Point2, y: Point2| x.dist(y) <= slack;
                    let what = format!("弦長 {chord}、向き {angle}、符号 {sign}");
                    for i in 0..=10 {
                        let t = f64::from(i) / 10.0;
                        assert!(close(a.point_at(t), line.point_at(t)), "{what}: t = {t}");
                    }
                    assert!(close(a.midpoint(), line.midpoint()), "{what}: 中点");
                    assert!(eq_len(a.length(), line.length()), "{what}: 長さ");
                    assert!(
                        a.area_beyond_chord().abs() <= EPS_LEN * chord,
                        "{what}: 面積"
                    );
                    let (b, l) = (a.bbox(), line.bbox());
                    assert!(close(b.min, l.min) && close(b.max, l.max), "{what}: 範囲");
                    for (along, off) in [
                        (0.5, 3.0),
                        (0.2, -0.4),
                        (0.9, 100.0),
                        (-0.3, 1.0),
                        (1.4, -2.0),
                    ] {
                        let q = line.point_at(along) + v.perp() * (off / chord);
                        let what = format!("{what}: {along} から {off} 離れた点");
                        assert!(
                            (a.dist_to(q) - line.dist_to(q)).abs() <= slack,
                            "{what}までの距離 {}（線分なら {}）",
                            a.dist_to(q),
                            line.dist_to(q)
                        );
                        // 弧の法線は弦の法線から高々 `2 × ふくらみ` 傾く。離れた点ほど、
                        // そのぶん足の位置が弦に沿ってずれる（丸め誤差ではなく形の違い）。
                        let lean = 2.0 * a.bulge().abs() * off.abs();
                        assert!(
                            a.closest_point(q).dist(line.closest_point(q)) <= slack + lean,
                            "{what}の最近点が {:?}（線分なら {:?}）",
                            a.closest_point(q),
                            line.closest_point(q)
                        );
                    }
                    for q in a.tessellate(0.1) {
                        assert!(line.dist_to(q) <= slack, "{what}: 折れ線");
                    }
                }
            }
        }
    }

    /// 境目より少し上から半円まで、弧の高さがふくらみに比例して連続に育つ。
    ///
    /// 途中で計算方法が切り替わる所（級数・逆数）でも段差ができない。
    #[test]
    fn the_shape_grows_smoothly_from_flat_to_round() {
        let (start, end) = (p(0.0, 0.0), p(1000.0, 0.0));
        let mut bulge = 1.0 / 1.0e11;
        let mut previous: Option<(f64, f64)> = None;
        while bulge < 50.0 {
            let a = arc(start, end, bulge);
            // 弧の四分の一の点の高さ。平らな弧では放物線になり、頂点の高さの 3/4。
            let quarter = a.point_at(0.25);
            if bulge < 0.001 {
                let expected = -0.75 * 500.0 * bulge;
                assert!(
                    (quarter.y - expected).abs() <= expected.abs() * 0.001,
                    "ふくらみ {bulge}: 高さ {}（{expected} のはず）",
                    quarter.y
                );
            }
            let now = (a.length(), a.area_beyond_chord());
            if let Some(before) = previous {
                // 平らなうちは長さがほとんど変わらないので、丸めぶんだけ余裕を見る。
                let slack = before.0 * f64::EPSILON * 4.0;
                assert!(now.0 >= before.0 - slack, "ふくらみ {bulge}: 長さが減った");
                assert!(now.1 > before.1, "ふくらみ {bulge}: 面積が減った");
                // 3 % ずつ増やしているので、1 段で大きくは変わらない。
                assert!(now.0 <= before.0 * 1.06, "ふくらみ {bulge}: 長さが飛んだ");
                assert!(now.1 <= before.1 * 1.07, "ふくらみ {bulge}: 面積が飛んだ");
            }
            previous = Some(now);
            bulge *= 1.03;
        }
    }

    /// 3 点を通る円弧のふくらみ。作った弧が通過点を通る。
    #[test]
    fn bulge_through_a_point_passes_through_it() {
        let (a, b) = (p(-1.0, 0.0), p(1.0, 0.0));
        assert_eq!(ArcSegment::bulge_through(a, p(0.0, -1.0), b), Some(1.0));
        assert_eq!(ArcSegment::bulge_through(a, p(0.0, 1.0), b), Some(-1.0));
        assert_eq!(ArcSegment::bulge_through(a, p(0.3, 0.0), b), Some(0.0));
        // 一直線に並んで外側にある・端点と重なるときは、通る弧が無い。
        assert_eq!(ArcSegment::bulge_through(a, p(3.0, 0.0), b), None);
        assert_eq!(ArcSegment::bulge_through(a, a, b), None);
        assert_eq!(ArcSegment::bulge_through(a, b, b), None);
        // 弦が傾いていて、延長の上の点が丸めでわずかにずれていても同じ。
        let (c, d) = (p(0.1, 0.7), p(10.3, 4.9));
        for t in [-3.0, -0.3, 1.1, 2.7, 9.9] {
            let through = c.lerp(d, t);
            assert_eq!(ArcSegment::bulge_through(c, through, d), None, "{t}");
        }

        let mut rng = Lcg::new(12002);
        for _ in 0..500 {
            let mut point = || p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let (a, through, b) = (point(), point(), point());
            let bulge = ArcSegment::bulge_through(a, through, b).expect("一直線ではない");
            let s = arc(a, b, bulge);
            assert!(
                s.dist_to(through) < s.radius() / 1.0e9,
                "{a:?} → {through:?} → {b:?}: {} 離れている",
                s.dist_to(through)
            );
        }
    }

    /// 終点での向き。手で分かる円と、定義だけから割った折れ線の最後の弦と突き合わせる。
    #[test]
    fn the_end_direction_is_the_tangent() {
        // 原点を中心にした円の右端から上端へ、反時計回りの四分円。最後は左を向く。
        let left = arc(p(10.0, 0.0), p(0.0, 10.0), bulge_of(90.0));
        assert!(left.end_direction().eq_tol(-Vec2::X));
        // 逆にたどると時計回りで、最後は下を向く。
        let down = arc(p(0.0, 10.0), p(10.0, 0.0), bulge_of(-90.0));
        assert!(down.end_direction().eq_tol(-Vec2::Y));
        assert_eq!(
            Segment::new(p(0.0, 0.0), p(0.0, 5.0), 0.0).end_direction(),
            Some(Vec2::Y)
        );
        assert_eq!(
            Segment::new(p(1.0, 1.0), p(1.0, 1.0), 1.0).end_direction(),
            None,
            "長さ 0 の区間に向きは無い"
        );

        let mut rng = Lcg::new(12005);
        for _ in 0..200 {
            let a = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let b = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let bulge = random_bulge(&mut rng);
            let single =
                Polyline::with_bulges(vec![PolyVertex::new(a, bulge), PolyVertex::from(b)], false);
            let points: Vec<Point2> = folded(&single, FOLD_DEPTH).points().collect();
            let last = Line::new(points[points.len() - 2], b).dir();
            let last = last.expect("長さがある");
            let s = Segment::new(a, b, bulge);
            let direction = s.end_direction().expect("長さがある");
            // 最後の弦は接線から、弦 1 本が見込む中心角の半分だけ傾く。
            let lean = TAU / f64::from(1_u32 << FOLD_DEPTH);
            assert!(eq_len(direction.len(), 1.0));
            assert!(
                (direction - last).len() <= lean,
                "{a:?} → {b:?} ふくらみ {bulge}: {direction:?}（最後の弦 {last:?}）"
            );
        }
    }

    /// 向きを決めて出る円弧。左へ曲がれば正。真正面は直線、真後ろと同じ点には届かない。
    #[test]
    fn bulge_tangent_leaves_in_the_given_direction() {
        let o = p(0.0, 0.0);
        let to = |x, y| ArcSegment::bulge_tangent(o, Vec2::X, p(x, y));
        assert_eq!(to(0.0, 10.0), Some(1.0), "真横は半円");
        assert_eq!(to(0.0, -10.0), Some(-1.0));
        assert!(arc(o, p(0.0, 10.0), 1.0).midpoint().eq_tol(p(5.0, 5.0)));
        for (x, y, degrees) in [(10.0, 10.0, 90.0), (-10.0, 10.0, 270.0), (5.0, -5.0, -90.0)] {
            let bulge = to(x, y).expect("届く");
            assert!(
                eq_len(bulge, bulge_of(degrees)),
                "({x}, {y}) へは {degrees} 度: ふくらみ {bulge}"
            );
        }
        assert_eq!(to(7.0, 0.0), Some(0.0), "真正面は直線");
        assert_eq!(to(-7.0, 0.0), None, "真後ろ");
        assert_eq!(to(0.0, 0.0), None, "同じ点");
        // 向きが傾いていて、真後ろの点が丸めでわずかにずれていても同じ。
        let tilted = Vec2::from_angle(0.7);
        for back in [0.1, 3.0, 777.0] {
            let end = p(12.0, 34.0) - tilted * back;
            assert_eq!(
                ArcSegment::bulge_tangent(p(12.0, 34.0), tilted, end),
                None,
                "真後ろへ {back}"
            );
        }

        let mut rng = Lcg::new(12006);
        for _ in 0..500 {
            let start = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let end = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let direction = Vec2::from_angle(rng.next_f64(-PI, PI));
            let bulge = ArcSegment::bulge_tangent(start, direction, end).expect("真後ろではない");
            // 逆にたどった区間の終わりの向きは、始まりの向きのちょうど反対。
            let back = Segment::new(end, start, -bulge).end_direction();
            let back = back.expect("長さがある");
            assert!(
                (back + direction).len() <= EPS_LEN,
                "{start:?} から {direction:?} の向きに {end:?} へ: 実際は {:?}",
                -back
            );
        }
    }

    /// 円弧の図形へ直しても同じ形。向きが負の区間は両端が入れ替わる。
    #[test]
    fn to_arc_keeps_the_shape() {
        let mut rng = Lcg::new(12003);
        for _ in 0..300 {
            let a = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let b = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let bulge = random_bulge(&mut rng);
            let Segment::Arc(s) = Segment::new(a, b, bulge) else {
                continue;
            };
            let Some(entity) = s.to_arc() else {
                // 断ってよいのは、弧の高さが丸め誤差と同じくらいしか無いときだけ。
                assert!(s.sagitta() < 0.001, "ふくらみ {bulge} の弧を断った");
                continue;
            };
            let (from, to) = if bulge > 0.0 { (a, b) } else { (b, a) };
            // ふつうの弧では座標の丸めくらい。平らな弧では悪くても弧の高さまで。
            let rounding = (s.radius() + 200.0) * f64::EPSILON * 32.0;
            let error = s.sagitta().min(rounding);
            assert!(entity.start_point().dist(from) <= error);
            assert!(entity.end_point().dist(to) <= error);
            for i in 0..=8 {
                let q = entity.point_at(f64::from(i) / 8.0);
                assert!(s.dist_to(q) <= error, "弧の上から {} 離れた", s.dist_to(q));
            }
        }
        // 平らすぎて角度では表せない弧。
        let flat = arc(p(0.0, 0.0), p(1000.0, 0.0), 1.0 / 1.0e11);
        assert_eq!(flat.to_arc(), None);
    }

    /// 折れ線近似は許容誤差に収まる。
    #[test]
    fn tessellation_stays_within_the_sagitta() {
        for bulge in [0.01, 0.5, 1.0, -1.0, 3.0, -20.0] {
            let a = arc(p(0.0, 0.0), p(100.0, 30.0), bulge);
            for limit in [1.0, 0.1, 0.01] {
                let points = a.tessellate(limit);
                for pair in points.windows(2) {
                    let mid = pair[0].lerp(pair[1], 0.5);
                    assert!(
                        a.dist_to(mid) <= limit * 1.0001,
                        "ふくらみ {bulge}、許容 {limit}: {} 離れた",
                        a.dist_to(mid)
                    );
                }
            }
        }
    }

    /// 乱数の弧について、点・長さ・面積・範囲・最近点を、定義だけから割った折れ線と突き合わせる。
    #[test]
    fn random_arcs_agree_with_a_finely_folded_line() {
        let mut rng = Lcg::new(12004);
        for i in 0..150 {
            let a = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let b = p(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            let bulge = random_bulge(&mut rng);
            let s = Segment::new(a, b, bulge);
            let single =
                Polyline::with_bulges(vec![PolyVertex::new(a, bulge), PolyVertex::from(b)], false);
            let fold = folded(&single, FOLD_DEPTH);
            let error = fold_error(&single, FOLD_DEPTH) + EPS_LEN;
            let what = format!("{i} 回目 {a:?} → {b:?} ふくらみ {bulge}");

            // 割った点はどれも弧の上にあり、弧に沿って等間隔に並ぶ。
            let points: Vec<Point2> = fold.points().collect();
            let last = f64::from(u32::try_from(points.len() - 1).expect("収まる"));
            for (k, q) in points.iter().enumerate().step_by(97) {
                let t = f64::from(u32::try_from(k).expect("収まる")) / last;
                assert!(s.dist_to(*q) <= EPS_LEN * 10.0, "{what}: 弧から離れた点");
                assert!(s.point_at(t).dist(*q) <= EPS_LEN * 10.0, "{what}: t = {t}");
            }
            let length: f64 = points.windows(2).map(|w| w[0].dist(w[1])).sum();
            assert!(
                (s.length() - length).abs() <= length / 1.0e6,
                "{what}: 長さ {}（折れ線 {length}）",
                s.length()
            );
            let area: f64 = points
                .windows(2)
                .map(|w| 0.5 * (w[0] - a).cross(w[1] - a))
                .sum();
            assert!(
                (s.area_beyond_chord() - area).abs() <= error * length + EPS_LEN,
                "{what}: 面積 {}（折れ線 {area}）",
                s.area_beyond_chord()
            );
            let (mine, theirs) = (s.bbox(), Aabb::from_points(points.iter().copied()));
            for (x, y) in [
                (mine.min.x, theirs.min.x),
                (mine.min.y, theirs.min.y),
                (theirs.max.x, mine.max.x),
                (theirs.max.y, mine.max.y),
            ] {
                assert!(
                    x <= y + EPS_LEN && y - x <= error,
                    "{what}: 範囲 {mine:?}（折れ線 {theirs:?}）"
                );
            }
            for _ in 0..8 {
                let q = p(rng.next_f64(-200.0, 200.0), rng.next_f64(-200.0, 200.0));
                let expected = points
                    .windows(2)
                    .map(|w| Line::new(w[0], w[1]).dist_to(q))
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    (s.dist_to(q) - expected).abs() <= error,
                    "{what}: {q:?} までの距離 {}（折れ線 {expected}）",
                    s.dist_to(q)
                );
                let on = s.closest_point(q);
                assert!(
                    is_zero_len(on.dist(q) - s.dist_to(q)),
                    "{what}: 最近点と距離が食い違う"
                );
            }
        }
    }

    /// とても大きなふくらみ（ほぼ 1 周）でも、値が有限のまま。
    #[test]
    fn a_huge_bulge_stays_finite() {
        let a = arc(p(0.0, 0.0), p(1.0, 0.0), 1.0e200);
        assert!(a.radius().is_finite());
        assert!(eq_len(a.sweep(), TAU));
        assert!(a.length().is_finite());
        let q = a.closest_point(p(3.0, 4.0));
        assert!(q.x.is_finite() && q.y.is_finite());
    }
}
