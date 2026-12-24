//! グループの操作と分解。

use super::{Command, EditCtx};
use crate::component::{self, DefinitionTable};
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::Segment;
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
    /// このコマンドが確保したグループ ID。
    ///
    /// **Undo でも捨てない。** Redo で作り直すときに同じ ID を使うため。
    /// ID が変わると、Undo スタックに残る他のコマンド（そのグループを指す
    /// `Ungroup` など）の参照が壊れる（[ADR-0004] と同じ理由）。
    ///
    /// [ADR-0004]: ../../../../docs/DECISIONS.md
    allocated: Option<GroupId>,
    /// いま図面にグループが存在するか。`undo` で false になる。
    active: bool,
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
            allocated: None,
            active: false,
            previous: Vec::new(),
        }
    }

    /// 適用後に作られたグループの ID。適用前は `None`。
    ///
    /// Undo したあとも同じ ID を返す（Redo で同じ ID を使い回すため）。
    #[must_use]
    pub fn created(&self) -> Option<GroupId> {
        self.active.then_some(self.allocated).flatten()
    }
}

impl Command for CreateGroup {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if self.targets.is_empty() {
            return Err(CadError::NotEditable("グループにする要素がありません"));
        }
        // Redo で再実行されるので毎回作り直す。
        self.previous.clear();

        // 2 回目以降（Redo）は最初に確保した ID をそのまま使う。
        let group = match self.allocated {
            Some(id) => {
                ctx.restore_group(id, Group::new(self.group_name.clone()))?;
                id
            }
            None => {
                let id = ctx.add_group(Group::new(self.group_name.clone()));
                self.allocated = Some(id);
                id
            }
        };
        self.active = true;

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
                    let _ = ctx.remove_group(group);
                    self.active = false;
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
        if self.active {
            if let Some(group) = self.allocated {
                ctx.remove_group(group)?;
            }
            self.active = false;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// グループを解除する。所属していた要素は残る。
#[derive(Debug)]
pub struct Ungroup {
    name: &'static str,
    target: GroupId,
    /// Undo 用に、取り除いたグループそのものを控える。
    removed: Option<Group>,
    /// Undo 用に、所属していた要素を控える。
    members: Vec<EntityId>,
}

impl Ungroup {
    /// 解除するグループを指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: GroupId) -> Self {
        Self {
            name,
            target,
            removed: None,
            members: Vec::new(),
        }
    }
}

impl Command for Ungroup {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.members.clear();

        // 所属はエンティティ側が持っているので、走査して集める。
        let members: Vec<EntityId> = ctx
            .entities()
            .iter()
            .filter(|(_, e)| e.group == Some(self.target))
            .map(|(id, _)| id)
            .collect();

        let removed = ctx.remove_group(self.target)?;

        for id in &members {
            // 直前に走査して得た ID なので必ず存在する。
            ctx.entity_mut(*id)?.group = None;
        }
        self.members = members;
        self.removed = Some(removed);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let Some(group) = self.removed.take() else {
            return Ok(());
        };
        ctx.restore_group(self.target, group)?;
        for id in self.members.drain(..) {
            ctx.entity_mut(id)?.group = Some(self.target);
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// ポリラインを線分と円弧の集合へ、インスタンスを定義の中身へ分解する。
///
/// 分解できない要素（線分・円・円弧・作図線）は素通しする。
/// レイヤ・色・グループ所属は元の要素から引き継ぐ。
#[derive(Debug)]
pub struct ExplodeEntities {
    name: &'static str,
    targets: Vec<EntityId>,
    /// Undo 用に、取り除いた元の要素を控える。
    removed: Vec<(EntityId, Entity)>,
    /// 適用で作られた要素。Undo で消す。
    created: Vec<EntityId>,
}

impl ExplodeEntities {
    /// 分解する対象を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, targets: Vec<EntityId>) -> Self {
        Self {
            name,
            targets,
            removed: Vec::new(),
            created: Vec::new(),
        }
    }

    /// 適用後に作られた要素の ID。適用前は空。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        &self.created
    }

    /// 分解した結果の図形。分解できないものは空を返す。
    fn pieces(entity: &Entity, defs: &DefinitionTable) -> Vec<Entity> {
        match &entity.geom {
            // ポリラインは区間ごとの線分・円弧へ。属性は元の要素から引き継ぐ。
            Geometry::Polyline(p) => p
                .segments()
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
            Geometry::Instance(i) => component::resolve_entities(i, defs),
            _ => Vec::new(),
        }
    }
}

impl Command for ExplodeEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // Redo で再実行されるので毎回作り直す。
        self.removed.clear();
        self.created.clear();

        for id in &self.targets {
            // `?` で早期リターンすると、それまでに分解した分が残ってしまう。
            // all-or-nothing を守るため、必ず巻き戻してから返す。
            let Some(entity) = ctx.entities().get(*id).cloned() else {
                self.rollback(ctx);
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
                    self.rollback(ctx);
                    return Err(e);
                }
            };
            self.removed.push((*id, removed));

            for piece in pieces {
                self.created.push(ctx.add_entity(piece));
            }
        }

        if self.removed.is_empty() {
            return Err(CadError::NotEditable("分解できる要素がありません"));
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for id in self.created.drain(..).rev() {
            ctx.remove_entity(id)?;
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

impl ExplodeEntities {
    /// 途中で失敗したときに、それまでの変更を巻き戻す。
    fn rollback(&mut self, ctx: &mut EditCtx<'_>) {
        for id in self.created.drain(..).rev() {
            let _ = ctx.remove_entity(id);
        }
        for (id, entity) in self.removed.drain(..).rev() {
            let _ = ctx.restore_entity(id, entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::EntityStore;
    use crate::geom::{Line, Point2, Polyline};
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
