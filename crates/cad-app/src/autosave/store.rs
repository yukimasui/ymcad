//! 自動保存のファイル。図面 1 つにつき `<番号>.ymc` と `<番号>.info` を 1 組置く。
//!
//! `.ymc` は普通の図面なので、`.info` が壊れていても開ける。

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

use cad_core::{native, CadError, Document};

use super::launch::{Id, Launch};
use crate::baseline::{Baseline, Gone, Missing};
use crate::storage::Staged;

/// 図面のことを書いたファイルの拡張子。
const INFO_EXTENSION: &str = "info";
/// ファイルの権限。図面の中身と場所を、ほかの利用者に見せない（置き場所のディレクトリも 0700）。
const PRIVATE: u32 = 0o600;

/// 編集中だったコンポーネント。名前と、図面にどう入れたか。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Component {
    /// 編集を終えた形（`ENDCOMP` した後と同じ）。
    Finished(String),
    /// 編集を終えられず、配置が外れて、中身がばらの図形のまま。
    Loose(String),
    /// 編集を終えられず、配置が無い。中身がすべて消されていたので、ばらの図形も無い。
    Emptied(String),
}

/// `.info` の中身。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// 元のファイル。まだ保存したことの無い図面は `None`。
    pub source: Option<PathBuf>,
    /// 元のファイルを、開いた・保存したときの控え。
    pub baseline: Baseline,
    pub component: Option<Component>,
    /// 書いた ymcad が動いていた所（[`Launch::machine`]）。
    pub machine: String,
    /// 図面を写した時刻（UNIX 時刻の秒）。
    pub saved_at: u64,
}

impl Info {
    fn render(&self) -> String {
        let mut text =
            String::from("# ymcad の自動保存。図面の中身は、同じ名前の .ymc にあります。\n");
        let mut put = |name: &str, value: &[u8]| {
            text.push_str(&format!("{name} = {}\n", escape(value)));
        };
        if let Some(source) = &self.source {
            put("source", source.as_os_str().as_bytes());
        }
        if let Some(modified) = &self.baseline.modified {
            put("source_modified", modified.as_bytes());
        }
        // 無いことも書く。この項目を書かない版（ADR-0075 より前）のものと見分けるため。
        // 上書きするとただの線になるものがあれば、それだけを読まない版が「消えるものは無い」と思わないように、
        // 空の項目は書かない。
        let Missing { gone, drawn } = &self.baseline.missing;
        if let Some(list) = drawn {
            put("source_only_drawn", list.as_bytes());
        }
        match gone {
            Gone::Nothing if drawn.is_some() => {}
            Gone::Nothing => put("source_only", b""),
            Gone::Unread(list) => put("source_only", list.as_bytes()),
            Gone::Looks(list) => put("source_only_looks", list.as_bytes()),
            Gone::Both(list) => put("source_only_both", list.as_bytes()),
            Gone::Unknown => {}
        }
        match &self.component {
            Some(Component::Finished(name)) => put("component", name.as_bytes()),
            Some(Component::Loose(name)) => put("loose_component", name.as_bytes()),
            Some(Component::Emptied(name)) => put("emptied_component", name.as_bytes()),
            None => {}
        }
        // 必ずある項目を後ろに置く。途中で切れたファイルは、これが欠けるので読めない扱いになる
        // （切れた `source` を正しい場所と思うと、保存で別のファイルを書いてしまう）。
        put("machine", self.machine.as_bytes());
        put("saved_at", self.saved_at.to_string().as_bytes());
        text
    }

