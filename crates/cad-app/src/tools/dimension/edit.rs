//! 置いた寸法の文字（ひな形）を直す。寸法のダブルクリックで始まる。

use cad_core::command::ReplaceGeometries;
use cad_core::dimension::Dimension;
use cad_core::{EntityId, Geometry};

use super::read_template;
use crate::tools::{StepInput, StepOutcome, Tool, ToolCtx};

/// 寸法の文字を直す。コマンド表には無い（指してから名前を打つより、ダブルクリックのほうが早い）。
#[derive(Clone, Debug, Default)]
pub struct DimTextTool {
    target: Option<EntityId>,
}

/// 入力欄に、はじめから入れておく文字。
#[must_use]
pub fn shown_template(dim: &Dimension) -> &str {
    dim.text.as_deref().unwrap_or("<>")
}

impl DimTextTool {
    fn replace(&self, text: Option<String>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let entity = self
            .target
            .and_then(|id| Some((id, ctx.doc.entities().get(id)?)));
        let Some((id, Geometry::Dimension(dim))) = entity.map(|(id, e)| (id, &e.geom)) else {
            return StepOutcome::Abort("直していた寸法がありません".to_owned());
        };
        if dim.text == text {
            return StepOutcome::Done("寸法の文字は変わっていません".to_owned());
        }
        let new = Geometry::Dimension(Box::new(Dimension {
            text,
            ..(**dim).clone()
        }));
        StepOutcome::Apply(Box::new(ReplaceGeometries::one(self.name(), id, new)))
    }
}

impl Tool for DimTextTool {
    fn name(&self) -> &'static str {
        "DIMTEXT"
    }

    fn prompt(&self) -> String {
        "寸法の文字を入力（<> が測った値。例 4-<>、<>H7）<Enter で測った値だけ>:".to_owned()
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.target.into_iter().collect()
    }

    fn takes_point(&self) -> bool {
        false
    }

    fn wants_raw_text(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Entity { id, .. } => {
                self.target = Some(id);
                StepOutcome::Continue
            }
            StepInput::Word(text) => self.replace(read_template(&text), ctx),
            StepInput::Enter => self.replace(None, ctx),
            _ => StepOutcome::Reject("先に、寸法の文字を確定してください".to_owned()),
        }
    }
}
