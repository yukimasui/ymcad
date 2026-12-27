//! いつ書くか・いつ消すか。画面を通した確認は `app/behavior_tests/autosave.rs`。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, Geometry, LayerId};

use super::launch::FakeProc;
use super::store::Leftover;
use super::*;
use crate::test_util::{average_time, TempDir};

/// 線を `lines` 本引いた図面（保存していない）。
pub fn drawing(lines: u32) -> Document {
    let mut doc = Document::new();
    for _ in 0..lines {
        draw(&mut doc);
    }
    doc
}

/// 線を 1 本足す。
fn draw(doc: &mut Document) {
    draw_on(doc, LayerId::ZERO);
}

fn draw_on(doc: &mut Document, layer: LayerId) {
    let line = Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0));
    let entity = Entity::new(Geometry::Line(line), layer);
    doc.apply(Box::new(AddEntities::one("LINE", entity)))
        .expect("引ける");
}

/// 自動保存の置き場所と、そこで動いたことにする ymcad。
struct Desk {
    dir: TempDir,
    proc: FakeProc,
}

impl Desk {
    fn new() -> Self {
        Self {
            dir: TempDir::new("autosave"),
            proc: FakeProc::new(),
        }
    }

    /// プロセス番号 `pid` の ymcad を始める。
    fn start(&self, pid: u32) -> Autosave {
        let launch = Ok(self.proc.start(pid, 7));
        let (autosave, _, note) = Autosave::open(Some(self.dir.join("autosave")), launch);
        assert_eq!(note, None);
        autosave
    }

    /// `pid` を強制終了する。後片付けは何も走らない。
    fn kill(&self, pid: u32, autosave: Autosave) {
        self.proc.stop(pid);
        // 書いている途中のものはここで書き終わる（本物の強制終了では途中で止まる）。
        drop(autosave);
    }

    /// 置いてあるファイルの名前。
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.join("autosave"))
            .into_iter()
            .flatten()
            .map(|e| e.expect("読める").file_name().into_string().expect("文字"))
            .collect();
        names.sort();
        names
    }

    /// 次に始めた ymcad に見えるもの。
    fn leftovers(&self) -> Vec<Leftover> {
        let place = Place::new(self.dir.join("autosave"), self.proc.start(9_999, 7));
        place.leftovers().expect("読める")
    }

    /// 番号の自動保存に入っている図形の数。
    fn entities(&self, name: &str) -> usize {
        let bytes = std::fs::read(self.dir.join(&format!("autosave/{name}.ymc"))).expect("ある");
        let (doc, _) = store::read_drawing(&bytes).expect("開ける");
        doc.entities().len()
    }
}

/// `now` に 1 フレーム回し、書き終わるまで待つ。返すのは案内。
fn frame(autosave: &mut Autosave, doc: &Document, now: f64) -> Option<String> {
    let (note, _) = autosave.tick(doc, &Baseline::default(), None, now);
    let finished = autosave.wait_for_jobs(now);
    note.or(finished)
}

/// 変更して 5 秒落ち着くまで回す。
fn settle(autosave: &mut Autosave, doc: &Document, from: f64) {
    for step in 0..=5 {
        assert_eq!(frame(autosave, doc, from + f64::from(step)), None);
    }
}

#[test]
fn waits_for_the_drawing_to_settle() {
    let mut s = Schedule::default();
    assert_eq!(s.wait(1, 60.0, 0.0), Some(5.0));
    assert_eq!(s.wait(1, 60.0, 3.0), Some(2.0));
    assert_eq!(s.wait(2, 60.0, 4.0), Some(5.0), "変更したら数え直す");
    assert_eq!(s.wait(2, 60.0, 9.0), Some(0.0));
    s.start(2);
    assert_eq!(s.wait(2, 60.0, 9.0), Some(POLL_SECONDS), "書いている間");
    assert_eq!(s.finish(true, 60.0, 9.5), 0);
    assert_eq!(s.wait(2, 60.0, 100.0), None, "変わらなければ書かない");
    assert_eq!(s.wait(3, 60.0, 101.0), Some(5.0));
}

