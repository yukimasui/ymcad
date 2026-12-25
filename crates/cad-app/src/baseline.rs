//! 元のファイルを上書きしてよいか決めるための、開いた・保存したときの控え（ADR-0075）。
//!
//! 図面の中身ではなく、図面と保存先の関係なので `Document` には入れない。いまの図面のものを持つのは
//! [`FileOps`](crate::file_ops::FileOps) だけ。自動保存は、急に終わった後も同じように聞けるように、
//! 図面と一緒に書いて引き継ぐ。

use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use cad_core::dxf::read::Lost;

/// 並べる種類の数の上限。残りは「ほか N 種類」にする（残りが 1 種類なら、それも並べる）。
const MAX_LISTED: usize = 5;

/// 上書きすると行ごとに分かれる文字の、`cad_core` が付ける名前。
const MULTILINE: &str = "何行もある文字";

/// 図面と元のファイルの中身が同じだったとき（開いた・保存したとき）に分かっていたこと。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Baseline {
    /// 元のファイルの更新時刻（[`modified`]）。
    pub modified: Option<String>,
    /// 元のファイルにだけあるもの。
    pub missing: Missing,
}

/// 元のファイルにあって、図面に無いもの。上書きすると、どこにも残らない。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    /// 図面に何も残っていないもの。
    pub gone: Gone,
    /// 形は図面にあるが、上書きするとただの線や文字になるもの（`寸法 25・楕円 1・作図線 3`）。
    pub drawn: Option<String>,
}

/// 図面に何も残っていないもの。文字列は、人に見せる並び（`文字 5・寸法 3`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Gone {
    /// 無い。または、消えてよいと利用者が決めた。
    #[default]
    Nothing,
    /// 読み込まなかったもの。
    Unread(String),
    /// 表せない見た目（線種・線の太さ）だけ。図形はすべて図面にある。
    Looks(String),
    /// 読み込まなかったものと、表せない見た目。
    Both(String),
    /// 分からない（この控えを書かない版の自動保存から開いた）。
    Unknown,
}

impl From<Gone> for Missing {
    fn from(gone: Gone) -> Self {
        Self { gone, drawn: None }
    }
}

impl Missing {
    /// DXF を読んで、図面に無いもの。
    #[must_use]
    pub fn of(lost: &[Lost]) -> Self {
        let (drawn, gone): (Vec<&Lost>, Vec<&Lost>) = lost.iter().partition(|l| l.is_drawn);
        let has = |is_look| gone.iter().any(|l| l.is_look == is_look);
        let list = listed(&gone);
        Self {
            gone: match (has(false), has(true)) {
                (false, false) => Gone::Nothing,
                (true, false) => Gone::Unread(list),
                (false, true) => Gone::Looks(list),
                (true, true) => Gone::Both(list),
            },
            drawn: (!drawn.is_empty()).then(|| listed(&drawn)),
        }
    }

    /// 無いものが 1 つも無いか。
    #[must_use]
    pub fn is_nothing(&self) -> bool {
        *self == Self::default()
    }

    /// 図面に何も残っていないものが、何がいくつあるかの 1 行。`heading` は、並びの前に置く見出し。
    /// 無ければ `None`。
    #[must_use]
    pub fn describe(&self, heading: &str) -> Option<String> {
        match &self.gone {
            Gone::Nothing => None,
            Gone::Unread(list) | Gone::Looks(list) | Gone::Both(list) => {
                Some(format!("{heading}: {list}"))
            }
            Gone::Unknown => {
                Some("この DXF には、読めなかったものがあったかもしれません".to_owned())
            }
        }
    }

    /// 上書きするとただの線や文字になるものを、多いほうから 2 種類まで（`寸法や曲線`）。
    #[must_use]
    pub fn drawn_kinds(&self) -> Option<String> {
        let mut kinds: Vec<&str> = Vec::new();
        for item in self.drawn.as_deref()?.split('・') {
            let kind = match item.split_once(' ').map_or(item, |(name, _)| name) {
                "楕円" | "自由曲線" => "曲線",
                kind => kind,
            };
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds.truncate(2);
        Some(kinds.join("や"))
    }

    /// [`drawn`](Self::drawn) のものが、何行もある文字だけか。
    #[must_use]
    pub fn is_only_split(&self) -> bool {
        self.drawn_kinds().as_deref() == Some(MULTILINE)
    }

    /// [`drawn`](Self::drawn) のものが、上書きすると何になるか。文字の入るものがあれば、文字も言う。
    #[must_use]
    pub fn drawn_as(&self) -> &'static str {
        const WITH_TEXT: [&str; 6] = ["寸法", "表", "引き出し線", "属性", MULTILINE, "ほか"];
        if self.is_only_split() {
            return "行ごとの文字";
        }
        let list = self.drawn.as_deref().unwrap_or_default();
        let has_text = list
            .split('・')
            .any(|item| WITH_TEXT.iter().any(|kind| item.starts_with(kind)));
        if has_text {
            "ただの線や文字"
        } else {
            "ただの線"
        }
    }
}

