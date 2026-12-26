//! 図形としての寸法と、その変形。

use super::DimStyle;
use crate::error::{CadError, Result};
use crate::geom::tolerance::{eq_angle, is_zero_len, len_tolerance, wrap_2pi, wrap_signed};
use crate::geom::{Aabb, Line, Point2, Vec2};
use std::f64::consts::PI;

/// 図面の寸法。
#[derive(Clone, Debug, PartialEq)]
pub struct Dimension {
    /// 何をどこで測るか。
    pub shape: DimShape,
    /// 出す文字のひな形。`<>` が測った値（`R` `φ` `°` つき）に置き換わる（例 `4-<>`）。
    /// `None` は測った値だけ。
    pub text: Option<String>,
    /// 文字を手で動かしたときだけ。`None` は決まりどおりの場所。
    ///
    /// **文字の足もとの、寸法線の側の点**（文字の真ん中ではない）。文字はここから、読む向きの上へ
    /// [`DimStyle::text_gap`] だけ離れて乗る。だから寸法を 180 度回しても、文字は線の上に来る。
    /// 半径・直径で円の外にあるときは、引き出し線の折れる点。
    pub text_at: Option<Point2>,
    /// 見た目。
    pub style: DimStyle,
}

/// 寸法の種類と、測る点。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DimShape {
    /// 2 点の間の長さ。
    Linear {
        /// 測る点。
        a: Point2,
        /// 測る点。狭いときは、文字がこちらの外へ出る。
        b: Point2,
        /// 測る向き \[rad\]（0 = 水平、π/2 = 垂直）。`None` は `a` から `b` に平行。
        angle: Option<f64>,
        /// 寸法線が通る点。
        line_at: Point2,
    },
    /// 半径。
    Radius {
        /// 円の中心。
        center: Point2,
        /// 円の上の点（矢印の先）。
        on: Point2,
    },
    /// 直径。
    Diameter {
        /// 円の中心。
        center: Point2,
        /// 円の上の点（矢印の先）。
        on: Point2,
    },
    /// `vertex` から `a`・`b` への 2 方向の間の角のうち、`arc_at` がある側。
    Angular {
        /// 角の頂点。
        vertex: Point2,
        /// 一方の辺の上の点。
        a: Point2,
        /// もう一方の辺の上の点。
        b: Point2,
        /// 寸法線の円弧が通る点。
        arc_at: Point2,
    },
}

/// 角度の寸法の円弧。
#[derive(Clone, Copy, Debug)]
pub(super) struct AngleSpan {
    pub radius: f64,
    /// 反時計回りの始まりの向き \[rad\]。
    pub start: f64,
    /// 角の大きさ \[rad\]。正。
    pub sweep: f64,
    /// `b` が、反時計回りの終わりの側にあるか。
    pub b_is_end: bool,
}

/// `p` が `vertex` から `to` への半直線の上にあるとみなせるか。
///
/// 向きの差では比べない。座標が大きいと、誤差のぶんだけで [`EPS_ANGLE`](crate::geom::EPS_ANGLE) を超える。
fn is_on_ray(vertex: Point2, to: Point2, p: Point2) -> bool {
    let (Some(along), v) = (direction(vertex, to), p - vertex) else {
        return false;
    };
    let largest = [vertex, to, p]
        .into_iter()
        .fold(0.0, |m: f64, q| m.max(q.x.abs()).max(q.y.abs()));
    // `to` が頂点に近いほど、その座標の誤差が `p` の所で大きくなる。
    let reach = (v.len() / vertex.dist(to)).max(1.0);
    v.dot(along) > 0.0 && v.cross(along).abs() <= len_tolerance(largest, 0.0) * reach
}

/// `a` と `b` が、頂点を挟んで反対の向き（180 度）とみなせるか。
fn is_straight(vertex: Point2, a: Point2, b: Point2) -> bool {
    is_on_ray(vertex, a, vertex + (vertex - b))
}

/// `a` から `b` への向き。座標の誤差しか無い成分は 0 とみなす（縦の寸法が、誤差で上から下へ読む
/// 向きにならないように）。2 点が同じなら `None`。
pub(super) fn direction(a: Point2, b: Point2) -> Option<Vec2> {
    let clean = |from: f64, to: f64| {
        let d = to - from;
        if d.abs() <= len_tolerance(from, to) {
            0.0
        } else {
            d
        }
    };
    Vec2::new(clean(a.x, b.x), clean(a.y, b.y)).normalized()
}