/// 描き続けていて落ち着かなくても、間隔ごとに書く。
#[test]
fn keeps_writing_while_changes_continue() {
    let mut s = Schedule::default();
    let mut written = Vec::new();
    for second in 0..200_u32 {
        let revision = u64::from(second);
        let now = f64::from(second);
        if s.wait(revision, 60.0, now) == Some(0.0) {
            written.push(second);
            s.start(revision);
            s.finish(true, 60.0, now);
        }
    }
    // 書き終えた後の最初の変更から 60 秒。
    assert_eq!(written, [60, 121, 182]);
}

/// 書けないときに、毎フレーム試し続けない。
#[test]
fn failures_wait_before_retrying() {
    let mut s = Schedule::default();
    s.wait(1, 60.0, 0.0);
    s.start(1);
    assert_eq!(s.finish(false, 60.0, 10.0), 1);
    s.hurry = true;
    assert_eq!(s.wait(1, 60.0, 10.0), Some(5.0), "急いでいても待つ");
    s.start(1);
    assert_eq!(s.finish(false, 60.0, 15.0), 2);
    assert_eq!(s.wait(2, 60.0, 16.0), Some(59.0));
    s.start(2);
    assert_eq!(s.finish(true, 60.0, 75.0), 0);
    assert_eq!(s.wait(3, 60.0, 76.0), Some(5.0), "書けたら元の調子に戻る");
}

#[test]
fn leaving_the_window_does_not_wait() {
    let mut s = Schedule::default();
    s.wait(1, 60.0, 0.0);
    s.hurry = true;
    assert_eq!(s.wait(1, 60.0, 0.25), Some(0.0));
    s.start(1);
    // 書いている間に、また変更して離れた。
    s.hurry = true;
    s.wait(2, 60.0, 0.5);
    s.finish(true, 60.0, 0.75);
    assert_eq!(s.wait(2, 60.0, 0.75), Some(0.0));
    s.start(2);
    s.finish(true, 60.0, 1.0);
    s.hurry = true;
    assert_eq!(s.wait(2, 60.0, 1.25), None, "書くものが無い");
    assert_eq!(s.wait(3, 60.0, 1.5), Some(5.0), "次の変更には残らない");
}

#[test]
fn a_change_is_written_after_five_seconds_and_removed_by_saving() {
    let desk = Desk::new();
    let mut autosave = desk.start(100);
    let mut doc = Document::new();
    settle(&mut autosave, &doc, 0.0);
    assert!(desk.files().is_empty(), "変えていない図面は書かない");

    draw(&mut doc);
    frame(&mut autosave, &doc, 10.0);
    frame(&mut autosave, &doc, 14.75);
    assert!(desk.files().is_empty(), "まだ落ち着いていない");
    frame(&mut autosave, &doc, 15.0);
    assert_eq!(desk.files(), ["100-7-1.info", "100-7-1.ymc"]);
    assert_eq!(desk.entities("100-7-1"), 1);

    // 同じ版は書き直さない（書いたら戻る印を付けておく）。
    let marked = desk.dir.join("autosave/100-7-1.ymc");
    std::fs::write(&marked, "印").expect("書ける");
    settle(&mut autosave, &doc, 100.0);
    assert_eq!(std::fs::read(&marked).expect("ある"), "印".as_bytes());
    draw(&mut doc);
    settle(&mut autosave, &doc, 200.0);
    assert_eq!(desk.entities("100-7-1"), 2, "変われば書く");

    doc.mark_saved(Some(desk.dir.join("a.ymc")));
    frame(&mut autosave, &doc, 300.0);
    assert!(desk.files().is_empty(), "保存したので要らない");

    // 保存した後の変更は、別の番号に書く。
    draw(&mut doc);
    settle(&mut autosave, &doc, 400.0);
    assert_eq!(desk.files(), ["100-7-2.info", "100-7-2.ymc"]);
}

