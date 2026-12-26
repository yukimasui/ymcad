//! 図形をまとめる・分けるコマンドの、変えたものの控え。

use super::{Created, EditCtx};
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};

/// 1 つの図形の行き先。
#[derive(Debug)]
pub(super) struct Change {
    pub(super) id: EntityId,
    /// 元の ID のまま残す形。無ければ元の図形は消える。
    pub(super) keep: Option<Geometry>,
    /// 新しい図形にする形。レイヤ・色・線種・グループは元の図形のまま。
    pub(super) add: Vec<Geometry>,
}

/// 変えたものの控え。取り消しで元へ戻し、やり直しでは同じ ID で作る。
#[derive(Debug)]
pub(super) struct Rework {
    reshaped: Vec<(EntityId, Geometry)>,
    removed: Vec<(EntityId, Entity)>,
    created: Created<Entity>,
}

impl Rework {
    pub(super) fn new() -> Self {
        Self {
            reshaped: Vec::new(),
            removed: Vec::new(),
            created: Created::new(),
        }
    }

    /// 適用後に作られた図形の ID。適用前は空。
    pub(super) fn created(&self) -> &[EntityId] {
        self.created.ids()
    }

    /// 全部変えるか、何も変えずに失敗する。
    pub(super) fn apply(&mut self, ctx: &mut EditCtx<'_>, changes: Vec<Change>) -> Result<()> {
        self.reshaped.clear();
        self.removed.clear();
        let mut pieces = Vec::new();
        for change in &changes {
            let original = ctx.entities().get(change.id);
            let original = original.ok_or(CadError::EntityNotFound)?;
            pieces.extend(change.add.iter().map(|geom| Entity {
                geom: geom.clone(),
                ..original.clone()
            }));
        }
        // 先に作る。作れなければ、まだ何も変えていないうちに失敗する。
        self.created.add_all(ctx, pieces)?;
        for Change { id, keep, .. } in changes {
            if let Some(geom) = keep {
                let slot = ctx.entity_mut(id)?;
                self.reshaped
                    .push((id, std::mem::replace(&mut slot.geom, geom)));
            } else {
                self.removed.push((id, ctx.remove_entity(id)?));
            }
        }
        Ok(())
    }

    pub(super) fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)?;
        for (id, geom) in self.reshaped.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        for (id, entity) in self.removed.drain(..).rev() {
            ctx.restore_entity(id, entity)?;
        }
        Ok(())
    }
}
