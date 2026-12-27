//! グループの操作と分解。

use std::collections::HashSet;

use super::{Command, Created, EditCtx};
use crate::component::{self, DefinitionTable};
use crate::dimension::DimFill;
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::{Polyline, Segment};
use crate::group::{Group, GroupId};

/// 選択した要素を 1 つのグループにまとめる。
///
/// 既に別のグループに属している要素も、この操作で新しいグループへ移る
/// （AutoCAD は入れ子のグループを許すが、本プロトタイプでは 1 段だけ扱う）。
#[derive(Debug)]
pub struct CreateGroup {
    name: &'static str,
    group_name: String,
    targets: Vec<EntityId>,
    /// 作ったグループ。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Group>,
    /// Undo 用に、各要素の元の所属を控える。
    previous: Vec<(EntityId, Option<GroupId>)>,
}

impl CreateGroup {
    /// グループ名と対象を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, group_name: impl Into<String>, targets: Vec<EntityId>) -> Self {
        Self {
            name,
            group_name: group_name.into(),
            targets,
            created: Created::new(),
            previous: Vec::new(),
        }
    }

    /// 適用後に作られたグループの ID。適用の前と、取り消した後は `None`。
    #[must_use]
    pub fn created(&self) -> Option<GroupId> {
        self.created.first()
    }
}

impl Command for CreateGroup {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if self.targets.is_empty() {
            return Err(CadError::NotEditable("グループにする要素がありません"));
        }
        // Redo で再実行されるので毎回作り直す。
        self.previous.clear();

        let group = self.created.add(ctx, Group::new(self.group_name.clone()))?;

