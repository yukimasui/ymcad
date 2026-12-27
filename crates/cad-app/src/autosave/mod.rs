//! 自動保存と、保存せずに終わった図面の復帰（Issue #124、ADR-0063）。
//!
//! **元のファイルには書かない。** 保存していない変更の写しを、利用者のファイルとは別の場所
//! （[`crate::storage::Places::autosave`]）に置く。元のファイルが変わるのは、利用者が保存したときだけ。
//!
//! # 消すのは、利用者が決めた後だけ
//!
//! 残って困ることは無い（次の起動で聞くだけ）が、消えると作業を失う。消すのは次のときに限る。
//!
//! - 保存した
//! - 「保存しない」を選んで、図面を入れ替えたか終わった
//! - 復帰の窓で「捨てる」を確かめた
//! - 復帰の窓で開いたものを、この起動の自動保存として書き終えた
//!
//! 強制終了・panic・画面のサーバーとの切断では消さない。迷う所では、消さない・書かない・聞く。
//!
//! # 分け方
//!
//! - ここ … いつ書くか、いつ消すか
//! - [`snapshot`] … 書く図面の写し / [`worker`] … 書き込みのスレッド
//! - [`store`] … ファイルの形と一覧 / [`launch`] … 書いた ymcad が動いているか
//! - [`recovery`] … 起動したときの窓

mod launch;
mod recovery;
mod snapshot;
mod store;
mod worker;

use std::io;
use std::path::PathBuf;

use cad_core::{CadError, Document, Entity};

#[cfg(test)]
pub use launch::FakeProc;
pub use launch::{Id, Launch};
pub use recovery::{Choice, Recovery};
pub use store::Place;

use snapshot::Snapshot;
use worker::{Job, Worker};

use crate::baseline::Baseline;
use crate::editing::EditSession;
use crate::settings::Settings;

/// 最後の変更から、落ち着くのを待つ秒数。
const SETTLE_SECONDS: f64 = 5.0;
/// 書いている間、結果を見に起きる間隔（秒）。
const POLL_SECONDS: f64 = 0.25;

/// いつ書くか。時刻は秒で数える時計（egui の時刻）。
#[derive(Debug, Default)]
struct Schedule {
    /// 最後に見た版と、それを初めて見た時刻。
    seen: Option<(u64, f64)>,
    /// まだ書いていない変更のうち、最初のものを見た時刻。
    since: Option<f64>,
    /// 書いている最中の版。
    running: Option<u64>,
    /// 最後に書けた版。
    stored: Option<u64>,
    /// 続けて書けなかった回数と、次に試す時刻。
    failures: u32,
    retry: Option<f64>,
    /// 落ち着くのを待たずに書く。
    hurry: bool,
}

impl Schedule {
    /// `revision` の図面を書くまで待つ秒数。0 なら今すぐ。書くものが無ければ `None`。
    fn wait(&mut self, revision: u64, interval: f64, now: f64) -> Option<f64> {
        if self.running.is_some() {
            return Some(POLL_SECONDS);
        }
        if self.stored == Some(revision) {
            self.hurry = false;
            return None;
        }
        let changed = match self.seen {
            Some((seen, at)) if seen == revision => at,
            _ => now,
        };
        self.seen = Some((revision, changed));
        let since = *self.since.get_or_insert(changed);
        let due = match self.retry {
            Some(retry) => retry,
            None if self.hurry => now,
            None => (changed + SETTLE_SECONDS).min(since + interval),
        };
        Some((due - now).max(0.0))
    }

    /// `revision` を書き始めた。
    fn start(&mut self, revision: u64) {
        self.running = Some(revision);
        self.since = None;
        self.hurry = false;
    }