impl DimShape {
    /// 測る点。スナップが止まり、図形と一緒に動く。
    #[must_use]
    pub fn measured_points(&self) -> Vec<Point2> {
        match *self {
            Self::Linear { a, b, .. } => vec![a, b],
            Self::Radius { center, on } | Self::Diameter { center, on } => vec![center, on],
            Self::Angular { vertex, a, b, .. } => vec![vertex, a, b],
        }
    }

    /// 全部の点を `f` で移す。
    fn mapped(&self, f: &impl Fn(Point2) -> Point2) -> Self {
        match *self {
            Self::Linear {
                a,
                b,
                angle,
                line_at,
            } => Self::Linear {
                a: f(a),
                b: f(b),
                angle,
                line_at: f(line_at),
            },
            Self::Radius { center, on } => Self::Radius {
                center: f(center),
                on: f(on),
            },
            Self::Diameter { center, on } => Self::Diameter {
                center: f(center),
                on: f(on),
            },
            Self::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => Self::Angular {
                vertex: f(vertex),
                a: f(a),
                b: f(b),
                arc_at: f(arc_at),
            },
        }
    }

    /// 測る向きだけを変える。
    fn with_angle(mut self, f: impl FnOnce(f64) -> f64) -> Self {
        if let Self::Linear { angle: Some(v), .. } = &mut self {
            *v = wrap_signed(f(*v));
        }
        self
    }
}

/// 長さの寸法の、測る向き（単位ベクトル）。
pub(super) fn linear_direction(a: Point2, b: Point2, angle: Option<f64>) -> Vec2 {
    match angle {
        Some(angle) => Vec2::from_angle(angle),
        None => direction(a, b).unwrap_or(Vec2::new(1.0, 0.0)),
    }
}

/// 長さの寸法の、寸法線の両端（`a` の側、`b` の側）。
pub(super) fn linear_ends(
    a: Point2,
    b: Point2,
    angle: Option<f64>,
    line_at: Point2,
) -> (Point2, Point2) {
    let up = linear_direction(a, b, angle).perp();
    let foot = |p: Point2| p + up * (line_at - p).dot(up);
    (foot(a), foot(b))
}

/// 角度の寸法の円弧。`arc_at` がある側を選ぶ。
///
/// `arc_at` が辺の上にあれば、180 度以下の側にする。どちらの側かが計算の誤差で決まると、鏡像や回転の
/// たびに 30 度が 330 度に変わる。
pub(super) fn angle_span(vertex: Point2, a: Point2, b: Point2, arc_at: Point2) -> AngleSpan {
    let angle_to = |p: Point2| direction(vertex, p).map_or(0.0, Vec2::angle);
    let (from, to) = (angle_to(a), angle_to(b));
    let sweep = wrap_2pi(to - from);
    let b_is_end = if is_straight(vertex, a, b) {
        // どちらの側も 180 度なので、辺の上なら `a` から反時計回りの側に決める。
        is_on_ray(vertex, a, arc_at)
            || is_on_ray(vertex, b, arc_at)
            || wrap_2pi(angle_to(arc_at) - from) <= sweep
    } else if is_on_ray(vertex, a, arc_at) || is_on_ray(vertex, b, arc_at) {
        sweep <= PI
    } else {
        wrap_2pi(angle_to(arc_at) - from) <= sweep
    };
    let radius = arc_at.dist(vertex);
    if b_is_end {
        AngleSpan {
            radius,
            start: from,
            sweep,
            b_is_end,
        }
    } else {
        AngleSpan {
            radius,
            start: to,
            sweep: wrap_2pi(from - to),
            b_is_end,
        }
    }
}

impl Dimension {
    /// 既定の見た目の寸法。
    #[must_use]
    pub fn new(shape: DimShape, style: DimStyle) -> Self {
        Self {
            shape,
            text: None,
            text_at: None,
            style,
        }
    }

    /// 測った値。長さは図面の単位（[`DimStyle::measure_factor`] を掛ける前）、角度はラジアン。
    #[must_use]
    pub fn measured(&self) -> f64 {
        match self.shape {
            DimShape::Linear { a, b, angle, .. } => match angle {
                Some(angle) => (b - a).dot(Vec2::from_angle(angle)).abs(),
                None => a.dist(b),
            },
            DimShape::Radius { center, on } => center.dist(on),
            DimShape::Diameter { center, on } => 2.0 * center.dist(on),
            DimShape::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => angle_span(vertex, a, b, arc_at).sweep,
        }
    }

