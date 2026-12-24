//! ファイルをアトミックに置き換える。
//!
//! # なぜ必要か
//!
//! `std::fs::write` は **既存ファイルを切り詰めてから書く**。書き込みの途中で
//! クラッシュ・電源断・ディスク満杯が起きると、
//! **保存前の正常なファイルまで失われる**。
//! 図面は失うと作り直しになるので、これは受け入れられない。
//!
//! # 手順と、順序を守る理由
//!
//! 1. **保存先と同じディレクトリに**一時ファイルを作る
//! 2. 書いて `sync_all()` で実際にディスクへ届かせる
//! 3. `rename` で置き換える
//! 4. ディレクトリを `sync_all()` して、置き換えたこともディスクへ届かせる
//!
//! **一時ファイルを `std::env::temp_dir()` に作ってはいけない。**
//! 別のファイルシステムだと `rename` が「コピー + 削除」に退化してアトミック性を失う。
//!
//! **`sync_all()` を省いてもいけない。** `rename` 自体はアトミックだが、
//! 中身がまだページキャッシュにあるだけの状態で電源断が起きると、
//! **中身が空のファイルが正しい名前で残る**。名前だけ正しくて中身が無いのは、
//! 書き換えに失敗するより悪い。
//!
//! 3 までで守れるのは「**`path` は常に、書き終わった状態か元の状態のどちらか**」という性質で、
//! 書きかけの中間状態が `path` から見えることはない。4 が無いと、保存した直後の電源断で、
//! 保存したはずの内容が元の状態に戻りうる。
//!
//! # シンボリックリンク
//!
//! `path` がシンボリックリンクなら、**指している先**を置き換える。リンクの名前へそのまま
//! `rename` すると、リンクが普通のファイルになり、指している先は古いまま残る。
//! 一時ファイルは先と同じディレクトリに作る。先が無いリンクと輪になったリンクは、
//! 何も変えずに失敗する。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{CadError, Result};

/// 一時ファイル名の衝突を避けるための連番。
///
/// プロセス ID だけでは、同じプロセスから続けて保存したときに衝突する。
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 一時ファイル名の候補を作り直す回数。
///
/// クラッシュで取り残された一時ファイルとプロセス ID が偶然一致した場合に備える。
/// これを設けないと、隠しファイルを手で消すまで保存が一切できなくなる。
const NAME_ATTEMPTS: u32 = 32;

/// バイト列を `path` へアトミックに書く。
///
/// 成功すれば `path` は `bytes` の内容になり、失敗すれば **`path` は元のまま**。
/// どちらの場合も一時ファイルは残らない。
///
/// # Errors
///
/// 一時ファイルが作れない、書けない、`rename` できない場合 [`CadError::Io`]。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let path = &resolve_link(path)?;
    let (mut file, tmp) = create_temp(path)?;

    // ここから先の失敗は、一時ファイルを片付けてから返す。
    if let Err(e) = write_and_sync(&mut file, bytes) {
        discard(file, &tmp);
        return Err(e);
    }
    // rename の前に閉じる。開いたまま rename しても Unix では動くが、
    // 閉じてからのほうが意図が明確で、他のプラットフォームでも安全。
    drop(file);

    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(CadError::cannot_write(&e));
    }
    // ディレクトリを開けない・同期できない所もある（読めないディレクトリ、ネットワークの
    // ファイルシステム）。もう置き換わっていて `path` を開けば新しい内容が読めるので、
    // 「保存に失敗した」とは言わない。
    let _ = File::open(parent_dir(path)).and_then(|dir| dir.sync_all());
    Ok(())
}

/// 実際に置き換える先。リンクならたどった先、そうでなければ `path` のまま。
fn resolve_link(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path).map_err(|e| {
            CadError::Io(format!(
                "シンボリックリンク {} の指す先をたどれません: {}",
                path.display(),
                CadError::cannot_read(&e)
            ))
        }),
        // 無い（新しいファイル）・読めない場合は、後の手順がそのまま扱う。
        _ => Ok(path.to_path_buf()),
    }
}

/// 書いてディスクへ届かせる。
fn write_and_sync(file: &mut File, bytes: &[u8]) -> Result<()> {
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    written.map_err(|e| CadError::cannot_write(&e))
}

/// 失敗した経路で一時ファイルを捨てる。
fn discard(file: File, tmp: &Path) {
    drop(file);
    // 消せなくても報告するのは元の失敗のほうなので、ここでは握る。
    let _ = fs::remove_file(tmp);
}

/// 保存先と同じディレクトリに、まだ存在しない一時ファイルを作る。
fn create_temp(path: &Path) -> Result<(File, PathBuf)> {
    let dir = parent_dir(path);
    let name = path
        .file_name()
        .ok_or_else(|| CadError::Io("保存先がファイル名で終わっていません".to_owned()))?
        .to_string_lossy()
        .into_owned();

    let mut last = None;
    for _ in 0..NAME_ATTEMPTS {
        let tmp = dir.join(temp_name(&name));
        // create_new なので、既にあるファイルを黙って上書きすることはない。
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((file, tmp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // 取り残された一時ファイルとぶつかった。別の名前で試す。
                last = Some(e);
            }
            Err(e) => return Err(CadError::cannot_write(&e)),
        }
    }
    Err(CadError::cannot_write(&last.unwrap_or_else(|| {
        std::io::Error::other("一時ファイル名を決められませんでした")
    })))
}

