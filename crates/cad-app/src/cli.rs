//! コマンドラインの引数（`ymcad [ファイル]`）。
//!
//! 解釈は純粋な関数（[`parse`]）にし、表示と終了は `main.rs` が行う。

use std::ffi::OsString;
use std::path::PathBuf;

/// 引数の意味。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// アプリを起動する。`file` があれば開く。
    Run {
        /// 起動時に開くファイル。
        file: Option<PathBuf>,
    },
    /// 使い方を出して終わる。
    Help,
    /// 名前と版を出して終わる。
    Version,
}

/// 使い方。
pub const USAGE: &str = "使い方: ymcad [オプション] [ファイル]

  ファイル     起動して開く図面（.ymc か .dxf）
  --help       この使い方を出して終わる
  --version    版を出して終わる
  --           この後ろはすべてファイル名として扱う（- で始まる名前を開くとき）";

/// `--version` で出す文。
pub const VERSION: &str = concat!("ymcad ", env!("CARGO_PKG_VERSION"));

/// 引数（プログラム名を除く）を解釈する。
///
/// # Errors
///
/// 知らないオプション、ファイルが 2 つ以上のとき、理由の文を返す。
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut file: Option<PathBuf> = None;
    let mut options_done = false;
    for arg in args {
        if !options_done && arg.as_encoded_bytes().starts_with(b"-") {
            match arg.to_str() {
                Some("--") => options_done = true,
                Some("--help") => return Ok(Command::Help),
                Some("--version") => return Ok(Command::Version),
                _ => return Err(format!("知らない引数です: {}", arg.to_string_lossy())),
            }
        } else if file.is_some() {
            return Err("開くファイルは 1 つだけ指定してください".to_owned());
        } else {
            file = Some(PathBuf::from(arg));
        }
    }
    Ok(Command::Run { file })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    fn open(path: &str) -> Result<Command, String> {
        Ok(Command::Run {
            file: Some(PathBuf::from(path)),
        })
    }

    #[test]
    fn no_arguments_or_one_file() {
        assert_eq!(run(&[]), Ok(Command::Run { file: None }));
        assert_eq!(run(&["図面.ymc"]), open("図面.ymc"));
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["--help"]), Ok(Command::Help));
        assert_eq!(run(&["--version"]), Ok(Command::Version));
        assert_eq!(run(&["a.ymc", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn unknown_options_and_two_files_are_errors() {
        for args in [&["--open"][..], &["-x"], &["-"], &["a.ymc", "b.ymc"]] {
            assert!(run(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn everything_after_double_dash_is_a_file_name() {
        assert_eq!(run(&["--", "--help"]), open("--help"));
        assert_eq!(run(&["--", "-a.dxf"]), open("-a.dxf"));
        assert!(run(&["--", "a", "b"]).is_err());
    }

    /// UTF-8 でないファイル名もそのまま渡る。
    #[test]
    fn non_utf8_file_names_are_kept() {
        use std::os::unix::ffi::OsStringExt as _;
        let name = OsString::from_vec(vec![b'a', 0xff, b'.', b'y', b'm', b'c']);
        assert_eq!(
            parse([name.clone()]),
            Ok(Command::Run {
                file: Some(PathBuf::from(name))
            })
        );
    }
}