    /// 測った値を、丸めて記号（`R` `φ` `°`）を付けたもの。
    #[must_use]
    pub fn value_text(&self) -> String {
        let (before, after) = self.symbols();
        format!("{before}{}{after}", self.value_digits())
    }

    /// 寸法に出す文字。ひな形の `<>` に測った値を入れたもの。
    ///
    /// ひな形が自分で記号を付けていれば（直径に `φ<>`）、二重には付けない。
    #[must_use]
    pub fn label(&self) -> String {
        let Some(template) = &self.text else {
            return self.value_text();
        };
        let digits = self.value_digits();
        let (before, after) = self.symbols();
        let mut out = String::new();
        let mut rest = template.as_str();
        while let Some(at) = rest.find("<>") {
            out.push_str(&rest[..at]);
            rest = &rest[at + 2..];
            if !ends_with_symbol(&out, before) {
                out.push_str(before);
            }
            out.push_str(&digits);
            if !rest.starts_with(after) {
                out.push_str(after);
            }
        }
        out.push_str(rest);
        out
    }

    fn value_digits(&self) -> String {
        match self.shape {
            DimShape::Angular { .. } => self.style.format_angle(self.measured()),
            _ => self.style.format_length(self.measured()),
        }
    }

    /// DXF に書くひな形。`<>` に付く記号は読む側が足すので、ひな形が自分で付けたものは外す。
    pub(crate) fn template_without_symbols(&self) -> Option<String> {
        let (before, after) = self.symbols();
        let mut out = String::new();
        let mut rest = self.text.as_deref()?;
        while let Some(at) = rest.find("<>") {
            out.push_str(&rest[..at]);
            if !before.is_empty() && ends_with_symbol(&out, before) {
                out.pop();
            }
            out.push_str("<>");
            rest = &rest[at + 2..];
            rest = rest.strip_prefix(after).unwrap_or(rest);
        }
        out.push_str(rest);
        Some(out)
    }

    /// 角度の寸法で、円弧の反時計回りの始まりと終わりの側の測る点と、円弧の真ん中。ほかの寸法では `None`。
    pub(crate) fn counterclockwise(&self) -> Option<[Point2; 3]> {
        let DimShape::Angular {
            vertex,
            a,
            b,
            arc_at,
        } = self.shape
        else {
            return None;
        };
        let span = angle_span(vertex, a, b, arc_at);
        let middle = vertex + Vec2::polar(span.start + 0.5 * span.sweep, span.radius);
        let (start, end) = if span.b_is_end { (a, b) } else { (b, a) };
        Some([start, end, middle])
    }

    /// 値の前と後に付く記号。
    fn symbols(&self) -> (&'static str, &'static str) {
        match self.shape {
            DimShape::Linear { .. } => ("", ""),
            DimShape::Radius { .. } => ("R", ""),
            DimShape::Diameter { .. } => ("φ", ""),
            DimShape::Angular { .. } => ("", "°"),
        }
    }

    /// 寸法線の両端。半径は中心と円の上の点、角度は円弧の両端。
    #[must_use]
    pub fn line_ends(&self) -> [Point2; 2] {
        match self.shape {
            DimShape::Linear {
                a,
                b,
                angle,
                line_at,
            } => linear_ends(a, b, angle, line_at).into(),
            DimShape::Radius { center, on } => [center, on],
            DimShape::Diameter { center, on } => [center + (center - on), on],
            DimShape::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => {
                let span = angle_span(vertex, a, b, arc_at);
                let on =
                    |p| vertex + direction(vertex, p).unwrap_or(Vec2::new(1.0, 0.0)) * span.radius;
                [on(a), on(b)]
            }
        }
    }

    /// 図形として成り立つか。
    ///
    /// # Errors
    ///
    /// [`Self::validate_values`] に通らない場合と、測る長さや角度が 0 の場合、寸法線の円弧の半径が 0 の場合。
    pub fn validate(&self) -> Result<()> {
        self.validate_values()?;
        let is_flat = match self.shape {
            DimShape::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => {
                vertex.eq_tol(a)
                    || vertex.eq_tol(b)
                    || vertex.eq_tol(arc_at)
                    || eq_angle(wrap_signed(self.measured()), 0.0)
            }
            _ => is_zero_len(self.measured()),
        };
        if is_flat {
            return Err(CadError::DegenerateGeometry(
                "寸法を測る 2 点（2 つの向き）が同じです",
            ));
        }
        Ok(())
    }

