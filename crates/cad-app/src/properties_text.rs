//! プロパティパネルの、文字の中身の欄と揃え（Issue #10、ADR-0058）。中身の欄は、寸法に出す文字にも使う。
//!
//! 数値の項目は、ほかの図形と同じく `properties_panel.rs` が出す。
//!
//! # 中身の欄
//!
//! キーは打つ画面（`text_editor.rs`）と同じで、`Enter` で確定、`Shift+Enter` で改行、`Esc` で取り消し。
//! 変換中の `Enter`・`Esc` は IME のもの。確定は 1 回だけで、`ReplaceGeometries` を 1 つ返す
//! （ADR-0041）。欄から離れたとき・選択が変わったとき・保存や終了の前にも確定し、打った文字が
//! 黙って消えないようにする。確定できないときは値を戻し、理由を欄の下に出す。

use cad_core::command::ReplaceGeometries;
use cad_core::{Command, Document, EntityId, Geometry};

use crate::properties_edit::reason;
use crate::properties_panel::{EDIT_COMMAND, STALE_NOTE};
use crate::text_editor::{self, HeldKey, Ime, Then};

/// 値がそろっていないときに、欄に出す文字。
pub const MIXED: &str = "（複数）";

/// 寸法の中身の欄の下に出す、値の入れ方。
const VALUE_NOTE: &str = "<> の所に測った値が入る（例: 4-<>）。空なら値だけ";

/// 欄に出す中身。中身の無い図形なら `None`。寸法で空なのは、測った値をそのまま出すもの。
pub fn content(geom: &Geometry) -> Option<&str> {
    match geom {
        Geometry::Text(t) => Some(&t.content),
        Geometry::Dimension(d) => Some(d.text.as_deref().unwrap_or_default()),
        _ => None,
    }
}

fn set_content(geom: &mut Geometry, content: &str) {
    match geom {
        Geometry::Text(t) => content.clone_into(&mut t.content),
        Geometry::Dimension(d) => d.text = Some(content.to_owned()).filter(|t| !t.is_empty()),
        _ => {}
    }
}

