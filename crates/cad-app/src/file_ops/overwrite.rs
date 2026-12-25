//! 上書きする前に聞くこと（ADR-0075）。
//!
//! 聞くのは、上書きすると消えて、図面にも残らないものがあるときだけ。いつも聞くと、読まずに
//! 「上書きする」を押すようになる。

use std::path::{Path, PathBuf};

use super::{is_dxf, name_of, with_known_extension, NATIVE_EXTENSION};
use crate::baseline::{modified, seconds, Baseline, Gone, Missing};
use crate::clock;
use crate::confirm::Confirm;
use crate::probe;

/// 上書きすると消えるもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overwrite {
    /// 図面の元のファイルにだけあるもの。
    Source {
        /// 元のファイルにあって、開いたときから図面に無いもの。
        missing: Missing,
        /// 開いた・保存した後に、別の所で変わっていれば、いまの更新時刻。
        changed: Option<String>,
    },
    /// 図面とは別のファイルの中身。いまの更新時刻。
    Other(String),
}

impl Overwrite {
    /// `path` へ保存すると消えるもの。無ければ `None`。
    ///
    /// `source` は図面の元のファイル、`baseline` はその控え。
    #[must_use]
    pub fn of(path: &Path, source: Option<&Path>, baseline: &Baseline) -> Option<Self> {
        // ファイルが無ければ、消えるものも無い。調べられない所には、たぶん書けもしない。
        let now = modified(path)?;
        if source != Some(path) {
            return Some(Self::Other(now));
        }
        let missing = if is_dxf(path) {
            baseline.missing.clone()
        } else {
            Missing::default()
        };
        let changed = (baseline.modified.as_ref() != Some(&now)).then_some(now);
        (!missing.is_nothing() || changed.is_some()).then_some(Self::Source { missing, changed })
    }

    /// 聞く窓。`path` は上書きするファイル。
    #[must_use]
    pub fn window(&self, path: &Path) -> Confirm {
        let time = |modified: &str| clock::since_now(seconds(modified));
        let mut window = Confirm {
            title: String::new(),
            lines: Vec::new(),
            warning: None,
            safe: "別の名前で保存",
            lossy: "上書きする",
        };
        match self {
            Self::Other(now) => {
                window.title = format!("「{}」は、もうあります", name_of(path));
                window.lines.push(format!(
                    "上書きすると、そのファイルの中身は消えます（最後の変更: {}）。",
                    time(now)
                ));
            }
            Self::Source { missing, changed } if missing.is_nothing() => {
                "このファイルは、別の所で変わっています".clone_into(&mut window.title);
                let changed = changed.as_deref().map(time);
                let changed = changed.map(|time| format!("変わった時刻: {time}"));
                window.lines.extend(changed);
                window.lines.extend([
                    "上書きすると、そちらの内容は消えます。".to_owned(),
                    "別の名前で保存すれば、どちらも残ります。".to_owned(),
                ]);
            }
            Self::Source { missing, changed } => {
                const LOSES: &str = "このまま DXF に上書きすると、消えるものがあります";
                let (title, line) = match (&missing.gone, changed) {
                    // 別の所で足された図形も消える。見た目だけとも、かもしれないとも言わない。
                    (_, Some(changed)) => (
                        LOSES,
                        Some(format!(
                            "別の所で変わった内容も消えます（変わった時刻: {}）。",
                            time(changed)
                        )),
                    ),
                    (Gone::Nothing, None) => ("このまま DXF に上書きすると、元に戻せません", None),
                    (Gone::Looks(_), None) if missing.drawn.is_none() => (
                        "このまま DXF に上書きすると、見た目の一部が消えます",
                        Some("図形はすべて残ります。".to_owned()),
                    ),
                    (Gone::Unknown, None) => {
                        ("DXF に上書きすると、消えるものがあるかもしれません", None)
                    }
                    (_, None) => (LOSES, None),
                };
                title.clone_into(&mut window.title);
                window.lines.extend(missing.describe("消えるもの"));
                if let (Some(list), Some(kinds)) = (&missing.drawn, missing.drawn_kinds()) {
                    let how = if kinds == "作図線" {
                        "端のある、長い線分になります".to_owned()
                    } else if missing.is_only_split() {
                        "形は残りますが、1 つの文字としては直せなくなります".to_owned()
                    } else {
                        format!("形は残りますが、{kinds}としては直せなくなります")
                    };
                    window
                        .lines
                        .push(format!("{}になるもの: {list}（{how}）", missing.drawn_as()));
                }
                window.lines.extend(line);
                window
                    .lines
                    .push(".ymc で保存すれば、元の DXF はそのまま残ります。".to_owned());
                window.safe = ".ymc で保存";
                window.lossy = "DXF に上書き";
            }
        }
        window
    }

