//! 線種の名前から、いちばん近い ymcad の線種を選ぶ（ADR-0070 の決定 9）。
//!
//! ymcad の線種は 4 つだけなので、ほかの名前は `LTYPE` の表にある刻み（線と隙間の長さ）を見て決める。
//! 名前だけで決めると、`ACAD_ISO02W100`（破線）や、よその言葉の名前が実線になる。

use std::collections::HashMap;

use super::{parse_f64_pair, Pair};
use crate::dxf::encoding;
use crate::layer::LineType;

/// 刻みの 1 回ぶんの長さに対して、これより短い線は点とみなす。
///
/// 点を 0 でなく、ごく短い線（12.0・-5.95・0.1・-5.95 の 0.1）で書くファイルが多い。`CENTER` の短い線は
/// 1 回ぶんの 1/8 なので、点とは区別できる。
const DOT_RATIO: f64 = 1.0 / 20.0;

/// 長いほうの線が短いほうのこの倍を超えていれば、長短の混ざった線とみなす。
const LONG_AND_SHORT: f64 = 2.0;

/// `LTYPE` の表。
#[derive(Default)]
pub(super) struct Linetypes {
    /// 大文字にそろえた名前 → 刻み（49）。正は線、負は隙間、0 は点。
    patterns: HashMap<String, Vec<f64>>,
}

impl Linetypes {
    /// `LTYPE` の 1 レコードを足す。
    pub(super) fn add(&mut self, attrs: &[Pair<'_>]) {
        let Some(name) = attrs.iter().find(|p| p.code == 2) else {
            return;
        };
        let pattern = attrs
            .iter()
            .filter(|p| p.code == 49)
            .filter_map(|&p| parse_f64_pair(p).ok())
            .filter(|v| v.is_finite());
        self.patterns.insert(key(name.value), pattern.collect());
    }

    /// `name` にいちばん近い線種と、別の見た目に置き換えたか。
    ///
    /// 切れ目の無い線を、ほかの名前（`Durchgehend` など）で書いただけのものは、置き換えたとは言わない。
    pub(super) fn nearest(&self, name: &str) -> (LineType, bool) {
        let key = key(name);
        // 外部参照を取り込んだ名前（`図面$0$DASHED`・`図面|DASHED`）は、後ろだけを見る。
        let own = key.rsplit(['$', '|']).next().unwrap_or_default();
        match own {
            "" | "CONTINUOUS" | "BYLAYER" | "BYBLOCK" => (LineType::Continuous, false),
            "DASHED" => (LineType::Dashed, false),
            "CENTER" => (LineType::Center, false),
            "HIDDEN" => (LineType::Hidden, false),
            _ => match self.patterns.get(&key) {
                Some(pattern) => (by_pattern(own, pattern), !pattern.is_empty()),
                None => (by_name(own), true),
            },
        }
    }
}

/// 線種の名前は大文字・小文字を区別しない。
fn key(name: &str) -> String {
    encoding::unescape(name).trim().to_uppercase()
}

/// 刻みから決める。
fn by_pattern(name: &str, pattern: &[f64]) -> LineType {
    let gaps = pattern.iter().filter(|v| **v < 0.0).count();
    if gaps == 0 {
        return LineType::Continuous;
    }
    let whole: f64 = pattern.iter().map(|v| v.abs()).sum();
    let (dots, lines): (Vec<f64>, Vec<f64>) = pattern
        .iter()
        .filter(|v| **v >= 0.0)
        .partition(|v| **v <= whole * DOT_RATIO);
    let longest = lines.iter().copied().fold(0.0, f64::max);
    let is_mixed = lines.iter().any(|v| v * LONG_AND_SHORT < longest);
    if lines.is_empty() {
        // 点だけ。ymcad でいちばん細かい刻みが隠線。
        LineType::Hidden
    } else if is_mixed || !dots.is_empty() {
        LineType::Center
    } else if name.contains("HIDDEN") {
        LineType::Hidden
    } else {
        LineType::Dashed
    }
}

/// `LTYPE` の表に無い名前を、よく使われる名前の一部から決める。
fn by_name(name: &str) -> LineType {
    let has = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    if has(&["CENTER", "DASHDOT", "PHANTOM", "DIVIDE"]) {
        LineType::Center
    } else if has(&["HIDDEN"]) {
        LineType::Hidden
    } else if has(&["DASH"]) {
        LineType::Dashed
    } else if has(&["DOT"]) {
        LineType::Hidden
    } else {
        LineType::Continuous
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(&str, &[f64])]) -> Linetypes {
        let rows = rows.iter().map(|(name, p)| (key(name), p.to_vec()));
        Linetypes {
            patterns: rows.collect(),
        }
    }