    /// 書き終えた。返すのは、続けて書けなかった回数。
    fn finish(&mut self, stored: bool, interval: f64, now: f64) -> u32 {
        let revision = self.running.take();
        if stored {
            self.stored = revision;
            self.failures = 0;
            self.retry = None;
        } else {
            self.failures += 1;
            // 1 回目はたまたまかもしれないので、すぐ試し直す。
            let wait = if self.failures == 1 {
                SETTLE_SECONDS
            } else {
                interval
            };
            self.retry = Some(now + wait);
        }
        self.failures
    }
}

/// 復帰の窓で開いた自動保存。自分のものとして書き終えたら消す。
///
/// まだ動いているかもしれない ymcad のものなら `None`（写すだけにして、消さない）。
#[derive(Clone, Copy, Debug)]
pub struct Inherited(Option<Id>);

/// いまの図面の自動保存。
#[derive(Debug)]
pub struct Autosave {
    /// `None` は、置き場所が無い（テストや、`HOME` が無いとき）。何も書かない。
    place: Option<Place>,
    /// 設定の `autosave` と `autosave_interval`。
    on: bool,
    interval: f64,
    worker: Option<Worker>,
    /// この起動で何枚目の図面か。保存するか入れ替えるたびに進める。
    serial: u32,
    /// いまの番号のファイルを書いたか（書き終えていないものも含む）。
    written: bool,
    /// 復帰の窓で開いた、前の起動の自動保存。いまの図面を自分の番号で書き終えたら消す。
    inherited: Option<Id>,
    /// 描きかけの図形。図面にはまだ無く、写しにだけ入れる。
    drawn: Option<Entity>,
    /// 書くものが変わるたびに進める番号と、最後に見た図面の版。
    changes: u64,
    revision: Option<u64>,
    schedule: Schedule,
}

impl Default for Autosave {
    fn default() -> Self {
        let settings = Settings::default();
        Self {
            place: None,
            on: settings.autosave,
            interval: settings.autosave_interval,
            worker: None,
            serial: 1,
            written: false,
            inherited: None,
            drawn: None,
            changes: 0,
            revision: None,
            schedule: Schedule::default(),
        }
    }
}

impl Autosave {
    /// `dir` に置く。前の起動が残したものがあれば、復帰の窓も返す。
    ///
    /// 最後の `Option` は、使えないときに履歴へ出す案内。
    #[must_use]
    pub fn open(
        dir: Option<PathBuf>,
        launch: io::Result<Launch>,
    ) -> (Self, Option<Recovery>, Option<String>) {
        let Some(dir) = dir else {
            return (Self::default(), None, None);
        };
        let launch = match launch {
            Ok(launch) => launch,
            Err(e) => {
                let note = format!(
                    "自動保存は使えません（/proc: {}）",
                    CadError::cannot_read(&e)
                );
                return (Self::default(), None, Some(note));
            }
        };
        let place = Place::new(dir.clone(), launch);
        let (recovery, note) = match place.leftovers() {
            Ok(found) => (Recovery::new(place.clone(), found), None),
            Err(e) => {
                let note = format!(
                    "前に自動保存した図面があるか確かめられません: {}: {}",
                    dir.display(),
                    CadError::cannot_read(&e)
                );
                (None, Some(note))
            }
        };
        let autosave = Self {
            place: Some(place),
            ..Self::default()
        };
        (autosave, recovery, note)
    }

    /// 設定を反映する。
    pub fn configure(&mut self, settings: &Settings) {
        self.on = settings.autosave;
        self.interval = settings.autosave_interval;
    }

    /// 自動保存をするか（設定の `autosave`）。
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// 変更が続いている間の間隔（設定の `autosave_interval`）。
    #[must_use]
    pub fn interval(&self) -> f64 {
        self.interval
    }

    /// 置き場所。使わないとき（`HOME` が無いなど）は `None`。
    #[must_use]
    pub fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    /// まだ書いていない変更を、落ち着くのを待たずに書く（ウィンドウから離れた・隠れた）。
    ///
    /// 隠れたウィンドウは描き直されず、[`Self::tick`] が呼ばれないことがある
    /// （Wayland で別のワークスペースへ移ったときなど）。
    pub fn hurry(&mut self) {
        self.schedule.hurry = true;
    }

