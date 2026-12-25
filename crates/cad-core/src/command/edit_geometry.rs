//! 図形そのものを切り貼りするコマンド（TRIM / EXTEND / FILLET / CHAMFER）。

use super::{Command, Created, EditCtx};
use crate::component::{shown_parts, DefinitionTable};
use crate::document::Document;
use crate::entity::{Entity, EntityId, EntityStore, Geometry};
use crate::error::{CadError, Result};
use crate::geom::corner::{chamfer, fillet, CornerResult};
use crate::geom::trim::{extend, trim, Edge};
use crate::geom::{Aabb, Line, Point2};
use crate::layer::LayerTable;

/// 切る・伸ばす相手になる線の一覧。**見えている図形ぜんぶ**で、コンポーネントの配置は、見えている中身に
/// 展開してある（Issue #60）。
///
/// 図面だけで決まるので、画面で乗せている間は使い回せる。実行（[`TrimEntities`] / [`ExtendEntities`]）も
/// これを作って使うので、仮の表示と結果の相手は必ず同じになる。
#[derive(Clone, Debug, Default)]
pub struct CutEdges {
    parts: Vec<(EntityId, Aabb, Geometry)>,
}

impl CutEdges {
    /// 図面の、見えている図形から作る。
    #[must_use]
    pub fn of(doc: &Document) -> Self {
        Self::collect(doc.entities(), doc.layers(), doc.definitions())
    }

    fn collect(entities: &EntityStore, layers: &LayerTable, defs: &DefinitionTable) -> Self {
        let mut parts = Vec::with_capacity(entities.len());
        for (id, entity) in entities.iter() {
            for part in shown_parts(entity, defs, layers) {
                // 文字を境目にしない。字の線で切れると、何で切れたのか分からない。
                if matches!(*part.geom, Geometry::Text(_)) {
                    continue;
                }
                parts.push((id, part.geom.bbox(defs), part.geom.into_owned()));
            }
        }
        Self { parts }
    }

    /// `target` のほかの線。
    pub fn except(&self, target: EntityId) -> impl Iterator<Item = Edge<'_>> + Clone {
        let others = self.parts.iter().filter(move |(id, ..)| *id != target);
        others.map(|(_, bounds, geom)| Edge {
            geom,
            bounds: *bounds,
        })
    }
}

/// 図形と、その上で指した所。なぞったときは、横切った所が 1 つの図形に 2 つ以上あることもある。
pub type Picked = (EntityId, Vec<Point2>);

/// 指した図形ごとに `f` を呼び、断られなかったものだけを集める。相手は、変える前の図面から決める。
///
/// 何本もなぞったときに、切れないものが混ざっていても残りは切る。1 つも切れなければ、はじめの理由。
fn plan<T>(
    ctx: &EditCtx<'_>,
    picked: &[Picked],
    f: impl Fn(&Geometry, EntityId, &CutEdges, &[Point2]) -> Result<T>,
) -> Result<Vec<(EntityId, T)>> {
    let edges = CutEdges::collect(ctx.entities(), ctx.layers(), ctx.definitions());
    let mut plans = Vec::with_capacity(picked.len());
    let mut refused = None;
    for (id, at) in picked {
        let entity = ctx.entities().get(*id).ok_or(CadError::EntityNotFound)?;
        match f(&entity.geom, *id, &edges, at) {
            Ok(plan) => plans.push((*id, plan)),
            Err(e) => {
                refused.get_or_insert(e);
            }
        }
    }
    match refused {
        Some(e) if plans.is_empty() => Err(e),
        _ => Ok(plans),
    }
}

