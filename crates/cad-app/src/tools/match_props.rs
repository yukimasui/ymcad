//! 図形の見た目を、ほかの図形に写す（MATCHPROP。Issue #129、ADR-0088）。

use cad_core::command::{matched, MatchProperties};
use cad_core::geom::Point2;
use cad_core::{Entity, EntityId, Geometry};

use super::edit::keeps_bindings;
use super::{EntityPreview, LockedShapes, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx};

/// 元の図形をクリック → 写す相手をクリックか、囲む。続けて何度でも。
#[derive(Debug, Default, Clone)]
pub struct MatchTool {
    source: Option<EntityId>,
}

/// 写した結果。
struct Plan {
    changed: Vec<(EntityId, Entity)>,
    /// 高さが式で決まっているので、高さは変えなかった文字の数。
    kept_heights: usize,
}

const LOST: &str = "写す元の図形が無くなりました";

const NO_CHANGE: &str = "もう同じ見た目です";

impl MatchTool {
    /// `ids` のうち、見た目が変わるもの。
    fn plan(&self, ids: &[EntityId], ctx: &ToolCtx<'_>) -> Plan {
        let entities = ctx.doc.entities();
        let mut plan = Plan {
            changed: Vec::new(),
            kept_heights: 0,
        };
        let Some((from, source)) = self.source.and_then(|id| Some((id, entities.get(id)?))) else {
            return plan;
        };
        for id in ids.iter().copied().filter(|id| *id != from) {
            let Some(target) = entities.get(id) else {
                continue;
            };
            let mut after = matched(source, target);
            if !keeps_bindings(id, &target.geom, &after.geom, ctx.editing, ctx.doc) {
                // 変えても、編集を終えたときに式の値へ戻る。
                if let (Geometry::Text(before), Geometry::Text(text)) =
                    (&target.geom, &mut after.geom)
                {
                    text.height = before.height;
                    plan.kept_heights += 1;
                }
            }
            if after != *target {
                plan.changed.push((id, after));
            }
        }
        plan
    }

    /// 1 つを指したとき、変わらない理由。変わるなら `None`。
    fn refusal(&self, id: EntityId, ctx: &ToolCtx<'_>) -> Option<&'static str> {
        if self.is_source_lost(ctx) {
            return Some(LOST);
        }
        if self.source == Some(id) {
            return Some("写す元の図形です。写す相手をクリックしてください");
        }
        self.plan(&[id], ctx)
            .changed
            .is_empty()
            .then_some(NO_CHANGE)
    }

    /// 元の図形が、パネルの操作などで無くなったか。
    ///
    /// 元はロックしたレイヤの図形でもよいので、`held_entities` では確かめられない（ロックでも中断する）。
    fn is_source_lost(&self, ctx: &ToolCtx<'_>) -> bool {
        self.source
            .is_some_and(|id| !ctx.doc.entities().contains(id))
    }

    fn apply(&self, ids: &[EntityId], ctx: &ToolCtx<'_>) -> StepOutcome {
        let plan = self.plan(ids, ctx);
        let count = plan.changed.len();
        let Some((_, first)) = plan.changed.first() else {
            return StepOutcome::Reject("囲んだ所に、見た目の変わる図形はありません".to_owned());
        };
        let layer = ctx.doc.layers().get(first.layer);
        let locked = layer.filter(|layer| layer.locked);
        let mut warning = Vec::new();
        if let Some(layer) = locked {
            warning.push(format!(
                "ロックしたレイヤ「{}」に入ったので、選べなくなりました",
                layer.name
            ));
        }
        if plan.kept_heights > 0 {
            warning.push(format!(
                "文字 {} つの高さは、式で決まっているのでそのままです",
                plan.kept_heights
            ));
        }
        let cmd = Box::new(MatchProperties::new("MATCHPROP", plan.changed));
        if warning.is_empty() {
            StepOutcome::ApplyContinueAndTell(cmd, format!("{count} 個に見た目を写しました"))
        } else {
            StepOutcome::ApplyContinueAndWarn(cmd, warning.join("。"))
        }
    }

    fn take_source(&mut self, id: EntityId) -> StepOutcome {
        self.source = Some(id);
        StepOutcome::Continue
    }
}

impl Tool for MatchTool {
    fn name(&self) -> &'static str {
        "MATCHPROP"
    }

    fn prompt(&self) -> String {
        if self.source.is_none() {
            "見た目を写す元の図形をクリック:".to_owned()
        } else {
            "写す相手の図形をクリック <Enter で終了>:".to_owned()
        }
    }

    fn wants_entity(&self) -> bool {
        true
    }

    fn wants_window(&self) -> bool {
        self.source.is_some()
    }

    fn locked_shapes(&self) -> LockedShapes {
        // 元は見るだけなので、ロックしたレイヤの図形でもよい。
        if self.source.is_none() {
            LockedShapes::Also
        } else {
            LockedShapes::Skip
        }
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        (ctx.selection.len() == 1).then_some(StepInput::SelectionReady)
    }

    fn held_parts(&self, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let source = self.source.and_then(|id| ctx.doc.entities().get(id));
        source
            .map(|entity| entity.geom.clone())
            .into_iter()
            .collect()
    }

    fn pointer_hints(&self, _shift: bool) -> &'static [(&'static str, &'static str)] {
        if self.source.is_some() {
            &[("ドラッグ", "囲んだ図形に写す")]
        } else {
            &[]
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if self.is_source_lost(ctx) {
            return StepOutcome::Abort(LOST.to_owned());
        }
        match input {
            StepInput::SelectionReady => match ctx.selection.iter().next() {
                Some(id) => self.take_source(id),
                None => StepOutcome::Continue,
            },
            StepInput::Entity { id, .. } if self.source.is_none() => self.take_source(id),
            StepInput::Entity { id, .. } => match self.refusal(id, ctx) {
                Some(why) => StepOutcome::Reject(why.to_owned()),
                None => self.apply(&[id], ctx),
            },
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Point(_) | StepInput::Number(_) => {
                StepOutcome::Reject("図形の上をクリックしてください".to_owned())
            }
        }
    }

    fn window(&mut self, ids: &[EntityId], ctx: &ToolCtx<'_>) -> StepOutcome {
        if self.is_source_lost(ctx) {
            return StepOutcome::Abort(LOST.to_owned());
        }
        self.apply(ids, ctx)
    }

    fn entity_preview(
        &self,
        id: EntityId,
        _at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        if self.source.is_none() {
            return Ok(None);
        }
        if let Some(why) = self.refusal(id, &ctx.tool) {
            return Err(why.to_owned());
        }
        // 色とレイヤは注記で言う。大きさや模様が変わるなら、変わった後の形を見せる。
        let before = ctx.tool.doc.entities().get(id).map(|e| &e.geom);
        let after = self.plan(&[id], &ctx.tool).changed.pop();
        let after = after.map(|(_, entity)| entity.geom);
        let added = after.filter(|geom| Some(geom) != before);
        Ok(added.map(|geom| EntityPreview {
            removed: Vec::new(),
            added: vec![geom],
            made: Vec::new(),
        }))
    }

    /// 元を選ぶ間は、その図形のレイヤ。相手を選ぶ間は、移るレイヤ。
    fn entity_note(&self, id: EntityId, _at: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let entities = ctx.doc.entities();
        let layer = |id| ctx.doc.layers().get(entities.get(id)?.layer);
        let pointed = layer(id)?;
        let Some(source) = self.source.and_then(layer) else {
            return Some(format!("レイヤ「{}」", pointed.name));
        };
        (source.name != pointed.name).then(|| format!("レイヤ「{}」に移る", source.name))
    }
}