    /// 描きかけの図形が、いまどうなっているか。[`Self::tick`] と [`Self::finish`] の前に毎回伝える。
    pub fn set_drawn(&mut self, drawn: Option<Entity>) {
        if self.drawn != drawn {
            self.drawn = drawn;
            self.changes += 1;
        }
    }

    /// 書くものの版。図面か描きかけの図形が変わると変わる。
    fn version(&mut self, doc: &Document) -> u64 {
        if self.revision != Some(doc.revision()) {
            self.revision = Some(doc.revision());
            self.changes += 1;
        }
        self.changes
    }

    /// ファイルに無いものがあるか。
    fn has_unsaved(&self, doc: &Document) -> bool {
        doc.is_dirty() || self.drawn.is_some()
    }

    /// 毎フレーム呼ぶ。書く時機なら図面を写し、書き込みのスレッドへ渡す。
    ///
    /// `baseline` は一緒に書いておく。ここでは元のファイルを調べ直さない。つながらない共有フォルダに
    /// あると、調べるだけで何分も返ってこないことがあり、自動保存まで止まってしまう。
    ///
    /// `now` は秒で数える時計。返すのは、続けて書けなかったときの案内（1 回だけ）と、
    /// 次に呼んでほしい秒数。
    pub fn tick(
        &mut self,
        doc: &Document,
        baseline: &Baseline,
        editing: Option<&EditSession>,
        now: f64,
    ) -> (Option<String>, Option<f64>) {
        let note = self.receive(now);
        if !self.has_unsaved(doc) {
            // 保存した（か、まだ何も変えていない、変えたのを取り消して保存したときの図面に戻った）。
            self.discard();
            return (note, None);
        }
        if !self.wants_to_write() {
            return (note, None);
        }
        let version = self.version(doc);
        let mut wait = self.schedule.wait(version, self.interval, now);
        if wait.is_some_and(|w| w <= 0.0) {
            self.write(doc, baseline, editing);
            wait = Some(POLL_SECONDS);
        }
        (note, wait)
    }

    /// 書いてよいか。自動保存を切っていても、復帰の窓で開いたものは引き継ぎ終えるまで書く
    /// （終えないと、前の起動のものを消せない）。
    fn wants_to_write(&self) -> bool {
        self.place.is_some() && (self.on || self.inherited.is_some())
    }

    fn write(&mut self, doc: &Document, baseline: &Baseline, editing: Option<&EditSession>) {
        let Some(place) = &self.place else {
            return;
        };
        // 前にパソコンを起動したときの ymcad と、プロセス番号も開始時刻も偶然同じことがありうる。
        // まだ書いていない番号のファイルがあれば、それは自分のものではないので上書きしない。
        while !self.written && place.contains(place.launch().id(self.serial)) {
            self.serial += 1;
        }
        let id = place.launch().id(self.serial);
        let drawn = self.drawn.clone();
        let snapshot = Snapshot::take(id, self.inherited, doc, baseline, editing, drawn);
        self.written = true;
        let version = self.version(doc);
        self.schedule.start(version);
        self.send(Job::Write(Box::new(snapshot)));
    }

    fn send(&mut self, job: Job) {
        let Some(place) = &self.place else {
            return;
        };
        if self.worker.is_none() {
            // 作れなければ `receive` が失敗として数え、次に書くときまた試す。
            self.worker = Worker::spawn(place.clone()).ok();
        }
        if let Some(worker) = &self.worker {
            worker.send(job);
        }
    }

    /// 書き込みの結果を受け取る。返すのは、続けて書けなかったときの案内（1 回だけ）。
    fn receive(&mut self, now: f64) -> Option<String> {
        let mut note = None;
        while let Some(worker) = &self.worker {
            let done = worker.try_done();
            match done {
                Ok(None) => return note,
                Ok(Some((id, result))) => note = self.settle(id, result, now).or(note),
                Err(_) => self.worker = None,
            }
        }
        if self.schedule.running.is_some() {
            // 書き込みのスレッドを作れなかったか、途中で終わった。
            let reason = Err("書き込みを始められません".to_owned());
            let id = self.place.as_ref()?.launch().id(self.serial);
            note = self.settle(id, reason, now).or(note);
        }
        note
    }