/// 図形を切り取る（TRIM）。
///
/// 相手は選ばず、**見えている図形ぜんぶ**（[`CutEdges`]）で切る。残った先頭の 1 つは元の ID を引き継ぎ、
/// 2 つ目からは新しい図形になる。
#[derive(Debug)]
pub struct TrimEntities {
    name: &'static str,
    picked: Vec<Picked>,
    /// 元の ID を引き継がせない図形（[`Self::with_new_ids`]）。
    renewed: Vec<EntityId>,
    /// Undo 用に、形を変えた図形の元の形。
    reshaped: Vec<(EntityId, Geometry)>,
    /// Undo 用に、取り除いた図形。
    removed: Vec<(EntityId, Entity)>,
    /// 新しく作った図形。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl TrimEntities {
    /// 対象と、それぞれの切る所を指定して作る。同じ図形を 2 度入れない。
    #[must_use]
    pub fn new(name: &'static str, picked: Vec<Picked>) -> Self {
        Self {
            name,
            picked,
            renewed: Vec::new(),
            reshaped: Vec::new(),
            removed: Vec::new(),
            created: Created::new(),
        }
    }

    /// 1 か所だけ切る。
    #[must_use]
    pub fn one(name: &'static str, target: EntityId, at: Point2) -> Self {
        Self::new(name, vec![(target, vec![at])])
    }

    /// `ids` の残りは、全部新しい図形にする。元の図形を指している式を、切った後の形に当てはめないため。
    #[must_use]
    pub fn with_new_ids(self, ids: Vec<EntityId>) -> Self {
        Self {
            renewed: ids,
            ..self
        }
    }

    /// 適用後に作られた要素の ID。適用前は空。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        self.created.ids()
    }
}