        for id in &self.targets {
            match ctx.entity_mut(*id) {
                Ok(entity) => {
                    self.previous.push((*id, entity.group));
                    entity.group = Some(group);
                }
                Err(e) => {
                    // 全部成功するか、何も変えずに失敗するか。
                    for (rid, prev) in self.previous.drain(..).rev() {
                        if let Ok(entity) = ctx.entity_mut(rid) {
                            entity.group = prev;
                        }
                    }
                    let _ = self.created.remove_all(ctx);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, prev) in self.previous.drain(..).rev() {
            ctx.entity_mut(id)?.group = prev;
        }
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// グループを解除する。所属していた要素は残る。
#[derive(Debug)]
pub struct Ungroup {
    name: &'static str,
    targets: Vec<GroupId>,
    /// Undo 用に、取り除いたグループそのものを控える。
    removed: Vec<(GroupId, Group)>,
    /// Undo 用に、所属していた要素と、そのグループを控える。
    members: Vec<(EntityId, GroupId)>,
}

impl Ungroup {
    /// 解除するグループを指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: GroupId) -> Self {
        Self::many(name, vec![target])
    }

    /// 何個かのグループを、まとめて解除する。
    ///
    /// 所属は要素の側が持っているので、解除には全部の要素を見る。1 つずつのコマンドを並べると、寸法が何百もある
    /// 図面で、その回数だけ見ることになる。
    #[must_use]
    pub fn many(name: &'static str, targets: Vec<GroupId>) -> Self {
        Self {
            name,
            targets,
            removed: Vec::new(),
            members: Vec::new(),
        }
    }
}

impl Command for Ungroup {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.members.clear();
        self.removed.clear();

        for target in &self.targets {
            match ctx.remove_group(*target) {
                Ok(group) => self.removed.push((*target, group)),
                Err(e) => {
                    self.undo(ctx)?;
                    return Err(e);
                }
            }
        }

        let targets: HashSet<GroupId> = self.targets.iter().copied().collect();
        let entities = ctx.entities().iter();
        let members = entities.filter_map(|(id, e)| Some((id, e.group?)));
        self.members = members.filter(|(_, g)| targets.contains(g)).collect();
        for (id, _) in &self.members {
            // 直前に走査して得た ID なので必ず存在する。
            ctx.entity_mut(*id)?.group = None;
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, group) in self.removed.drain(..) {
            ctx.restore_group(id, group)?;
        }
        for (id, group) in self.members.drain(..) {
            ctx.entity_mut(id)?.group = Some(group);
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// ポリラインを線分と円弧の集合へ、インスタンスを定義の中身へ、文字を字の線（ポリライン）へ、寸法を
/// 線・円弧・矢印の輪郭・文字へ分解する。
///
/// 分解できない要素（線分・円・円弧・作図線と、全部の頂点が重なったポリライン）は素通しする。
/// レイヤ・色・グループ所属は元の要素から引き継ぐ。
#[derive(Debug)]
pub struct ExplodeEntities {
    name: &'static str,
    targets: Vec<EntityId>,
    /// Undo 用に、取り除いた元の要素を控える。
    removed: Vec<(EntityId, Entity)>,
    /// 作った要素。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl ExplodeEntities {
    /// 分解する対象を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, targets: Vec<EntityId>) -> Self {
        Self {
            name,
            targets,
            removed: Vec::new(),
            created: Created::new(),
        }
    }

    /// 適用後に作られた要素の ID。適用前は空。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        self.created.ids()
    }

    /// 分解すると図形が多すぎるなら断る（ADR-0093）。
    ///
    /// 多すぎる部品は、展開した形の代わりに枠が返る。枠に分解すると、中身が消える。1 つずつは多すぎなくても、
    /// 一度に全部を分解すると、メモリが足りなくなることがある。
    fn refuse_too_many(&self, ctx: &EditCtx<'_>) -> Result<()> {
        let mut all: usize = 0;
        for entity in self.targets.iter().filter_map(|id| ctx.entities().get(*id)) {
            let Geometry::Instance(i) = &entity.geom else {
                continue;
            };
            let weight = component::weight_of(i, ctx.definitions());
            if weight > component::MAX_CONTENTS {
                return Err(CadError::NotEditable(
                    "中身が多すぎて分解できない部品があります。\
                     中へ入って編集（EDITCOMP）すれば、内側の部品から分解できます",
                ));
            }
            all = all.saturating_add(weight);
        }
        if all > component::MAX_SHOWN {
            return Err(CadError::NotEditable(
                "選んだ部品の中身が、合わせて多すぎます。何回かに分けて分解してください",
            ));
        }
        Ok(())
    }

    /// 分解した結果の図形。分解できないものは空を返す。
    fn pieces(entity: &Entity, defs: &DefinitionTable) -> Vec<Entity> {
        match &entity.geom {
            // ポリラインは区間ごとの線分・円弧へ。属性は元の要素から引き継ぐ。
            // 頂点が重なった所の区間は作らない（見えない線分が図面に残る）。
            Geometry::Polyline(p) => p
                .segments()
                .filter(|s| !s.is_degenerate())
                .map(|s| {
                    let mut piece = entity.clone();
                    piece.geom = match s {
                        Segment::Line(l) => Geometry::Line(l),
                        // 平らすぎて中心と半径では表せない弧は、弦のほうが元の形に近い
                        // （差はトレランスの近く。[`crate::geom::ArcSegment::to_arc`]）。
                        Segment::Arc(a) => {
                            a.to_arc().map_or(Geometry::Line(a.chord()), Geometry::Arc)
                        }
                    };
                    piece
                })
                .collect(),
            // インスタンスは定義の中身へ。
            //
            // **中身が持っていたレイヤ・色に戻る**（AutoCAD と同じ）。
            // インスタンス側の属性を被せると、分解しただけで図面の色分けが崩れる。
            // グループだけは引き継ぐ。寸法の矢印だけが、分解でまとまりから外れないように。
            Geometry::Instance(i) => {
                let mut contents = component::resolve_entities(i, defs);
                for piece in &mut contents {
                    piece.group = entity.group;
                }
                contents
            }
            // 属性は、ポリラインと同じく元の要素から引き継ぐ。
            Geometry::Text(t) => pieces_like(
                entity,
                t.strokes()
                    .into_iter()
                    .map(|points| Geometry::Polyline(Polyline::new(points, false))),
            ),
            // 文字は文字のまま残す。もう 1 回分解すれば線になる。
            Geometry::Dimension(d) => {
                let parts = d.parts();
                let lines = parts.lines.into_iter().map(Geometry::Line);
                let arcs = parts.arcs.into_iter().map(Geometry::Arc);
                // 塗る図形はまだ無いので、輪郭にする。
                let fills = parts.fills.into_iter().map(|fill| match fill {
                    DimFill::Triangle(points) => {
                        Geometry::Polyline(Polyline::new(points.to_vec(), true))
                    }
                    DimFill::Disc(circle) => Geometry::Circle(circle),
                });
                let text = std::iter::once(Geometry::Text(parts.text));
                pieces_like(entity, lines.chain(arcs).chain(fills).chain(text))
            }
            // 模様は線になる。塗りつぶしと、細かすぎる模様は分解できない。
            Geometry::Hatch(h) => pieces_like(
                entity,
                h.pattern_lines()
                    .unwrap_or_default()
                    .into_iter()
                    .map(Geometry::Line),
            ),
            Geometry::Line(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Xline(_) => {
                Vec::new()
            }
        }
    }
}

/// `geoms` を、`entity` と同じレイヤ・色・グループの図形にする。
///
/// ごく小さな文字の線など、長さが 0 とみなされるものは図面に入れない。
fn pieces_like(entity: &Entity, geoms: impl Iterator<Item = Geometry>) -> Vec<Entity> {
    geoms
        .filter(|geom| geom.validate().is_ok())
        .map(|geom| Entity { geom, ..*entity })
        .collect()
}

impl Command for ExplodeEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // Redo で再実行されるので毎回作り直す。
        self.removed.clear();
        self.refuse_too_many(ctx)?;

        for id in &self.targets {
            // `?` で早期リターンすると、それまでに分解した分が残ってしまう。
            // all-or-nothing を守るため、必ず `undo` で巻き戻してから返す。
            let Some(entity) = ctx.entities().get(*id).cloned() else {
                let _ = self.undo(ctx);
                return Err(CadError::EntityNotFound);
            };
            let pieces = Self::pieces(&entity, ctx.definitions());
            if pieces.is_empty() {
                // 分解できない種類は触らない。
                continue;
            }

            let removed = match ctx.remove_entity(*id) {
                Ok(e) => e,
                Err(e) => {
                    let _ = self.undo(ctx);
                    return Err(e);
                }
            };
            self.removed.push((*id, removed));

            if let Err(e) = self.created.add_all(ctx, pieces) {
                let _ = self.undo(ctx);
                return Err(e);
            }
        }

        if self.removed.is_empty() {
            let is_too_fine = |id: &EntityId| {
                let geom = ctx.entities().get(*id).map(|e| &e.geom);
                matches!(geom, Some(Geometry::Hatch(h)) if h.pattern_lines().is_none())
            };
            return Err(CadError::NotEditable(
                if self.targets.iter().any(is_too_fine) {
                    "模様が細かすぎて分解できません"
                } else {
                    "分解できる要素がありません"
                },
            ));
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)?;
        for (id, entity) in self.removed.drain(..).rev() {
            ctx.restore_entity(id, entity)?;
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
    use crate::entity::EntityStore;
    use crate::geom::{Line, Point2};
    use crate::group::GroupTable;
    use crate::layer::{LayerId, LayerTable};

    fn new_parts() -> (EntityStore, LayerTable, GroupTable, DefinitionTable) {
        (
            EntityStore::new(),
            LayerTable::new(),
            GroupTable::new(),
            DefinitionTable::new(),
        )
    }

    fn line_entity(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x, 1.0))),
            LayerId::ZERO,
        )
    }

    fn rect_entity() -> Entity {
        Entity::new(
            Geometry::Polyline(Polyline::rectangle(Point2::ORIGIN, Point2::new(10.0, 10.0))),
            LayerId::ZERO,
        )
    }

    // ---- CreateGroup ----

    #[test]
    fn create_group_execute_assigns_all_targets() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            (
                ctx.add_entity(line_entity(0.0)),
                ctx.add_entity(line_entity(1.0)),
            )
        };
        let mut cmd = CreateGroup::new("GROUP", "壁", vec![a, b]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        let gid = cmd.created().expect("グループができるはず");
        assert_eq!(ctx.entities().get(a).unwrap().group, Some(gid));
        assert_eq!(ctx.entities().get(b).unwrap().group, Some(gid));
        assert_eq!(ctx.groups().get(gid).unwrap().name, "壁");
    }

    #[test]
    fn create_group_undo_restores_previous_membership() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let a = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(0.0))
        };

        let mut first = CreateGroup::new("GROUP", "A", vec![a]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        first.execute(&mut ctx).unwrap();
        let first_id = first.created().unwrap();

        // 2 つ目のグループへ移す。
        let mut second = CreateGroup::new("GROUP", "B", vec![a]);
        second.execute(&mut ctx).unwrap();
        assert_eq!(ctx.entities().get(a).unwrap().group, second.created());

        second.undo(&mut ctx).unwrap();
        assert_eq!(
            ctx.entities().get(a).unwrap().group,
            Some(first_id),
            "元の所属へ戻ること"
        );
        assert!(
            ctx.groups().by_name("B").is_none(),
            "作ったグループも消える"
        );
    }

    /// **Redo で同じグループ ID が使われること。**
    ///
    /// ID が変わると、Undo スタックに残る他コマンド（そのグループを指す `Ungroup` など）の
    /// 参照が壊れる。エンティティで `restore` を用意したのと同じ理由（ADR-0004）。
    #[test]
    fn create_group_redo_reuses_the_same_group_id() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let a = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(0.0))
        };
        let mut cmd = CreateGroup::new("GROUP", "壁", vec![a]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        cmd.execute(&mut ctx).unwrap();
        let first = cmd.created().expect("最初の適用で ID が決まる");

        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(cmd.created(), Some(first), "Redo でも同じ ID を使うこと");
        assert_eq!(ctx.entities().get(a).unwrap().group, Some(first));
    }

    #[test]
    fn create_group_redo_after_undo_works() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let a = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(0.0))
        };
        let mut cmd = CreateGroup::new("GROUP", "壁", vec![a]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        assert!(ctx.entities().get(a).unwrap().group.is_none());

        cmd.execute(&mut ctx).unwrap();
        assert!(ctx.entities().get(a).unwrap().group.is_some());
    }

    #[test]
    fn create_group_missing_target_fails_and_leaves_document_unchanged() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (alive, dead) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let alive = ctx.add_entity(line_entity(0.0));
            let dead = ctx.add_entity(line_entity(1.0));
            ctx.remove_entity(dead).unwrap();
            (alive, dead)
        };

        let mut cmd = CreateGroup::new("GROUP", "壁", vec![alive, dead]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::EntityNotFound));
        assert!(
            ctx.entities().get(alive).unwrap().group.is_none(),
            "生きている要素の所属が変わっていないこと"
        );
        assert!(ctx.groups().by_name("壁").is_none(), "グループも作られない");
    }

    #[test]
    fn create_group_with_no_targets_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut cmd = CreateGroup::new("GROUP", "空", Vec::new());
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(cmd.execute(&mut ctx).is_err());
    }

    // ---- Ungroup ----

    #[test]
    fn ungroup_execute_clears_membership_but_keeps_entities() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b, gid) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let a = ctx.add_entity(line_entity(0.0));
            let b = ctx.add_entity(line_entity(1.0));
            let mut create = CreateGroup::new("GROUP", "壁", vec![a, b]);
            create.execute(&mut ctx).unwrap();
            (a, b, create.created().unwrap())
        };

        let mut cmd = Ungroup::new("UNGROUP", gid);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        assert!(ctx.entities().get(a).unwrap().group.is_none());
        assert!(ctx.entities().get(b).unwrap().group.is_none());
        assert_eq!(ctx.entities().len(), 2, "要素そのものは残る");
        assert!(ctx.groups().get(gid).is_none());
    }

    #[test]
    fn ungroup_undo_restores_the_group_and_membership() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b, gid) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let a = ctx.add_entity(line_entity(0.0));
            let b = ctx.add_entity(line_entity(1.0));
            let mut create = CreateGroup::new("GROUP", "壁", vec![a, b]);
            create.execute(&mut ctx).unwrap();
            (a, b, create.created().unwrap())
        };

        let mut cmd = Ungroup::new("UNGROUP", gid);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.entities().get(a).unwrap().group, Some(gid));
        assert_eq!(ctx.entities().get(b).unwrap().group, Some(gid));
        assert_eq!(
            ctx.groups().get(gid).unwrap().name,
            "壁",
            "同じ ID・同じ名前で戻ること"
        );
    }

    /// 既に解除されたグループをもう一度解除しようとしたら失敗すること。
    #[test]
    fn ungroup_missing_group_fails() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let gid = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let a = ctx.add_entity(line_entity(0.0));
            let mut create = CreateGroup::new("GROUP", "壁", vec![a]);
            create.execute(&mut ctx).unwrap();
            create.created().unwrap()
        };

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        Ungroup::new("UNGROUP", gid).execute(&mut ctx).unwrap();

        let mut again = Ungroup::new("UNGROUP", gid);
        assert_eq!(again.execute(&mut ctx), Err(CadError::GroupNotFound));
    }

    /// まとめて解除すると、頼んだグループだけが解け、Undo で全部戻る。1 つでも無ければ、何も変えない。
    #[test]
    fn ungroup_many_takes_only_the_given_groups() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let ids: Vec<EntityId> = (0..6)
            .map(|i| ctx.add_entity(line_entity(f64::from(i))))
            .collect();
        let groups: Vec<GroupId> = ids
            .chunks(2)
            .zip(["寸法1", "寸法2", "寸法3"])
            .map(|(pair, name)| {
                let mut create = CreateGroup::new("GROUP", name, pair.to_vec());
                create.execute(&mut ctx).unwrap();
                create.created().unwrap()
            })
            .collect();
        let of = |ctx: &EditCtx<'_>| -> Vec<Option<GroupId>> {
            let group = |id: &EntityId| ctx.entities().get(*id).unwrap().group;
            ids.iter().map(group).collect()
        };
        let [a, b, c] = [groups[0], groups[1], groups[2]].map(Some);

        let mut cmd = Ungroup::many("UNGROUP", vec![groups[0], groups[2]]);
        for _ in 0..2 {
            cmd.execute(&mut ctx).unwrap();
            assert_eq!(of(&ctx), [None, None, b, b, None, None]);
            assert_eq!(ctx.groups().len(), 1);
            cmd.undo(&mut ctx).unwrap();
            assert_eq!(of(&ctx), [a, a, b, b, c, c]);
            assert_eq!(ctx.groups().len(), 3);
        }

        Ungroup::new("UNGROUP", groups[1])
            .execute(&mut ctx)
            .unwrap();
        let mut one_is_gone = Ungroup::many("UNGROUP", groups);
        assert_eq!(one_is_gone.execute(&mut ctx), Err(CadError::GroupNotFound));
        assert_eq!(of(&ctx), [a, a, None, None, c, c]);
        assert_eq!(ctx.groups().len(), 2);
    }

    // ---- ExplodeEntities ----

    #[test]
    fn explode_execute_splits_a_polyline_into_lines() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(rect_entity())
        };

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        // 閉じた矩形なので 4 本になる。
        assert_eq!(ctx.entities().len(), 4);
        assert_eq!(cmd.created().len(), 4);
        assert!(ctx.entities().get(id).is_none(), "元のポリラインは消える");
        for (_, entity) in ctx.entities().iter() {
            assert!(matches!(entity.geom, Geometry::Line(_)));
        }
    }

    /// 分解した破片が元の属性を引き継ぐこと。
    #[test]
    fn explode_keeps_layer_color_and_group() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (id, gid) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let id = ctx.add_entity(rect_entity());
            let mut create = CreateGroup::new("GROUP", "枠", vec![id]);
            create.execute(&mut ctx).unwrap();
            (id, create.created().unwrap())
        };
        let original = e.get(id).unwrap().clone();

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        for (_, entity) in ctx.entities().iter() {
            assert_eq!(entity.layer, original.layer);
            assert_eq!(entity.color, original.color);
            assert_eq!(entity.group, Some(gid), "グループ所属も引き継ぐ");
        }
    }

    #[test]
    fn explode_undo_restores_the_original_entity_with_the_same_id() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(rect_entity())
        };
        let original = e.get(id).unwrap().clone();

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.entities().len(), 1);
        assert_eq!(
            ctx.entities().get(id),
            Some(&original),
            "同じ ID・同じ内容で戻ること"
        );
    }

    #[test]
    fn explode_redo_after_undo_works() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(rect_entity())
        };
        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();
        assert_eq!(ctx.entities().len(), 4);
    }

    /// 分解できない種類しか無ければ失敗すること（黙って何もしないより親切）。
    #[test]
    fn explode_with_nothing_explodable_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(line_entity(0.0))
        };
        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(cmd.execute(&mut ctx).is_err());
        assert_eq!(ctx.entities().len(), 1, "図面は変わらない");
    }

    #[test]
    fn explode_missing_target_fails_and_leaves_document_unchanged() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (alive, dead) = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let alive = ctx.add_entity(rect_entity());
            let dead = ctx.add_entity(rect_entity());
            ctx.remove_entity(dead).unwrap();
            (alive, dead)
        };

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![alive, dead]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::EntityNotFound));
        assert_eq!(ctx.entities().len(), 1, "分解されていないこと");
        assert!(matches!(
            ctx.entities().get(alive).unwrap().geom,
            Geometry::Polyline(_)
        ));
    }

    // ---- インスタンスの分解 -----------------------------------------------

    /// コンポーネントのインスタンスが中身へ分解されること。
    #[test]
    fn explode_expands_a_component_instance() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;
        use crate::geom::Circle;

        let (mut e, mut l, mut g, mut d) = new_parts();
        let target;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let contents = vec![
                Entity::new(
                    Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(1.0, 0.0))),
                    LayerId::ZERO,
                ),
                Entity::new(
                    Geometry::Circle(Circle::new(Point2::new(0.0, 0.0), 2.0)),
                    LayerId::ZERO,
                ),
            ];
            let mut def = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
            def.execute(&mut ctx).expect("定義");
            let def_id = def.created().expect("ID");

            let mut ins = InsertInstance::new(
                "INSERT",
                def_id,
                Placement::at(Point2::new(10.0, 0.0)),
                LayerId::ZERO,
            );
            ins.execute(&mut ctx).expect("配置");
            target = ins.created().expect("ID");
        }
        assert_eq!(e.len(), 1, "インスタンス 1 件");

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![target]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("分解できる");
        }

        assert_eq!(e.len(), 2, "線分 1 本 + 円 1 つ");
        assert!(!e.contains(target), "インスタンスは消える");
        assert_eq!(d.len(), 1, "定義は残る");

        // ワールド座標へ移った位置になっていること。
        let line = e
            .iter()
            .find_map(|(_, ent)| match &ent.geom {
                Geometry::Line(l) => Some(*l),
                _ => None,
            })
            .expect("線分があるはず");
        assert!(
            crate::geom::tolerance::eq_len(line.a.x, 10.0),
            "配置ぶん動いている: {}",
            line.a.x
        );
    }

    /// **分解すると定義の中身のレイヤに戻ること。**
    ///
    /// インスタンス側のレイヤを被せると、分解しただけで図面の色分けが崩れる。
    /// AutoCAD もブロックを分解すると中身のレイヤに戻る。
    #[test]
    fn explode_restores_the_layers_of_the_contents() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;
        use crate::layer::{AciColor, Layer};

        let (mut e, mut l, mut g, mut d) = new_parts();
        let inner_layer = l.insert(Layer::new("中身", AciColor::RED));
        let outer_layer = l.insert(Layer::new("配置先", AciColor(5)));

        let target;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let contents = vec![Entity::new(
                Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(1.0, 0.0))),
                inner_layer,
            )];
            let mut def = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
            def.execute(&mut ctx).expect("定義");
            let def_id = def.created().expect("ID");

            // インスタンスは別のレイヤに置く。
            let mut ins =
                InsertInstance::new("INSERT", def_id, Placement::at(Point2::ORIGIN), outer_layer);
            ins.execute(&mut ctx).expect("配置");
            target = ins.created().expect("ID");
        }

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![target]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("分解できる");
        }

        let (_, piece) = e.iter().next().expect("1 件あるはず");
        assert_eq!(
            piece.layer, inner_layer,
            "中身のレイヤに戻る（配置先のレイヤにならない）"
        );
    }

    /// 中身は、インスタンスと同じグループに入る。グループに入っていなければ、どこにも入らない。
    #[test]
    fn explode_keeps_the_contents_in_the_group() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;

        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let contents = vec![line_entity(0.0), line_entity(1.0)];
        let mut def = DefineComponent::new("COMPONENT", "矢印", Point2::ORIGIN, contents);
        def.execute(&mut ctx).unwrap();
        let mut place = || {
            let at = Placement::at(Point2::ORIGIN);
            let mut ins = InsertInstance::new("INSERT", def.created().unwrap(), at, LayerId::ZERO);
            ins.execute(&mut ctx).unwrap();
            ins.created().unwrap()
        };
        let (grouped, alone) = (place(), place());
        let mut group = CreateGroup::new("GROUP", "寸法1", vec![grouped]);
        group.execute(&mut ctx).unwrap();

        for (target, expected) in [(grouped, group.created()), (alone, None)] {
            let mut cmd = ExplodeEntities::new("EXPLODE", vec![target]);
            cmd.execute(&mut ctx).unwrap();
            let of = |id: &EntityId| ctx.entities().get(*id).unwrap().group;
            let groups: Vec<_> = cmd.created().iter().map(of).collect();
            assert_eq!(groups, [expected; 2]);
        }
    }

    /// 分解の Undo でインスタンスが同じ ID で戻ること。
    #[test]
    fn explode_undo_restores_the_instance() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;

        let (mut e, mut l, mut g, mut d) = new_parts();
        let target;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let contents = vec![Entity::new(
                Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(1.0, 0.0))),
                LayerId::ZERO,
            )];
            let mut def = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
            def.execute(&mut ctx).expect("定義");
            let mut ins = InsertInstance::new(
                "INSERT",
                def.created().expect("ID"),
                Placement::at(Point2::ORIGIN),
                LayerId::ZERO,
            );
            ins.execute(&mut ctx).expect("配置");
            target = ins.created().expect("ID");
        }
        let before = e.get(target).cloned().expect("あるはず");

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![target]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("分解");
            cmd.undo(&mut ctx).expect("戻す");
        }
        assert_eq!(e.len(), 1);
        assert_eq!(e.get(target), Some(&before), "同じ ID・内容で戻る");
    }

    /// 頂点が重なった所（DXF から読んだ図面にある）からは何も作らない。どの区間にも長さが無い
    /// ポリラインは、作れるものが無いので消さずに残す。
    #[test]
    fn explode_makes_nothing_from_empty_segments() {
        use crate::geom::PolyVertex;

        let v = |x: f64, y: f64, bulge: f64| PolyVertex::new(Point2::new(x, y), bulge);
        // 始点を重ねて閉じた三角形。途中の頂点も重なり、片方にはふくらみまである。
        let doubled = Polyline::with_bulges(
            vec![
                v(0.0, 0.0, 0.0),
                v(10.0, 0.0, 1.0),
                v(10.0, 0.0, 0.0),
                v(10.0, 5.0, 0.0),
                v(0.0, 0.0, 0.0),
            ],
            true,
        );
        let point = Polyline::with_bulges(vec![v(3.0, 3.0, 1.0); 3], true);

        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let [doubled, point] = [doubled, point]
            .map(|p| ctx.add_entity(Entity::new(Geometry::Polyline(p), LayerId::ZERO)));

        let mut cmd = ExplodeEntities::new("EXPLODE", vec![doubled, point]);
        cmd.execute(&mut ctx).unwrap();
        assert_eq!(cmd.created().len(), 3, "三角形の 3 辺だけ");
        for id in cmd.created() {
            let Geometry::Line(side) = &ctx.entities().get(*id).unwrap().geom else {
                panic!("線分のはず")
            };
            assert!(!side.is_degenerate(), "長さ 0 の線分: {side:?}");
        }
        assert!(ctx.entities().contains(point), "作れないものは残す");

        let mut only_point = ExplodeEntities::new("EXPLODE", vec![point]);
        assert!(matches!(
            only_point.execute(&mut ctx),
            Err(CadError::NotEditable(_))
        ));
    }

    /// 円弧の区間は円弧に、直線の区間は線分になる。時計回りの区間も同じ形の円弧になる。
    #[test]
    fn explode_turns_arcs_into_arcs() {
        use crate::geom::tolerance::eq_len;
        use crate::geom::PolyVertex;

        let p = |x: f64, y: f64| Point2::new(x, y);
        let bent = Polyline::with_bulges(
            vec![
                PolyVertex::new(p(-5.0, 0.0), 1.0),
                PolyVertex::new(p(5.0, 0.0), 0.0),
                PolyVertex::new(p(5.0, 10.0), -1.0),
                // ほとんど直線（弧の高さ 0.01 µ）。中心と半径では表せないので線分にする。
                PolyVertex::new(p(5.0, 20.0), 1.0 / 5.0e8),
            ],
            true,
        );
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut entity = Entity::new(Geometry::Polyline(bent.clone()), LayerId::ZERO);
        entity.color = crate::layer::ColorSpec::Aci(crate::layer::AciColor(3));
        let id = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            ctx.add_entity(entity.clone())
        };
        let mut cmd = ExplodeEntities::new("EXPLODE", vec![id]);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        cmd.execute(&mut ctx).unwrap();

        let pieces: Vec<Entity> = cmd
            .created()
            .iter()
            .map(|id| ctx.entities().get(*id).unwrap().clone())
            .collect();
        assert_eq!(pieces.len(), 4);
        assert!(
            pieces.iter().all(|p| p.color == entity.color),
            "色は引き継ぐ"
        );
        let Geometry::Arc(first) = pieces[0].geom else {
            panic!("円弧のはず: {:?}", pieces[0].geom)
        };
        assert!(first.center.eq_tol(p(0.0, 0.0)) && eq_len(first.radius, 5.0));
        assert!(first.start_point().eq_tol(p(-5.0, 0.0)));
        assert!(first.end_point().eq_tol(p(5.0, 0.0)));
        assert!(first.mid_point().eq_tol(p(0.0, -5.0)));
        assert_eq!(
            pieces[1].geom,
            Geometry::Line(Line::new(p(5.0, 0.0), p(5.0, 10.0)))
        );
        // 時計回りの区間は、反時計回りの円弧（両端が入れ替わる）で同じ側へふくらむ。
        let Geometry::Arc(second) = pieces[2].geom else {
            panic!("円弧のはず: {:?}", pieces[2].geom)
        };
        assert!(second.start_point().eq_tol(p(5.0, 20.0)));
        assert!(second.end_point().eq_tol(p(5.0, 10.0)));
        assert!(second.mid_point().eq_tol(p(0.0, 15.0)));
        assert_eq!(
            pieces[3].geom,
            Geometry::Line(Line::new(p(5.0, 20.0), p(-5.0, 0.0)))
        );

        cmd.undo(&mut ctx).unwrap();
        assert_eq!(ctx.entities().get(id), Some(&entity), "Undo で元のとおり");
        assert_eq!(ctx.entities().len(), 1);
    }
}
