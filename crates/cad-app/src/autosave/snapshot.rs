//! 書き込む図面の写し。UI スレッドで作り、書き込みのスレッド（[`super::worker`]）へ渡す。
//!
//! `Document` はスレッドをまたがない。渡すのは `.ymc` のバイト列と、それに入らないことだけ。

use std::path::{Path, PathBuf};

use cad_core::command::{ExitDefinitionEdit, SetCurrentLayer};
use cad_core::component::Placement;
use cad_core::{native, Document, EntityId};

use super::clock;
use super::launch::Id;
use super::store::{read_drawing, Component, Info, Place};
use crate::editing::EditSession;

/// ある時点の図面。
#[derive(Debug)]
pub struct Snapshot {
    pub id: Id,
    /// 書き終えたら消す自動保存（復帰の窓で開いた、前の起動のもの）。
    pub replaces: Option<Id>,
    source: Option<PathBuf>,
    /// 元のファイルの更新時刻（`Autosave::base`）。
    source_modified: Option<String>,
    taken_at: u64,
    drawing: Vec<u8>,
    /// 図形の数。
    entities: usize,
    editing: Option<Unfinished>,
}

impl Snapshot {
    /// いまの図面を写す。
    #[must_use]
    pub fn take(
        id: Id,
        replaces: Option<Id>,
        source_modified: Option<String>,
        doc: &Document,
        editing: Option<&EditSession>,
    ) -> Self {
        Self {
            id,
            replaces,
            source: doc.path().map(Path::to_path_buf),
            source_modified,
            taken_at: clock::now(),
            drawing: native::write::write_to_bytes(doc),
            entities: doc.entities().len(),
            editing: editing.and_then(|session| Unfinished::new(doc, session)),
        }
    }

    /// 置き場所に書く。書けたら、引き継いだ自動保存を消す。
    ///
    /// **読み戻せないものは書かない。** 前に書いた自動保存を、開けない内容で上書きしないため。
    ///
    /// # Errors
    ///
    /// 書けなかった理由。前に書いた自動保存はそのまま残る。
    pub fn store(&self, place: &Place) -> Result<(), String> {
        let finished = self.editing.as_ref().and_then(|e| e.finish(self));
        let component = self.editing.as_ref().map(|e| {
            let name = e.component.clone();
            match finished {
                Some(_) => Component::Finished(name),
                None => Component::Loose(name),
            }
        });
        let drawing = match &finished {
            Some(drawing) => drawing,
            None => {
                read_back(&self.drawing, self.entities)?;
                &self.drawing
            }
        };
        let info = Info {
            source: self.source.clone(),
            source_modified: self.source_modified.clone(),
            component,
            machine: place.launch().machine().to_owned(),
            saved_at: self.taken_at,
        };
        place
            .write(self.id, &info, drawing)
            .map_err(|e| format!("{}: {e}", place.dir().display()))?;
        if let Some(old) = self.replaces {
            // 消せなくても困らない。次の起動でまた聞くだけ。
            let _ = place.remove(old);
        }
        Ok(())
    }
}

/// 書き出したバイト列を図面に戻す。図形の数が `entities` と違えば失敗にする。
fn read_back(drawing: &[u8], entities: usize) -> Result<Document, String> {
    let doc = read_drawing(drawing)?;
    if doc.entities().len() == entities {
        Ok(doc)
    } else {
        Err("書き出した内容から、図形が抜けています".to_owned())
    }
}

/// 編集を終えていないコンポーネント。
///
/// 編集中の図面は、配置を外して中身をばらの図形として置いた形をしている（`editing.rs`）。
/// そのまま残すと、開き直したときに配置が無くなり、定義は編集する前のまま、図形だけが
/// ばらばらに残る。そこで、写しの上で編集を終えてから書く（`ENDCOMP` した後と同じ形になる）。
#[derive(Debug)]
struct Unfinished {
    component: String,
    placement: Placement,
    /// 中身になる図形。図面の先頭から何番目か。
    members: Vec<usize>,
    /// それぞれの、元の定義での添字。
    origins: Vec<Option<usize>>,
    /// 現在レイヤの名前。終えたときに配置を置くレイヤで、`.ymc` には入らない。
    layer: String,
}

impl Unfinished {
    fn new(doc: &Document, session: &EditSession) -> Option<Self> {
        let (members, origins) = session.members(doc);
        let ids: Vec<EntityId> = doc.entities().ids().collect();
        let layers = doc.layers();
        Some(Self {
            component: doc.definitions().get(session.definition())?.name.clone(),
            placement: session.placement(),
            // `ids` はスロット番号の昇順。
            members: members
                .iter()
                .map(|id| ids.binary_search(id).ok())
                .collect::<Option<_>>()?,
            origins,
            layer: layers.get(layers.current())?.name.clone(),
        })
    }

    /// 編集を終えた形のバイト列。終えられなければ `None`（中身が 1 つも無い、自分自身を
    /// 含んでいるなど。`ENDCOMP` が断るのと同じ）。
    fn finish(&self, snapshot: &Snapshot) -> Option<Vec<u8>> {
        if self.members.is_empty() {
            return None;
        }
        // 読み戻した図面の並びは、書いた図面の並びと同じ。
        let mut doc = read_back(&snapshot.drawing, snapshot.entities).ok()?;
        let ids: Vec<EntityId> = doc.entities().ids().collect();
        let members = self
            .members
            .iter()
            .map(|i| ids.get(*i).copied())
            .collect::<Option<Vec<_>>>()?;
        let definition = doc.definitions().by_name(&self.component)?;
        let layer = doc.layers().by_name(&self.layer)?;
        doc.apply(Box::new(SetCurrentLayer::new(layer))).ok()?;
        doc.apply(Box::new(ExitDefinitionEdit::new(
            "AUTOSAVE",
            definition,
            self.placement,
            members,
            self.origins.clone(),
        )))
        .ok()?;
        let drawing = native::write::write_to_bytes(&doc);
        read_back(&drawing, doc.entities().len()).ok()?;
        Some(drawing)
    }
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
        let take = |lines| Snapshot::take(id, None, None, &drawing(lines), None);
        take(2).store(&place).expect("書ける");

        let mut broken = take(3);
        broken.drawing.truncate(broken.drawing.len() - 1);
        assert!(broken.store(&place).is_err());
        let mut missing = take(3);
        missing.drawing = take(1).drawing;
        assert!(missing.store(&place).is_err(), "図形が抜けている");

        let kept = place.open(id).expect("ある").expect("開ける");
        assert_eq!(kept.entities().len(), 2, "前に書いたものが残る");
    }
}
