//! 区間の載っている直線・円と、相手の線との交点。
//!
//! 範囲に入っているかは、割合ではなく長さで比べる。

use crate::entity::Geometry;
use crate::geom::arc::Arc;
use crate::geom::intersect::Rim;
use crate::geom::polyline::Polyline;
use crate::geom::segment::Segment;
use crate::geom::tolerance::{eq_angle, len_tolerance};
use crate::geom::{Aabb, Point2, Vec2, Xline};

/// 多くても 2 つの交点。
pub(in crate::geom) type Hits = [Option<Point2>; 2];

/// 切る相手の線。
#[derive(Clone, Copy, Debug)]
pub(in crate::geom) enum Blade {
    /// 線分か円弧。
    Segment(Segment),
    /// どちらにも終わりの無い線。
    Xline(Xline),
}

impl Blade {
    pub(in crate::geom) fn dist_to(&self, p: Point2) -> f64 {
        match self {
            Self::Segment(s) => s.dist_to(p),
            Self::Xline(x) => x.dist_to(p),
        }
    }
}

/// 図形を、相手の線に分けて `f` へ渡す。相手にならないものは何も渡さない。
pub(in crate::geom) fn blades(geom: &Geometry, mut f: impl FnMut(Blade)) {
    match geom {
        Geometry::Line(l) => f(Blade::Segment(Segment::Line(*l))),
        Geometry::Xline(x) => f(Blade::Xline(*x)),
        Geometry::Circle(c) => halves_of_circle(c.center, c.radius)
            .into_iter()
            .for_each(|s| f(Blade::Segment(s))),
        Geometry::Arc(a) => halves_of_arc(a)
            .into_iter()
            .for_each(|s| f(Blade::Segment(s))),
        Geometry::Polyline(p) => p.segments().for_each(|s| f(Blade::Segment(s))),
        // 配置は、渡す前に中身へ展開しておく約束（[`super::Edge`]）。
        Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) | Geometry::Instance(_) => {
        }
    }
}

/// 円を半円 2 つに分けたもの。反時計回りに、右端から始まる。
pub(in crate::geom) fn halves_of_circle(center: Point2, radius: f64) -> [Segment; 2] {
    let (right, left) = (
        center + Vec2::new(radius, 0.0),
        center - Vec2::new(radius, 0.0),
    );
    [
        Segment::new(right, left, 1.0),
        Segment::new(left, right, 1.0),
    ]
}

/// 円弧を真ん中で 2 つに分けたもの。1 周に近い円弧は、1 つの区間では表せない（ふくらみが発散する）。
pub(in crate::geom) fn halves_of_arc(a: &Arc) -> [Segment; 2] {
    let bulge = (a.sweep() / 8.0).tan();
    let middle = a.mid_point();
    [
        Segment::new(a.start_point(), middle, bulge),
        Segment::new(middle, a.end_point(), bulge),
    ]
}

/// 区間の始点から `p` までの長さ。区間の先なら長さより大きく、手前なら負になる。
pub(in crate::geom) fn along(s: &Segment, p: Point2) -> f64 {
    match s {
        Segment::Line(l) => l.dir().map_or(0.0, |dir| (p - l.a).dot(dir)),
        Segment::Arc(a) => a.closest_param(p) * a.length(),
    }
}

/// 載っている線の上の点 `p` が、区間の範囲に入っているか。
pub(in crate::geom) fn is_on(s: &Segment, p: Point2, tol: f64) -> bool {
    let at = along(s, p);
    at >= -tol && at <= s.length() + tol
}

/// 区間の載っている直線か円。
#[derive(Clone, Copy, Debug)]
pub(in crate::geom) enum Carrier {
    Line { through: Point2, dir: Vec2 },
    Rim(Rim),
}

impl Carrier {
    /// 長さ 0 の区間には無い。
    pub(in crate::geom) fn of(s: &Segment) -> Option<Self> {
        match s {
            Segment::Line(l) => l.dir().map(|dir| Self::Line { through: l.a, dir }),
            Segment::Arc(a) => Some(Self::Rim(Rim::of_segment(a))),
        }
    }

