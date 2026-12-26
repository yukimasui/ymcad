//! 図形の長さと面積の合計（`LIST` とステータスバー。Issue #126）。

use cad_core::geom::fill;
use cad_core::Geometry;

use crate::properties::{fmt_compact, fmt_short};
use crate::tools::area::{area_text, SHOW_SQUARE_METERS_FROM};

/// 長さと面積の合計。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    /// 長さを足した図形の数。
    pub lines: usize,
    pub length: f64,
    /// 面積を足した図形の数。
    pub closed: usize,
    pub area: f64,
    /// 閉じているのに、面積を計算できなかった図形の数。
    pub unmeasured: usize,
}

/// 形が細かすぎて、面積を計算できない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooComplex;

impl Totals {
    pub fn add(&mut self, geom: &Geometry) {
        if let Some(length) = length_of(geom) {
            self.lines += 1;
            self.length += length;
        }
        match area_of(geom) {
            Some(Ok(area)) => {
                self.closed += 1;
                self.area += area;
            }
            Some(Err(TooComplex)) => self.unmeasured += 1,
            None => {}
        }
    }

    /// 長さの合計。足した図形が無ければ `None`。
    #[must_use]
    pub fn length(&self) -> Option<f64> {
        (self.lines > 0 && self.length.is_finite()).then_some(self.length)
    }

    /// 面積の合計。閉じた図形が無ければ `None`。計算できない図形が 1 つでもあればエラー（少ない合計を、
    /// 正しい値に見せない）。
    #[must_use]
    pub fn area(&self) -> Option<Result<f64, TooComplex>> {
        if self.unmeasured > 0 {
            return Some(Err(TooComplex));
        }
        (self.closed > 0 && self.area.is_finite()).then_some(Ok(self.area))
    }

    /// ステータスバーに出す長さと、乗せたときの説明。
    #[must_use]
    pub fn length_status(&self) -> Option<(String, String)> {
        let length = self.length()?;
        let text = format!("{} {}", name("長さ", self.lines), brief(length));
        let what = format!(
            "選んだ線・円・円弧・ポリライン {} 個の長さ: {}\n\
             ほかの図形は数えません。1 つずつの値は LIST（LI）",
            self.lines,
            fmt_short(length)
        );
        Some((text, what))
    }

    /// ステータスバーに出す面積と、乗せたときの説明。大きければ ㎡ だけを出す（欄が狭い）。
    #[must_use]
    pub fn area_status(&self) -> Option<(String, String)> {
        let Ok(area) = self.area()? else {
            let mut what = format!(
                "形が細かすぎて面積を計算できない図形が {} 個あります",
                self.unmeasured
            );
            if self.closed > 0 {
                let rest = area_text(self.area);
                what += &format!("\nほかの {} 個の面積: {rest}", self.closed);
            }
            return Some(("面積 計算できない図形あり".to_owned(), what));
        };
        let value = if area < SHOW_SQUARE_METERS_FROM {
            brief(area)
        } else {
            format!("{:.2} ㎡", area / SHOW_SQUARE_METERS_FROM)
        };
        let text = format!("{} {value}", name("面積", self.closed));
        let what = format!(
            "選んだ円・閉じたポリライン・塗り {} 個の面積: {}\n\
             重なっている所も、それぞれ数えます",
            self.closed,
            area_text(area)
        );
        Some((text, what))
    }
}

/// 2 つ以上を足した値なら「計」を付ける。
fn name(what: &str, count: usize) -> String {
    format!("{what}{}", if count > 1 { "計" } else { "" })
}

/// ステータスバーに出す値。長くなる大きな値は、小数を省く。
fn brief(value: f64) -> String {
    const WITHOUT_DECIMALS_FROM: f64 = 100_000.0;
    if value < WITHOUT_DECIMALS_FROM {
        fmt_compact(value)
    } else {
        format!("{value:.0}")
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

/// 閉じた図形の面積。閉じていなければ `None`。
///
/// 自分と交わる形では、塗り・AREA と同じ数え方（偶奇）で、囲んだ所を足す。
#[must_use]
pub fn area_of(geom: &Geometry) -> Option<Result<f64, TooComplex>> {
    let measured = |area: Option<f64>| Some(area.ok_or(TooComplex));
    match geom {
        Geometry::Circle(c) => Some(Ok(std::f64::consts::PI * c.radius * c.radius)),
        Geometry::Polyline(p) if p.closed => measured(fill::area(std::slice::from_ref(p))),
        Geometry::Hatch(h) => measured(h.area()),
        Geometry::Polyline(_)
        | Geometry::Line(_)
        | Geometry::Arc(_)
        | Geometry::Xline(_)
        | Geometry::Instance(_)
        | Geometry::Text(_)
        | Geometry::Dimension(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::properties;
    use cad_core::component::DefinitionTable;
    use cad_core::geom::{Hatch, HatchFill, Point2, Polyline};

    /// 自分と何百万回も交わるので、面積を計算しきれない輪。
    fn tangle() -> Polyline {
        let mut state = 5_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state >> 16) / 100.0
        };
        let corners = (0..5_000).map(|_| Point2::new(next(), next()));
        Polyline::new(corners.collect(), true)
    }

    /// 計算できない塗りがあれば、残りだけの合計を出さずに、そう言う。
    #[test]
    fn a_shape_too_complex_to_measure_is_told() {
        let tangled = Geometry::Hatch(Hatch {
            loops: vec![tangle()],
            fill: HatchFill::Solid,
        });
        let room = Polyline::rectangle(Point2::ORIGIN, Point2::new(20.0, 10.0));
        let mut totals = Totals::default();
        totals.add(&Geometry::Polyline(room));
        assert_eq!(totals.area(), Some(Ok(200.0)));
        totals.add(&tangled);
        assert_eq!(totals.area(), Some(Err(TooComplex)));
        let (text, what) = totals.area_status().expect("消さない");
        assert_eq!(text, "面積 計算できない図形あり");
        assert!(
            what.contains("1 個あります\nほかの 1 個の面積: 200"),
            "{what}"
        );
    }

    /// 塗りでなく、閉じたポリラインでも同じ。プロパティにも理由が出る。
    #[test]
    fn a_tangled_polyline_says_why_it_has_no_area() {
        let items = properties::items(&Geometry::Polyline(tangle()), &DefinitionTable::new());
        let area = items.iter().find(|i| i.label == "面積").expect("消さない");
        assert_eq!(area.value, properties::TOO_COMPLEX);
    }
}
