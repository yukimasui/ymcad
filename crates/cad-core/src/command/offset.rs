//! 図形を平行にずらした複写を作るコマンド（OFFSET）。

use super::{Command, Created, EditCtx};
use crate::entity::{Entity, EntityId};
use crate::error::{CadError, Result};
use crate::geom::{offset, OffsetCorner, Side};

/// 図形を平行にずらした複写を作る。
///
/// 複写は元の図形のレイヤ・色・線種を引き継ぐが、グループには入らない。
/// ずらした形が残らない図形が 1 つでもあれば、何も作らずに失敗する。
#[derive(Debug)]
pub struct OffsetEntities {
    name: &'static str,
    /// 元の図形と、ずらす側。
    sources: Vec<(EntityId, Side)>,
    distance: f64,
    corner: OffsetCorner,
    /// 作った複写。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl OffsetEntities {
    /// 元の図形と側・距離・角のつなぎ方を指定して作る。
    #[must_use]
    pub fn new(
        name: &'static str,
        sources: Vec<(EntityId, Side)>,
        distance: f64,
        corner: OffsetCorner,
    ) -> Self {
        Self {
            name,
            sources,
            distance,
            corner,
            created: Created::new(),
        }
    }
}

impl Command for OffsetEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let mut copies = Vec::new();
        for (id, side) in &self.sources {
            let source = ctx.entities().get(*id).ok_or(CadError::EntityNotFound)?;
            for geom in offset(&source.geom, self.distance, *side, self.corner)? {
                copies.push(Entity {
                    geom,
                    group: None,
                    ..source.clone()
                });
            }
        }
        self.created.add_all(ctx, copies)
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, CreateGroup};
    use crate::geom::{Line, Point2, Polyline};
    use crate::{AciColor, ColorSpec, Document, Geometry};

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    #[test]
    fn the_copy_keeps_the_looks_but_not_the_group() {
        let mut doc = Document::new();
        let layer = doc.layers().current();
        let mut line = Entity::new(Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0))), layer);
        line.color = ColorSpec::Aci(AciColor::RED);
        doc.apply(Box::new(AddEntities::one("LINE", line)))
            .expect("作れる");
        let id = doc.entities().ids().next().expect("ある");
        doc.apply(Box::new(CreateGroup::new("GROUP", "柱", vec![id])))
            .expect("まとめられる");

        let sources = vec![(id, Side::Left)];
        let cmd = OffsetEntities::new("OFFSET", sources, 3.0, OffsetCorner::Sharp);
        doc.apply(Box::new(cmd)).expect("ずらせる");
        let (_, copy) = doc.entities().iter().nth(1).expect("増えた");
        assert_eq!(
            copy.geom,
            Geometry::Line(Line::new(p(0.0, 3.0), p(10.0, 3.0)))
        );
        assert_eq!(copy.color, ColorSpec::Aci(AciColor::RED));
        assert_eq!(copy.group, None);
        assert!(doc.undo().is_ok());
        assert_eq!(doc.entities().len(), 1);
    }

    /// 残らない形が混ざっていたら、残る形も作らない。
    #[test]
    fn nothing_is_made_when_one_source_vanishes() {
        let mut doc = Document::new();
        let layer = doc.layers().current();
        let shapes = [(0.0, 100.0), (200.0, 10.0)].map(|(x, size)| {
            let rect = Polyline::rectangle(p(x, 0.0), p(x + size, size));
            Entity::new(Geometry::Polyline(rect), layer)
        });
        doc.apply(Box::new(AddEntities::many("REC", shapes.to_vec())))
            .expect("作れる");
        let sources = doc.entities().ids().map(|id| (id, Side::Left)).collect();
        let cmd = OffsetEntities::new("OFFSET", sources, 8.0, OffsetCorner::Sharp);
        assert!(doc.apply(Box::new(cmd)).is_err());
        assert_eq!(doc.entities().len(), 2);
    }
}
