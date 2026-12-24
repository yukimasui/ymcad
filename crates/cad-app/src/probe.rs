//! ファイルを、待つ時間を決めて調べる。
//!
//! つながらない共有フォルダにあると、調べるだけで何分も返ってこないことがある。画面やダイアログが
//! 止まらないように別のスレッドで調べ、間に合わなければ、調べられなかったことにする。

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// 待つ時間。
const LIMIT: Duration = Duration::from_secs(1);

/// `path` を `look` で調べた答え。間に合わなければ `None`。
pub fn one<T: Send + 'static>(path: &Path, look: fn(&Path) -> T) -> Option<T> {
    let path = std::iter::once(Some(path.to_path_buf()));
    all(path, look).pop().flatten()
}

/// それぞれを `look` で調べた答え。待つのは、全部で [`LIMIT`] まで。
pub fn all<T: Send + 'static>(
    paths: impl Iterator<Item = Option<PathBuf>>,
    look: fn(&Path) -> T,
) -> Vec<Option<T>> {
    let start = |path: PathBuf| {
        let (outbox, inbox) = mpsc::channel();
        // スレッドを作れなければ、調べられなかったことになる。
        let _ = std::thread::Builder::new().spawn(move || outbox.send(look(&path)));
        inbox
    };
    let started: Vec<_> = paths.map(|path| path.map(start)).collect();
    let deadline = Instant::now() + LIMIT;
    let answer = |inbox: mpsc::Receiver<T>| {
        let left = deadline.saturating_duration_since(Instant::now());
        inbox.recv_timeout(left).ok()
    };
    let started = started.into_iter();
    started.map(|inbox| inbox.and_then(answer)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 返ってこない場所にあるファイルがあっても待ち続けず、ほかのファイルの答えは使う。
    #[test]
    fn a_file_that_never_answers_is_given_up() {
        let name = |path: &Path| {
            if path.ends_with("hang") {
                std::thread::sleep(Duration::from_secs(60));
            }
            path.display().to_string()
        };
        let start = Instant::now();
        let paths = [Some("/hang"), None, Some("/a"), Some("/hang"), Some("/b")];
        let paths = paths.into_iter().map(|p| p.map(PathBuf::from));
        let [a, b] = ["/a", "/b"].map(|name| Some(name.to_owned()));
        assert_eq!(all(paths, name), [None, None, a.clone(), None, b]);
        assert_eq!(one(Path::new("/hang"), name), None);
        assert_eq!(one(Path::new("/a"), name), a);
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}