    /// 刻みから選ぶ。値は、集めた図面に実際にあったもの。
    #[test]
    fn unknown_names_follow_the_dashes_in_the_table() {
        use LineType::{Center, Continuous, Dashed, Hidden};
        let cases: [(&str, &[f64], LineType); 14] = [
            ("DASHDOT", &[12.0, -5.95, 0.1, -5.95], Center),
            ("Dash dot", &[0.5, -0.25, 0.0, -0.25], Center),
            ("CENTER2", &[19.05, -3.175, 3.175, -3.175], Center),
            ("ACAD_ISO08W100", &[24.0, -3.0, 6.0, -3.0], Center),
            ("DIVIDE", &[30.0, -9.0, 2.5, -5.0, 2.5, -9.0], Center),
            ("ACAD_ISO02W100", &[12.0, -3.0], Dashed),
            ("1mm Dash", &[1.0, -1.0, 1.0, -1.0], Dashed),
            // 名前は点線でも、書いてある刻みは破線。
            ("DOT", &[6.0, -2.0], Dashed),
            ("Hidden2", &[0.125, -0.0625], Hidden),
            ("DOT2", &[0.0, -6.35], Hidden),
            ("DOTX2", &[0.1, -12.4], Hidden),
            // 隙間が無ければ切れ目は出ない（線の上に絵を並べる線種）。
            ("TRACKS", &[0.15, 0.15], Continuous),
            ("Durchgehend", &[], Continuous),
            ("K5LT_THIN", &[], Continuous),
        ];
        let table = table(&cases.map(|(name, pattern, _)| (name, pattern)));
        for (name, pattern, expected) in cases {
            let (found, replaced) = table.nearest(name);
            assert_eq!(found, expected, "{name}");
            assert_eq!(replaced, !pattern.is_empty(), "{name}");
        }
    }

    /// 表に無い名前は、名前の一部で決める。外部参照の名残は、後ろの名前だけを見る。
    #[test]
    fn names_missing_from_the_table_are_read_by_their_words() {
        use LineType::{Center, Continuous, Dashed, Hidden};
        let table = table(&[("PLAN$0$GRID", &[9.0, -1.0, 0.0, -1.0])]);
        for (name, expected, replaced) in [
            ("continuous", Continuous, false),
            ("ByLayer", Continuous, false),
            ("", Continuous, false),
            ("Dashed", Dashed, false),
            ("HIDDEN", Hidden, false),
            ("PLAN$0$DASHED", Dashed, false),
            ("CENTER-PLAN$0$CONTINUOUS", Continuous, false),
            ("PLAN|CENTER", Center, false),
            ("PLAN$0$GRID", Center, true),
            ("PLAN$0$DASHED2", Dashed, true),
            ("CENTERX2", Center, true),
            ("DASHDOTX2", Center, true),
            ("PHANTOM2", Center, true),
            ("DIVIDE2", Center, true),
            ("HIDDEN2", Hidden, true),
            ("DOTX2", Hidden, true),
            ("GRID", Continuous, true),
        ] {
            assert_eq!(table.nearest(name), (expected, replaced), "{name}");
        }
    }
}
