//! 読み込まなかったものと、表せない見た目。
//!
//! ymcad で開いた `.dxf` へ上書き保存すると、元のファイルから消える。上書きする前に確かめられるように
//! （ADR-0075）、警告の文とは別に、何がいくつ無いかを型で渡す。

use std::collections::BTreeMap;

/// 元のファイルにあって、読み込んだ図面に無いもの 1 種類。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    /// 人に見せる名前（`文字`・`寸法`）。名前の表に無い種類は、DXF の種類名のまま。
    pub name: String,
    /// 数。
    pub count: usize,
    /// 見た目だけのもの（線種・線の太さ）。図形そのものは、図面にある。
    pub is_look: bool,
    /// 線は図面にあるが、上書きするとただの線や文字になるもの。今ある図形にして読んだもの（線と文字に分けた
    /// 寸法・文字にした属性・近似した曲線）と、作図線。
    pub is_drawn: bool,
}

impl Lost {
    pub(super) fn new(name: impl Into<String>, count: usize) -> Self {
        Self {
            name: name.into(),
            count,
            is_look: false,
            is_drawn: false,
        }
    }

    /// 線は図面にあるが、上書きするとただの線や文字になるもの。
    pub(super) fn drawn(name: impl Into<String>, count: usize) -> Self {
        Self {
            is_drawn: true,
            ..Self::new(name, count)
        }
    }

    /// 見た目だけのもの。
    pub(super) fn look(name: impl Into<String>, count: usize) -> Self {
        Self {
            is_look: true,
            ..Self::new(name, count)
        }
    }
}

/// DXF の図形の種類の、人に見せる名前。**種類の名前を画面に出すときは、ここだけを見る。**
const NAMES: [(&str, &[&str]); 19] = [
    ("文字", &["TEXT", "MTEXT", "ARCALIGNEDTEXT", "RTEXT"]),
    (
        DIMENSION,
        &["DIMENSION", "ARC_DIMENSION", "LARGE_RADIAL_DIMENSION"],
    ),
    ("引き出し線", &["LEADER", "MULTILEADER", "MLEADER"]),
    ("ハッチング", &["HATCH", "MPOLYGON"]),
    ("塗りつぶし", &["SOLID", "TRACE"]),
    ("属性", &["ATTRIB", "ATTDEF"]),
    ("表", &["ACAD_TABLE"]),
    ("幾何公差", &["TOLERANCE"]),
    ("点", &["POINT"]),
    ("楕円", &["ELLIPSE"]),
    ("自由曲線", &["SPLINE", "HELIX"]),
    ("作図線", &["XLINE"]),
    ("片側だけの作図線", &["RAY"]),
    ("マルチライン", &["MLINE"]),
    ("画像", &["IMAGE"]),
    (
        "下敷きの図面",
        &["PDFUNDERLAY", "DWFUNDERLAY", "DGNUNDERLAY"],
    ),
    ("ワイプアウト", &["WIPEOUT"]),
    ("ビューポート", &["VIEWPORT"]),
    (
        "立体や面",
        &[
            "3DFACE",
            "3DSOLID",
            "BODY",
            "EXTRUDEDSURFACE",
            "LOFTEDSURFACE",
            "MESH",
            "PLANESURFACE",
            "REGION",
            "REVOLVEDSURFACE",
            "SURFACE",
            "SWEPTSURFACE",
        ],
    ),
];

/// 今ある図形にした種類の名前と、何をしたか。`NAMES` の名前で書く。作図線は、そのまま読めている
/// （変わるのは上書きするとき）ので、載せない。
const SIMPLIFIED: [(&[&str], &str); 5] = [
    (
        &["楕円", "自由曲線"],
        "円弧をつないだポリラインで近似しました",
    ),
    (
        &[DIMENSION, "表", "引き出し線"],
        "線と文字のまとまりにしました",
    ),
    (&["属性"], "文字として読み込みました"),
    (&["塗りつぶし"], "輪郭だけを読み込みました"),
    (&["立体や面"], "上から見た辺の線にしました"),
];

/// 寸法の、人に見せる名前。
const DIMENSION: &str = "寸法";

/// 名前の表に無い種類（線や円）を、まとめて呼ぶ名前。
pub(super) const SHAPE: &str = "図形";