/// 一時ファイル名。
///
/// 元のファイル名を含めておくと、万一取り残されたときに何の一時ファイルか分かる。
/// 先頭の `.` は Unix で隠しファイルになり、ファイル一覧を汚さない。
fn temp_name(original: &str) -> String {
    format!(
        ".{original}.tmp-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// 保存先のディレクトリ。
///
/// `Path::parent` は `"a.ymc"` のような裸のファイル名に対して**空のパス**を返すので、
/// そのまま `join` すると相対パスの意味が変わる。カレントディレクトリへ寄せる。
fn parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Path::parent` は裸のファイル名に対して**空のパス**を返す。
    /// そのまま `join` すると一時ファイルの位置が変わってしまうので、
    /// カレントディレクトリへ寄せていること。
    #[test]
    fn bare_file_name_resolves_to_the_current_directory() {
        assert_eq!(parent_dir(Path::new("drawing.ymc")), PathBuf::from("."));
    }

    #[test]
    fn parent_directory_is_kept_when_present() {
        assert_eq!(
            parent_dir(Path::new("/tmp/somewhere/drawing.ymc")),
            PathBuf::from("/tmp/somewhere")
        );
        assert_eq!(
            parent_dir(Path::new("sub/drawing.ymc")),
            PathBuf::from("sub")
        );
    }

    /// 一時ファイル名は元の名前を含み、隠しファイルになり、毎回変わること。
    #[test]
    fn temp_names_are_unique_and_derived_from_the_original() {
        let a = temp_name("drawing.ymc");
        let b = temp_name("drawing.ymc");
        assert_ne!(a, b, "続けて保存しても衝突しないこと");
        for name in [&a, &b] {
            assert!(name.starts_with('.'), "隠しファイルになること: {name}");
            assert!(name.contains("drawing.ymc"), "元の名前を含むこと: {name}");
            assert!(name.contains(".tmp-"), "一時ファイルと分かること: {name}");
        }
    }

    /// テスト用の空のディレクトリ。
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ymcad_atomic_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// リンクへ書くと指している先が変わり、リンクはリンクのまま残る。相対のリンクと
    /// 別のディレクトリを指すリンクでも同じ。
    #[test]
    fn writing_through_a_link_updates_the_target_and_keeps_the_link() {
        use std::os::unix::fs::symlink;
        let dir = scratch("link");
        fs::create_dir(dir.join("real")).unwrap();
        let target = dir.join("real/a.ymc");
        fs::write(&target, b"old").unwrap();
        symlink("real/a.ymc", dir.join("relative.ymc")).unwrap();
        symlink(dir.join("relative.ymc"), dir.join("chain.ymc")).unwrap();

        for (link, bytes) in [("relative.ymc", b"one"), ("chain.ymc", b"two")] {
            write_atomic(&dir.join(link), bytes).unwrap();
            assert_eq!(fs::read(&target).unwrap(), bytes, "{link}");
            assert!(fs::symlink_metadata(dir.join(link))
                .unwrap()
                .file_type()
                .is_symlink());
        }
        assert_eq!(fs::read_dir(dir.join("real")).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// ディレクトリを同期できなくても、置き換わっていれば保存は成功。
    ///
    /// 読めないディレクトリは開けないので同期できない（root で走らせると開ける）。
    #[test]
    fn a_directory_that_cannot_be_synced_does_not_fail_the_save() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("unreadable");
        fs::write(dir.join("a.ymc"), b"old").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o300)).unwrap();
        let result = write_atomic(&dir.join("a.ymc"), b"new");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        result.unwrap();
        assert_eq!(fs::read(dir.join("a.ymc")).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 先の無いリンク・輪になったリンクには書かず、何も変えない。
    #[test]
    fn a_dangling_or_looping_link_is_an_error_and_nothing_changes() {
        use std::os::unix::fs::symlink;
        let dir = scratch("badlink");
        symlink("none.ymc", dir.join("dangling.ymc")).unwrap();
        symlink("loop.ymc", dir.join("loop.ymc")).unwrap();
        for name in ["dangling.ymc", "loop.ymc"] {
            let err = write_atomic(&dir.join(name), b"x").unwrap_err();
            assert!(err.to_string().contains("シンボリックリンク"), "{err}");
            assert!(fs::symlink_metadata(dir.join(name))
                .unwrap()
                .file_type()
                .is_symlink());
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "何も増えない");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// ファイル名で終わらないパスは、一時ファイルを作る前に断ること。
    #[test]
    fn a_path_without_a_file_name_is_rejected() {
        let err = create_temp(Path::new("/")).unwrap_err();
        assert!(matches!(err, CadError::Io(_)), "{err:?}");
    }
}
