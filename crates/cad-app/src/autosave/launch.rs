//! 自動保存を書いた ymcad が、いまも動いているかを見分ける。
//!
//! 動いている ymcad のものを「保存せずに終わった図面」として出すと、利用者がそれを捨てうる。
//! プロセス番号は使い回されるので、**番号と開始時刻の組**で 1 つの起動を指す。

use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// 「そのプロセスはいない」の `errno`。
const ESRCH: i32 = 3;

/// 自動保存 1 組の番号。ファイル名になる。
///
/// **書くファイルと消すファイルの名前は、この型からしか作れない。** 元のファイルや、
/// 置き場所にあるほかのファイルには手が届かない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id {
    /// 書いた ymcad のプロセス番号。
    pid: u32,
    /// そのプロセスの開始時刻（`/proc/<番号>/stat` の 22 番目）。
    started: u64,
    /// その起動で何枚目の図面か。図面ごとに変えるので、前の図面の中身に次の図面の場所が付かない。
    serial: u32,
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.pid, self.started, self.serial)
    }
}

impl Id {
    /// ファイル名 `<番号>.<extension>` の番号。ほかの名前なら `None`。
    #[must_use]
    pub fn from_file_name(name: &OsStr, extension: &str) -> Option<Self> {
        let stem = name.to_str()?.strip_suffix(extension)?.strip_suffix('.')?;
        let mut parts = stem.splitn(3, '-');
        let id = Self {
            pid: parts.next()?.parse().ok()?,
            started: parts.next()?.parse().ok()?,
            serial: parts.next()?.parse().ok()?,
        };
        // `+1` や `01` も数として読めるが、それは ymcad が付けた名前ではない。
        (id.to_string() == stem).then_some(id)
    }
}

/// 動いている ymcad 1 つの身元。
#[derive(Clone, Debug)]
pub struct Launch {
    /// `/proc`（テストでは作り物）。
    proc: PathBuf,
    pid: u32,
    started: u64,
    machine: String,
}

impl Launch {
    /// このプロセス。
    ///
    /// # Errors
    ///
    /// `/proc` から自分の開始時刻を読めないとき。
    pub fn current() -> io::Result<Self> {
        let machine_id = Path::new("/etc/machine-id");
        Self::read(Path::new("/proc"), machine_id, std::process::id())
    }

    /// `proc` にいるプロセス `pid`。
    fn read(proc: &Path, machine_id: &Path, pid: u32) -> io::Result<Self> {
        let started =
            start_time(proc, pid)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let line = |path: &Path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            text.trim().to_owned()
        };
        let namespace = std::fs::read_link(proc.join(format!("{pid}/ns/pid"))).unwrap_or_default();
        Ok(Self {
            proc: proc.to_path_buf(),
            pid,
            started,
            machine: format!(
                "{} {:016x} {}",
                line(&proc.join("sys/kernel/hostname")),
                digest(line(machine_id).as_bytes()),
                namespace.display()
            ),
        })
    }

    /// この起動の、`serial` 枚目の図面の番号。
    #[must_use]
    pub fn id(&self, serial: u32) -> Id {
        Id {
            pid: self.pid,
            started: self.started,
            serial,
        }
    }

    /// プロセス番号が通じる範囲（パソコンの名前・`/etc/machine-id`・PID 名前空間）。
    ///
    /// ホームを共有する別のパソコンや、コンテナの中の ymcad は、`/proc` を見ても
    /// 動いているか分からない。1 つでも違えば「終わった」と決めつけない（名前の同じパソコンも、
    /// 複製して `machine-id` が同じパソコンもある）。
    ///
    /// PID 名前空間の番号は、コンテナの作り直しや WSL の再起動でも変わる。同じパソコンの前の
    /// 起動のものが「違う」になるが、消さない側なのでそのままにする。
    #[must_use]
    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// `id` を書いた ymcad がここで動いているか。調べられないときは、動いているとみなす。
    #[must_use]
    pub fn is_running(&self, id: Id) -> bool {
        start_time(&self.proc, id.pid).map_or(true, |started| started == Some(id.started))
    }
}

/// 元の値に戻せない短い値にする（64 ビットの FNV-1a）。
///
/// `machine-id` はそのパソコンだけの番号で、そのままよそへ書かないことになっている
/// （`man machine-id`）。同じなら同じ値になれば足りる。標準の `DefaultHasher` は Rust の版で
/// 変わりうるので使わない（ymcad を新しくしただけで、別のパソコンに見えてしまう）。
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// プロセス `pid` の開始時刻。いなければ `None`（終わって片付けを待つだけのゾンビも含む）。
fn start_time(proc: &Path, pid: u32) -> io::Result<Option<u64>> {
    let stat = match std::fs::read(proc.join(format!("{pid}/stat"))) {
        Ok(stat) => stat,
        // 開いてから読むまでの間に終わると `ESRCH` になる。
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ESRCH) => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    // 2 番目の項目（名前）は括弧で囲まれ、空白も括弧も入りうる。最後の `)` の後ろから数える。
    let stat = String::from_utf8_lossy(&stat);
    let mut fields = stat
        .rsplit_once(')')
        .map_or("", |(_, rest)| rest)
        .split_whitespace();
    let state = fields.next();
    // 3 番目（状態）を読んだ後なので、22 番目は 18 個飛ばした先。
    let started = fields.nth(18).and_then(|f| f.parse().ok());
    match (state, started) {
        (Some("Z" | "X"), _) => Ok(None),
        (Some(_), Some(started)) => Ok(Some(started)),
        _ => Err(io::Error::from(io::ErrorKind::InvalidData)),
    }
}

