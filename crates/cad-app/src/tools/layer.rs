//! 図形を指してレイヤを操作するコマンド（LAYISO・LAYOFF・LAYLCK・LAYULK・LAYMCUR、ADR-0071）。
//!
//! どれも、先に選んである図形があればそれを使い、無ければ指してもらう。絞る前の表示を覚えるのは
//! `Session`（`session/layers.rs`）。

use std::collections::BTreeSet;

use cad_core::command::{LayerSwitch, SwitchLayers};
use cad_core::geom::Point2;
use cad_core::{Document, EntityId, LayerId};

use super::{EntityPreview, LockedShapes, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx};
use crate::selection::Selection;
use crate::unseen;

/// 選んだ図形のレイヤ。
pub fn layers_of(selection: &Selection, doc: &Document) -> BTreeSet<LayerId> {
    let entities = selection.iter().filter_map(|id| doc.entities().get(id));
    entities.map(|entity| entity.layer).collect()
}

fn layer_at(id: EntityId, doc: &Document) -> Option<LayerId> {
    doc.entities().get(id).map(|entity| entity.layer)
}

/// カーソルのそばに出す、指している図形のレイヤ。
fn pointed_layer(id: EntityId, doc: &Document) -> Option<String> {
    let layer = doc.layers().get(layer_at(id, doc)?)?;
    Some(format!("レイヤ「{}」", layer.name))
}

/// 図形を待っているときの、図形でない入力への答え。
fn not_a_shape(input: &StepInput) -> StepOutcome {
    StepOutcome::Reject(match input {
        StepInput::Word(word) => format!("不明なオプションです: {word}"),
        _ => "図形の上をクリックしてください".to_owned(),
    })
}

/// LAYISO。選んだ図形のレイヤだけを表示する。
#[derive(Debug, Default, Clone)]
pub struct IsolateTool {
    /// 絞っている間でも、元に戻さずにさらに絞るか（メニューから）。
    pub narrows: bool,
}

impl Tool for IsolateTool {
    fn name(&self) -> &'static str {
        "LAYISO"
    }

    fn prompt(&self) -> String {
        "残すレイヤの図形を選択 [前回の選択(P)/最後の図形(L)] (Enter で確定):".to_owned()
    }

    fn selection_prompt(&self) -> Option<String> {
        Some(self.prompt())
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn undoes_isolation(&self) -> bool {
        !self.narrows
    }

    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Also
    }

    fn selection_note(&self, ids: &[EntityId], doc: &Document) -> Option<String> {
        let layers: BTreeSet<_> = ids.iter().filter_map(|id| layer_at(*id, doc)).collect();
        Some(format!("レイヤ{}", unseen::names(doc, &layers)))
    }

    fn step(&mut self, _input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        StepOutcome::IsolateLayers(layers_of(ctx.selection, ctx.doc))
    }
}

/// [`SwitchTool`] のすること。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Hide,
    Lock,
    Unlock,
}

/// LAYOFF・LAYLCK・LAYULK。指した図形のレイヤを切り替える。続けて何枚でも。
#[derive(Debug, Clone)]
pub struct SwitchTool {
    action: Action,
}

impl SwitchTool {
    /// LAYOFF。
    #[must_use]
    pub fn hide() -> Self {
        Self {
            action: Action::Hide,
        }
    }

    /// LAYLCK。
    #[must_use]
    pub fn lock() -> Self {
        Self {
            action: Action::Lock,
        }
    }

    /// LAYULK。
    #[must_use]
    pub fn unlock() -> Self {
        Self {
            action: Action::Unlock,
        }
    }

    /// `targets` を切り替えるコマンドと、その案内。
    ///
    /// # Errors
    ///
    /// 現在レイヤしか無いのに隠そうとした。隠すと、描いた線が出なくなる。
    pub fn command(
        &self,
        mut targets: BTreeSet<LayerId>,
        ctx: &ToolCtx<'_>,
    ) -> Result<(SwitchLayers, String), String> {
        let current = ctx.doc.layers().current();
        let has_current = targets.contains(&current);
        let current_name = unseen::names(ctx.doc, &BTreeSet::from([current]));
        let mut more = String::new();
        let (switch, done) = match self.action {
            Action::Hide => {
                targets.remove(&current);
                if targets.is_empty() {
                    return Err(format!(
                        "{current_name}は現在レイヤなので隠せません。\
                         ほかのレイヤを現在レイヤにしてからにしてください"
                    ));
                }
                if has_current {
                    more = format!("。現在レイヤ{current_name}は残しました");
                }
                (LayerSwitch::Visible(false), "を隠しました")
            }
            Action::Lock => {
                if has_current {
                    more = "。現在レイヤなので、これから描く図形もロックされます".to_owned();
                }
                (LayerSwitch::Locked(true), "をロックしました")
            }
            Action::Unlock => (LayerSwitch::Locked(false), "のロックを外しました"),
        };
        let note = format!("レイヤ{}{done}{more}", unseen::names(ctx.doc, &targets));
        let changes = targets.into_iter().map(|id| (id, switch)).collect();
        Ok((SwitchLayers::new(self.name(), changes), note))
    }
}

