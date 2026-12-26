//! 端のつながった線を 1 本にまとめるコマンド（JOIN。Issue #129、ADR-0087）。

use super::rework::{Change, Rework};
use super::{Command, EditCtx};
use crate::entity::{EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::join::{can_join, join, Allowance};

/// 端のつながった線を 1 本にまとめる。
///
/// まとめた線は、つないだ中で `targets` のいちばん前にある図形の ID・レイヤ・色・線種・グループを引き継ぐ。
/// ほかは消える。つながらなかった図形は変わらない。
#[derive(Debug)]
pub struct JoinEntities {
    name: &'static str,
    targets: Vec<EntityId>,
    gap: Allowance,
    done: Rework,
}

impl JoinEntities {
    /// 対象と、離れていてもつなぐ幅を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, targets: Vec<EntityId>, gap: Allowance) -> Self {
        Self {
            name,
            targets,
            gap,
            done: Rework::new(),
        }
    }
}

impl Command for JoinEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let mut geoms: Vec<&Geometry> = Vec::with_capacity(self.targets.len());
        for id in &self.targets {
            let entity = ctx.entities().get(*id).ok_or(CadError::EntityNotFound)?;
            can_join(&entity.geom)?;
            geoms.push(&entity.geom);
        }
        let mut changes = Vec::new();
        for chain in join(&geoms, self.gap).chains {
            chain.geom.validate()?;
            let mut keep = Some(chain.geom);
            changes.extend(chain.members.iter().map(|i| Change {
                id: self.targets[*i],
                keep: keep.take(),
                add: Vec::new(),
            }));
        }
        if changes.is_empty() {
            return Err(CadError::NotEditable("つながる端がありません"));
        }
        self.done.apply(ctx, changes)
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.done.undo(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, CreateGroup};
    use crate::geom::{Line, Point2};
    use crate::{AciColor, ColorSpec, Document, Entity};

    fn doc_with(lines: &[[f64; 4]]) -> (Document, Vec<EntityId>) {
        let mut doc = Document::new();
        let layer = doc.layers().current();
        let entities = lines
            .iter()
            .enumerate()
            .map(|(i, [ax, ay, bx, by])| {
                let line = Line::new(Point2::new(*ax, *ay), Point2::new(*bx, *by));
                let mut entity = Entity::new(Geometry::Line(line), layer);
                if i == 1 {
                    entity.color = ColorSpec::Aci(AciColor::RED);
                }
                entity
            })
            .collect();
        doc.apply(Box::new(AddEntities::many("LINE", entities)))
            .expect("描ける");
        let ids = doc.entities().ids().collect();
        (doc, ids)
    }

    /// 前に置いた図形の ID と見た目とグループを引き継ぐ。取り消すと全部戻る。
    #[test]
    fn the_first_target_gives_its_looks() {
        let (mut doc, ids) = doc_with(&[
            [0.0, 0.0, 10.0, 0.0],
            [10.0, 0.0, 10.0, 5.0],
            [50.0, 0.0, 60.0, 0.0],
        ]);
        doc.apply(Box::new(CreateGroup::new("GROUP", "柱", vec![ids[1]])))
            .expect("まとめられる");
        let before: Vec<_> = doc
            .entities()
            .iter()
            .map(|(id, e)| (id, e.clone()))
            .collect();
        let order = vec![ids[1], ids[0], ids[2]];
        doc.apply(Box::new(JoinEntities::new(
            "JOIN",
            order,
            Allowance::default(),
        )))
        .expect("つながる");
        assert_eq!(doc.entities().len(), 2);
        assert!(doc.entities().get(ids[0]).is_none());
        let made = doc.entities().get(ids[1]).expect("残る");
        assert_eq!(made.color, ColorSpec::Aci(AciColor::RED));
        assert!(made.group.is_some());
        assert!(matches!(&made.geom, Geometry::Polyline(p) if p.vertices.len() == 3));

        doc.undo().expect("戻せる");
        let after: Vec<_> = doc
            .entities()
            .iter()
            .map(|(id, e)| (id, e.clone()))
            .collect();
        assert_eq!(after, before);
    }

    #[test]
    fn nothing_changes_when_nothing_meets() {
        let (mut doc, ids) = doc_with(&[[0.0, 0.0, 10.0, 0.0], [20.0, 5.0, 30.0, 0.0]]);
        let revision = doc.revision();
        let refused = doc.apply(Box::new(JoinEntities::new(
            "JOIN",
            ids,
            Allowance::default(),
        )));
        assert!(refused.is_err());
        assert_eq!(doc.revision(), revision);
    }
}