/// `ids` のうち `value` のある図形の全部で同じなら、その値。
pub fn common<'a, T: PartialEq>(
    doc: &'a Document,
    ids: &'a [EntityId],
    value: impl Fn(&'a Geometry) -> Option<T>,
) -> Option<T> {
    let entities = ids.iter().filter_map(|id| doc.entities().get(*id));
    let mut values = entities.filter_map(|e| value(&e.geom));
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

/// `ids` の図形を `change` で変えるコマンド。変わるものが無ければ `None`。
///
/// # Errors
///
/// どれか 1 つでも図形として成り立たなければ、画面に出す理由。どれも変えない。
pub fn change_all(
    doc: &Document,
    ids: &[EntityId],
    change: impl Fn(&mut Geometry),
) -> Result<Option<Box<dyn Command>>, String> {
    let mut replacements = Vec::new();
    for id in ids {
        let Some(entity) = doc.entities().get(*id) else {
            continue;
        };
        let mut geom = entity.geom.clone();
        change(&mut geom);
        if geom != entity.geom {
            geom.validate().map_err(|e| reason(&e))?;
            replacements.push((*id, geom));
        }
    }
    if replacements.is_empty() {
        return Ok(None);
    }
    let command = ReplaceGeometries::new(EDIT_COMMAND, replacements);
    Ok(Some(Box::new(command)))
}

/// 打ちかけの中身。欄にフォーカスがある間だけある。
#[derive(Debug)]
struct Draft {
    /// 打ち始めたときに選んでいた文字。確定先はいまの選択ではなくこれ。
    ids: Vec<EntityId>,
    revision: u64,
    original: String,
    text: String,
    is_composing: bool,
}

/// 中身の欄の状態。
#[derive(Debug, Default)]
pub struct ContentField {
    draft: Option<Draft>,
    /// 確定できなかった理由と、それを出す選択・図面の版番号。
    note: Option<(Vec<EntityId>, u64, String)>,
    held: HeldKey,
}

impl ContentField {
    /// 打ちかけの中身と理由を捨てる（図面が入れ替わったとき）。
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// フレームの最初に呼ぶ。欄を閉じたキーを押し続けても、コマンドラインに届かないようにする。
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.held.ignore_repeats(ctx);
    }

    /// 図形は変わらず、版番号だけが進んだ（`PropertiesPanel::follow_revision`）。
    pub fn follow_revision(&mut self, before: u64, now: u64) {
        if let Some(d) = self.draft.as_mut().filter(|d| d.revision == before) {
            d.revision = now;
        }
    }

    /// 変換中か。
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.is_composing)
    }

    /// 打ちかけの中身を確定する。変わっていなければ `None`。
    #[must_use]
    pub fn commit(&mut self, doc: &Document) -> Option<Box<dyn Command>> {
        let draft = self.draft.take()?;
        if draft.text == draft.original {
            return None;
        }
        let result = if draft.revision == doc.revision() {
            // 打つ画面と同じく、見えない末尾の空白と改行は落とす。
            let content = draft.text.trim_end();
            change_all(doc, &draft.ids, |g| set_content(g, content))
        } else {
            Err(STALE_NOTE.to_owned())
        };
        result.unwrap_or_else(|why| {
            self.note = Some((draft.ids, doc.revision(), why));
            None
        })
    }

    /// 確定できなかった理由。
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        self.note.as_ref().map(|(_, _, why)| why.as_str())
    }

    /// 選択が `ids` でなくなっていたら、打ちかけの中身を元の選択に確定する。
    #[must_use]
    pub fn commit_if_left(
        &mut self,
        doc: &Document,
        ids: Option<&[EntityId]>,
    ) -> Option<Box<dyn Command>> {
        let stays = |d: &Draft| ids == Some(&d.ids[..]);
        if self.draft.as_ref().is_none_or(stays) {
            return None;
        }
        self.commit(doc)
    }

    /// 欄を描き、確定した変更を返す。
    #[must_use]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        ids: &[EntityId],
        editable: bool,
    ) -> Option<Box<dyn Command>> {
        let ctx = ui.ctx().clone();
        let id = egui::Id::new(("properties_content", ids));
        let shared = common(doc, ids, content);
        let mut then = Then::KeepTyping;
        if let Some(draft) = &mut self.draft {
            let ime = ctx.input_mut(|i| {
                i.events.iter_mut().for_each(text_editor::clean);
                Ime::read(&i.events, draft.is_composing)
            });
            draft.is_composing = ime.is_composing;
            if !ime.has_keys && ctx.memory(|m| m.has_focus(id)) {
                then = text_editor::take_keys(&ctx);
                self.held.hold(then);
            }
        }

        let original = shared.unwrap_or_default();
        let draft = self.draft.as_ref();
        let mut text = draft.map_or_else(|| original.to_owned(), |d| d.text.clone());
        let first = ids.first().and_then(|id| doc.entities().get(*id));
        let measured = first.and_then(|e| match &e.geom {
            Geometry::Dimension(d) => Some(d.value_text()),
            _ => None,
        });
        ui.add(egui::Label::new("中身").selectable(false));
        let hint = match &measured {
            _ if shared.is_none() => MIXED.to_owned(),
            Some(value) if ids.len() == 1 => format!("{value}（測った値）"),
            Some(_) => "測った値".to_owned(),
            None => String::new(),
        };
        let field = text_editor::multiline(&mut text, id)
            .hint_text(hint)
            .interactive(editable);
        let has_focus = egui::ScrollArea::vertical()
            .id_salt("properties_content_scroll")
            .max_height(text_editor::MAX_FIELD_HEIGHT)
            .show(ui, |ui| ui.add(field).has_focus())
            .inner;
        if editable {
            ui.weak(egui::RichText::new(text_editor::KEYS).small());
            if measured.is_some() {
                ui.weak(egui::RichText::new(VALUE_NOTE).small());
            }
        }

        if has_focus && self.draft.is_none() {
            self.note = None;
            // 前に開いたときに打った文字が、`Ctrl+Z` で出てこないようにする。
            if let Some(mut state) = egui::TextEdit::load_state(&ctx, id) {
                state.clear_undoer();
                state.store(&ctx, id);
            }
            self.draft = Some(Draft {
                ids: ids.to_vec(),
                revision: doc.revision(),
                original: original.to_owned(),
                text: String::new(),
                is_composing: false,
            });
        }
        if let Some(draft) = &mut self.draft {
            draft.text = text;
        }
        if then != Then::KeepTyping {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        let command = match then {
            Then::Discard => {
                self.draft = None;
                None
            }
            Then::KeepTyping if has_focus => None,
            Then::KeepTyping | Then::Confirm => self.commit(doc),
        };
        if let Some((for_ids, revision, why)) = &self.note {
            if for_ids == ids && *revision == doc.revision() {
                ui.colored_label(ui.visuals().error_fg_color, why);
            }
        }
        command
    }
}
