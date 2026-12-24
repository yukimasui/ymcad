//! 自動保存のファイルを書く・消すスレッド。
//!
//! 書き終えるまでの時間はディスクしだい（`sync_all` を待つ）なので、UI スレッドでは行わない。
//!
//! **1 本のスレッドが、頼まれた順に 1 つずつ片付ける。** 消すほうだけ UI スレッドで行うと、
//! 書いている途中のものが後から現れて、保存済みの図面の自動保存が残る。

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::thread::JoinHandle;

use super::launch::Id;
use super::snapshot::Snapshot;
use super::store::Place;

/// 頼むこと。
#[derive(Debug)]
pub enum Job {
    Write(Box<Snapshot>),
    /// 利用者が保存したか、捨てると決めた自動保存を消す。
    Remove(Id),
}

/// 書き込み 1 回の結果。失敗なら理由。
pub type Done = (Id, Result<(), String>);

/// 書き込みのスレッド。`Drop` で、頼んだ分が全部済むのを待つ。
#[derive(Debug)]
pub struct Worker {
    /// `None` は、もう頼まない。
    jobs: Option<mpsc::Sender<Job>>,
    done: mpsc::Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// スレッドを始める。
    ///
    /// # Errors
    ///
    /// スレッドを作れないとき。
    pub fn spawn(place: Place) -> io::Result<Self> {
        let (jobs, inbox) = mpsc::channel();
        let (outbox, done) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("autosave".to_owned())
            .spawn(move || run(&place, &inbox, &outbox))?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }

    /// 頼む。すぐ戻る。
    pub fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // 受け手がいないのはスレッドが終わったときだけ。`try_done` が `Err` を返して分かる。
            let _ = jobs.send(job);
        }
    }

    /// 届いている結果を 1 つ取り出す。
    ///
    /// # Errors
    ///
    /// スレッドが終わっていて、もう届かない。
    pub fn try_done(&self) -> Result<Option<Done>, mpsc::RecvError> {
        match self.done.try_recv() {
            Ok(done) => Ok(Some(done)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(mpsc::RecvError),
        }
    }

    /// 頼んだ分が全部済むのを待つ。
    pub fn finish(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.finish();
    }
}

fn run(place: &Place, inbox: &mpsc::Receiver<Job>, outbox: &mpsc::Sender<Done>) {
    for job in inbox {
        match job {
            Job::Write(snapshot) => {
                let id = snapshot.id;
                // panic しても、次からの自動保存は続ける。
                let result = catch_unwind(AssertUnwindSafe(|| snapshot.store(place)))
                    .unwrap_or_else(|_| Err("自動保存の処理が中断しました".to_owned()));
                // 結果を待たずに終わるときは受け手がいない。
                let _ = outbox.send((id, result));
            }
            // 消せなくても困らない。次の起動で「保存せずに終わった図面」としてまた聞くだけ。
            Job::Remove(id) => drop(place.remove(id)),
        }
    }
}
