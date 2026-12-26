//! 図形の長さと面積の合計（`LIST`。Issue #126）。

use cad_core::Geometry;

/// 長さと面積の合計。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    /// 長さを足した図形の数。
    pub lines: usize,
    pub length: f64,
    /// 面積を足した図形の数。
    pub closed: usize,
    /// 1 つでも計算できない塗りがあれば `NaN`（少ない合計を、正しい値に見せない）。
    pub area: f64,
}

impl Totals {
    pub fn add(&mut self, geom: &Geometry) {
        if let Some(length) = length_of(geom) {
            self.lines += 1;
            self.length += length;
        }
        if let Some(area) = area_of(geom) {
            self.closed += 1;
            self.area += area;
        }
    }

    /// 長さの合計。足した図形が無ければ `None`。
    #[must_use]
    pub fn length(&self) -> Option<f64> {
        (self.lines > 0 && self.length.is_finite()).then_some(self.length)
    }

    /// 面積の合計。足した図形が無いか、計算できない塗りがあれば `None`。
    #[must_use]
    pub fn area(&self) -> Option<f64> {
        (self.closed > 0 && self.area.is_finite()).then_some(self.area)
    }
}

/// 線の長さ。円は円周。塗りの周は、囲んでいる線と 2 重になるので数えない。
fn length_of(geom: &Geometry) -> Option<f64> {
    match geom {
        Geometry::Line(l) => Some(l.length()),
        Geometry::Circle(c) => Some(std::f64::consts::TAU * c.radius),
        Geometry::Arc(a) => Some(a.length()),
        Geometry::Polyline(p) => Some(p.length()),
        Geometry::Hatch(_)
        | Geometry::Xline(_)
        | Geometry::Instance(_)
        | Geometry::Text(_)
        | Geometry::Dimension(_) => None,
    }
}

/// 閉じた図形の面積。
fn area_of(geom: &Geometry) -> Option<f64> {
    match geom {
        Geometry::Circle(c) => Some(std::f64::consts::PI * c.radius * c.radius),
        Geometry::Polyline(p) if p.closed => Some(p.area().abs()),
        Geometry::Hatch(h) => Some(h.area().unwrap_or(f64::NAN)),
        Geometry::Polyline(_)
        | Geometry::Line(_)
        | Geometry::Arc(_)
        | Geometry::Xline(_)
        | Geometry::Instance(_)
        | Geometry::Text(_)
        | Geometry::Dimension(_) => None,
    }
}