    /// 持っている点の全部（測る点・寸法線の位置・動かした文字の位置）。
    pub(crate) fn points(&self) -> Vec<Point2> {
        let line_at = match self.shape {
            DimShape::Linear { line_at, .. } => Some(line_at),
            DimShape::Angular { arc_at, .. } => Some(arc_at),
            DimShape::Radius { .. } | DimShape::Diameter { .. } => None,
        };
        let mut points = self.shape.measured_points();
        points.extend(line_at);
        points.extend(self.text_at);
        points
    }

    /// 数と文字が使えるものか。測る点が重なっているものは通す（図形を伸ばして長さが 0 になっても、
    /// 線分と同じく図面には残り、値は 0 と出る）。
    ///
    /// # Errors
    ///
    /// 数が有限でない・大きすぎる、見た目が [`DimStyle::validate`] に通らない、出す文字が
    /// [`crate::Text::validate`] に通らない場合。
    pub fn validate_values(&self) -> Result<()> {
        use CadError::DegenerateGeometry;
        let finite = |p: Point2| p.x.is_finite() && p.y.is_finite();
        if !self.points().into_iter().all(finite) {
            return Err(DegenerateGeometry("寸法の点が有限ではありません"));
        }
        if let DimShape::Linear { angle: Some(v), .. } = self.shape {
            if !v.is_finite() {
                return Err(DegenerateGeometry("寸法の向きが有限ではありません"));
            }
        }
        self.style.validate()?;
        self.parts().text.validate()?;
        let b = self.bbox();
        if !finite(b.min) || !finite(b.max) {
            return Err(DegenerateGeometry("寸法が大きすぎます"));
        }
        Ok(())
    }

    /// 全部の点を `f`（相似変換）で移したもの。
    fn mapped(&self, f: impl Fn(Point2) -> Point2) -> Self {
        Self {
            shape: self.shape.mapped(&f),
            text_at: self.text_at.map(&f),
            ..self.clone()
        }
    }