/// 作り物の `/proc`。テストで、同じプロセスの中に別の起動を作るため。
#[cfg(test)]
pub struct FakeProc(crate::test_util::TempDir);

#[cfg(test)]
impl FakeProc {
    /// 1 台のパソコン。名前はどれも同じで、`machine-id` が違う。
    pub fn new() -> Self {
        let dir = crate::test_util::TempDir::new("proc");
        std::fs::create_dir_all(dir.join("sys/kernel")).expect("作れる");
        std::fs::write(dir.join("sys/kernel/hostname"), "pc\n").expect("書ける");
        std::fs::write(dir.join("machine-id"), dir.path().display().to_string()).expect("書ける");
        Self(dir)
    }

    /// プロセス `pid` を `started` に始める。
    pub fn start(&self, pid: u32, started: u64) -> Launch {
        self.set_stat(
            pid,
            &format!("{pid} (ymcad) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {started} 0 0\n"),
        );
        Launch::read(self.0.path(), &self.0.join("machine-id"), pid).expect("読める")
    }

    /// プロセス `pid` を終わらせる。
    pub fn stop(&self, pid: u32) {
        std::fs::remove_dir_all(self.0.join(&pid.to_string())).expect("消せる");
    }

    fn set_stat(&self, pid: u32, stat: &str) {
        let dir = self.0.join(&pid.to_string());
        std::fs::create_dir_all(&dir).expect("作れる");
        std::fs::write(dir.join("stat"), stat).expect("書ける");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_round_trip_and_others_are_ignored() {
        let id = FakeProc::new().start(100, 555).id(3);
        assert_eq!(id.to_string(), "100-555-3");
        let parse = |name: &str| Id::from_file_name(OsStr::new(name), "ymc");
        assert_eq!(parse("100-555-3.ymc"), Some(id));
        for other in [
            "100-555-3.info",
            "100-555-3",
            "100-555.ymc",
            "100-555-3-4.ymc",
            "+100-555-3.ymc",
            "0100-555-3.ymc",
            ".100-555-3.ymc.tmp-100-0",
            "図面.ymc",
            "backup-100-555-3.ymc",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    /// 番号が同じでも、開始時刻が違えば別のプロセス。
    #[test]
    fn a_reused_process_number_is_not_mistaken() {
        let proc = FakeProc::new();
        let me = proc.start(1, 1);
        let old = proc.start(100, 555).id(1);
        assert!(me.is_running(old));
        proc.stop(100);
        assert!(!me.is_running(old), "終わった");
        let new = proc.start(100, 999).id(1);
        assert!(!me.is_running(old), "番号だけ同じ別のプロセス");
        assert!(me.is_running(new));
    }

    /// 名前に空白や括弧があっても、項目を数え違えない。終わったゾンビは「いない」。
    #[test]
    fn odd_names_and_zombies() {
        let proc = FakeProc::new();
        let me = proc.start(1, 1);
        let id = proc.start(100, 555).id(1);
        let rest = "1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 555 0 0";
        proc.set_stat(100, &format!("100 (a) R 9 (b c) S {rest}"));
        assert!(me.is_running(id));
        proc.set_stat(100, &format!("100 (ymcad) Z {rest}"));
        assert!(!me.is_running(id), "ゾンビ");
    }

    /// 調べられなければ、動いているとみなす（出さない・消さない側に倒す）。
    #[test]
    fn when_in_doubt_it_is_running() {
        let proc = FakeProc::new();
        let me = proc.start(1, 1);
        let id = proc.start(100, 555).id(1);
        proc.set_stat(100, "読めない内容");
        assert!(me.is_running(id));
    }

    /// 名前と `machine-id` のどちらかが違えば、別のパソコン。
    #[test]
    fn machines_are_told_apart() {
        let proc = FakeProc::new();
        let machine = || proc.start(1, 1).machine().to_owned();
        let here = machine();
        assert_eq!(machine(), here);
        assert_ne!(FakeProc::new().start(1, 1).machine(), here, "名前は同じ");
        std::fs::write(proc.0.join("sys/kernel/hostname"), "other\n").expect("書ける");
        assert_ne!(machine(), here, "machine-id は同じ");
    }

    /// `machine-id` は書かない。残す値は、ymcad の版が変わっても同じ。
    #[test]
    fn the_machine_id_is_not_written_as_is() {
        let proc = FakeProc::new();
        std::fs::write(proc.0.join("machine-id"), "foobar\n").expect("書ける");
        let machine = proc.start(1, 1).machine().to_owned();
        assert!(!machine.contains("foobar"), "{machine}");
        assert!(machine.contains("85944171f73967e8"), "{machine}");
    }

    /// 本物の `/proc` で、自分と子プロセスを見分けられる。
    #[test]
    fn real_processes() {
        let me = Launch::current().expect("読める");
        assert!(me.is_running(me.id(1)));
        assert_ne!(me.machine().trim(), "");
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("起動できる");
        let machine_id = Path::new("/etc/machine-id");
        let other = Launch::read(Path::new("/proc"), machine_id, child.id()).expect("読める");
        assert!(me.is_running(other.id(1)));
        assert_eq!(me.machine(), other.machine());
        child.kill().expect("止められる");
        // 親が `wait` するまではゾンビとして残る。それも「いない」。
        for _ in 0..200 {
            if !me.is_running(other.id(1)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!me.is_running(other.id(1)));
        child.wait().expect("待てる");
        assert!(!me.is_running(other.id(1)));
    }
}
