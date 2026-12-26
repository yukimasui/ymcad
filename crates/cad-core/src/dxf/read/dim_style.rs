//! 寸法スタイル（`DIMSTYLE`）と、図形ごとの上書き。
//!
//! 引き出し線（[`super::leader`]）と寸法（[`super::dimension`]）が使う。値は、寸法スタイルの表のグループコードで引く。

use std::collections::HashMap;

use super::{curve, Pair, Record};

/// ヘッダの変数の名前と、寸法スタイルの表でのグループコード。
const HEADER: [(&str, i32); 32] = [
    ("$DIMPOST", 3),
    ("$DIMBLK", 5),
    ("$DIMBLK1", 6),
    ("$DIMSCALE", 40),
    ("$DIMASZ", 41),
    ("$DIMEXO", 42),
    ("$DIMEXE", 44),
    ("$DIMRND", 45),
    ("$DIMTOL", 71),
    ("$DIMLIM", 72),
    ("$DIMTIH", 73),
    ("$DIMTOH", 74),
    ("$DIMSE1", 75),
    ("$DIMSE2", 76),
    ("$DIMTAD", 77),
    ("$DIMZIN", 78),
    ("$DIMAZIN", 79),
    ("$DIMTXT", 140),
    ("$DIMTSZ", 142),
    ("$DIMLFAC", 144),
    ("$DIMGAP", 147),
    ("$DIMALT", 170),
    ("$DIMSAH", 173),
    ("$DIMCLRD", 176),
    ("$DIMADEC", 179),
    ("$DIMUNIT", 270),
    ("$DIMDEC", 271),
    ("$DIMAUNIT", 275),
    ("$DIMLUNIT", 277),
    ("$DIMDSEP", 278),
    ("$DIMSD1", 281),
    ("$DIMSD2", 282),
];

/// CAD の初期値。スタイルに書いていない値は、CAD ではこれになる（ADR-0085）。
///
/// CAD は、これと違う値だけを書く。メートルの図面でも、インチの図面の値（文字の高さ 0.18、小数 4 桁）を使う。
/// 載せていない番号は、0 か空。
const INITIAL: [(i32, &str); 12] = [
    (40, "1"),
    (41, "0.18"),
    (42, "0.0625"),
    (44, "0.18"),
    (73, "1"),
    (74, "1"),
    (140, "0.18"),
    (144, "1"),
    (147, "0.09"),
    (271, "4"),
    (277, "2"),
    (278, "46"),
];

/// グループコード → 値。
type Values = HashMap<i32, String>;

/// 図面の寸法スタイル。
#[derive(Default)]
pub(super) struct DimStyles {
    /// ヘッダに書いてある、今の設定。
    header: Values,
    /// 名前（大文字にそろえたもの）→ スタイル。
    by_name: HashMap<String, Values>,
    /// ブロックのハンドル → 名前。矢印の形を、名前でなくハンドルで指す版がある。
    blocks: HashMap<String, String>,
}

/// 図形 1 つの寸法スタイル。
#[derive(Clone, Copy)]
pub(super) struct DimLook<'a> {
    styles: &'a DimStyles,
    style: Option<&'a Values>,
    /// 図形に付けた上書き（拡張データの `DSTYLE`）。
    own: &'a [Pair<'a>],
}

impl DimStyles {
    /// `DIMSTYLE` テーブルの 1 レコード。
    pub(super) fn add(&mut self, record: &Record<'_>) {
        if let Some(name) = record.find(2) {
            let values = record.attrs.iter().map(|p| (p.code, p.value.to_owned()));
            self.by_name
                .insert(name.value.to_uppercase(), values.collect());
        }
    }

    /// `BLOCK_RECORD` テーブルの 1 レコード。
    pub(super) fn add_block(&mut self, record: &Record<'_>) {
        if let (Some(handle), Some(name)) = (record.find(5), record.find(2)) {
            self.blocks
                .insert(handle.value.to_uppercase(), name.value.to_owned());
        }
    }

    /// ヘッダの変数 1 つ。
    pub(super) fn take_header(&mut self, name: &str, value: Pair<'_>) {
        if let Some((_, code)) = HEADER.iter().find(|(known, _)| *known == name) {
            self.header.insert(*code, value.value.to_owned());
        }
    }