    /// 内容を読む。足りない・壊れているなら `None`。
    fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        if !text.ends_with('\n') {
            return None;
        }
        let mut source = None;
        let mut modified = None;
        let (mut gone, mut drawn) = (None, None);
        let mut component = None;
        let mut machine = None;
        let mut saved_at = None;
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (name, value) = line.split_once(" = ")?;
            let value = unescape(value)?;
            if name == "source" {
                let path = PathBuf::from(OsString::from_vec(value));
                // 相対パスは、いまの作業ディレクトリにある別のファイルを指してしまう。
                if !path.is_absolute() {
                    return None;
                }
                source = Some(path);
                continue;
            }
            let value = String::from_utf8(value).ok()?;
            match name {
                "source_modified" => modified = Some(value),
                "source_only" if value.is_empty() => gone = Some(Gone::Nothing),
                "source_only" => gone = Some(Gone::Unread(value)),
                "source_only_looks" => gone = Some(Gone::Looks(value)),
                "source_only_both" => gone = Some(Gone::Both(value)),
                "source_only_drawn" => drawn = Some(value),
                "component" => component = Some(Component::Finished(value)),
                "loose_component" => component = Some(Component::Loose(value)),
                "emptied_component" => component = Some(Component::Emptied(value)),
                "machine" => machine = Some(value),
                "saved_at" => saved_at = Some(value.parse().ok()?),
                // 新しい版が足した項目。
                _ => {}
            }
        }
        let gone = gone.unwrap_or(if drawn.is_some() {
            Gone::Nothing
        } else {
            Gone::Unknown
        });
        Some(Self {
            source,
            baseline: Baseline {
                modified,
                missing: Missing { gone, drawn },
            },
            component,
            machine: machine?,
            saved_at: saved_at?,
        })
    }
}

/// 1 行に書ける形にする。制御文字・`%`・UTF-8 でないバイトを `%XX` にし、[`unescape`] で元に戻る。
///
/// パスは 1 バイトでも違うと別のファイルになるので、表示用の文字列（`display`）では残さない。
fn escape(bytes: &[u8]) -> String {
    fn hex(out: &mut String, bytes: &[u8]) {
        for b in bytes {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    let mut out = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c == '%' || c.is_control() {
                hex(&mut out, c.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                out.push(c);
            }
        }
        hex(&mut out, chunk.invalid());
    }
    out
}

fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut parts = text.split('%');
    out.extend_from_slice(parts.next()?.as_bytes());
    for part in parts {
        let (hex, rest) = part.split_at_checked(2)?;
        out.push(u8::from_str_radix(hex, 16).ok()?);
        out.extend_from_slice(rest.as_bytes());
    }
    Some(out)
}

/// 読んだ図面と、壊れたところを直して開いたときの警告。
pub type Drawing = (Document, Vec<String>);

/// 図面として読む。壊れたファイルのせいで起動できなくならないよう、panic も理由として返す。
///
/// # Errors
///
/// 読めない理由。
pub fn read_drawing(bytes: &[u8]) -> Result<Drawing, String> {
    match std::panic::catch_unwind(|| native::read::read_with_warnings(bytes)) {
        Ok(Ok(drawing)) => Ok(drawing),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("内容を解釈できません".to_owned()),
    }
}

/// 前の起動が残した自動保存。
#[derive(Debug)]
pub struct Leftover {
    pub id: Id,
    /// 図面のこと。読めなければ `None`（元のファイルがどれだったか分からない）。
    pub info: Option<Info>,
    /// 自動保存した時刻（UNIX 時刻の秒）。
    pub saved_at: u64,
    /// 図形の数。図面を読めなければ、その理由。
    pub entities: Result<usize, String>,
    /// 書いた ymcad が終わったと言い切れるか。別のパソコンなどで書かれたものは、
    /// そちらで動いているかもしれない。
    pub ended: bool,
}

/// 自動保存の置き場所と、この起動の身元。
#[derive(Clone, Debug)]
pub struct Place {
    dir: PathBuf,
    launch: Launch,
}

impl Place {
    #[must_use]
    pub fn new(dir: PathBuf, launch: Launch) -> Self {
        Self { dir, launch }
    }

    #[must_use]
    pub fn launch(&self) -> &Launch {
        &self.launch
    }