impl Command for TrimEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.reshaped.clear();
        self.removed.clear();
        let plans = plan(ctx, &self.picked, |geom, id, edges, at| {
            trim(geom, edges.except(id), at)
        })?;

        let mut pieces = Vec::new();
        let mut firsts = Vec::with_capacity(plans.len());
        for (id, trimmed) in plans {
            let original = ctx.entities().get(id).ok_or(CadError::EntityNotFound)?;
            let mut kept = trimmed.kept.into_iter();
            let first = (!self.renewed.contains(&id)).then(|| kept.next()).flatten();
            firsts.push((id, first));
            pieces.extend(kept.map(|geom| Entity {
                geom,
                ..original.clone()
            }));
        }
        // 先に作る。作れなければ、まだ何も変えていないうちに失敗する。
        self.created.add_all(ctx, pieces)?;
        for (id, first) in firsts {
            if let Some(geom) = first {
                let slot = ctx.entity_mut(id)?;
                self.reshaped
                    .push((id, std::mem::replace(&mut slot.geom, geom)));
            } else {
                self.removed.push((id, ctx.remove_entity(id)?));
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)?;
        for (id, geom) in self.reshaped.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        for (id, entity) in self.removed.drain(..).rev() {
            ctx.restore_entity(id, entity)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// 図形の端を、次に交わる所まで伸ばす（EXTEND）。相手は TRIM と同じ。
#[derive(Debug)]
pub struct ExtendEntities {
    name: &'static str,
    picked: Vec<Picked>,
    /// Undo 用に、実行前の形を控える。
    originals: Vec<(EntityId, Geometry)>,
}

impl ExtendEntities {
    /// 対象と、伸ばす端の側を示す所を指定して作る。同じ図形を 2 度入れない。
    #[must_use]
    pub fn new(name: &'static str, picked: Vec<Picked>) -> Self {
        Self {
            name,
            picked,
            originals: Vec::new(),
        }
    }

    /// 1 か所だけ伸ばす。
    #[must_use]
    pub fn one(name: &'static str, target: EntityId, at: Point2) -> Self {
        Self::new(name, vec![(target, vec![at])])
    }
}

impl Command for ExtendEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.originals.clear();
        let plans = plan(ctx, &self.picked, |geom, id, edges, at| {
            extend(geom, edges.except(id), at)
        })?;
        for (id, extended) in plans {
            let slot = ctx.entity_mut(id)?;
            self.originals
                .push((id, std::mem::replace(&mut slot.geom, extended.geom)));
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
}

/// 角を処理する（FILLET / CHAMFER 共通）。
///
/// 2 本の線分を切り詰め、間に図形を 1 つ挟む。
#[derive(Debug)]
pub struct CornerEntities {
    name: &'static str,
    first: EntityId,
    second: EntityId,
    pick1: Point2,
    pick2: Point2,
    kind: CornerKind,
    /// Undo 用に、実行前の 2 線分を控える。
    originals: Vec<(EntityId, Geometry)>,
    /// 挟んだ図形。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

/// 角の処理の種類。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CornerKind {
    /// 半径を指定して丸める。
    Fillet { radius: f64 },
    /// 2 つの距離を指定して面取りする。
    Chamfer { d1: f64, d2: f64 },
}

impl CornerEntities {
    /// 2 本の線分と、それぞれのクリック位置、処理の種類を指定して作る。
    #[must_use]
    pub fn new(
        name: &'static str,
        first: EntityId,
        second: EntityId,
        pick1: Point2,
        pick2: Point2,
        kind: CornerKind,
    ) -> Self {
        Self {
            name,
            first,
            second,
            pick1,
            pick2,
            kind,
            originals: Vec::new(),
            created: Created::new(),
        }
    }

    /// 適用後に挟まれた図形の ID。適用前は `None`。
    #[must_use]
    pub fn created(&self) -> Option<EntityId> {
        self.created.first()
    }

    fn line_of(ctx: &EditCtx<'_>, id: EntityId) -> Result<(Entity, Line)> {
        let entity = ctx
            .entities()
            .get(id)
            .ok_or(CadError::EntityNotFound)?
            .clone();
        match entity.geom {
            Geometry::Line(l) => Ok((entity, l)),
            _ => Err(CadError::NotEditable(
                "FILLET / CHAMFER は線分同士にのみ対応しています",
            )),
        }
    }
}

impl Command for CornerEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.originals.clear();

        if self.first == self.second {
            return Err(CadError::NotEditable("同じ線分が 2 回指定されました"));
        }

        let (entity1, l1) = Self::line_of(ctx, self.first)?;
        let (_, l2) = Self::line_of(ctx, self.second)?;

        let (result, bridge): (CornerResult, Geometry) = match self.kind {
            CornerKind::Fillet { radius } => {
                let (r, arc) = fillet(&l1, &l2, self.pick1, self.pick2, radius).ok_or(
                    CadError::NotEditable("この角は指定した半径で丸められません"),
                )?;
                (r, Geometry::Arc(arc))
            }
            CornerKind::Chamfer { d1, d2 } => {
                let (r, seg) = chamfer(&l1, &l2, self.pick1, self.pick2, d1, d2).ok_or(
                    CadError::NotEditable("この角は指定した距離で面取りできません"),
                )?;
                (r, Geometry::Line(seg))
            }
        };

        // 間に挟む図形は 1 本目の属性を引き継ぐ。
        // 先に作る。作れなければ、まだ何も変えていないうちに失敗する。
        let mut piece = entity1;
        piece.geom = bridge;
        self.created.add(ctx, piece)?;

        // 2 線分を切り詰める。
        for (id, line) in [(self.first, result.first), (self.second, result.second)] {
            let slot = ctx.entity_mut(id)?;
            self.originals.push((id, slot.geom.clone()));
            slot.geom = Geometry::Line(line);
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)?;
        for (id, geom) in self.originals.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::tolerance::eq_len;
    use crate::group::GroupTable;
    use crate::layer::LayerId;

    fn new_parts() -> (EntityStore, LayerTable, GroupTable, DefinitionTable) {
        (
            EntityStore::new(),
            LayerTable::new(),
            GroupTable::new(),
            DefinitionTable::new(),
        )
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Line {
        Line::new(Point2::new(x0, y0), Point2::new(x1, y1))
    }

    fn line_entity(l: Line) -> Entity {
        Entity::new(Geometry::Line(l), LayerId::ZERO)
    }

    fn geom_line(g: &Geometry) -> Line {
        match g {
            Geometry::Line(l) => *l,
            other => panic!("線分のはず: {other:?}"),
        }
    }

    // ---- TrimEntities ----

    #[test]
    fn trim_execute_replaces_the_target_with_the_remaining_pieces() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let t = ctx.add_entity(line_entity(line(0.0, 0.0, 10.0, 0.0)));
            ctx.add_entity(line_entity(line(3.0, -1.0, 3.0, 1.0)));
            ctx.add_entity(line_entity(line(7.0, -1.0, 7.0, 1.0)));
            t
        };

        let mut cmd = TrimEntities::one("TRIM", target, Point2::new(5.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        let first = geom_line(&ctx.entities().get(target).expect("元の ID が残る").geom);
        assert_eq!(first, line(0.0, 0.0, 3.0, 0.0));
        assert_eq!(cmd.created().len(), 1, "2 本目だけが新しい");
        assert_eq!(ctx.entities().len(), 4, "エッジ 2 本 + 破片 2 本");
    }

    #[test]
    fn trim_undo_restores_the_original_line_with_the_same_id() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let t = ctx.add_entity(line_entity(line(0.0, 0.0, 10.0, 0.0)));
            ctx.add_entity(line_entity(line(4.0, -1.0, 4.0, 1.0)));
            t
        };
        let original = e.get(target).unwrap().clone();

        let mut cmd = TrimEntities::one("TRIM", target, Point2::new(1.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(
            ctx.entities().get(target),
            Some(&original),
            "同じ ID・同じ内容で戻ること"
        );
    }

    #[test]
    fn trim_redo_after_undo_works() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let t = ctx.add_entity(line_entity(line(0.0, 0.0, 10.0, 0.0)));
            ctx.add_entity(line_entity(line(4.0, -1.0, 4.0, 1.0)));
            t
        };
        let mut cmd = TrimEntities::one("TRIM", target, Point2::new(1.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();
        let left = geom_line(&ctx.entities().get(target).expect("残る").geom);
        assert_eq!(left, line(4.0, 0.0, 10.0, 0.0));
    }

    #[test]
    fn trim_missing_target_fails() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let dead = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let d = ctx.add_entity(line_entity(line(0.0, 0.0, 1.0, 0.0)));
            ctx.remove_entity(d).unwrap();
            d
        };
        let mut cmd = TrimEntities::one("TRIM", dead, Point2::ORIGIN);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::EntityNotFound));
    }

    // ---- ExtendEntities ----

    #[test]
    fn extend_execute_grows_the_line_and_keeps_its_id() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let t = ctx.add_entity(line_entity(line(0.0, 0.0, 5.0, 0.0)));
            ctx.add_entity(line_entity(line(8.0, -1.0, 8.0, 1.0)));
            t
        };

        let mut cmd = ExtendEntities::one("EXTEND", target, Point2::new(4.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        let l = geom_line(&ctx.entities().get(target).unwrap().geom);
        assert!(eq_len(l.b.x, 8.0), "{l:?}");
        assert_eq!(ctx.entities().len(), 2, "要素は増えない");
    }

    #[test]
    fn extend_undo_restores_the_original_geometry() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let t = ctx.add_entity(line_entity(line(0.0, 0.0, 5.0, 0.0)));
            ctx.add_entity(line_entity(line(8.0, -1.0, 8.0, 1.0)));
            t
        };
        let original = e.get(target).unwrap().geom.clone();

        let mut cmd = ExtendEntities::one("EXTEND", target, Point2::new(4.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.entities().get(target).unwrap().geom, original);
    }

    #[test]
    fn extend_without_a_reachable_edge_fails() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let target = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(line(0.0, 0.0, 5.0, 0.0)))
        };
        let mut cmd = ExtendEntities::one("EXTEND", target, Point2::new(4.0, 0.0));
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(matches!(
            cmd.execute(&mut ctx),
            Err(CadError::NotEditable(_))
        ));
    }

    // ---- CornerEntities ----

    /// 直角の角丸めで、2 線分が切り詰められ円弧が 1 本入ること。
    #[test]
    fn fillet_execute_trims_both_lines_and_inserts_an_arc() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0))),
                ctx.add_entity(line_entity(line(0.0, 0.0, 0.0, 10.0))),
            )
        };

        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            b,
            Point2::new(9.0, 0.0),
            Point2::new(0.0, 9.0),
            CornerKind::Fillet { radius: 3.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.entities().len(), 3, "2 線分 + 円弧");
        let arc_id = cmd.created().expect("円弧ができるはず");
        assert!(matches!(
            ctx.entities().get(arc_id).unwrap().geom,
            Geometry::Arc(_)
        ));
        // 線分が接点まで縮んでいる。
        let la = geom_line(&ctx.entities().get(a).unwrap().geom);
        assert!(eq_len(la.b.x, 3.0), "{la:?}");
    }

    #[test]
    fn chamfer_execute_inserts_a_line() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0))),
                ctx.add_entity(line_entity(line(0.0, 0.0, 0.0, 10.0))),
            )
        };

        let mut cmd = CornerEntities::new(
            "CHAMFER",
            a,
            b,
            Point2::new(9.0, 0.0),
            Point2::new(0.0, 9.0),
            CornerKind::Chamfer { d1: 3.0, d2: 4.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        let bridge = geom_line(&ctx.entities().get(cmd.created().unwrap()).unwrap().geom);
        assert!(bridge.a.eq_tol(Point2::new(3.0, 0.0)), "{bridge:?}");
        assert!(bridge.b.eq_tol(Point2::new(0.0, 4.0)), "{bridge:?}");
    }

    #[test]
    fn corner_undo_restores_both_lines_and_removes_the_bridge() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0))),
                ctx.add_entity(line_entity(line(0.0, 0.0, 0.0, 10.0))),
            )
        };
        let (ga, gb) = (
            e.get(a).unwrap().geom.clone(),
            e.get(b).unwrap().geom.clone(),
        );

        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            b,
            Point2::new(9.0, 0.0),
            Point2::new(0.0, 9.0),
            CornerKind::Fillet { radius: 3.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.entities().len(), 2, "円弧が消える");
        assert_eq!(ctx.entities().get(a).unwrap().geom, ga);
        assert_eq!(ctx.entities().get(b).unwrap().geom, gb);
    }

    #[test]
    fn corner_redo_after_undo_works() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0))),
                ctx.add_entity(line_entity(line(0.0, 0.0, 0.0, 10.0))),
            )
        };
        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            b,
            Point2::new(9.0, 0.0),
            Point2::new(0.0, 9.0),
            CornerKind::Fillet { radius: 3.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();
        assert_eq!(ctx.entities().len(), 3);
    }

    #[test]
    fn corner_with_the_same_line_twice_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let a = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0)))
        };
        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            a,
            Point2::new(9.0, 0.0),
            Point2::new(1.0, 0.0),
            CornerKind::Fillet { radius: 1.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(matches!(
            cmd.execute(&mut ctx),
            Err(CadError::NotEditable(_))
        ));
    }

    /// 半径が大きすぎて成立しない場合、図面が変わらないこと。
    #[test]
    fn corner_that_does_not_fit_leaves_document_unchanged() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(line(10.0, 0.0, 0.0, 0.0))),
                ctx.add_entity(line_entity(line(0.0, 0.0, 0.0, 10.0))),
            )
        };
        let ga = e.get(a).unwrap().geom.clone();

        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            b,
            Point2::new(9.0, 0.0),
            Point2::new(0.0, 9.0),
            CornerKind::Fillet { radius: 1000.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(cmd.execute(&mut ctx).is_err());
        assert_eq!(ctx.entities().len(), 2, "何も増えていない");
        assert_eq!(ctx.entities().get(a).unwrap().geom, ga, "線分も変わらない");
    }

    #[test]
    fn corner_at_large_coordinates() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let o = Point2::new(1_000_000.0, 1_000_000.0);
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(Line::new(Point2::new(o.x + 100.0, o.y), o))),
                ctx.add_entity(line_entity(Line::new(o, Point2::new(o.x, o.y + 100.0)))),
            )
        };
        let mut cmd = CornerEntities::new(
            "FILLET",
            a,
            b,
            Point2::new(o.x + 90.0, o.y),
            Point2::new(o.x, o.y + 90.0),
            CornerKind::Fillet { radius: 10.0 },
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        assert_eq!(ctx.entities().len(), 3);
    }
}