    /// `p` までの、ほぼ符号つきの距離（近いほど正確）。
    pub(in crate::geom) fn offset(&self, p: Point2) -> f64 {
        match self {
            Self::Line { through, dir } => dir.cross(p - *through),
            Self::Rim(rim) => rim.offset(p),
        }
    }

    /// 範囲を見ない交点。
    pub(in crate::geom) fn meet(&self, other: &Self) -> Hits {
        match (self, other) {
            (
                Self::Line { through, dir },
                Self::Line {
                    through: to,
                    dir: d,
                },
            ) => {
                let sin = dir.cross(*d);
                if eq_angle(sin, 0.0) {
                    return [None, None];
                }
                [
                    Some(*through + *dir * ((*to - *through).cross(*d) / sin)),
                    None,
                ]
            }
            (Self::Line { through, dir }, Self::Rim(rim))
            | (Self::Rim(rim), Self::Line { through, dir }) => rim.meet_line(*through, *dir),
            (Self::Rim(a), Self::Rim(b)) => a.meet(b),
        }
    }

    /// `blade` の範囲の中での交点。重なって走っている（交わる点が決まらない）なら `None`。
    pub(in crate::geom) fn hits(&self, blade: &Blade, tol: f64) -> Option<Hits> {
        let s = match blade {
            Blade::Xline(x) => {
                return Some(self.meet(&Self::Line {
                    through: x.origin,
                    dir: x.direction,
                }))
            }
            Blade::Segment(s) => s,
        };
        let (a, b) = (s.start(), s.end());
        let (from, to) = (self.offset(a), self.offset(b));
        let touches = (from.abs() <= tol, to.abs() <= tol);
        if touches == (true, true) && self.offset(s.midpoint()).abs() <= tol {
            return None;
        }
        if let (Self::Line { .. }, Segment::Line(l)) = (self, s) {
            // 両端がどちら側にあるかで決める。平行に近くても、触れているかどうかを長さで答えられる。
            if touches == (false, false) && (from > 0.0) == (to > 0.0) {
                return Some([None, None]);
            }
            let t = (from / (from - to)).clamp(0.0, 1.0);
            return Some([Some(l.point_at(t)), None]);
        }
        let other = Self::of(s)?;
        let hits = self
            .meet(&other)
            .map(|hit| hit.filter(|p| is_on(s, *p, tol)));
        // 浅い角度で端が触れていると、交点の誤差が大きくなって範囲の外に出る。
        if hits == [None, None] {
            return Some([touches.0.then_some(a), touches.1.then_some(b)]);
        }
        Some(hits)
    }

    /// `bounds` に届くか。伸ばす先を探すとき、関係の無い図形を先に外す。
    pub(in crate::geom) fn may_reach(&self, bounds: &Aabb, around: Option<Aabb>, tol: f64) -> bool {
        if bounds.is_unbounded() {
            return true;
        }
        match (self, around) {
            (Self::Line { dir, .. }, _) => {
                let half = bounds.size() * 0.5;
                let reach = dir.x.abs() * half.y + dir.y.abs() * half.x;
                self.offset(bounds.center()).abs() <= reach + tol
            }
            (Self::Rim(_), Some(circle)) => circle.intersects(bounds),
            (Self::Rim(_), None) => true,
        }
    }
}

/// 座標の大きさに見合った、長さの許容誤差。
pub(in crate::geom) fn tolerance_around(bounds: &Aabb) -> f64 {
    let far = [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y]
        .into_iter()
        .fold(0.0_f64, |far, c| far.max(c.abs()));
    len_tolerance(far, bounds.width().max(bounds.height()))
}

/// 開いた 2 頂点のポリライン。
pub(in crate::geom) fn polyline_of(s: &Segment) -> Geometry {
    Geometry::Polyline(Polyline::with_bulges(
        vec![
            super::path::vertex(s.start(), s),
            super::path::vertex(s.end(), s),
        ],
        false,
    ))
}