    /// `path` の代わりに勧める、まだ無い名前。
    #[must_use]
    pub fn instead(&self, path: &Path) -> PathBuf {
        match self {
            Self::Source { missing, .. } if !missing.is_nothing() => native_name(path),
            _ => unused(&with_known_extension(path)),
        }
    }
}

/// DXF の代わりに勧める、まだ無い `.ymc` の名前。
#[must_use]
pub fn native_name(path: &Path) -> PathBuf {
    unused(&path.with_extension(NATIVE_EXTENSION))
}

/// `path` がもうあれば、名前の後ろに番号を付ける（`図面-2.ymc`）。すぐに調べられない所なら付けない
/// （ある名前を選んでも、置き換えてよいかは OS のダイアログが聞く）。
fn unused(path: &Path) -> PathBuf {
    let found = probe::one(path, |path| {
        let numbered = |n: u32| {
            let mut name = path.file_stem().unwrap_or_default().to_os_string();
            name.push(format!("-{n}."));
            name.push(path.extension().unwrap_or_default());
            path.with_file_name(name)
        };
        std::iter::once(path.to_path_buf())
            .chain((2..100).map(numbered))
            .find(|p| !p.exists())
    });
    found.flatten().unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn baseline(modified: Option<String>, missing: Missing) -> Baseline {
        Baseline { modified, missing }
    }

    /// 聞くのは、消えるものがあるときだけ。
    #[test]
    fn it_only_asks_when_something_would_be_lost() {
        let dir = TempDir::new("overwrite");
        let texts = || Missing::from(Gone::Unread("文字 5".to_owned()));
        for name in ["a.ymc", "a.dxf"] {
            let path = dir.join(name);
            let source = Some(path.as_path());
            let of = |b: &Baseline| Overwrite::of(&path, source, b);
            assert_eq!(of(&baseline(None, texts())), None, "ファイルが無い");

            std::fs::write(&path, "x").expect("書ける");
            let now = modified(&path);
            assert!(now.is_some());
            assert_eq!(of(&baseline(now.clone(), Missing::default())), None);
            let changed = Overwrite::Source {
                missing: Missing::default(),
                changed: now.clone(),
            };
            let before = baseline(Some("1.0".to_owned()), Missing::default());
            assert_eq!(of(&before), Some(changed));

            // 図面に無いものがあって聞くのは、DXF に書き戻すときだけ。
            let drawn = Missing {
                gone: Gone::Nothing,
                drawn: Some("寸法 1".to_owned()),
            };
            for missing in [texts(), Gone::Unknown.into(), drawn] {
                let lost = Overwrite::Source {
                    missing: missing.clone(),
                    changed: None,
                };
                let expected = (name == "a.dxf").then_some(lost);
                assert_eq!(of(&baseline(now.clone(), missing)), expected);
            }
            let other = Overwrite::of(&path, None, &Baseline::default());
            assert_eq!(other, now.map(Overwrite::Other), "図面とは別のファイル");
        }
    }

    /// 勧める名前は、まだ無いもの。名前の中の点は、拡張子と取り違えない。
    #[test]
    fn it_suggests_a_name_that_is_not_used() {
        let dir = TempDir::new("overwrite_name");
        let changed = |missing| Overwrite::Source {
            missing,
            changed: Some("1.0".to_owned()),
        };
        let same = changed(Missing::default());
        let dxf = changed(Gone::Unknown.into());
        for (what, path, expected) in [
            (&same, "図面.ymc", "図面-2.ymc"),
            (&same, "図面.ymc", "図面-3.ymc"),
            (&same, "平面図 2026.12.24", "平面図 2026.12.24.ymc"),
            (&same, "平面図 2026.12.24", "平面図 2026.12.24-2.ymc"),
            (&dxf, "平面図 2026.12.24.DXF", "平面図 2026.12.24-3.ymc"),
            (&dxf, "元.dxf", "元.ymc"),
            (&Overwrite::Other("1.0".to_owned()), "壁.dxf", "壁-2.dxf"),
        ] {
            std::fs::write(dir.join(path), "x").expect("書ける");
            let name = what.instead(&dir.join(path));
            assert_eq!(name, dir.join(expected));
            std::fs::write(name, "x").expect("書ける");
        }
    }
}