    /// 平行移動した寸法。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        self.mapped(|p| p + v)
    }

    /// `center` を中心に `angle` \[rad\] だけ回した寸法。文字は読める向きのまま。
    #[must_use]
    pub fn rotated(&self, center: Point2, angle: f64) -> Self {
        let mut out = self.mapped(|p| center + (p - center).rotated(angle));
        out.shape = out.shape.with_angle(|v| v + angle);
        out
    }

    /// `center` を中心に `factor` 倍（0 でない有限の値）にした寸法。
    ///
    /// 動くのは点だけなので、値は `factor` 倍になる。**文字と矢印の大きさは変わらない。**
    #[must_use]
    pub fn scaled(&self, center: Point2, factor: f64) -> Self {
        self.mapped(|p| center + (p - center) * factor)
    }

    /// `axis` の鏡像。文字は読める向きのまま。`axis` の長さが 0 なら元のまま。
    #[must_use]
    pub fn mirrored(&self, axis: &Line) -> Self {
        let Some(dir) = axis.dir() else {
            return self.clone();
        };
        let mut out = self.mapped(|p| {
            let foot = axis.point_at(axis.closest_param(p));
            foot + (foot - p)
        });
        out.shape = out.shape.with_angle(|v| 2.0 * dir.angle() - v);
        out
    }

    /// 測る点のうち `regions` に入っているものだけを `delta` 動かした寸法（STRETCH）。
    ///
    /// 円の中心を測る寸法は、中心が入っていれば全体が動く（円と同じ）。
    #[must_use]
    pub fn stretched(&self, regions: &[Aabb], delta: Vec2) -> Self {
        let is_inside = |p: Point2| regions.iter().any(|r| r.contains(p));
        let moved = |p: Point2| if is_inside(p) { p + delta } else { p };
        let points = self.shape.measured_points().into_iter().map(moved);
        self.with_measured(&points.collect::<Vec<_>>())
    }

    /// 測る点を `to`（[`DimShape::measured_points`] と同じ並び）にした寸法。寸法線の測る点からの離れと、
    /// 文字の寸法線に対する位置は保つ。数が違えば元のまま。
    ///
    /// 半径・直径は、中心の動きに円ごとついて行く。
    #[must_use]
    pub fn with_measured(&self, to: &[Point2]) -> Self {
        let points = self.shape.measured_points();
        if points.len() != to.len() {
            return self.clone();
        }
        let moves: Vec<Vec2> = points
            .iter()
            .zip(to)
            .map(|(from, to)| *to - *from)
            .collect();
        // 全部が同じだけ動くなら平行移動。点ごとに計算し直すと、誤差のぶん値が変わる。
        let is_circle = matches!(
            self.shape,
            DimShape::Radius { .. } | DimShape::Diameter { .. }
        );
        if is_circle || moves.iter().all(|m| *m == moves[0]) {
            return self.translated(moves[0]);
        }
        match self.shape {
            DimShape::Linear {
                a,
                b,
                angle,
                line_at,
            } => self.linear_between(to[0], to[1], (a, b, angle, line_at)),
            DimShape::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => {
                let old = angle_span(vertex, a, b, arc_at);
                let is_small = old.sweep <= PI || is_straight(vertex, a, b);
                self.angular_between([to[0], to[1], to[2]], old, is_small, vertex)
            }
            DimShape::Radius { .. } | DimShape::Diameter { .. } => self.clone(),
        }
    }

    /// 長さの寸法の測る点を `a`・`b` にする。`old` は今の点・向き・寸法線の位置。
    fn linear_between(
        &self,
        a: Point2,
        b: Point2,
        old: (Point2, Point2, Option<f64>, Point2),
    ) -> Self {
        let (old_a, old_b, angle, old_line) = old;
        let (u, old_u) = (
            linear_direction(a, b, angle),
            linear_direction(old_a, old_b, angle),
        );
        let (n, old_n) = (u.perp(), old_u.perp());
        // 寸法線が両方の点の同じ側にあれば、近いほうの点からの離れを保つ。間を通っているなら動かさない。
        let heights = [old_a, old_b].map(|p| (old_line - p).dot(old_n));
        let level = if heights[0] >= 0.0 && heights[1] >= 0.0 {
            let top = (a - Point2::ORIGIN).dot(n).max((b - Point2::ORIGIN).dot(n));
            top + heights[0].min(heights[1])
        } else if heights[0] <= 0.0 && heights[1] <= 0.0 {
            let low = (a - Point2::ORIGIN).dot(n).min((b - Point2::ORIGIN).dot(n));
            low + heights[0].max(heights[1])
        } else {
            (old_line - Point2::ORIGIN).dot(n)
        };
        let (len, old_len) = ((b - a).dot(u), (old_b - old_a).dot(old_u));
        // 寸法線に沿った位置は、長さに対する割合で保つ。
        let moved = |p: Point2| {
            let ratio = if is_zero_len(old_len) {
                0.5
            } else {
                (p - old_a).dot(old_u) / old_len
            };
            let along = (a - Point2::ORIGIN).dot(u) + ratio * len;
            Point2::ORIGIN + u * along + n * (level + (p - old_line).dot(old_n))
        };
        Self {
            shape: DimShape::Linear {
                a,
                b,
                angle,
                line_at: moved(old_line),
            },
            text_at: self.text_at.map(moved),
            ..self.clone()
        }
    }

    /// 角度の寸法の `[頂点, a, b]` を `to` にする。円弧の半径と、弧に沿った位置の割合を保つ。
    ///
    /// `is_small` は、今の角が 180 度以下とみなせるか。
    fn angular_between(
        &self,
        to: [Point2; 3],
        old: AngleSpan,
        is_small: bool,
        old_vertex: Point2,
    ) -> Self {
        let [vertex, a, b] = to;
        let angle_to = |p| direction(vertex, p).map_or(0.0, Vec2::angle);
        let sweep = wrap_2pi(angle_to(b) - angle_to(a));
        // 辺が反対側へまわっても、180 度より小さい角は小さいまま（大きい角は大きいまま）にする。
        // ちょうど 180 度では誤差でどちらにもなるので、弧を今の側に残す。
        let b_is_end = if is_straight(vertex, a, b) {
            old.b_is_end
        } else {
            (sweep <= PI) == is_small
        };
        let (start, sweep) = if b_is_end {
            (angle_to(a), sweep)
        } else {
            (angle_to(b), wrap_2pi(-sweep))
        };
        let moved = |p: Point2| {
            let v = p - old_vertex;
            // 弧の外（文字を外へ出したとき）も続きの割合で表せるように、角の真ん中から測る。
            let from_middle = wrap_signed(v.angle() - old.start - 0.5 * old.sweep);
            let mut ratio = from_middle / old.sweep.max(crate::geom::EPS_ANGLE);
            if b_is_end != old.b_is_end {
                ratio = -ratio;
            }
            vertex + Vec2::polar(start + sweep * (0.5 + ratio.clamp(-1.0, 1.0)), v.len())
        };
        let middle = old_vertex + Vec2::polar(old.start + 0.5 * old.sweep, old.radius);
        Self {
            shape: DimShape::Angular {
                vertex,
                a,
                b,
                arc_at: moved(middle),
            },
            text_at: self.text_at.map(moved),
            ..self.clone()
        }
    }

    /// 寸法線（円弧）が `p` を通る寸法。半径・直径では、矢印を `p` の向きへ回す。
    #[must_use]
    pub fn with_line_at(&self, p: Point2) -> Self {
        let mut out = self.clone();
        match &mut out.shape {
            DimShape::Linear { line_at, .. } => {
                // 手で動かした文字は、寸法線と一緒に動く。
                if let (Some(at), DimShape::Linear { a, b, angle, .. }) =
                    (&mut out.text_at, self.shape)
                {
                    let up = linear_direction(a, b, angle).perp();
                    *at += up * (p - *line_at).dot(up);
                }
                *line_at = p;
            }
            DimShape::Angular { vertex, arc_at, .. } => {
                let (old, new) = (arc_at.dist(*vertex), p.dist(*vertex));
                if let Some(at) = &mut out.text_at {
                    if !is_zero_len(old) {
                        *at = *vertex + (*at - *vertex) * (new / old);
                    }
                }
                *arc_at = p;
            }
            DimShape::Radius { center, on } | DimShape::Diameter { center, on } => {
                // 手で動かした文字は、矢印と一緒に回る。
                let old = *on;
                turn_to(*center, on, p);
                if let (Some(at), Some(from), Some(to)) = (
                    &mut out.text_at,
                    direction(*center, old),
                    direction(*center, *on),
                ) {
                    *at = *center + (*at - *center).rotated(to.angle() - from.angle());
                }
            }
        }
        out
    }

    /// 文字を `by` だけ動かした寸法（文字のグリップを引いたとき）。
    ///
    /// 寸法線からわずかに離れただけなら、線の上に乗せる（線に沿って動かしたつもりの文字が、斜めに
    /// ずれないように）。
    #[must_use]
    pub fn with_text_moved(&self, by: Vec2) -> Self {
        let p = self.parts().text_at + by;
        let near = 0.5 * self.style.text_height * self.style.scale;
        let on_line = match self.shape {
            DimShape::Linear {
                a,
                b,
                angle,
                line_at,
            } => {
                let up = linear_direction(a, b, angle).perp();
                Some(p + up * (line_at - p).dot(up))
            }
            DimShape::Angular { vertex, arc_at, .. } => {
                direction(vertex, p).map(|d| vertex + d * arc_at.dist(vertex))
            }
            // 矢印のほうが、文字の向きへ回る。
            DimShape::Radius { .. } | DimShape::Diameter { .. } => None,
        };
        self.with_text_at(on_line.filter(|q| q.dist(p) < near).unwrap_or(p))
    }

    /// 文字の足もと（[`Self::text_at`]）を `p` にした寸法。
    ///
    /// 半径・直径では矢印も `p` の向きへ回す（寸法線が中心を向いたままになる）。
    #[must_use]
    pub fn with_text_at(&self, p: Point2) -> Self {
        let mut out = self.clone();
        out.text_at = Some(p);
        if let DimShape::Radius { center, on } | DimShape::Diameter { center, on } = &mut out.shape
        {
            turn_to(*center, on, p);
        }
        out
    }
}

/// `text` が、値の前に付く記号 `symbol` で終わるか。直径の記号は、打ち方が何通りもある。
fn ends_with_symbol(text: &str, symbol: &str) -> bool {
    match symbol {
        "φ" => text.ends_with(['φ', 'Φ', 'ø', 'Ø', '⌀', '∅']),
        symbol => text.ends_with(symbol),
    }
}

/// 円の上の点 `on` を、`p` の向きへ回す。`p` が中心なら動かさない。
fn turn_to(center: Point2, on: &mut Point2, p: Point2) {
    if let Some(d) = direction(center, p) {
        *on = center + d * center.dist(*on);
    }
}
