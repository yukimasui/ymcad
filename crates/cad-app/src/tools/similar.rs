//! 同じものを選ぶ（SELECTSIMILAR、Issue #119、ADR-0083）。

use std::collections::BTreeSet;

use cad_core::{AciColor, Document, Entity, EntityId, Geometry, LayerId};

use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::{kind_of, Kind};
use crate::selection;

/// 選んだ図形と同じものを、図面から全部選び足す。
#[derive(Debug, Default, Clone)]
pub struct SimilarTool;

/// 「同じもの」を決める組。種類・レイヤ・見えている色と、コンポーネントの配置なら定義。
type Key = (Kind, LayerId, AciColor, Option<cad_core::DefinitionId>);

fn key_of(doc: &Document, entity: &Entity) -> Key {
    let definition = match &entity.geom {
        Geometry::Instance(i) => Some(i.definition),
        _ => None,
    };
    let color = doc.layers().resolve_color(entity);
    (kind_of(&entity.geom), entity.layer, color, definition)
}

impl Tool for SimilarTool {
    fn name(&self) -> &'static str {
        "SELECTSIMILAR"
    }

    fn prompt(&self) -> String {
        "見本の図形を選択 [前回の選択(P)/最後の図形(L)] (Enter で確定):".to_owned()
    }

    fn selection_prompt(&self) -> Option<String> {
        Some(self.prompt())
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, _input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let entities = ctx.doc.entities();
        let seeds = ctx.selection.iter().filter_map(|id| entities.get(id));
        let keys: BTreeSet<Key> = seeds.map(|e| key_of(ctx.doc, e)).collect();
        let is_new = |id: &EntityId| {
            // コンポーネントの編集中は、全選択と同じく、編集している中身だけ（ADR-0079）。
            !ctx.selection.contains(*id) && ctx.editing.is_none_or(|e| e.contains(*id))
        };
        let found = selection::selectable_ids(ctx.doc).filter(is_new);
        let found: Vec<EntityId> = found
            .filter(|id| {
                let entity = entities.get(*id);
                entity.is_some_and(|e| keys.contains(&key_of(ctx.doc, e)))
            })
            .collect();
        let before = ctx.selection.len();
        let note = if found.is_empty() {
            format!("同じもの: ほかにありません（選択は {before} 個のまま）")
        } else {
            let (added, total) = (found.len(), before + found.len());
            format!("同じもの: {added} 個を選び足しました（合わせて {total} 個）")
        };
        StepOutcome::Select(found, note)
    }
}
