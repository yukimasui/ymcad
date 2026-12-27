//! 書き込む図面の写し。UI スレッドで作り、書き込みのスレッド（[`super::worker`]）へ渡す。
//!
//! UI スレッドは写すだけ。`.ymc` にするのも、編集中のコンポーネントの編集を終えるのも
//! （[`ToSave`]）、書き込みのスレッドで行う。

use std::path::{Path, PathBuf};

use cad_core::{native, CadError, Document, Entity};

use super::launch::Id;
use super::store::{read_drawing, Component, Info, Place};
use crate::baseline::Baseline;
use crate::clock;
use crate::editing::{EditSession, ToSave, Unfinished};

/// ある時点の図面。
#[derive(Debug)]
pub struct Snapshot {
    pub id: Id,
    /// 書き終えたら消す自動保存（復帰の窓で開いた、前の起動のもの）。
    pub replaces: Option<Id>,
    source: Option<PathBuf>,
    baseline: Baseline,
    taken_at: u64,
    drawing: ToSave,
}

impl Snapshot {
    /// いまの図面を写す。
    #[must_use]
    pub fn take(
        id: Id,
        replaces: Option<Id>,
        doc: &Document,
        baseline: &Baseline,
        editing: Option<&EditSession>,
        drawn: Option<Entity>,
    ) -> Self {
        Self {
            id,
            replaces,
            source: doc.path().map(Path::to_path_buf),
            baseline: baseline.clone(),
            taken_at: clock::now(),
            drawing: ToSave::new(doc, editing).with_drawn(drawn),
        }
    }

    /// 置き場所に書く。書けたら、引き継いだ自動保存を消す。
    ///
    /// # Errors
    ///
    /// 書けなかった理由。前に書いた自動保存はそのまま残る。
    pub fn store(self, place: &Place) -> Result<(), String> {
        let finished = self.drawing.finish();
        let info = Info {
            source: self.source,
            baseline: self.baseline,
            component: finished.edited.map(|edited| match edited.loose {
                None => Component::Finished(edited.component),
                Some(Unfinished::Empty) => Component::Emptied(edited.component),
                Some(Unfinished::Refused(_)) => Component::Loose(edited.component),
            }),
            machine: place.launch().machine().to_owned(),
            saved_at: self.taken_at,
        };
        let drawing = native::write::write_to_bytes(&finished.doc);
        write_readable(
            place,
            self.id,
            &info,
            &drawing,
            finished.doc.entities().len(),
        )?;
        if let Some(old) = self.replaces {
            // 消せなくても困らない。次の起動でまた聞くだけ。
            let _ = place.remove(old);
        }
        Ok(())
    }
}

/// `drawing` を、図形が `entities` 個の図面として読み戻せることを確かめてから書く。
///
/// **読み戻せないものは書かない。** 前に書いた自動保存を、開けない内容で上書きしないため。
fn write_readable(
    place: &Place,
    id: Id,
    info: &Info,
    drawing: &[u8],
    entities: usize,
) -> Result<(), String> {
    let (doc, _) = read_drawing(drawing)?;
    if doc.entities().len() != entities {
        return Err("書き出した内容から、図形が抜けています".to_owned());
    }
    place
        .write(id, info, drawing)
        .map_err(|e| format!("{}: {}", place.dir().display(), CadError::cannot_write(&e)))
}

#[cfg(test)]
mod tests {
    use super::super::launch::FakeProc;
    use super::super::tests::drawing;
    use super::*;
    use crate::test_util::TempDir;

    /// 読み戻せないものは書かない。開けない内容で、前に書いたものを消さない。
    #[test]
    fn what_cannot_be_read_back_is_not_written() {
        let dir = TempDir::new("snapshot");
        let launch = FakeProc::new().start(100, 7);
        let id = launch.id(1);
        let place = Place::new(dir.path().to_path_buf(), launch);
        Snapshot::take(id, None, &drawing(2), &Baseline::default(), None, None)
            .store(&place)
            .expect("書ける");

        let info = Info {
            source: None,
            baseline: Baseline::default(),
            component: None,
            machine: place.launch().machine().to_owned(),
            saved_at: 0,
        };
        let three = native::write::write_to_bytes(&drawing(3));
        let cut = &three[..three.len() - 1];
        assert!(write_readable(&place, id, &info, cut, 3).is_err());
        assert!(
            write_readable(&place, id, &info, &three, 4).is_err(),
            "図形が抜けている"
        );

        let (kept, _) = place.open(id).expect("ある").expect("開ける");
        assert_eq!(kept.entities().len(), 2, "前に書いたものが残る");
    }
}
