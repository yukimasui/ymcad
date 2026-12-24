//! 元のファイルを上書きしてよいか決めるための、開いた・保存したときの控え（ADR-0075）。
//!
//! 図面の中身ではなく、図面と保存先の関係なので `Document` には入れない。いまの図面のものを持つのは
//! [`FileOps`](crate::file_ops::FileOps) だけ。自動保存は、急に終わった後も同じように聞けるように、
//! 図面と一緒に書いて引き継ぐ。

use std::fmt;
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

/// 元のファイルにあって、図面に読み込まなかったもの。上書きすると、どこにも残らない。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Missing {
    /// 無い。または、消えてよいと利用者が決めた。
    #[default]
    Nothing,
    /// 人に見せる並び（`文字 5・寸法 3`）。
    Listed(String),
    /// 分からない（この控えを書かない版の自動保存から開いた）。
    Unknown,
}

impl Missing {
    /// DXF から読み込まなかったもの。
    #[must_use]
    pub fn of(lost: &[Lost]) -> Self {
        if lost.is_empty() {
            return Self::Nothing;
        }
        let shown = lost.iter().take(MAX_LISTED);
        let mut list: Vec<String> = shown.map(|l| format!("{} {}", l.name, l.count)).collect();
        if let Some(rest @ 1..) = lost.len().checked_sub(MAX_LISTED) {
            list.push(format!("ほか {rest} 種類"));
        }
        Self::Listed(list.join("・"))
    }
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("読み込まなかったものはありません"),
            Self::Listed(list) => write!(f, "読み込まなかったもの: {list}"),
            Self::Unknown => f.write_str("この DXF には、読めなかったものがあったかもしれません"),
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

    fn listed(kinds: usize) -> Missing {
        let lost: Vec<Lost> = (0..kinds)
            .map(|n| Lost {
                name: format!("種類{n}"),
                count: 10 - n,
            })
            .collect();
        Missing::of(&lost)
    }

    #[test]
    fn long_lists_are_cut_with_the_number_of_the_rest() {
        assert_eq!(listed(0), Missing::Nothing);
        assert_eq!(listed(2), Missing::Listed("種類0 10・種類1 9".to_owned()));
        let five = "種類0 10・種類1 9・種類2 8・種類3 7・種類4 6";
        assert_eq!(listed(5), Missing::Listed(five.to_owned()));
        let eight = format!("{five}・ほか 3 種類");
        assert_eq!(listed(8), Missing::Listed(eight));
    }

    #[test]
    fn the_time_can_be_shown() {
        assert_eq!(seconds("1798090320.000000012"), 1_798_090_320);
        assert_eq!(seconds("-1.500000000"), 0);
        assert_eq!(seconds(""), 0);
    }
}
