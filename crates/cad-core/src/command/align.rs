//! 図形を、相手の位置・向き・大きさに合わせる（ALIGN）。

use super::transform::Reshaped;
use super::{Command, EditCtx, Motion};
use crate::entity::EntityId;
use crate::error::Result;

/// 選択した要素を、[`Motion`] のとおりに動かす。
#[derive(Debug)]
pub struct AlignEntities {
    name: &'static str,
    targets: Vec<EntityId>,
    motion: Motion,
    reshaped: Reshaped,
}

impl AlignEntities {
    /// 動かす対象と、動かし方を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, targets: Vec<EntityId>, motion: Motion) -> Self {
        Self {
            name,
            targets,
            motion,
            reshaped: Reshaped::default(),
        }
    }
}

impl Command for AlignEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.reshaped
            .apply(ctx, &self.targets, |g| self.motion.apply(g))
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.reshaped.restore(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }

    /// 向きも大きさも変えないなら、MOVE と同じく寸法が付いてくる。
    fn reshapes(&self) -> Vec<EntityId> {
        if self.motion.is_shift() {
            self.targets.clone()
        } else {
            Vec::new()
        }
    }

    fn turns(&self) -> Vec<EntityId> {
        if self.motion.is_shift() {
            Vec::new()
        } else {
            self.targets.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::AddEntities;
    use crate::entity::{Entity, Geometry};
    use crate::geom::{Line, Point2};
    use crate::{Document, LayerId};

    #[test]
    fn a_shape_meets_the_other_and_undo_restores_it_exactly() {
        let p = Point2::new;
        let mut doc = Document::new();
        let before = Geometry::Line(Line::new(p(0.1, 0.2), p(3.1, 4.2)));
        let add = AddEntities::one("TEST", Entity::new(before.clone(), LayerId::ZERO));
        doc.apply(Box::new(add)).unwrap();
        let id = doc.entities().ids().next().unwrap();
        let motion = Motion {
            from: p(0.1, 0.2),
            to: p(50.0, 60.0),
            angle: -(4.0_f64.atan2(3.0)),
            factor: 2.0,
        };
        let align = AlignEntities::new("ALIGN", vec![id], motion);
        assert_eq!(align.turns(), [id]);
        assert!(align.reshapes().is_empty());
        doc.apply(Box::new(align)).unwrap();
        let Geometry::Line(line) = &doc.entities().get(id).unwrap().geom else {
            panic!("種類が変わった");
        };
        assert!(line.a.eq_tol(p(50.0, 60.0)) && line.b.eq_tol(p(60.0, 60.0)));
        doc.undo().unwrap();
        assert_eq!(doc.entities().get(id).unwrap().geom, before);
    }
}
