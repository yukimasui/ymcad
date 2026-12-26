//! プリンタへ送る（CUPS の `lp` / `lpstat`。ADR-0066）。
//!
//! プリンタごとの設定画面は持たない。ここで決めるのは、紙・部数と「縮めないこと」だけ。
//! どちらの命令も、つながらないプリンタサーバがあると返ってこないことがあるので、UI スレッドで呼ばない。

use std::ffi::OsString;
use std::io::{Error, ErrorKind, Read as _, Write as _};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cad_core::pdf::Paper;

/// `lp` が無いときの、入れ方。
const HOW_TO_INSTALL: &str = "Ubuntu では sudo apt install cups-client で入ります";

const NOT_FOUND: &str = "プリンタが見つかりません（PDF は使えます）";

/// プリンタへ送る仕組み。命令は差し替えられる（テストでは、渡されたものを書き残すスクリプト）。
#[derive(Clone, Debug)]
pub struct Cups {
    /// `lp` の命令と、いつも付ける引数。
    lp: Vec<OsString>,
    lpstat: Vec<OsString>,
    /// プリンタを探すのを待つ長さ。つながらないサーバがあると、`lpstat` は長く返ってこない。
    patience: Duration,
}

/// 見つかったプリンタ。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Printers {
    pub names: Vec<String>,
    /// このパソコンの既定のプリンタ。
    pub default: Option<String>,
}

/// プリンタを使えない理由。どちらも人に見せる文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unusable {
    /// 窓に出す短い文。
    pub what: &'static str,
    /// 直し方。
    pub how: String,
}

/// 送り方。
#[derive(Clone, Debug, PartialEq)]
pub struct Ticket {
    pub printer: String,
    pub paper: Paper,
    pub copies: u32,
    /// 印刷の待ち行列に出る名前。
    pub title: String,
}

impl Default for Cups {
    fn default() -> Self {
        // テストで本物のプリンタへ送らない。
        let command = |name: &str| {
            if cfg!(test) {
                vec![format!("ymcad-test-no-{name}").into()]
            } else {
                vec![name.into()]
            }
        };
        Self {
            lp: command("lp"),
            lpstat: command("lpstat"),
            patience: Duration::from_secs(3),
        }
    }
}

impl Cups {
    /// 命令を指定して作る。
    #[cfg(test)]
    pub fn with_commands(lp: Vec<OsString>, lpstat: Vec<OsString>) -> Self {
        Self {
            lp,
            lpstat,
            // 混んだマシンのテストで、時間切れにしない。
            patience: Duration::from_secs(60),
        }
    }

    /// プリンタを探す。
    ///
    /// # Errors
    ///
    /// 使えるプリンタが無いとき。
    pub fn printers(&self) -> Result<Printers, Unusable> {
        let deadline = Instant::now() + self.patience;
        let ask = |what| output_before(command(&self.lpstat).arg(what), deadline);
        let list = match ask("-e") {
            Ok(list) => list,
            Err(e) => {
                let (what, how) = match e.kind() {
                    ErrorKind::TimedOut => (
                        "プリンタの返事がありません（PDF は使えます）",
                        "プリンタのつながりを確かめて、印刷の窓を開き直してください".to_owned(),
                    ),
                    ErrorKind::NotFound => (
                        NOT_FOUND,
                        format!("印刷の仕組み（CUPS）が入っていません。{HOW_TO_INSTALL}"),
                    ),
                    _ => ("プリンタを調べられません（PDF は使えます）", e.to_string()),
                };
                return Err(Unusable { what, how });
            }
        };
        let text = String::from_utf8_lossy(&list);
        let names: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        if names.is_empty() {
            return Err(Unusable {
                what: NOT_FOUND,
                how: "パソコンの設定でプリンタを足すと、ここで選べます".to_owned(),
            });
        }
        // 「system default destination: 名前」。既定が無ければ、別の文が出る。
        let default = ask("-d").ok();
        let default = default.and_then(|found| {
            let text = String::from_utf8_lossy(&found).into_owned();
            let name = text.trim().strip_prefix("system default destination:")?;
            Some(name.trim().to_owned())
        });
        let default = default.filter(|name| names.contains(name));
        Ok(Printers { names, default })
    }

