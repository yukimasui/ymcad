//! 座標と大きさの値が、図面に置ける範囲か（ADR-0070 の決定 7）。
//!
//! NaN・無限大・けた違いに大きい値の図形が 1 つ混ざるだけで、図面の範囲が決まらず、全体表示で何も見えなくなる。

use std::collections::HashMap;

use super::{BlockRecord, InsertRecord, RawShape};
use crate::entity::Geometry;
use crate::geom::{Aabb, Point2};

/// 図面に置ける座標の絶対値の上限。これを超えた値は、壊れているとみなす。
///
/// 値が大きいほど、`f64` で表せる細かさは粗くなる。座標の比べは値の 1 兆分の 1（`EPS_REL`）までを同じと
/// みなすので、この大きさでは図面の単位の端数（0.1）を区別できない。mm で描いた図面なら 10 万 km で、
/// 地球 1 周（4 万 km）が入るので、地図の座標で描いた図面は読める。
///
/// `f64` で整数しか表せなくなる大きさ（4500 兆）まで許すと、全体表示の倍率が画面の下限
/// （1 単位が 10 億分の 1 px）に当たり、ほかの図形が見えない。この値なら、下限でも 200 px に収まる。
const MAX_COORDINATE: f64 = 1e11;

/// 図面に置ける形か。NaN はどの比べでも偽になるので、置けない側になる。
pub(super) fn is_sound(geom: &Geometry) -> bool {
    let is_text_sound = match geom {
        // 文字は、枠の大きさのほかにも条件がある（倍率・行送りなど）。
        Geometry::Text(t) => t.validate().is_ok(),
        _ => true,
    };
    is_text_sound && reach(geom, Point2::ORIGIN) <= MAX_COORDINATE
}

/// 図面に置ける点か。
pub(super) fn is_point_sound(p: Point2) -> bool {
    p.dist(Point2::ORIGIN) <= MAX_COORDINATE
}

/// 大きいほう。どちらかが NaN なら NaN（`f64::max` は NaN を捨てる）。
fn farther(a: f64, b: f64) -> f64 {
    if a.is_nan() || a > b {
        a
    } else {
        b
    }
}

/// `from` から、図形のいちばん遠い所までの距離。値が壊れていれば NaN か無限大。
fn reach(geom: &Geometry, from: Point2) -> f64 {
    let to = |p: Point2| p.dist(from);
    match geom {
        Geometry::Line(l) => farther(to(l.a), to(l.b)),
        Geometry::Circle(c) if c.radius > 0.0 => to(c.center) + c.radius,
        Geometry::Arc(a) if a.radius > 0.0 && (a.start_angle + a.end_angle).is_finite() => {
            to(a.center) + a.radius
        }
        Geometry::Circle(_) | Geometry::Arc(_) => f64::NAN,
        Geometry::Polyline(p) => {
            let vertices = p.points().map(to).fold(0.0, farther);
            if !p.has_bulge() {
                return vertices;
            }
            // 円弧の区間は、頂点の外までふくらむ。
            let Aabb { min, max } = p.bbox();
            let others = [Point2::new(min.x, max.y), Point2::new(max.x, min.y)];
            let corners = [min, max].into_iter().chain(others);
            corners.map(to).fold(vertices, farther)
        }
        Geometry::Text(t) => {
            let Aabb { min, max } = t.bbox();
            let others = [Point2::new(min.x, max.y), Point2::new(max.x, min.y)];
            let corners = [min, max].into_iter().chain(others);
            corners.map(to).fold(to(t.position), farther)
        }
        Geometry::Xline(x) => to(x.origin),
        // 文字は、測る点から離れた所に置けるが、置く所を決めるのは絵で、絵の範囲は別に見ている。
        Geometry::Dimension(d) => d
            .shape
            .measured_points()
            .into_iter()
            .map(to)
            .fold(0.0, farther),
        Geometry::Hatch(h) => {
            let Aabb { min, max } = h.bbox();
            let others = [Point2::new(min.x, max.y), Point2::new(max.x, min.y)];
            let corners = [min, max].into_iter().chain(others);
            corners.map(to).fold(0.0, farther)
        }
        Geometry::Instance(i) => to(i.placement.origin),
    }
}

