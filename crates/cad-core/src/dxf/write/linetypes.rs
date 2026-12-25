//! 線種の定義（`LTYPE` の表）と、刻みの倍率（`$LTSCALE`）。

use super::Writer;
use crate::document::Document;
use crate::geom::tolerance::is_zero_len;
use crate::layer::LineType;

/// 線種の説明と刻み（正は描く長さ、負は空ける長さ）。
///
/// AutoCAD のミリ用の標準（`acadiso.lin`）と同じ。同じ名前の線種がもう入っている図面へ貼り付けても、
/// 刻みが変わらない。
fn definition(linetype: LineType) -> (&'static str, &'static [f64]) {
    match linetype {
        LineType::Continuous => ("Solid line", &[]),
        LineType::Dashed => ("Dashed __ __ __ __ __ __", &[12.7, -6.35]),
        LineType::Center => ("Center ____ _ ____ _ ____ _", &[31.75, -6.35, 6.35, -6.35]),
        LineType::Hidden => ("Hidden _ _ _ _ _ _ _ _ _", &[6.35, -3.175]),
    }
}

/// 定義を書く線種。レイヤがどれも実線なら空。
pub(super) fn to_define(doc: &Document) -> Vec<LineType> {
    let used: Vec<LineType> = doc.layers().iter().map(|(_, l)| l.linetype).collect();
    if used.iter().all(|t| *t == LineType::Continuous) {
        return Vec::new();
    }
    let mut out = LineType::all().to_vec();
    out.retain(|t| *t == LineType::Continuous || used.contains(t));
    out
}

/// `LTYPE` の表。レイヤが名前で引くので、`LAYER` の表より**前**に置く。
pub(super) fn write_table(w: &mut Writer, linetypes: &[LineType]) {
    let count = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    w.pair(0, "TABLE");
    w.pair(2, "LTYPE");
    w.pair_i32(70, count(linetypes.len()));
    for linetype in linetypes {
        let (description, dashes) = definition(*linetype);
        w.pair(0, "LTYPE");
        w.pair(2, linetype.dxf_name());
        w.pair_i32(70, 0);
        w.pair(3, description);
        // 65 は文字 `A`。線の両端が、必ず「描く」で終わるように刻みを合わせる（R12 ではこれだけ）。
        w.pair_i32(72, 65);
        w.pair_i32(73, count(dashes.len()));
        // `sum` だと、刻みの無い実線が `-0.000000000000` になる。
        w.pair_f64(40, dashes.iter().fold(0.0, |sum, dash| sum + dash.abs()));
        for dash in dashes {
            w.pair_f64(49, *dash);
        }
    }
    w.pair(0, "ENDTAB");
}

/// 刻みの倍率（`$LTSCALE`）。
///
/// 刻みは図面の単位の長さなので、図面の大きさに合わせないと、つぶれて実線に見えるか、1 つの刻みが
/// 線より長くなる。図面の対角線に 3000 目盛りが入るようにすると、全体を表示したときに一点鎖線が
/// 60 回ほど繰り返す。A3 の原寸で 0.2、A3 に 1/100 で入る図面で 20 になる。
pub(super) fn scale(doc: &Document) -> f64 {
    let bbox = doc.bbox();
    if bbox.is_empty() {
        return 1.0;
    }
    let scale = bbox.size().len() / 3000.0;
    if !scale.is_finite() || is_zero_len(scale) {
        return 1.0;
    }
    round_to_1_2_5(scale)
}

/// 1・2・5 に 10 の累乗を掛けた数のうち、比で見て `v`（正の数）にいちばん近いもの。
fn round_to_1_2_5(v: f64) -> f64 {
    let power = 10_f64.powf(v.log10().floor());
    // 隣どうしの境目は √(1・2)、√(2・5)、√(5・10)。
    let step = match (v / power).powi(2) {
        square if square < 2.0 => 1.0,
        square if square < 10.0 => 2.0,
        square if square < 50.0 => 5.0,
        _ => 10.0,
    };
    step * power
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::AddEntities;
    use crate::entity::{Entity, Geometry};
    use crate::geom::tolerance::eq_len;
    use crate::geom::{Line, Point2};
    use crate::layer::LayerId;

    /// `width` × `height` の対角線を 1 本引いた図面の倍率。
    fn scale_of(width: f64, height: f64) -> f64 {
        let mut doc = Document::new();
        let diagonal = Line::new(Point2::ORIGIN, Point2::new(width, height));
        let entity = Entity::new(Geometry::Line(diagonal), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("LINE", entity)))
            .unwrap();
        scale(&doc)
    }

    #[test]
    fn the_scale_follows_the_size_of_the_drawing() {
        for (width, height, want) in [
            (420.0, 297.0, 0.2),        // A3 の原寸
            (42_000.0, 29_700.0, 20.0), // A3 に 1/100
            (20_000.0, 15_000.0, 10.0), // 20m × 15m の住宅
            (3000.0, 0.0, 1.0),
            (0.03, 0.0, 0.000_01),
            (3e12, 4e12, 2e9),
        ] {
            let got = scale_of(width, height);
            assert!(eq_len(got, want), "{width} × {height}: {got}");
        }
        assert_eq!(scale(&Document::new()), 1.0, "空の図面");
        for (width, height) in [(0.0, 0.0), (0.000_001, 0.0), (f64::MAX, f64::MAX)] {
            assert_eq!(scale_of(width, height), 1.0, "{width} × {height}");
        }
    }

    #[test]
    fn scales_are_rounded_to_the_nearest_ratio() {
        for (v, want) in [
            (1.0, 1.0),
            (1.41, 1.0),
            (1.42, 2.0),
            (3.16, 2.0),
            (3.17, 5.0),
            (7.07, 5.0),
            (7.08, 10.0),
            (9.99, 10.0),
            (0.0141, 0.01),
            (0.0142, 0.02),
            (708.0, 1000.0),
        ] {
            let got = round_to_1_2_5(v);
            assert!(eq_len(got, want), "{v}: {got}");
        }
    }
}