    /// `pdf` を印刷する。戻るのは、印刷の待ち行列に入ったとき。
    ///
    /// # Errors
    ///
    /// 送れなかった理由。
    pub fn print(&self, ticket: &Ticket, pdf: &[u8]) -> Result<(), String> {
        let mut lp = command(&self.lp);
        lp.args(["-d", &ticket.printer])
            .args(["-n", &ticket.copies.to_string()])
            .args(["-t", &ticket.title])
            .args(["-o", &format!("media={}", media(ticket.paper))])
            // どちらも「紙に合わせて縮めない」。上は今の cups-filters、下は古い版が見る。
            .args(["-o", "print-scaling=none"])
            .args(["-o", "fit-to-page=false"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = lp.spawn().map_err(|e| match e.kind() {
            ErrorKind::NotFound => format!("lp が見つかりません。{HOW_TO_INSTALL}"),
            _ => format!("lp を始められません: {e}"),
        })?;
        // ファイル名を渡さなければ、標準入力を印刷する。一時ファイルが残らない。
        let sent = child.stdin.take().map(|mut stdin| stdin.write_all(pdf));
        let done = child
            .wait_with_output()
            .map_err(|e| format!("lp の結果を受け取れません: {e}"))?;
        if !done.status.success() {
            return Err(reason(&done));
        }
        match sent {
            Some(Err(e)) => Err(format!("lp に図面を渡しきれませんでした: {e}")),
            _ => Ok(()),
        }
    }
}

fn command(words: &[OsString]) -> Command {
    let (program, args) = words.split_first().expect("命令は空でない");
    let mut command = Command::new(program);
    // 訳された文では、既定のプリンタを読み取れない。
    command.args(args).env("LC_ALL", "C");
    command
}

/// `command` が書いたもの。`deadline` までに終わらなければ、止めて `TimedOut`。
fn output_before(command: &mut Command, deadline: Instant) -> std::io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // 孫のプロセスが握っていると読み終わらないので、読むのは別のスレッドにする。
    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let read = stdout.map_or(Ok(0), |mut from| from.read_to_end(&mut out));
        let _ = tx.send(read.map(|_| out));
    });
    let rest = deadline.saturating_duration_since(Instant::now());
    let read = rx.recv_timeout(rest);
    // 読み終わっていれば、もう用は無い。止めてから片付ける（片付けないと、プロセスの跡が残る）。
    let _ = child.kill();
    let _ = child.wait();
    read.unwrap_or_else(|_| Err(Error::from(ErrorKind::TimedOut)))
}

/// 失敗した命令が言ったこと。
fn reason(done: &Output) -> String {
    let said = String::from_utf8_lossy(&done.stderr);
    let said = said.trim();
    if said.is_empty() {
        format!("lp が失敗しました（{}）", done.status)
    } else {
        said.to_owned()
    }
}

/// CUPS の用紙の名前（PWG 5101.1 の自己記述名）。紙は縦長に置いた大きさで呼ぶ。横の図面は、CUPS が
/// 紙に合わせて回す。
///
/// 「B5」とだけ書くと、ISO の B5 と読むプリンタがある。大きさの入った名前なら取り違えない。
fn media(paper: Paper) -> String {
    /// 名前のある用紙。
    const KNOWN: [(&str, Paper); 8] = [
        ("iso_a4_210x297mm", Paper::new(210.0, 297.0)),
        ("iso_a3_297x420mm", Paper::new(297.0, 420.0)),
        ("iso_a2_420x594mm", Paper::new(420.0, 594.0)),
        ("iso_a1_594x841mm", Paper::new(594.0, 841.0)),
        ("iso_a0_841x1189mm", Paper::new(841.0, 1189.0)),
        ("jis_b5_182x257mm", Paper::new(182.0, 257.0)),
        ("jis_b4_257x364mm", Paper::new(257.0, 364.0)),
        ("jpn_hagaki_100x148mm", Paper::new(100.0, 148.0)),
    ];
    let paper = paper.portrait();
    let known = KNOWN.iter().find(|(_, size)| *size == paper);
    known.map_or_else(
        || format!("Custom.{}x{}mm", paper.width, paper.height),
        |(name, _)| (*name).to_owned(),
    )
}

/// `sh` で動かすスクリプトの命令（テストの `lp` と `lpstat`）。
///
/// 書いたばかりのファイルをじかに動かすと、別のテストが同時に別の命令を始めたときに「使用中」で失敗する
/// ことがあるので、`sh` に読ませる。
#[cfg(test)]
pub fn script(dir: &crate::test_util::TempDir, name: &str, text: &str) -> Vec<OsString> {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("書ける");
    vec!["sh".into(), path.into()]
}

/// `lp` のつもりのスクリプト。引数を `args`、受け取った PDF を `got` に書き残す。プリンタは
/// `Office_A3` と `Home`（既定）。
#[cfg(test)]
pub fn fake(dir: &crate::test_util::TempDir) -> Cups {
    fake_after(dir, ":")
}