/// 書いている途中で保存しても、書き終えたものが後から残らない。
#[test]
fn saving_while_writing_leaves_nothing_behind() {
    let desk = Desk::new();
    let mut autosave = desk.start(100);
    let mut doc = drawing(1);
    autosave.hurry();
    autosave.tick(&doc, &Baseline::default(), None, 0.0);
    doc.mark_saved(Some(desk.dir.join("a.ymc")));
    autosave.tick(&doc, &Baseline::default(), None, 0.25);
    autosave.wait_for_jobs(0.5);
    assert!(desk.files().is_empty());
}

/// 終わり方ごとの扱い。消すのは、保存したか「保存しない」を選んだときだけ。
#[test]
fn only_a_decided_exit_removes_it() {
    let desk = Desk::new();
    let written = |pid: u32| {
        let mut autosave = desk.start(pid);
        let mut doc = drawing(1);
        settle(&mut autosave, &doc, 0.0);
        draw(&mut doc);
        (autosave, doc)
    };

    let (mut autosave, doc) = written(100);
    assert_eq!(
        autosave.finish(&doc, &Baseline::default(), None, true),
        None
    );
    assert!(desk.files().is_empty(), "保存しないと決めた");

    let (mut autosave, mut doc) = written(200);
    doc.mark_saved(Some(desk.dir.join("a.ymc")));
    assert_eq!(
        autosave.finish(&doc, &Baseline::default(), None, false),
        None
    );
    assert!(desk.files().is_empty(), "保存した");

    let (mut autosave, doc) = written(300);
    assert_eq!(
        autosave.finish(&doc, &Baseline::default(), None, false),
        None
    );
    assert_eq!(
        desk.entities("300-7-1"),
        2,
        "決めていない。最後の変更まで残す"
    );

    let (autosave, _) = written(400);
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = autosave;
        std::panic::resume_unwind(Box::new("panic"));
    }));
    assert!(crashed.is_err());
    assert_eq!(
        desk.entities("400-7-1"),
        1,
        "panic では、最後に書いたものが残る"
    );
}

/// 同時に動いている ymcad のものは、出さない・消さない。終わったものだけを出す。
#[test]
fn running_ones_are_left_alone() {
    let desk = Desk::new();
    let (mut a, mut b) = (desk.start(100), desk.start(200));
    let (mut doc_a, doc_b) = (drawing(1), drawing(2));
    settle(&mut a, &doc_a, 0.0);
    settle(&mut b, &doc_b, 0.0);
    assert!(desk.leftovers().is_empty(), "どちらも動いている");

    doc_a.mark_saved(Some(desk.dir.join("a.ymc")));
    frame(&mut a, &doc_a, 10.0);
    assert_eq!(a.finish(&doc_a, &Baseline::default(), None, true), None);
    assert_eq!(desk.files(), ["200-7-1.info", "200-7-1.ymc"]);

    desk.kill(200, b);
    let found = desk.leftovers();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].entities, Ok(2));
    assert!(found[0].ended);
}

/// 保存したのと同じフレームでまた変えても、前の自動保存に次の保存先が付かない。
#[test]
fn a_change_right_after_saving_starts_a_new_one() {
    let desk = Desk::new();
    let mut autosave = desk.start(100);
    let mut doc = drawing(1);
    settle(&mut autosave, &doc, 0.0);
    doc.mark_saved(Some(desk.dir.join("a.ymc")));
    autosave.discard();
    draw(&mut doc);
    frame(&mut autosave, &doc, 10.0);
    assert!(desk.files().is_empty(), "保存する前の自動保存は残さない");
    settle(&mut autosave, &doc, 10.0);
    assert_eq!(desk.files(), ["100-7-2.info", "100-7-2.ymc"]);
}

