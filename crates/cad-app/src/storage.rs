//! 利用者のファイル（設定・最近使ったファイル・自動保存）の置き場所と、壊れにくい書き方。
//!
//! 置き場所は起動時に `main.rs` が決めてアプリへ渡す。**テストのアプリには渡さない**ので、
//! テストが利用者のファイルを読み書きすることはない。

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// 利用者のファイルの置き場所。`None` は読み書きしない。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// 設定ファイル。
    pub settings: Option<PathBuf>,
    /// 最近使ったファイルの一覧。
    pub recent: Option<PathBuf>,
    /// 自動保存を置くディレクトリ（Issue #124）。
    pub autosave: Option<PathBuf>,
}

impl Places {
    /// 環境変数（`env` で引く）から置き場所を決める（XDG Base Directory の規則）。
    ///
    /// XDG の変数は絶対パスのときだけ使い、無ければ `HOME` の下の既定の場所にする。
    /// どちらも無ければ置き場所なし。
    #[must_use]
    pub fn from_env(env: impl Fn(&str) -> Option<OsString>) -> Self {
        let absolute = |name: &str| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let dir = |xdg: &str, fallback: &str| {
            absolute(xdg).or_else(|| absolute("HOME").map(|home| home.join(fallback)))
        };
        Self {
            settings: dir("XDG_CONFIG_HOME", ".config").map(|d| d.join("ymcad/settings.conf")),
            recent: dir("XDG_STATE_HOME", ".local/state").map(|d| d.join("ymcad/recent")),
            autosave: dir("XDG_STATE_HOME", ".local/state").map(|d| d.join("ymcad/autosave")),
        }
    }
}

/// `path` を読む。無ければ空。
///
/// # Errors
///
/// 「無い」以外の理由で読めないとき。呼び出し側は、そのファイルを上書きしないこと。
pub fn read_or_empty(path: &Path) -> io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        other => other,
    }
}

/// 一時ファイルに書いてから `rename` で置き換える（ADR-0027 と同じ考え方）。
/// 途中で落ちても、`path` は元の内容か新しい内容のどちらかになる。
///
/// 親ディレクトリが無ければ作る。`path` がシンボリックリンクなら、指している先を置き換える
/// （設定ファイルをリンクで管理している人のリンクを壊さない）。
///
/// # Errors
///
/// ディレクトリ・一時ファイルの作成、書き込み、置き換えの失敗。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Staged::write(path, bytes, 0o666)?.commit()
}

/// [`write_atomic`] の途中。一時ファイルに書き終えて、まだ置き換えていない。
///
/// 組になるファイルは、**全部書き終えてから**続けて置き換える（1 つずつ済ませると、ディスクが
/// 一杯のときに片方だけが新しくなる）。[`Self::commit`] せずに捨てれば、一時ファイルも消える。
#[derive(Debug)]
pub struct Staged {
    tmp: PathBuf,
    target: PathBuf,
}

impl Staged {
    /// `bytes` を書く。`path` はまだ変わらない。`mode` はファイルの権限（umask の分は落ちる）。
    ///
    /// # Errors
    ///
    /// ディレクトリ・一時ファイルの作成、書き込みの失敗。
    pub fn write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<Self> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        // リンクなら指す先へ。先をたどれないリンクには書かない（リンクを壊さない）。
        let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        let target = if is_link {
            std::fs::canonicalize(path)?
        } else {
            path.to_path_buf()
        };
        let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        std::fs::create_dir_all(dir)?;
        let mut tmp_name = OsString::from(".");
        tmp_name.push(name);
        tmp_name.push(format!(
            ".tmp-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = dir.join(tmp_name);
        // ここから先で失敗しても、`Drop` が一時ファイルを消す。
        let staged = Self { tmp, target };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&staged.tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    /// 書いた内容に置き換える。
    ///
    /// # Errors
    ///
    /// 置き換えの失敗。元の内容はそのまま残る。
    pub fn commit(self) -> io::Result<()> {
        std::fs::rename(&self.tmp, &self.target)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // 置き換えた後は、もう無い。
        let _ = std::fs::remove_file(&self.tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn places(vars: &[(&str, &str)]) -> Places {
        Places::from_env(|name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        })
    }

    #[test]
    fn xdg_variables_win_over_home() {
        let p = places(&[
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "/s"),
        ]);
        assert_eq!(p.settings, Some(PathBuf::from("/c/ymcad/settings.conf")));
        assert_eq!(p.recent, Some(PathBuf::from("/s/ymcad/recent")));
        assert_eq!(p.autosave, Some(PathBuf::from("/s/ymcad/autosave")));
    }

    /// 空や相対の XDG の変数は使わない。`HOME` も無ければ置き場所なし。
    #[test]
    fn falls_back_to_home_or_nothing() {
        let p = places(&[
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", ""),
            ("XDG_STATE_HOME", "x"),
        ]);
        assert_eq!(
            p.settings,
            Some(PathBuf::from("/h/.config/ymcad/settings.conf"))
        );
        assert_eq!(
            p.recent,
            Some(PathBuf::from("/h/.local/state/ymcad/recent"))
        );
        assert_eq!(
            p.autosave,
            Some(PathBuf::from("/h/.local/state/ymcad/autosave"))
        );
        assert_eq!(places(&[("HOME", "")]), Places::default());
        assert_eq!(places(&[]), Places::default());
    }

    #[test]
    fn atomic_write_creates_directories_replaces_and_keeps_links() {
        let dir = TempDir::new("atomic");
        let path = dir.join("a/b/file");
        write_atomic(&path, b"1").expect("書ける");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&path, &link).expect("リンクを作れる");
        write_atomic(&link, b"2").expect("書ける");
        assert_eq!(std::fs::read(&path).expect("読める"), b"2");
        assert!(std::fs::symlink_metadata(&link).expect("ある").is_symlink());
        let left: Vec<_> = std::fs::read_dir(dir.join("a/b"))
            .expect("読める")
            .collect();
        assert_eq!(left.len(), 1, "一時ファイルを残さない");
    }
}
