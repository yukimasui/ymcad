//! ポリラインの丸めた角を、尖った角に戻すコマンド（ADR-0094）。

use super::{Command, EditCtx};
use crate::entity::{EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::rounded::{without_corners, Sharpened};

/// 丸めた角をすべて尖った角に戻す。ID もレイヤ・色・グループもそのまま。1 回の適用 = Undo 1 回。
///
/// 頂点の数が変わるので、[`ReplaceGeometries`](super::ReplaceGeometries) では断られる。式の指す頂点がずれるので、
/// **編集中のコンポーネントの、式で動く図形を渡さないのは呼び出し側の責任**。レイヤのロックも見ない。
#[derive(Debug)]
pub struct SharpenCorners {
    name: &'static str,
    targets: Vec<EntityId>,
    /// 元と同じ数の頂点が角で重なった形。測っている寸法の行き先を決めるのに使う。
    folded: Vec<(EntityId, Geometry)>,
    originals: Vec<(EntityId, Geometry)>,
}

impl SharpenCorners {
    /// 対象のポリラインを指定して作る。
    #[must_use]
    pub fn new(name: &'static str, targets: Vec<EntityId>) -> Self {
        Self {
            name,
            targets,
            folded: Vec::new(),
            originals: Vec::new(),
        }
    }

    /// 全部の新しい形を、何も変えずに求める。
    fn sharpened(&self, ctx: &EditCtx<'_>) -> Result<Vec<(EntityId, Sharpened)>> {
        let sharpen = |id: &EntityId| {
            let entity = ctx.entities().get(*id).ok_or(CadError::EntityNotFound)?;
            let made = match &entity.geom {
                Geometry::Polyline(p) => without_corners(p),
                _ => None,
            };
            let made = made.ok_or(CadError::NotEditable("丸めた角がありません"))?;
            Geometry::Polyline(made.shape.clone()).validate()?;
            Ok((*id, made))
        };
        self.targets.iter().map(sharpen).collect()
    }
}

impl Command for SharpenCorners {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let made = self.sharpened(ctx)?;
        self.folded.clear();
        self.originals.clear();
        for (id, made) in made {
            let slot = &mut ctx.entity_mut(id)?.geom;
            let old = std::mem::replace(slot, Geometry::Polyline(made.shape));
            self.originals.push((id, old));
            self.folded.push((id, Geometry::Polyline(made.folded)));
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, geom) in self.originals.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn reshapes(&self) -> Vec<EntityId> {
        self.targets.clone()
    }

    fn compared(&self) -> Vec<(EntityId, Geometry)> {
        self.folded.clone()
    }
}