/// 1 万図形・1000 レイヤでも、操作を止めるのは写しを作る間だけで、1 フレーム（16ms）に収まる。
/// `.ymc` にするのとディスクの仕事は別のスレッド。
#[test]
fn taking_a_snapshot_of_a_large_drawing_fits_in_a_frame() {
    let mut doc = Document::new();
    for n in 0..1_000 {
        let layer = AddLayer::new(format!("{n} 階"), AciColor::RED);
        doc.apply(Box::new(layer)).expect("足せる");
    }
    let layers: Vec<LayerId> = doc.layers().iter().map(|(id, _)| id).collect();
    for n in 0..10_000 {
        draw_on(&mut doc, layers[n % layers.len()]);
    }
    let id = FakeProc::new().start(100, 7).id(1);
    let avg = average_time(20, || {
        drop(Snapshot::take(
            id,
            None,
            &doc,
            &Baseline::default(),
            None,
            None,
        ))
    });
    println!("snapshot of 10,000 entities: {avg:?}");
    assert!(avg.as_millis() < 16, "{avg:?}");
}

/// 開いた自動保存は、自分のものとして書き終えるまで消さない。
#[test]
fn the_old_one_is_kept_until_the_new_one_is_written() {
    let desk = Desk::new();
    let mut crashed = desk.start(100);
    settle(&mut crashed, &drawing(3), 0.0);
    let old = crashed.place.as_ref().expect("ある").launch().id(1);
    desk.kill(100, crashed);

    // 書けないようにしておく（書く先の名前のディレクトリがある）。
    let blocker = desk.dir.join("autosave/200-7-1.info");
    std::fs::create_dir_all(blocker.join("x")).expect("作れる");
    let mut autosave = desk.start(200);
    // 切っていても、引き継ぎだけは書く。
    autosave.on = false;
    let doc = desk
        .leftovers()
        .first()
        .and_then(|l| autosave.place.as_ref()?.open(l.id))
        .expect("ある");
    let (mut doc, _) = doc.expect("開ける");
    doc.mark_unsaved(None);
    autosave.take_over(Inherited(Some(old)));
    frame(&mut autosave, &doc, 0.0);
    assert_eq!(desk.entities("100-7-1"), 3, "書けていないので残す");

    std::fs::remove_dir_all(&blocker).expect("消せる");
    settle(&mut autosave, &doc, 1.0);
    assert_eq!(desk.files(), ["200-7-1.info", "200-7-1.ymc"], "引き継いだ");
    assert_eq!(desk.entities("200-7-1"), 3);

    draw(&mut doc);
    settle(&mut autosave, &doc, 100.0);
    assert_eq!(
        desk.entities("200-7-1"),
        3,
        "切ってあるので、この先は書かない"
    );
}

/// 引き継ぎを書き終える前に保存したら、古いほうも要らない。
#[test]
fn saving_a_reopened_drawing_removes_the_old_one_too() {
    let desk = Desk::new();
    let mut crashed = desk.start(100);
    let mut doc = drawing(3);
    settle(&mut crashed, &doc, 0.0);
    let old = crashed.place.as_ref().expect("ある").launch().id(1);
    desk.kill(100, crashed);

    let mut autosave = desk.start(200);
    autosave.take_over(Inherited(Some(old)));
    doc.mark_saved(Some(desk.dir.join("a.ymc")));
    frame(&mut autosave, &doc, 0.0);
    assert!(desk.files().is_empty());
}

