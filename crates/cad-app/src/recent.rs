//! 最近使ったファイル（Issue #118）。新しい順に [`LIMIT`] 件、1 行 1 パスで置く。
//!
//! 書けなくても作業は止めない。案内は 1 回だけ返す。

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use cad_core::CadError;

use crate::storage;

/// 覚える件数。
pub const LIMIT: usize = 10;

/// 最近使ったファイルの一覧。
#[derive(Debug, Default)]
pub struct RecentFiles {
    /// 置き場所。`None` はメモリの上だけ。
    store: Option<PathBuf>,
    list: Vec<PathBuf>,
    /// 書けなかったことがあるか（案内を 1 回にし、手元の一覧を読み直しで失わないため）。
    failed: bool,
}

impl RecentFiles {
    /// `store` から読んで作る。
    #[must_use]
    pub fn load(store: Option<PathBuf>) -> Self {
        let mut recent = Self {
            store,
            list: Vec::new(),
            failed: false,
        };
        recent.reload();
        recent
    }

    /// 置き場所があるか（テスト用）。
    #[cfg(test)]
    #[must_use]
    pub fn has_place(&self) -> bool {
        self.store.is_some()
    }

    /// 新しい順の一覧。
    #[must_use]
    pub fn list(&self) -> &[PathBuf] {
        &self.list
    }

    /// 開いた・保存したファイルを先頭にする。返すのは書けなかったときの案内（1 回だけ）。
    pub fn add(&mut self, path: &Path) -> Option<String> {
        // 改行を含む名前は 1 行 1 パスで書けないので覚えない。
        if !path.is_absolute() || path.as_os_str().as_bytes().contains(&b'\n') {
            return None;
        }
        self.reload();
        push_front(&mut self.list, path);
        self.store_list()
    }

    /// 一覧から外す（ファイルが無くなったとき）。
    pub fn remove(&mut self, path: &Path) -> Option<String> {
        self.reload();
        self.list.retain(|p| p != path);
        self.store_list()
    }

    /// 同時に動いている別の ymcad が足した分を失わないよう、書く前に読み直す。
    fn reload(&mut self) {
        if self.failed {
            return;
        }
        if let Some(Ok(bytes)) = self.store.as_deref().map(storage::read_or_empty) {
            self.list = parse(&bytes);
        }
    }

    fn store_list(&mut self) -> Option<String> {
        let store = self.store.as_deref()?;
        // 読めないファイルは上書きしない。
        let result = storage::read_or_empty(store)
            .map_err(|e| CadError::cannot_read(&e))
            .and_then(|_| {
                let written = storage::write_atomic(store, &serialize(&self.list));
                written.map_err(|e| CadError::cannot_write(&e))
            });
        let error = result.err()?;
        let first = !std::mem::replace(&mut self.failed, true);
        first.then(|| {
            format!(
                "最近使ったファイルを記録できません（作業は続けられます）: {}: {error}",
                store.display()
            )
        })
    }
}

fn push_front(list: &mut Vec<PathBuf>, path: &Path) {
    list.retain(|p| p != path);
    list.insert(0, path.to_path_buf());
    list.truncate(LIMIT);
}

fn parse(bytes: &[u8]) -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = Vec::new();
    for line in bytes.split(|&b| b == b'\n') {
        let path = PathBuf::from(OsString::from_vec(line.to_vec()));
        if path.is_absolute() && !list.contains(&path) && list.len() < LIMIT {
            list.push(path);
        }
    }
    list
}

fn serialize(list: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in list {
        bytes.extend_from_slice(path.as_os_str().as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn newest_first_without_duplicates_up_to_the_limit() {
        let dir = TempDir::new("recent");
        let store = dir.join("state/recent");
        let mut recent = RecentFiles::load(Some(store.clone()));
        for i in 0..12 {
            assert_eq!(recent.add(Path::new(&format!("/d/{i}.ymc"))), None);
        }
        assert_eq!(recent.add(Path::new("/d/5.ymc")), None);
        let names: Vec<_> = recent
            .list()
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let expected = [5, 11, 10, 9, 8, 7, 6, 4, 3, 2].map(|i| format!("/d/{i}.ymc"));
        assert_eq!(names, expected);
        assert_eq!(RecentFiles::load(Some(store)).list(), recent.list(), "往復");
    }

    /// 別の ymcad が足した分を消さない。外すと書き戻される。
    #[test]
    fn two_instances_do_not_erase_each_other() {
        let dir = TempDir::new("recent_two");
        let store = dir.join("recent");
        let mut a = RecentFiles::load(Some(store.clone()));
        let mut b = RecentFiles::load(Some(store.clone()));
        let _ = a.add(Path::new("/a"));
        let _ = b.add(Path::new("/b"));
        assert_eq!(b.list(), [Path::new("/b"), Path::new("/a")]);
        let _ = a.remove(Path::new("/b"));
        assert_eq!(RecentFiles::load(Some(store)).list(), [Path::new("/a")]);
    }

    #[test]
    fn a_write_failure_is_told_once_and_the_list_still_works() {
        let dir = TempDir::new("recent_ro");
        std::fs::write(dir.join("file"), "").expect("書ける");
        // 親がファイルなので、ディレクトリを作れない。
        let mut recent = RecentFiles::load(Some(dir.join("file/recent")));
        let note = recent.add(Path::new("/a")).expect("言う");
        assert!(!note.contains("os error"), "{note}");
        assert_eq!(recent.add(Path::new("/b")), None, "2 回目は黙る");
        assert_eq!(recent.list(), [Path::new("/b"), Path::new("/a")]);
    }

    #[test]
    fn junk_lines_are_skipped() {
        assert_eq!(parse(b"\nrelative\n/a\n/a\n"), [Path::new("/a")]);
    }
}
