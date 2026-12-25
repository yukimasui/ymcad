//! 元のファイルを上書きしてよいか決めるための、開いた・保存したときの控え（ADR-0075）。
//!
//! 図面の中身ではなく、図面と保存先の関係なので `Document` には入れない。いまの図面のものを持つのは
//! [`FileOps`](crate::file_ops::FileOps) だけ。自動保存は、急に終わった後も同じように聞けるように、
//! 図面と一緒に書いて引き継ぐ。

use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use cad_core::dxf::read::Lost;

/// 並べる種類の数の上限。残りは「ほか N 種類」にする。
const MAX_LISTED: usize = 5;

/// 図面と元のファイルの中身が同じだったとき（開いた・保存したとき）に分かっていたこと。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Baseline {
    /// 元のファイルの更新時刻（[`modified`]）。
    pub modified: Option<String>,
    /// 元のファイルにだけあるもの。
    pub missing: Missing,
}

/// 元のファイルにあって、図面に無いもの。上書きすると、どこにも残らない。
///
/// 文字列は、人に見せる並び（`文字 5・寸法 3`）。線にして読んだものは、線が残ることも添える。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Missing {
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

impl Missing {
    /// DXF を読んで、図面に無いもの。
    #[must_use]
    pub fn of(lost: &[Lost]) -> Self {
        let shown = lost.iter().take(MAX_LISTED);
        let mut list: Vec<String> = shown.map(|l| format!("{} {}", l.name, l.count)).collect();
        if let Some(rest @ 1..) = lost.len().checked_sub(MAX_LISTED) {
            list.push(format!("ほか {rest} 種類"));
        }
        let mut list = list.join("・");
        // 名前と数だけだと、画面に見えている線まで消えるように読める。
        if lost.iter().any(|l| l.is_drawn) {
            list += "（画面に出ている線は残ります）";
        }
        let has = |is_look| lost.iter().any(|l| l.is_look == is_look);
        match (has(false), has(true)) {
            (false, false) => Self::Nothing,
            (true, false) => Self::Unread(list),
            (false, true) => Self::Looks(list),
            (true, true) => Self::Both(list),
        }
    }

    /// 何がいくつ無いかの 1 行。`heading` は、並びの前に置く見出し。無いものが無ければ `None`。
    #[must_use]
    pub fn describe(&self, heading: &str) -> Option<String> {
        match self {
            Self::Nothing => None,
            Self::Unread(list) | Self::Looks(list) | Self::Both(list) => {
                Some(format!("{heading}: {list}"))
            }
            Self::Unknown => {
                Some("この DXF には、読めなかったものがあったかもしれません".to_owned())
            }
        }
    }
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
        assert_eq!(missing(0, 0), Missing::Nothing);
        assert_eq!(
            missing(2, 0),
            Missing::Unread("種類0 10・種類1 9".to_owned())
        );
        let five = "種類0 10・種類1 9・種類2 8・種類3 7・種類4 6";
        assert_eq!(missing(5, 0), Missing::Unread(five.to_owned()));
        let eight = format!("{five}・ほか 3 種類");
        assert_eq!(missing(8, 0), Missing::Unread(eight.clone()));
        // 並べきれないものも、読み込まなかったものか、見た目だけかは見分ける。
        assert_eq!(missing(6, 2), Missing::Both(eight));
        assert_eq!(missing(0, 1), Missing::Looks("種類0 10".to_owned()));
    }

    /// 線にして読んだものがあれば、見えている線まで消えるようには読ませない。
    #[test]
    fn the_list_says_that_the_lines_on_screen_stay() {
        let list = |is_drawn| {
            let kinds = [("文字", false), ("寸法", is_drawn)];
            let kinds = kinds.map(|(name, is_drawn)| Lost {
                name: name.to_owned(),
                count: 2,
                is_look: false,
                is_drawn,
            });
            Missing::of(&kinds)
        };
        let unread = |list: &str| Missing::Unread(list.to_owned());
        assert_eq!(list(false), unread("文字 2・寸法 2"));
        let said = "文字 2・寸法 2（画面に出ている線は残ります）";
        assert_eq!(list(true), unread(said));
    }

    #[test]
    fn the_time_can_be_shown() {
        assert_eq!(seconds("1798090320.000000012"), 1_798_090_320);
        assert_eq!(seconds("-1.500000000"), 0);
        assert_eq!(seconds(""), 0);
    }
}