/// 書けなくても止まらない。1 回だけの失敗は黙り、続いたら 1 回だけ伝える。
#[test]
fn repeated_failures_are_told_once_and_the_last_good_one_stays() {
    let desk = Desk::new();
    let mut autosave = desk.start(100);
    let mut doc = drawing(1);
    settle(&mut autosave, &doc, 0.0);

    let info = desk.dir.join("autosave/100-7-1.info");
    let block = || {
        std::fs::remove_file(&info).expect("消せる");
        std::fs::create_dir_all(info.join("x")).expect("作れる");
    };
    let run = |autosave: &mut Autosave, doc: &Document, from: u32| -> Vec<(u32, String)> {
        (from..from + 300)
            .filter_map(|t| frame(autosave, doc, f64::from(t)).map(|note| (t, note)))
            .collect()
    };
    block();
    draw(&mut doc);
    let notes = run(&mut autosave, &doc, 100);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, 110, "5 秒で 1 回目、その 5 秒後の 2 回目");
    assert!(notes[0].1.contains("自動保存できません"), "{notes:?}");
    let place = desk.dir.join("autosave").display().to_string();
    assert!(notes[0].1.contains(&place), "どこに書けないか: {notes:?}");
    assert!(notes[0].1.contains("Ctrl+S"), "{notes:?}");
    assert!(!notes[0].1.contains("os error"), "日本語で: {notes:?}");
    assert_eq!(desk.entities("100-7-1"), 1, "前に書いたものは残る");

    std::fs::remove_dir_all(&info).expect("消せる");
    assert!(run(&mut autosave, &doc, 400).is_empty());
    assert_eq!(desk.entities("100-7-1"), 2, "書けるようになったら続ける");
    block();
    draw(&mut doc);
    assert_eq!(run(&mut autosave, &doc, 700).len(), 1, "また続いたら伝える");
}

#[test]
fn nothing_is_written_when_turned_off_or_without_a_place() {
    let desk = Desk::new();
    let doc = drawing(1);
    let mut autosave = desk.start(100);
    autosave.configure(&Settings {
        autosave: false,
        ..Settings::default()
    });
    settle(&mut autosave, &doc, 0.0);
    assert_eq!(
        autosave.finish(&doc, &Baseline::default(), None, false),
        None
    );
    let mut nowhere = Autosave::default();
    settle(&mut nowhere, &doc, 0.0);
    assert_eq!(
        nowhere.finish(&doc, &Baseline::default(), None, false),
        None
    );
    assert!(desk.files().is_empty());
}

/// 設定の間隔が効く。
#[test]
fn the_interval_comes_from_the_settings() {
    let desk = Desk::new();
    let mut autosave = desk.start(100);
    autosave.configure(&Settings {
        autosave_interval: 10.0,
        ..Settings::default()
    });
    let mut doc = Document::new();
    for second in 0..=10 {
        assert!(desk.files().is_empty(), "{second}");
        draw(&mut doc);
        frame(&mut autosave, &doc, f64::from(second));
    }
    assert_eq!(
        desk.entities("100-7-1"),
        11,
        "変更が続いていても 10 秒で書く"
    );
}

/// プロセス番号と開始時刻が、前にパソコンを起動したときの ymcad と偶然同じでも、上書きしない。
#[test]
fn a_file_with_the_same_number_is_not_overwritten() {
    let desk = Desk::new();
    let mut before = desk.start(100);
    settle(&mut before, &drawing(5), 0.0);
    drop(before);

    let mut autosave = desk.start(100);
    settle(&mut autosave, &drawing(1), 0.0);
    assert_eq!(desk.entities("100-7-1"), 5, "前のもの");
    assert_eq!(desk.entities("100-7-2"), 1);
}

/// `/proc` が読めない所では、ほかの ymcad と見分けられないので使わない。
#[test]
fn without_an_identity_it_is_not_used() {
    let desk = Desk::new();
    let error = Err(io::Error::from(io::ErrorKind::PermissionDenied));
    let (autosave, recovery, note) = Autosave::open(Some(desk.dir.join("autosave")), error);
    assert!(autosave.place().is_none());
    assert!(recovery.is_none());
    let expected = "自動保存は使えません（/proc: 読む権限がありません）";
    assert_eq!(note.as_deref(), Some(expected));
}