fn name_of(kind: &str) -> &str {
    NAMES
        .iter()
        .find(|(_, kinds)| kinds.contains(&kind))
        .map_or(kind, |(name, _)| name)
}

pub(super) fn listed(lost: &[Lost]) -> String {
    let each = lost.iter().map(|l| format!("{} {} 件", l.name, l.count));
    each.collect::<Vec<_>>().join("、")
}

/// DXF の種類名（`MTEXT`）ごとの、図形の数。
#[derive(Default)]
pub(super) struct Kinds(BTreeMap<String, usize>);

impl Kinds {
    pub(super) fn add(&mut self, kind: &str) {
        *self.0.entry(kind.to_owned()).or_default() += 1;
    }

    pub(super) fn absorb(&mut self, other: &Self) {
        for (kind, n) in &other.0 {
            *self.0.entry(kind.clone()).or_default() += n;
        }
    }

    /// 全部の種類を合わせた数。
    pub(super) fn count(&self) -> usize {
        self.0.values().sum()
    }

    /// 人に見せる名前で数え直す。多い順、同数なら名前順。
    pub(super) fn by_name(&self) -> Vec<Lost> {
        self.counted(name_of)
    }

    /// [`by_name`](Self::by_name) と同じ。ただし、名前の表に無い種類は「図形」にまとめる。
    pub(super) fn by_common_name(&self) -> Vec<Lost> {
        self.counted(|kind| Some(name_of(kind)).filter(|n| *n != kind).unwrap_or(SHAPE))
    }

    fn counted<'a>(&'a self, name_of: impl Fn(&'a str) -> &'a str) -> Vec<Lost> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for (kind, n) in &self.0 {
            *counts.entry(name_of(kind)).or_default() += n;
        }
        let mut lost: Vec<Lost> = counts
            .into_iter()
            .map(|(name, count)| Lost::new(name, count))
            .collect();
        lost.sort_by_key(|l| std::cmp::Reverse(l.count));
        lost
    }

    /// 人に見せる名前と数を並べた文（`文字 7 件、寸法 3 件`）。
    pub(super) fn list(&self) -> String {
        listed(&self.by_name())
    }

    /// 今ある図形にした図形の知らせ。扱いが同じものを 1 行にまとめる。
    ///
    /// `dimensions` は、寸法として読めた数。線と文字になった寸法があるときだけ、合わせて知らせる。
    pub(super) fn simplified(&self, dimensions: usize) -> Vec<String> {
        let all = self.by_name();
        let line = |(names, how): (&[&str], &str)| {
            let some = all.iter().filter(|l| names.contains(&&*l.name));
            let some: Vec<Lost> = some.cloned().collect();
            let is_dimension = |l: &Lost| l.name == DIMENSION;
            let rest = if dimensions > 0 && some.iter().any(is_dimension) {
                format!("（ほかの寸法 {dimensions} 件は、寸法として読み込みました）")
            } else {
                String::new()
            };
            (!some.is_empty()).then(|| format!("{}は、{how}{rest}", listed(&some)))
        };
        SIMPLIFIED.into_iter().filter_map(line).collect()
    }

    pub(super) fn into_map(self) -> BTreeMap<String, usize> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同じ名前になる種類は合わせて数え、表に無い種類は DXF の種類名のまま残す。
    #[test]
    fn kinds_are_counted_by_the_name_people_see() {
        let unread = [
            ("DIMENSION", 3),
            ("MTEXT", 2),
            ("OLE2FRAME", 1),
            ("TEXT", 5),
        ];
        let unread = Kinds(unread.map(|(kind, n)| (kind.to_owned(), n)).into());
        let expected = [("文字", 7), ("寸法", 3), ("OLE2FRAME", 1)];
        assert_eq!(unread.by_name(), expected.map(|(n, c)| Lost::new(n, c)));
    }

    /// 1 つの種類が 2 つの名前を持たない。読み込める種類は載せない。
    #[test]
    fn every_kind_has_one_name() {
        let kinds: Vec<&str> = NAMES
            .iter()
            .flat_map(|(_, kinds)| *kinds)
            .copied()
            .collect();
        for (i, kind) in kinds.iter().enumerate() {
            assert!(!kinds[..i].contains(kind), "{kind} が 2 回ある");
        }
        for read in super::super::READABLE {
            assert!(!kinds.contains(&read), "{read} は読み込める");
        }
    }
}