    fn settle(&mut self, id: Id, result: Result<(), String>, now: f64) -> Option<String> {
        // もう保存したか入れ替えた図面の結果は、いまの図面とは関係ない。
        if self.place.as_ref()?.launch().id(self.serial) != id {
            return None;
        }
        let failures = self.schedule.finish(result.is_ok(), self.interval, now);
        match result {
            Ok(()) => {
                // 書き終えたので、書き込みのスレッドが消した。
                self.inherited = None;
                None
            }
            // 1 回だけの失敗は言わない。続いたら 1 回だけ伝える（書けるようになるまで黙る）。
            Err(reason) => (failures == 2).then(|| {
                format!(
                    "自動保存できません: {reason}\n  \
                     作図は続けられますが、ymcad が急に終わると変更を失います。早めに保存してください（Ctrl+S）"
                )
            }),
        }
    }

    /// 復帰の窓で開いた自動保存を引き継ぐ。すぐに自分の番号で書き、書き終えたら古いほうを消す。
    ///
    /// 開いた直後に落ちても失わないように、書き終えるまでは古いほうを残す。
    pub fn take_over(&mut self, Inherited(old): Inherited) {
        self.inherited = old;
        self.hurry();
    }

    /// いまの図面の自動保存を消す。
    ///
    /// **呼んでよいのは、利用者が保存したか、保存しないと決めたか、取り消して保存したときの図面に戻った
    /// 後だけ**（ファイルに無い変更が残っていない）。保存した後は、すぐに呼ぶ。
    /// 同じフレームで続けて図面が変わると、[`Self::tick`] は保存したことに気づかない。
    pub fn discard(&mut self) {
        if let Some(old) = self.inherited.take() {
            self.send(Job::Remove(old));
        }
        if std::mem::take(&mut self.written) {
            if let Some(place) = &self.place {
                let id = place.launch().id(self.serial);
                self.send(Job::Remove(id));
            }
            self.serial += 1;
        }
        self.schedule = Schedule::default();
    }

    /// 終わるとき。頼んだ書き込みと削除が済むまで待つ。返すのは、書けなかったときの案内。
    ///
    /// `decided` … 利用者が終わってよいと決めた（変更があれば「保存しない」を選んだ）。
    /// 決めていない終わり方（Wayland のコンポジタとの切断）では、最後の変更まで書いて残す。
    ///
    /// X サーバーとの切断・panic・強制終了では呼ばれない（X では winit が panic する）。
    /// そのときは、最後に自動保存したものがそのまま残る。
    pub fn finish(
        &mut self,
        doc: &Document,
        baseline: &Baseline,
        editing: Option<&EditSession>,
        decided: bool,
    ) -> Option<String> {
        let version = self.version(doc);
        if decided || !self.has_unsaved(doc) {
            self.discard();
        } else if self.wants_to_write() && self.schedule.stored != Some(version) {
            self.write(doc, baseline, editing);
        }
        let mut worker = self.worker.take()?;
        worker.finish();
        let mut last = None;
        while let Ok(Some((_, result))) = worker.try_done() {
            last = result.err();
        }
        last.map(|reason| format!("自動保存できませんでした: {reason}"))
    }

    /// 頼んだ分が全部済むのを待って、結果を受け取る（テスト用）。
    #[cfg(test)]
    pub fn wait_for_jobs(&mut self, now: f64) -> Option<String> {
        let mut worker = self.worker.take()?;
        worker.finish();
        let mut note = None;
        while let Ok(Some((id, result))) = worker.try_done() {
            note = self.settle(id, result, now).or(note);
        }
        note
    }
}

#[cfg(test)]
mod tests;