/// ブロック（の名前の番号）→ 基点から、中身のいちばん遠い所までの距離。
///
/// 中身を見ずに `INSERT` の値だけを見ると、`1e9` 倍の入れ子のように、掛け合わせて初めて大きすぎるものを
/// 見落とす。
pub(super) struct Reaches(HashMap<usize, f64>);

impl Reaches {
    /// `order` は内側が先の順。
    pub(super) fn new(order: &[&BlockRecord]) -> Self {
        let mut reaches = Self(HashMap::new());
        for block in order {
            let shapes = block.contents.entities.iter().map(|e| &e.shape);
            let farthest = shapes.filter_map(|shape| match shape {
                RawShape::Geom(geom) => Some(reach(geom, block.base)),
                RawShape::Lines(lines) => {
                    let lines = lines.iter().map(|line| reach(line, block.base));
                    lines.reduce(farther)
                }
                RawShape::Insert(rec) | RawShape::Picture(rec, _) => {
                    let inner = reaches.of(rec.key)?;
                    is_insert_sound(rec, inner).then(|| rec.reach(inner, block.base))
                }
            });
            if let Some(farthest) = farthest.reduce(farther) {
                reaches.0.insert(block.key, farthest);
            }
        }
        reaches
    }

    /// 参照先まで見ても図形が 1 つも無いブロックは `None`。
    pub(super) fn of(&self, key: usize) -> Option<f64> {
        self.0.get(&key).copied()
    }
}

/// `INSERT` を図面に置けるか。`contents` は、参照先の中身が基点から届く距離。
pub(super) fn is_insert_sound(rec: &InsertRecord, contents: f64) -> bool {
    rec.rotation.is_finite() && rec.reach(contents, Point2::ORIGIN) <= MAX_COORDINATE
}

impl InsertRecord {
    /// `from` から、置いた中身のいちばん遠い所までの距離（それを超えない目安）。
    fn reach(&self, contents: f64, from: Point2) -> f64 {
        let x = if self.mirror_ocs {
            -self.insert.x
        } else {
            self.insert.x
        };
        let across = f64::from(self.cols - 1) * self.col_spacing.abs();
        let up = f64::from(self.rows - 1) * self.row_spacing.abs();
        let scale = farther(self.sx.abs(), self.sy.abs());
        Point2::new(x, self.insert.y).dist(from) + across + up + scale * contents
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{Arc, Circle, Line, PolyVertex, Polyline};

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    /// 端数を区別できる大きさまでは読み、それより大きい値・NaN・無限大・0 以下の半径は読まない。
    #[test]
    fn broken_values_are_told_from_large_ones() {
        let line = |x, y| Geometry::Line(Line::new(p(1.0, 2.0), p(x, y)));
        let circle = |x, r| Geometry::Circle(Circle::new(p(x, 0.0), r));
        let arc = |r, end| Geometry::Arc(Arc::new(p(0.0, 0.0), r, 1.0, end));
        let bulged = |x, bulge| {
            let vertices = vec![PolyVertex::new(p(0.0, 0.0), bulge), p(x, 0.0).into()];
            Geometry::Polyline(Polyline::with_bulges(vertices, false))
        };
        // 地球 1 周を mm で書いた値。
        let earth = 40_075_016_686.0;
        for sound in [
            line(-earth, earth),
            // 長さ 0 の線分は、ymcad でも持てる。
            line(1.0, 2.0),
            circle(earth, 1.0),
            arc(1.0, -400.0),
            bulged(earth, 1.0),
            // ほとんど平らな弧。円の中心は遠いが、弧は頂点のそばにある。
            bulged(1.0, 1.0 / earth / earth),
        ] {
            assert!(is_sound(&sound), "{sound:?}");
        }
        for broken in [
            line(f64::NAN, 0.0),
            line(0.0, f64::INFINITY),
            line(1e12, 0.0),
            circle(f64::NAN, 1.0),
            circle(0.0, f64::NAN),
            circle(0.0, f64::INFINITY),
            circle(0.0, 1e12),
            circle(0.0, 0.0),
            circle(0.0, -1.0),
            arc(0.0, 1.0),
            arc(1.0, f64::NAN),
            bulged(f64::NAN, 0.0),
            bulged(f64::NAN, 1.0),
            bulged(1.0, 1e300),
        ] {
            assert!(!is_sound(&broken), "{broken:?}");
        }
    }
}