/// [`fake`] と同じで、`lpstat` は先に `first` をする。
#[cfg(test)]
pub fn fake_after(dir: &crate::test_util::TempDir, first: &str) -> Cups {
    let lp = format!(
        "printf '%s\\n' \"$@\" > '{}'\ncat > '{}'\n",
        dir.join("args").display(),
        dir.join("got").display()
    );
    let lpstat = format!(
        "{first}\ncase $1 in -e) echo Office_A3; echo Home;; \
         -d) echo 'system default destination: Home';; esac"
    );
    Cups::with_commands(script(dir, "lp", &lp), script(dir, "lpstat", &lpstat))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use cad_core::pdf::PAPERS;

    fn ticket() -> Ticket {
        Ticket {
            printer: "Office_A3".to_owned(),
            paper: Paper::new(420.0, 297.0),
            copies: 2,
            title: "平面図 1F".to_owned(),
        }
    }

    /// 紙・部数・縮めないことと、PDF そのものが `lp` へ届く。
    #[test]
    fn the_pdf_goes_to_lp_unscaled() {
        let dir = TempDir::new("lp");
        let (args, got) = (dir.join("args"), dir.join("got"));
        let cups = fake(&dir);
        let pdf: Vec<u8> = (0..=255).cycle().take(300_000).collect();
        cups.print(&ticket(), &pdf).expect("送れる");
        assert_eq!(std::fs::read(&got).expect("届いた"), pdf);
        let args = std::fs::read_to_string(&args).expect("読める");
        let expected = [
            "-d",
            "Office_A3",
            "-n",
            "2",
            "-t",
            "平面図 1F",
            "-o",
            "media=iso_a3_297x420mm",
            "-o",
            "print-scaling=none",
            "-o",
            "fit-to-page=false",
        ];
        assert_eq!(args.lines().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_reason_lp_gives_is_shown() {
        let dir = TempDir::new("lp_fails");
        let text = "echo 'lp: The printer or class does not exist.' >&2\nexit 1\n";
        let cups = Cups::with_commands(script(&dir, "lp", text), Vec::new());
        let why = cups.print(&ticket(), &[0; 200_000]).unwrap_err();
        assert_eq!(why, "lp: The printer or class does not exist.");
    }

    #[test]
    fn printers_are_listed_with_the_default() {
        let dir = TempDir::new("lpstat");
        let find =
            |text: &str| Cups::with_commands(Vec::new(), script(&dir, "lpstat", text)).printers();
        let found = fake(&dir).printers();
        let names = vec!["Office_A3".to_owned(), "Home".to_owned()];
        let default = Some("Home".to_owned());
        let expected = Printers { names, default };
        assert_eq!(found, Ok(expected.clone()));
        let found = find(
            "case $1 in -e) echo Office_A3; echo Home;; \
             -d) echo 'no system default destination';; esac",
        );
        assert_eq!(
            found,
            Ok(Printers {
                default: None,
                ..expected
            })
        );
        let none = find("echo 'lpstat: No destinations added.' >&2; exit 1");
        assert!(none.unwrap_err().how.contains("プリンタを足す"));
    }

    /// `lpstat` が返ってこなくても、待ち続けない。
    #[test]
    fn a_silent_lpstat_is_given_up() {
        let dir = TempDir::new("lpstat_hangs");
        let mut cups = Cups::with_commands(Vec::new(), script(&dir, "lpstat", "sleep 30"));
        cups.patience = Duration::from_millis(200);
        let start = Instant::now();
        assert!(cups
            .printers()
            .unwrap_err()
            .what
            .contains("返事がありません"));
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn without_cups_the_way_to_install_it_is_told() {
        let missing = Cups::default();
        assert!(missing.printers().unwrap_err().how.contains("cups-client"));
        let why = missing.print(&ticket(), &[]).unwrap_err();
        assert!(why.contains("cups-client"), "{why}");
    }

    /// 紙の名前の大きさが、本当の大きさと同じ。向きは名前に出ない。
    #[test]
    fn every_paper_has_a_name_with_its_size() {
        for (name, paper) in PAPERS {
            let media = media(paper.landscape());
            let size = format!("{}x{}mm", paper.width, paper.height);
            assert!(media.ends_with(&size), "{name}: {media}");
            assert!(!media.starts_with("Custom"), "{name}");
        }
        assert_eq!(media(Paper::new(1000.0, 420.5)), "Custom.420.5x1000mm");
    }
}