/// 名前と数の並び。多すぎる種類は「ほか N 種類」にする。
fn listed(lost: &[&Lost]) -> String {
    // 1 種類だけ伏せても、短くならない。
    let count = if lost.len() == MAX_LISTED + 1 {
        lost.len()
    } else {
        MAX_LISTED
    };
    let shown = lost.iter().take(count);
    let mut list: Vec<String> = shown.map(|l| format!("{} {}", l.name, l.count)).collect();
    if let Some(rest @ 1..) = lost.len().checked_sub(count) {
        list.push(format!("ほか {rest} 種類"));
    }
    list.join("・")
}

/// ファイルの更新時刻。同じかどうかだけを比べる。ファイルが無い・調べられないなら `None`。
///
/// ほかの時刻との前後では比べない。共有フォルダの時計はこのパソコンとずれていることがあり、
/// 古い版を時刻ごとコピーして戻すと、更新時刻は前へ戻る。
#[must_use]
pub fn modified(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    Some(format!("{}.{:09}", meta.mtime(), meta.mtime_nsec()))
}

/// 更新時刻（[`modified`]）の、UNIX 時刻の秒。人に見せるときに使う。
#[must_use]
pub fn seconds(modified: &str) -> u64 {
    let seconds = modified.split('.').next().and_then(|s| s.parse().ok());
    seconds.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読み込まなかったもの `unread` 種類と、表せない見た目 `looks` 種類。
    fn missing(unread: usize, looks: usize) -> Missing {
        let kinds = (0..unread + looks).map(|n| Lost {
            name: format!("種類{n}"),
            count: 10 - n,
            is_look: n >= unread,
            is_drawn: false,
        });
        Missing::of(&kinds.collect::<Vec<_>>())
    }

    #[test]
    fn long_lists_are_cut_with_the_number_of_the_rest() {
        assert!(missing(0, 0).is_nothing());
        assert_eq!(
            missing(2, 0),
            Gone::Unread("種類0 10・種類1 9".to_owned()).into()
        );
        let five = "種類0 10・種類1 9・種類2 8・種類3 7・種類4 6";
        assert_eq!(missing(5, 0), Gone::Unread(five.to_owned()).into());
        let six = format!("{five}・種類5 5");
        assert_eq!(missing(6, 0), Gone::Unread(six).into());
        let eight = format!("{five}・ほか 3 種類");
        assert_eq!(missing(8, 0), Gone::Unread(eight.clone()).into());
        // 並べきれないものも、読み込まなかったものか、見た目だけかは見分ける。
        assert_eq!(missing(6, 2), Gone::Both(eight).into());
        assert_eq!(missing(0, 1), Gone::Looks("種類0 10".to_owned()).into());
    }

    /// 線にして読んだものは、消えるものとは分ける。見えている線まで消えるように読めるため。
    #[test]
    fn what_is_drawn_as_lines_is_listed_apart() {
        let list = |kinds: &[(&str, bool)]| {
            let kinds = kinds.iter().map(|(name, is_drawn)| Lost {
                name: (*name).to_owned(),
                count: 2,
                is_look: false,
                is_drawn: *is_drawn,
            });
            Missing::of(&kinds.collect::<Vec<_>>())
        };
        let both = list(&[("文字", false), ("寸法", true), ("寸法", false)]);
        assert_eq!(both.gone, Gone::Unread("文字 2・寸法 2".to_owned()));
        assert_eq!(both.drawn.as_deref(), Some("寸法 2"));

        let only = list(&[("楕円", true)]);
        assert_eq!(only.gone, Gone::Nothing);
        assert!(!only.is_nothing());
        for (kinds, said) in [
            (&["楕円"][..], "曲線"),
            (&["寸法", "楕円", "自由曲線"], "寸法や曲線"),
            (&["作図線", "寸法"], "作図線や寸法"),
            (
                &["自由曲線", "楕円", "塗りつぶし", "表"],
                "曲線や塗りつぶし",
            ),
        ] {
            let kinds: Vec<_> = kinds.iter().map(|k| (*k, true)).collect();
            assert_eq!(list(&kinds).drawn_kinds().as_deref(), Some(said));
            let has_text = kinds.iter().any(|(k, _)| ["寸法", "表"].contains(k));
            let becomes = ["ただの線", "ただの線や文字"][usize::from(has_text)];
            assert_eq!(list(&kinds).drawn_as(), becomes);
        }
        assert_eq!(list(&[("文字", false)]).drawn_kinds(), None);

        // 何行もある文字だけなら、線になるとは言わない。
        let split = list(&[(MULTILINE, true)]);
        assert_eq!(split.drawn_as(), "行ごとの文字");
        let mixed = list(&[(MULTILINE, true), ("楕円", true)]);
        assert_eq!(mixed.drawn_as(), "ただの線や文字");
    }

    #[test]
    fn the_time_can_be_shown() {
        assert_eq!(seconds("1798090320.000000012"), 1_798_090_320);
        assert_eq!(seconds("-1.500000000"), 0);
        assert_eq!(seconds(""), 0);
    }
}