impl Tool for SwitchTool {
    fn name(&self) -> &'static str {
        match self.action {
            Action::Hide => "LAYOFF",
            Action::Lock => "LAYLCK",
            Action::Unlock => "LAYULK",
        }
    }

    fn prompt(&self) -> String {
        match self.action {
            Action::Hide => "隠すレイヤの図形をクリック <Enter で終了>:".to_owned(),
            Action::Lock => "ロックするレイヤの図形をクリック <Enter で終了>:".to_owned(),
            Action::Unlock => "ロックを外すレイヤの図形をクリック <Enter で終了>:".to_owned(),
        }
    }

    fn refusal(&self, ctx: &ToolCtx<'_>) -> Option<String> {
        let mut layers = ctx.doc.layers().iter();
        let none = !layers.any(|(_, layer)| layer.locked && layer.visible);
        (self.action == Action::Unlock && none)
            .then(|| "表示しているレイヤに、ロックしたものはありません".to_owned())
    }

    fn wants_entity(&self) -> bool {
        true
    }

    fn locked_shapes(&self) -> LockedShapes {
        match self.action {
            Action::Hide => LockedShapes::Also,
            Action::Lock => LockedShapes::Skip,
            Action::Unlock => LockedShapes::Only,
        }
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        // ロックしたレイヤの図形は選べないので、LAYULK では選択を使わない。
        let uses = self.action != Action::Unlock && !ctx.selection.is_empty();
        uses.then_some(StepInput::SelectionReady)
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let (targets, stays) = match input {
            StepInput::SelectionReady => (layers_of(ctx.selection, ctx.doc), false),
            StepInput::Entity { id, .. } => (layer_at(id, ctx.doc).into_iter().collect(), true),
            StepInput::Enter => return StepOutcome::Finish,
            other => return not_a_shape(&other),
        };
        match self.command(targets, ctx) {
            Ok((command, note)) => StepOutcome::SwitchLayers {
                command: Box::new(command),
                note,
                stays,
            },
            Err(why) if stays => StepOutcome::Reject(why),
            Err(why) => StepOutcome::Abort(why),
        }
    }

    fn entity_preview(
        &self,
        id: EntityId,
        _at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let targets = layer_at(id, ctx.tool.doc).into_iter().collect();
        self.command(targets, &ctx.tool).map(|_| None)
    }

    fn entity_note(&self, id: EntityId, _at: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        pointed_layer(id, ctx.doc)
    }
}

/// LAYMCUR。指した図形のレイヤを現在レイヤにする。
#[derive(Debug, Default, Clone)]
pub struct MakeCurrentTool;

impl Tool for MakeCurrentTool {
    fn name(&self) -> &'static str {
        "LAYMCUR"
    }

    fn prompt(&self) -> String {
        "現在レイヤにするレイヤの図形をクリック:".to_owned()
    }

    fn wants_entity(&self) -> bool {
        true
    }

    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Also
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        // いくつものレイヤを選んでいたら決められないので、指してもらう。
        let layers = layers_of(ctx.selection, ctx.doc);
        (layers.len() == 1).then_some(StepInput::SelectionReady)
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let layer = match input {
            StepInput::SelectionReady => layers_of(ctx.selection, ctx.doc).first().copied(),
            StepInput::Entity { id, .. } => layer_at(id, ctx.doc),
            StepInput::Enter => return StepOutcome::Finish,
            other => return not_a_shape(&other),
        };
        layer.map_or(StepOutcome::Finish, StepOutcome::MakeCurrentLayer)
    }

    fn entity_note(&self, id: EntityId, _at: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        pointed_layer(id, ctx.doc)
    }
}