    /// 自動保存を置くディレクトリ。
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, id: Id, extension: &str) -> PathBuf {
        self.dir.join(format!("{id}.{extension}"))
    }

    /// `path` が自動保存のファイルか。後で消すものなので、図面の保存先にしてはいけない。
    #[must_use]
    pub fn owns(&self, path: &Path) -> bool {
        // リンクを通って来ても見分ける。
        let real = |dir: &Path| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        path.file_name()
            .and_then(|name| Id::from_file_name(name, native::EXTENSION))
            .is_some()
            && path.parent().is_some_and(|p| real(p) == real(&self.dir))
    }

    /// この番号の自動保存がもうあるか。
    #[must_use]
    pub fn contains(&self, id: Id) -> bool {
        self.path(id, native::EXTENSION).exists()
    }

    /// 1 組を書く。前の内容は、新しい内容を書き終えるまで残る。
    ///
    /// # Errors
    ///
    /// ディレクトリを作れない、書けないとき。
    pub fn write(&self, id: Id, info: &Info, drawing: &[u8]) -> io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        // 両方を書き終えてから置き換える。1 つずつ済ませると、ディスクがほぼ一杯のとき、小さい
        // `.info` だけが新しくなり、復帰の窓に出る時刻より中身が古くなる。
        let text = info.render();
        let info = Staged::write(&self.path(id, INFO_EXTENSION), text.as_bytes(), PRIVATE)?;
        let drawing = Staged::write(&self.path(id, native::EXTENSION), drawing, PRIVATE)?;
        // `.info` が先。間で落ちて `.info` だけが残っても一覧には出ないが、
        // `.ymc` だけが残ると、元のファイルがどれだったか分からない。
        info.commit()?;
        drawing.commit()?;
        // 名前の付け替えもディスクへ届かせる（引き継ぎでは、この後に古いほうを消す）。
        // 対応しないファイルシステムもあるので、失敗しても書けたものとする。
        if let Ok(dir) = std::fs::File::open(&self.dir) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    /// 1 組を消す。もう無ければ何もしない。
    ///
    /// # Errors
    ///
    /// 消せないとき。
    pub fn remove(&self, id: Id) -> io::Result<()> {
        // `.ymc` が先。間で落ちて `.info` だけが残っても一覧には出ない。
        for extension in [native::EXTENSION, INFO_EXTENSION] {
            match std::fs::remove_file(self.path(id, extension)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        // 書いている途中で落ちて残った一時ファイル（名前は `Staged::write` が付ける）。
        let unfinished = format!(".{id}.");
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if entry
                .file_name()
                .as_bytes()
                .starts_with(unfinished.as_bytes())
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// 中身を読む。もう無ければ `None`（ほかの ymcad が開いたか、捨てた）。
    #[must_use]
    pub fn open(&self, id: Id) -> Option<Result<Drawing, String>> {
        match std::fs::read(self.path(id, native::EXTENSION)) {
            Ok(bytes) => Some(read_drawing(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(CadError::cannot_read(&e).to_string())),
        }
    }

    /// 書いた ymcad がもう動いていない自動保存を、新しい順に返す。何も消さない。
    ///
    /// 時刻は秒までなので、同じ秒に書かれたものどうしの順は決まっていない。
    ///
    /// # Errors
    ///
    /// 置き場所を読めないとき（無いのは「1 つも無い」）。
    pub fn leftovers(&self) -> io::Result<Vec<Leftover>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut found: Vec<Leftover> = entries
            .flatten()
            .filter_map(|e| Id::from_file_name(&e.file_name(), native::EXTENSION))
            .filter(|id| !self.launch.is_running(*id))
            .filter_map(|id| self.examine(id))
            .collect();
        found.sort_by_key(|l| std::cmp::Reverse(l.saved_at));
        Ok(found)
    }

    fn examine(&self, id: Id) -> Option<Leftover> {
        let drawing = self.path(id, native::EXTENSION);
        let info = std::fs::read(self.path(id, INFO_EXTENSION))
            .ok()
            .and_then(|bytes| Info::parse(&bytes));
        let written = || {
            let seconds = std::fs::metadata(&drawing).ok()?.mtime();
            u64::try_from(seconds).ok()
        };
        Some(Leftover {
            id,
            saved_at: info
                .as_ref()
                .map(|i| i.saved_at)
                .or_else(written)
                .unwrap_or(0),
            entities: self.open(id)?.map(|(doc, _)| doc.entities().len()),
            ended: info
                .as_ref()
                .is_some_and(|i| i.machine == self.launch.machine()),
            info,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::launch::FakeProc;
    use super::*;
    use crate::test_util::TempDir;

    fn info(source: Option<&[u8]>) -> Info {
        Info {
            source: source.map(|b| PathBuf::from(OsString::from_vec(b.to_vec()))),
            baseline: Baseline {
                modified: source.map(|_| "1.000000002".to_owned()),
                missing: Missing::default(),
            },
            component: None,
            machine: "pc pid:[1]".to_owned(),
            saved_at: 1_800_000_000,
        }
    }

    fn drawing(lines: u32) -> Vec<u8> {
        native::write::write_to_bytes(&crate::autosave::tests::drawing(lines))
    }

    /// パスは 1 バイトも変わらずに戻る（違えば、保存で別のファイルを書いてしまう）。
    #[test]
    fn info_round_trips_exactly() {
        let sources: [&[u8]; 6] = [
            "/home/u/図面/間取り 1.ymc".as_bytes(),
            b"/d/100%25 = x.ymc ",
            b"/d/\xff\xe3\x81.ymc",
            b"/d/a\nsaved_at = 3\r\t\x7f.ymc",
            b"/d/# = .ymc",
            "/d/\u{85}\u{2028}.ymc".as_bytes(),
        ];
        for source in sources {
            for (component, gone) in [
                (None, Gone::Nothing),
                (
                    Some(Component::Finished("窓\n = %".to_owned())),
                    Gone::Unread("文字 5・寸法 3".to_owned()),
                ),
                (Some(Component::Loose(String::new())), Gone::Unknown),
                (
                    Some(Component::Emptied("窓".to_owned())),
                    Gone::Unread("A\n = %".to_owned()),
                ),
                (None, Gone::Looks("厚み 1".to_owned())),
                (None, Gone::Both("文字 5・厚み 1".to_owned())),
            ] {
                let mut i = info(Some(source));
                i.component = component;
                for drawn in [None, Some("寸法 25・楕円 1".to_owned())] {
                    // 分からない控えには、線にしたものの数も無い。
                    if drawn.is_some() && gone == Gone::Unknown {
                        continue;
                    }
                    i.baseline.missing = Missing {
                        gone: gone.clone(),
                        drawn,
                    };
                    assert_eq!(Info::parse(i.render().as_bytes()), Some(i.clone()));
                }
            }
        }
        let untitled = info(None);
        assert_eq!(Info::parse(untitled.render().as_bytes()), Some(untitled));
    }

    /// 上書きするとただの線になるものしか無いときは、「消えるものは無い」と書かない。それを読まない前の版が、
    /// 聞かずに上書きしてしまう。
    #[test]
    fn what_becomes_plain_lines_is_not_written_as_nothing_missing() {
        let mut i = info(Some(b"/d/a.dxf"));
        let says_nothing = |i: &Info| i.render().lines().any(|l| l.starts_with("source_only ="));
        i.baseline.missing = Missing::default();
        assert!(says_nothing(&i));
        i.baseline.missing.drawn = Some("寸法 1".to_owned());
        assert!(!says_nothing(&i), "{}", i.render());
    }

    /// どこで切れていても、切れたパスを正しい場所だと思わない。
    #[test]
    fn a_truncated_or_broken_info_is_not_trusted() {
        let text = info(Some("/d/図面 1.ymc".as_bytes())).render();
        for end in 0..text.len() {
            assert_eq!(Info::parse(&text.as_bytes()[..end]), None, "{end}");
        }
        for (from, to) in [
            ("/d/", "d/"),
            ("saved_at = 1", "saved_at = x"),
            ("/d/", "%/"),
            ("/d/", "/%é/"),
        ] {
            assert!(text.contains(from));
            assert_eq!(Info::parse(text.replace(from, to).as_bytes()), None, "{to}");
        }
    }

    #[test]
    fn writing_and_removing_touch_only_that_pair() {
        let dir = TempDir::new("autosave_store");
        let proc = FakeProc::new();
        let place = Place::new(dir.join("a/autosave"), proc.start(1, 1));
        let other = Place::new(dir.join("a/autosave"), proc.start(11, 1));
        let (mine, theirs) = (place.launch().id(1), other.launch().id(1));
        place.write(mine, &info(None), &drawing(1)).expect("書ける");
        other
            .write(theirs, &info(None), &drawing(2))
            .expect("書ける");
        for (path, private) in [
            ("a/autosave", 0o700),
            ("a/autosave/1-1-1.ymc", 0o600),
            ("a/autosave/1-1-1.info", 0o600),
        ] {
            let mode = std::fs::metadata(dir.join(path)).expect("ある").mode();
            assert_eq!(mode & 0o777, private, "ほかの利用者に見せない: {path}");
        }
        // 書いている途中で落ちて残った一時ファイル。
        std::fs::write(dir.join("a/autosave/.1-1-1.ymc.tmp-1-0"), "x").expect("書ける");
        std::fs::write(dir.join("a/autosave/.11-1-1.ymc.tmp-11-0"), "x").expect("書ける");

        place.remove(mine).expect("消せる");
        place.remove(mine).expect("もう無くてもよい");
        let mut left: Vec<String> = std::fs::read_dir(dir.join("a/autosave"))
            .expect("読める")
            .map(|e| e.expect("読める").file_name().into_string().expect("文字"))
            .collect();
        left.sort();
        assert_eq!(
            left,
            [".11-1-1.ymc.tmp-11-0", "11-1-1.info", "11-1-1.ymc"],
            "ほかの起動のものは残る"
        );
    }

    /// 図面を書けなかったら、`.info` も前のまま（時刻だけが新しい組にならない）。
    #[test]
    fn a_failed_write_leaves_the_old_pair() {
        let dir = TempDir::new("autosave_pair");
        let place = Place::new(dir.path().to_path_buf(), FakeProc::new().start(1, 1));
        let id = place.launch().id(1);
        place.write(id, &info(None), &drawing(1)).expect("書ける");
        let before = std::fs::read(dir.join("1-1-1.info")).expect("ある");
        // `.ymc` だけを、書き込めない形にする（先の無いリンク）。
        std::fs::remove_file(dir.join("1-1-1.ymc")).expect("消せる");
        std::os::unix::fs::symlink("nai/x", dir.join("1-1-1.ymc")).expect("作れる");

        let mut newer = info(None);
        newer.saved_at += 60;
        assert!(place.write(id, &newer, &drawing(2)).is_err());
        assert_eq!(std::fs::read(dir.join("1-1-1.info")).expect("ある"), before);
        assert_eq!(
            std::fs::read_dir(dir.path()).expect("読める").count(),
            2,
            "書きかけを残さない"
        );
    }

    /// 利用者が保存先にしてはいけないのは、置き場所にある自動保存だけ。
    #[test]
    fn it_knows_which_files_it_may_delete() {
        let dir = TempDir::new("autosave_owns");
        let place = Place::new(dir.join("autosave"), FakeProc::new().start(1, 1));
        place
            .write(place.launch().id(1), &info(None), &drawing(1))
            .expect("書ける");
        std::os::unix::fs::symlink(dir.join("autosave"), dir.join("link")).expect("作れる");
        for (path, owned) in [
            ("autosave/1-1-1.ymc", true),
            ("autosave/100-5-1.ymc", true), // もう消えたもの
            ("link/1-1-1.ymc", true),
            ("autosave/図面.ymc", false),
            ("autosave/x/1-1-1.ymc", false),
            ("1-1-1.ymc", false),
        ] {
            assert_eq!(place.owns(&dir.join(path)), owned, "{path}");
        }
    }

    #[test]
    fn leftovers_are_those_whose_writer_is_gone() {
        let dir = TempDir::new("autosave_list");
        let proc = FakeProc::new();
        let me = proc.start(1, 1);
        let place = |launch: &Launch| Place::new(dir.path().to_path_buf(), launch.clone());
        assert!(place(&me).leftovers().expect("読める").is_empty());

        let (gone, running) = (proc.start(100, 5), proc.start(200, 5));
        for (launch, serial, lines, saved_at) in [
            (&me, 1, 1, 10),
            (&gone, 1, 2, 20),
            (&gone, 2, 3, 30),
            (&running, 1, 4, 40),
        ] {
            let mut i = info(None);
            i.saved_at = saved_at;
            i.machine = launch.machine().to_owned();
            place(launch)
                .write(launch.id(serial), &i, &drawing(lines))
                .expect("書ける");
        }
        proc.stop(100);
        std::fs::write(dir.join("メモ.ymc"), "利用者が置いたもの").expect("書ける");

        let found = place(&me).leftovers().expect("読める");
        let seen: Vec<_> = found
            .iter()
            .map(|l| (l.id.to_string(), l.entities.clone(), l.ended))
            .collect();
        assert_eq!(
            seen,
            [
                ("100-5-2".to_owned(), Ok(3), true),
                ("100-5-1".to_owned(), Ok(2), true),
            ],
            "新しい順。自分と、動いているものは出さない"
        );
    }

    /// 壊れていても一覧に出す（勝手に消さない）。別のパソコンのものは、終わったと決めつけない。
    #[test]
    fn broken_and_foreign_files_are_listed_with_what_is_known() {
        let dir = TempDir::new("autosave_broken");
        let proc = FakeProc::new();
        let place = Place::new(dir.path().to_path_buf(), proc.start(1, 1));
        let mut foreign = info(Some(b"/d/a.ymc"));
        foreign.machine = "other pid:[1]".to_owned();
        let gone = proc.start(100, 5);
        place
            .write(gone.id(1), &foreign, &drawing(1))
            .expect("書ける");
        place
            .write(gone.id(2), &info(None), b"YMCAD broken")
            .expect("書ける");
        place
            .write(gone.id(3), &info(Some(b"/d/c.ymc")), &drawing(3))
            .expect("書ける");
        std::fs::write(dir.join("100-5-3.info"), "source = /d/").expect("書ける");
        proc.stop(100);

        let found = place.leftovers().expect("読める");
        let by = |serial| {
            let id = gone.id(serial);
            found.iter().find(|l| l.id == id).expect("一覧に出る")
        };
        assert!(!by(1).ended, "別のパソコン");
        assert!(by(2).entities.is_err(), "図面が壊れている");
        assert_eq!((&by(3).info, &by(3).entities), (&None, &Ok(3)));
        assert!(by(3).saved_at > 1_700_000_000, "ファイルの更新時刻で代える");
        assert!(!by(3).ended, "どこで書かれたか分からない");
        assert_eq!(std::fs::read_dir(dir.path()).expect("読める").count(), 6);
    }

    #[test]
    fn an_unreadable_place_is_an_error_not_an_empty_list() {
        let dir = TempDir::new("autosave_notdir");
        std::fs::write(dir.join("file"), "").expect("書ける");
        let place = Place::new(dir.join("file"), FakeProc::new().start(1, 1));
        assert!(place.leftovers().is_err());
    }
}
