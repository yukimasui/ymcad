//! 線 1 本を、それを切ったり伸ばしたりした形に置き換えるコマンド（BREAK・LENGTHEN・頂点の増減。Issue #129）。

use super::rework::{Change, Rework};
use super::{Command, EditCtx};
use crate::entity::{EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::trim::split::can_break;

/// 線 1 本を、1 つ以上の線に置き換える。
///
/// [`ReplaceGeometries`](super::ReplaceGeometries) と違い、種類（円 → 円弧）も頂点の数も変わってよい。式の
/// 指す所がずれるので、**編集中のコンポーネントの、式で動く図形を渡さないのは呼び出し側の責任**
/// （2 つに分けて良いときは [`Self::with_new_ids`]）。レイヤのロックも見ない。
///
/// 先頭の形は元の ID を引き継ぎ、2 つ目からは新しい図形になる。レイヤ・色・グループはどれも元のまま。
#[derive(Debug)]
pub struct ReplaceWithParts {
    name: &'static str,
    target: EntityId,
    parts: Vec<Geometry>,
    renews: bool,
    carries_dimensions: bool,
    done: Rework,
}

impl ReplaceWithParts {
    /// 対象と、置き換える形を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: EntityId, parts: Vec<Geometry>) -> Self {
        Self {
            name,
            target,
            parts,
            renews: false,
            carries_dimensions: false,
            done: Rework::new(),
        }
    }

    /// 全部新しい図形にする。元の図形を指している式を、切った後の形に当てはめないため。
    #[must_use]
    pub fn with_new_ids(self) -> Self {
        Self {
            renews: true,
            ..self
        }
    }

    /// 端が動いたとき、測っている寸法も付いてくるようにする（[`FollowDimensions`](super::FollowDimensions)）。
    ///
    /// 点を番号で突き合わせるので、頂点の数が変わらないときだけ使う。
    #[must_use]
    pub fn carrying_dimensions(self) -> Self {
        Self {
            carries_dimensions: true,
            ..self
        }
    }
}

impl Command for ReplaceWithParts {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let entity = ctx.entities().get(self.target);
        can_break(&entity.ok_or(CadError::EntityNotFound)?.geom)?;
        if self.parts.is_empty() {
            return Err(CadError::DegenerateGeometry("残る形がありません"));
        }
        for part in &self.parts {
            can_break(part)?;
            part.validate()?;
        }
        let mut parts = self.parts.iter().cloned();
        let keep = if self.renews { None } else { parts.next() };
        let change = Change {
            id: self.target,
            keep,
            add: parts.collect(),
        };
        self.done.apply(ctx, vec![change])
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.done.undo(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn reshapes(&self) -> Vec<EntityId> {
        if self.carries_dimensions {
            vec![self.target]
        } else {
            Vec::new()
        }
    }
}