    /// 図形の見た目。スタイル（3）の値を、図形に付けた上書きで置き換える。
    pub(super) fn of<'a>(&'a self, record: &'a Record<'a>) -> DimLook<'a> {
        let name = record.find(3).map(|p| p.value.trim().to_uppercase());
        DimLook {
            styles: self,
            style: name.and_then(|name| self.by_name.get(&name)),
            own: overrides(&record.attrs),
        }
    }
}

/// 上書きの、番号（1070）と値が交互に並ぶ所。無ければ空。
fn overrides<'p, 'a>(attrs: &'p [Pair<'a>]) -> &'p [Pair<'a>] {
    let is_start = |p: &Pair<'_>| (p.code, p.value) == (1000, "DSTYLE");
    let Some(start) = attrs.iter().position(is_start) else {
        return &[];
    };
    let mut rest = &attrs[start + 1..];
    if let [Pair { code: 1002, .. }, others @ ..] = rest {
        rest = others;
    }
    let end = rest.iter().position(|p| matches!(p.code, 1001 | 1002));
    &rest[..end.unwrap_or(rest.len())]
}

impl<'a> DimLook<'a> {
    /// 名前で指したスタイルが、図面にあるか。
    pub(super) fn has_style(&self) -> bool {
        self.style.is_some()
    }

    /// 図形の上書きと、スタイルに書いてある値。
    pub(super) fn own_or_style(&self, code: i32) -> Option<&'a str> {
        let (pairs, _) = self.own.as_chunks::<2>();
        let is_wanted = |number: &Pair<'_>| number.code == 1070 && number.value.parse() == Ok(code);
        let own = pairs.iter().find(|[number, _]| is_wanted(number));
        let own = own.map(|[_, value]| value.value);
        own.or_else(|| Some(self.style?.get(&code)?.as_str()))
    }

    /// 引き出し線の値。上書き、スタイル、ヘッダ、CAD の初期値の順に探す。
    pub(super) fn find(&self, code: i32) -> Option<&'a str> {
        let written = self.own_or_style(code).or_else(|| self.header(code));
        written.or_else(|| initial(code))
    }

    /// 寸法の値のうち、ファイルに書いてあるもの。スタイルがあれば、ヘッダ（これから描く寸法のもの）は見ない。
    pub(super) fn written(&self, code: i32) -> Option<&'a str> {
        let header = || self.header(code).filter(|_| !self.has_style());
        self.own_or_style(code).or_else(header)
    }

    /// 寸法の値。書いていなければ、CAD の初期値。
    pub(super) fn text(&self, code: i32) -> Option<&'a str> {
        self.written(code).or_else(|| initial(code))
    }

    fn header(&self, code: i32) -> Option<&'a str> {
        Some(self.styles.header.get(&code)?.as_str())
    }

    /// 寸法の値のうち、数。読めない値は NaN。
    pub(super) fn number(&self, code: i32) -> f64 {
        self.text(code).map_or(0.0, number)
    }

    /// 寸法の値のうち、整数。読めなければ、書いていないのと同じ。
    pub(super) fn choice(&self, code: i32) -> i32 {
        let values = [self.written(code), initial(code)].into_iter().flatten();
        let mut values = values.filter_map(|value| value.trim().parse().ok());
        values.next().unwrap_or(0)
    }

    /// 寸法の値のうち、ハンドルで指したブロックの名前。
    pub(super) fn block(&self, code: i32) -> Option<&'a str> {
        let handle = self.text(code)?.to_uppercase();
        self.styles.blocks.get(&handle).map(String::as_str)
    }
}

fn initial(code: i32) -> Option<&'static str> {
    let value = INITIAL.iter().find(|(known, _)| *known == code);
    value.map(|(_, value)| *value)
}

/// 数。読めない値は NaN。
pub(super) fn number(value: &str) -> f64 {
    let (code, line) = (0, 0);
    curve::number(Pair { code, value, line })
}

/// 全体の倍率（`DIMSCALE`）。0 は「用紙に合わせる」の印で、倍率ではない。
pub(super) fn scale(value: Option<&str>) -> f64 {
    let scale = value.map(number).filter(|scale| *scale != 0.0);
    scale.unwrap_or(1.0)
}
