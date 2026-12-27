//! 編集中の図面を、編集を終えた形で書き出す。

use cad_core::command::AddEntities;
use cad_core::{Document, DocumentCopy, Entity};

use super::{EditSession, Unfinished, EXIT_COMMAND};

/// 書き出すための、いまの図面の写し。**ファイルへ書くものは、必ずこれを通す。**
///
/// 編集中の図面は、入口のインスタンスを外して、中身をばらの図形として置いた形をしている。
/// そのまま書くと、開き直したときに配置が無く、定義は編集する前のままで、図形だけが残る。
/// そこで、写しの上で編集を終えてから（`ENDCOMP` した後と同じ形で）書く。図面そのものは
/// 編集中のままで、履歴も版番号も変わらない。
///
/// 重いのは [`Self::finish`] と書き出しで、どちらも別のスレッドでできる。[`Self::new`] は写すだけ。
#[derive(Debug, Clone)]
pub struct ToSave {
    drawing: DocumentCopy,
    editing: Option<EditSession>,
    /// 図面に足して書く、描きかけの図形。
    drawn: Option<Entity>,
}

/// 書き出す図面。
#[derive(Debug)]
pub struct Finished {
    /// 書き出す中身。保存先は持たない。
    pub doc: Document,
    /// 編集中だったコンポーネント。編集していなければ `None`。
    pub edited: Option<Edited>,
}

/// 編集中に書き出したコンポーネント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// コンポーネントの名前。
    pub component: String,
    /// 編集を終えられなかった理由。このとき中身は、ばらの図形のまま書き出される。
    pub loose: Option<Unfinished>,
}

impl ToSave {
    /// いまの図面を写す。
    #[must_use]
    pub fn new(doc: &Document, editing: Option<&EditSession>) -> Self {
        Self {
            drawing: doc.copy(),
            editing: editing.cloned(),
            drawn: None,
        }
    }

    /// 描きかけの図形も、描き終えたものとして書く（自動保存だけ）。
    #[must_use]
    pub fn with_drawn(mut self, drawn: Option<Entity>) -> Self {
        self.drawn = drawn;
        self
    }

    /// 編集中なら、写しの上で編集を終える。終えられなければ、編集中の形のまま返す。
    #[must_use]
    pub fn finish(self) -> Finished {
        let mut doc = self.drawing.into_document();
        if let Some(drawn) = self.drawn {
            // 足せなくても、ほかの図形は書く。
            let _ = doc.apply(Box::new(AddEntities::one("POLYLINE", drawn)));
        }
        let edited = self.editing.map(|session| Edited {
            component: session.component(&doc).to_owned(),
            loose: session.finish(&mut doc).err(),
        });
        Finished { doc, edited }
    }
}

impl Edited {
    /// 編集を終えた形で保存した後の案内。終えられなかったら `None`。
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let name = &self.component;
        let note = || format!("編集中の「{name}」は、ファイルには編集を終えた形で書きました");
        self.loose.is_none().then(note)
    }

    /// 編集を終えられないまま保存した後の警告（「注意:」は付けない）。終えられたら `None`。
    #[must_use]
    pub fn warning_after_saving(&self) -> Option<String> {
        let name = &self.component;
        let once_reopened = self.loose.as_ref()?.once_reopened();
        Some(format!(
            "「{name}」の編集を終えられないまま保存しました。開き直すと{once_reopened}"
        ))
    }

    /// 編集を終えられないまま保存した後の、直し方。終えられたら `None`。
    #[must_use]
    pub fn fix_after_saving(&self) -> Option<String> {
        let loose = self.loose.as_ref()?;
        let fix = loose.fix();
        Some(format!(
            "{loose}。{fix} {EXIT_COMMAND} してから、保存し直してください"
        ))
    }

    /// 編集を終えられないまま保存しようとしているときの警告（終了などの前の確認に出す）。
    /// 終えられるなら `None`。
    #[must_use]
    pub fn warning_before_saving(&self) -> Option<String> {
        let name = &self.component;
        let loose = self.loose.as_ref()?;
        let (once_reopened, fix) = (loose.once_reopened(), loose.fix());
        Some(format!(
            "注意: 「{name}」の編集を終えられないまま保存すると、開き直したときに{once_reopened}\n\
             {loose}。配置を残すには、キャンセルして、{fix} {EXIT_COMMAND} してから、保存してください"
        ))
    }
}

#[cfg(test)]
mod tests {
    use cad_core::command::Command;
    use cad_core::command::{AddLayer, DefineComponent, DeleteLayer, InsertInstance};
    use cad_core::component::Placement;
    use cad_core::geom::{Line, Point2};
    use cad_core::native::write::write_to_bytes;
    use cad_core::{AciColor, Entity, Geometry, LayerId};

    use super::*;

    fn apply(doc: &mut Document, command: impl Command + 'static) {
        doc.apply(Box::new(command)).expect("適用できる");
    }

    /// レイヤ「通り芯」に「枠」を 1 つ置いた図面。現在レイヤは「壁」。
    fn drawing() -> Document {
        let mut doc = Document::new();
        for name in ["通り芯", "壁"] {
            apply(&mut doc, AddLayer::new(name, AciColor::RED));
        }
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        let contents = vec![Entity::new(Geometry::Line(line), LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "枠", Point2::ORIGIN, contents);
        apply(&mut doc, define);
        let frame = doc.definitions().by_name("枠").expect("ある");
        let layer = |name| doc.layers().by_name(name).expect("ある");
        let (axes, walls) = (layer("通り芯"), layer("壁"));
        let at = Placement::at(Point2::new(5.0, 5.0));
        apply(&mut doc, InsertInstance::new("INSERT", frame, at, axes));
        doc.set_current_layer(walls).expect("切り替えられる");
        doc
    }

    /// 編集していなければ、図面をそのまま書く。
    #[test]
    fn a_drawing_without_an_edit_is_written_as_it_is() {
        let doc = drawing();
        let finished = ToSave::new(&doc, None).finish();
        assert_eq!(finished.edited, None);
        assert_eq!(write_to_bytes(&finished.doc), write_to_bytes(&doc));
    }

    /// 写しは別のスレッドへ渡せ、そこで編集を終えても、図面を編集中のまま変えない。書くものは、
    /// 図面のほうで終えた後と同じ（元のレイヤが消えていて、現在レイヤに戻すときも）。
    #[test]
    fn an_edit_is_finished_on_the_copy_even_on_another_thread() {
        let mut doc = drawing();
        let instance = doc.entities().ids().next().expect("ある");
        let session = EditSession::enter(&mut doc, instance).expect("編集に入る");
        let axes = doc.layers().by_name("通り芯").expect("ある");
        apply(&mut doc, DeleteLayer::new(axes));
        let before = (doc.revision(), write_to_bytes(&doc));

        let to_save = ToSave::new(&doc, Some(&session));
        let on_another_thread = std::thread::spawn(move || {
            let finished = to_save.finish();
            (write_to_bytes(&finished.doc), finished.edited)
        });
        let (written, edited) = on_another_thread.join().expect("終わる");
        assert_eq!((doc.revision(), write_to_bytes(&doc)), before);

        session.finish(&mut doc).expect("終えられる");
        assert_eq!(written, write_to_bytes(&doc));
        let component = "枠".to_owned();
        let expected = Edited {
            component,
            loose: None,
        };
        assert_eq!(edited, Some(expected));
    }
}
