//! レイヤ操作のコマンド（追加・属性変更・改名・削除・移動）。
//!
//! 現在レイヤの切り替えはコマンドではない（[`Document::set_current_layer`](crate::Document::set_current_layer)）。

use super::{Command, Created, EditCtx};
use crate::entity::{Entity, EntityId};
use crate::error::{CadError, Result};
use crate::layer::{AciColor, Layer, LayerId, LineType};

/// レイヤを追加する。
#[derive(Debug)]
pub struct AddLayer {
    name: String,
    color: AciColor,
    /// 作ったレイヤ。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Layer>,
}

impl AddLayer {
    /// 名前と色を指定して作る。
    #[must_use]
    pub fn new(name: impl Into<String>, color: AciColor) -> Self {
        Self {
            name: name.into(),
            color,
            created: Created::new(),
        }
    }

    /// 適用後に割り当てられた ID。適用前は `None`。
    #[must_use]
    pub fn created(&self) -> Option<LayerId> {
        self.created.first()
    }
}

impl Command for AddLayer {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let layer = Layer::new(self.name.clone(), self.color);
        self.created.add(ctx, layer)?;
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        "LAYER_ADD"
    }
}

/// レイヤの属性を変更する（色 / 表示 / ロック / 線種 のうち指定されたものだけ）。
#[derive(Debug)]
pub struct SetLayerProperties {
    target: LayerId,
    color: Option<AciColor>,
    visible: Option<bool>,
    locked: Option<bool>,
    linetype: Option<LineType>,
    /// Undo で戻すための、適用直前の全属性。
    prev: Option<Layer>,
}

impl SetLayerProperties {
    /// 対象レイヤを指定して作る。ビルダーメソッドで変更したい属性だけ指定する。
    #[must_use]
    pub fn new(target: LayerId) -> Self {
        Self {
            target,
            color: None,
            visible: None,
            locked: None,
            linetype: None,
            prev: None,
        }
    }

    /// 色を変更する。
    #[must_use]
    pub fn color(mut self, c: AciColor) -> Self {
        self.color = Some(c);
        self
    }

    /// 表示/非表示を変更する。
    #[must_use]
    pub fn visible(mut self, v: bool) -> Self {
        self.visible = Some(v);
        self
    }

    /// ロック状態を変更する。
    #[must_use]
    pub fn locked(mut self, v: bool) -> Self {
        self.locked = Some(v);
        self
    }

    /// 線種を変更する。
    #[must_use]
    pub fn linetype(mut self, t: LineType) -> Self {
        self.linetype = Some(t);
        self
    }
}

impl Command for SetLayerProperties {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let layer = ctx.layer_mut(self.target)?;
        // Redo で 2 度目に実行されることがあるので、必ず作り直す。
        self.prev = Some(layer.clone());
        if let Some(c) = self.color {
            layer.color = c;
        }
        if let Some(v) = self.visible {
            layer.visible = v;
        }
        if let Some(v) = self.locked {
            layer.locked = v;
        }
        if let Some(t) = self.linetype {
            layer.linetype = t;
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if let Some(prev) = self.prev.take() {
            let layer = ctx.layer_mut(self.target)?;
            *layer = prev;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        "LAYER_PROPS"
    }
}

/// レイヤの、表示かロックの切り替え。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerSwitch {
    /// 表示する・隠す。
    Visible(bool),
    /// ロックする・外す。
    Locked(bool),
}

/// いくつものレイヤの表示・ロックを、1 手でまとめて切り替える（ADR-0071）。
#[derive(Debug)]
pub struct SwitchLayers {
    name: &'static str,
    changes: Vec<(LayerId, LayerSwitch)>,
    /// Undo で戻す、切り替える前の表示とロック。
    prev: Vec<(LayerId, bool, bool)>,
}

impl SwitchLayers {
    /// 履歴に出す名前と、切り替えるものから作る。
    #[must_use]
    pub fn new(name: &'static str, changes: Vec<(LayerId, LayerSwitch)>) -> Self {
        Self {
            name,
            changes,
            prev: Vec::new(),
        }
    }
}

impl Command for SwitchLayers {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 途中で失敗して一部だけ変わらないように、先に全部あるかを見る。
        let missing = |(id, _): &(LayerId, _)| ctx.layers().get(*id).is_none();
        if self.changes.iter().any(missing) {
            return Err(CadError::LayerNotFound);
        }
        self.prev.clear();
        for (id, switch) in &self.changes {
            let layer = ctx.layer_mut(*id)?;
            self.prev.push((*id, layer.visible, layer.locked));
            match *switch {
                LayerSwitch::Visible(visible) => layer.visible = visible,
                LayerSwitch::Locked(locked) => layer.locked = locked,
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 逆順に戻すので、同じレイヤが 2 回あっても最初の状態に戻る。
        for (id, visible, locked) in self.prev.drain(..).rev() {
            let layer = ctx.layer_mut(id)?;
            layer.visible = visible;
            layer.locked = locked;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// レイヤ名を変更する。
#[derive(Debug)]
pub struct RenameLayer {
    target: LayerId,
    new_name: String,
    /// Undo で戻すための、変更前の名前。
    prev_name: Option<String>,
}

impl RenameLayer {
    /// 対象レイヤと新しい名前を指定して作る。
    #[must_use]
    pub fn new(target: LayerId, new_name: impl Into<String>) -> Self {
        Self {
            target,
            new_name: new_name.into(),
            prev_name: None,
        }
    }
}

impl Command for RenameLayer {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 判定は `LayerTable::check_rename` に 1 つだけ置く（レイヤパネルも適用の前に同じものを見る）。
        // 自分自身への改名（no-op）は通り、別レイヤとの名前衝突だけ拒否する。
        ctx.layers().check_rename(self.target, &self.new_name)?;
        let old = ctx.rename_layer(self.target, self.new_name.clone())?;
        self.prev_name = Some(old);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if let Some(prev) = self.prev_name.take() {
            ctx.rename_layer(self.target, prev)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        "LAYER_RENAME"
    }
}

/// レイヤを削除する。所属エンティティも一緒に消し、Undo で両方戻す。
///
/// **コンポーネントの中身が使っているレイヤは削除できない**（[`CadError::LayerInUse`]）。
/// 中身まで一緒に消すと、図面のあちこちにある配置の形が黙って変わる。放っておくと中身が
/// 存在しないレイヤを指し、分解した図形が描かれも選ばれもしなくなる（ADR-0067）。
#[derive(Debug)]
pub struct DeleteLayer {
    target: LayerId,
    /// Undo で元の `LayerId` のまま戻すために保持する、削除したレイヤ本体。
    removed_layer: Option<Layer>,
    /// Undo で元の `EntityId` のまま戻すために保持する、削除したエンティティ。
    removed_entities: Vec<(EntityId, Entity)>,
    /// 一度消したことがある（＝いまはやり直し）。
    is_redo: bool,
}

impl DeleteLayer {
    /// 削除対象を指定して作る。
    #[must_use]
    pub fn new(target: LayerId) -> Self {
        Self {
            target,
            removed_layer: None,
            removed_entities: Vec::new(),
            is_redo: false,
        }
    }
}

impl Command for DeleteLayer {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if self.target == LayerId::ZERO {
            return Err(CadError::NotEditable("レイヤ \"0\" は削除できません"));
        }
        // 取り消しで戻ったレイヤを現在レイヤにしてからでも、やり直せる。切り替えは履歴に無いので、
        // ここで断ると、その先の操作までやり直せなくなる。消した後の現在レイヤは `"0"`。
        if !self.is_redo && ctx.layers().current() == self.target {
            return Err(CadError::NotEditable("現在レイヤは削除できません"));
        }
        let layer = ctx
            .layers()
            .get(self.target)
            .ok_or(CadError::LayerNotFound)?;
        if let Some(users) = ctx.definitions().layer_users().get(&self.target) {
            return Err(CadError::LayerInUse {
                layer: layer.name.clone(),
                components: users.iter().map(|name| (*name).to_owned()).collect(),
            });
        }

        // 所属エンティティを先に確定させてから削除する。
        let ids: Vec<EntityId> = ctx
            .entities()
            .iter()
            .filter(|(_, e)| e.layer == self.target)
            .map(|(id, _)| id)
            .collect();

        // 「全部成功するか、何も変えずに失敗するか」を守るため、途中で失敗したら
        // ここまでに削除した分を元の ID のまま戻してから Err を返す。
        self.removed_entities.clear();
        for id in ids {
            match ctx.remove_entity(id) {
                Ok(e) => self.removed_entities.push((id, e)),
                Err(err) => {
                    for (rid, re) in self.removed_entities.drain(..).rev() {
                        let _ = ctx.restore_entity(rid, re);
                    }
                    return Err(err);
                }
            }
        }

        match ctx.remove_layer(self.target) {
            Ok(layer) => {
                self.removed_layer = Some(layer);
                self.is_redo = true;
                Ok(())
            }
            Err(err) => {
                for (rid, re) in self.removed_entities.drain(..).rev() {
                    let _ = ctx.restore_entity(rid, re);
                }
                Err(err)
            }
        }
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if let Some(layer) = self.removed_layer.take() {
            ctx.restore_layer(self.target, layer)?;
        }
        // レイヤ削除と逆順に、元の ID のままエンティティを戻す。
        for (id, entity) in self.removed_entities.drain(..).rev() {
            ctx.restore_entity(id, entity)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        "LAYER_DELETE"
    }
}

/// 選択したエンティティを別のレイヤへ移す。
#[derive(Debug)]
pub struct MoveEntitiesToLayer {
    targets: Vec<EntityId>,
    dest: LayerId,
    /// Undo で元のレイヤへ正確に戻すための退避先。
    prev: Vec<(EntityId, LayerId)>,
}

impl MoveEntitiesToLayer {
    /// 移動対象と移動先レイヤを指定して作る。
    #[must_use]
    pub fn new(targets: Vec<EntityId>, dest: LayerId) -> Self {
        Self {
            targets,
            dest,
            prev: Vec::new(),
        }
    }
}

impl Command for MoveEntitiesToLayer {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if ctx.layers().get(self.dest).is_none() {
            return Err(CadError::LayerNotFound);
        }

        // Redo で 2 度目に実行されることがあるので、必ず作り直す。
        self.prev.clear();
        for id in &self.targets {
            match ctx.entity_mut(*id) {
                Ok(e) => {
                    self.prev.push((*id, e.layer));
                    e.layer = self.dest;
                }
                Err(err) => {
                    // 「全部成功するか、何も変えずに失敗するか」を守るため、
                    // ここまでに移動した分を元のレイヤへ戻してから Err を返す。
                    for (rid, rl) in self.prev.drain(..).rev() {
                        if let Ok(e) = ctx.entity_mut(rid) {
                            e.layer = rl;
                        }
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 逆順に戻すので、同じ図形が 2 回指定されていても最初のレイヤに戻る。
        for (id, layer) in self.prev.drain(..).rev() {
            let e = ctx.entity_mut(id)?;
            e.layer = layer;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        "LAYER_MOVE_ENTITIES"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::DefinitionTable;
    use crate::entity::{EntityStore, Geometry};
    use crate::geom::{Line, Point2};
    use crate::group::GroupTable;
    use crate::layer::LayerTable;

    fn line_entity(layer: LayerId) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0))),
            layer,
        )
    }

    /// テスト用の `EntityStore` / `LayerTable` の組。`EditCtx` はこの 2 つの
    /// `&mut` からしか作れない。
    fn new_parts() -> (EntityStore, LayerTable, GroupTable, DefinitionTable) {
        (
            EntityStore::new(),
            LayerTable::new(),
            GroupTable::new(),
            DefinitionTable::new(),
        )
    }

    // ---- AddLayer -----------------------------------------------------

    #[test]
    fn add_layer_execute_creates_and_returns_id() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = AddLayer::new("WALL", AciColor::RED);
        assert!(cmd.created().is_none(), "適用前は None のはず");
        cmd.execute(&mut ctx).unwrap();

        let id = cmd.created().expect("適用後は Some のはず");
        assert_eq!(ctx.layers().get(id).unwrap().name, "WALL");
        assert_eq!(ctx.layers().get(id).unwrap().color, AciColor::RED);
        assert_eq!(ctx.layers().by_name("WALL"), Some(id));
    }

    #[test]
    fn add_layer_undo_removes_it_exactly() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let before = ctx.layers().len();

        let mut cmd = AddLayer::new("WALL", AciColor::RED);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.layers().len(), before);
        assert_eq!(ctx.layers().by_name("WALL"), None);
        assert!(cmd.created().is_none());
    }

    /// Redo で同じ `LayerId` になること（Issue #92）。
    ///
    /// 変わると、このレイヤを指す後のコマンドの Redo が失敗し、このレイヤに描いた図形が
    /// 存在しないレイヤに付いたまま戻る。
    #[test]
    fn add_layer_redo_after_undo_recreates_with_the_same_id() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = AddLayer::new("WALL", AciColor::RED);
        cmd.execute(&mut ctx).unwrap();
        let first = cmd.created();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(cmd.created(), first);
        let id = cmd.created().expect("Redo 後も Some のはず");
        assert_eq!(ctx.layers().get(id).unwrap().name, "WALL");
        assert_eq!(ctx.layers().by_name("WALL"), Some(id));
    }

    /// Redo の直前に同じ名前のレイヤがあれば、何も変えずに失敗すること。
    #[test]
    fn add_layer_redo_is_refused_when_the_name_is_taken() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = AddLayer::new("WALL", AciColor::RED);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        let other = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        assert!(matches!(
            cmd.execute(&mut ctx),
            Err(CadError::NotEditable(_))
        ));
        assert!(cmd.created().is_none());
        assert_eq!(ctx.layers().len(), 2, "レイヤ 0 と、先にあった WALL だけ");
        assert_eq!(ctx.layers().by_name("WALL"), Some(other));
    }

    // ---- SwitchLayers --------------------------------------------------

    /// 1 手で全部戻り、やり直せる。無いレイヤが混ざっていたら、何も変えずに断る。
    #[test]
    fn switch_layers_changes_them_all_in_one_step() {
        let mut doc = crate::Document::new();
        for name in ["壁", "家具"] {
            doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
                .unwrap();
        }
        let id = |doc: &crate::Document, name| doc.layers().by_name(name).unwrap();
        let (wall, desk) = (id(&doc, "壁"), id(&doc, "家具"));
        let states = |doc: &crate::Document| -> Vec<(bool, bool)> {
            let layers = doc.layers().iter();
            layers.map(|(_, l)| (l.visible, l.locked)).collect()
        };
        let before = states(&doc);
        let changes = vec![
            (wall, LayerSwitch::Visible(false)),
            (desk, LayerSwitch::Locked(true)),
            (wall, LayerSwitch::Locked(true)),
        ];
        doc.apply(Box::new(SwitchLayers::new("LAYISO", changes.clone())))
            .unwrap();
        let after = vec![(true, false), (false, true), (true, true)];
        assert_eq!(states(&doc), after);
        assert_eq!(doc.undo().unwrap(), Some("LAYISO"));
        assert_eq!(states(&doc), before);
        doc.redo().unwrap();
        assert_eq!(states(&doc), after);

        doc.undo().unwrap();
        doc.undo().unwrap();
        assert!(doc.layers().get(desk).is_none(), "前提: 家具は無い");
        let refused = doc.apply(Box::new(SwitchLayers::new("LAYISO", changes)));
        assert!(matches!(refused, Err(CadError::LayerNotFound)));
        assert_eq!(states(&doc), before[..2]);
    }

    // ---- SetLayerProperties --------------------------------------------

    #[test]
    fn set_layer_properties_execute_changes_only_specified_fields() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = SetLayerProperties::new(id)
            .color(AciColor::RED)
            .locked(true);
        cmd.execute(&mut ctx).unwrap();

        let layer = ctx.layers().get(id).unwrap();
        assert_eq!(layer.color, AciColor::RED);
        assert!(layer.locked);
        assert!(layer.visible, "指定していない属性は変わらないこと");
        assert_eq!(layer.linetype, LineType::Continuous);
    }

    #[test]
    fn set_layer_properties_undo_restores_all_fields() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = SetLayerProperties::new(id)
            .color(AciColor::RED)
            .visible(false)
            .locked(true)
            .linetype(LineType::Dashed);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        let layer = ctx.layers().get(id).unwrap();
        assert_eq!(layer.color, AciColor::WHITE);
        assert!(layer.visible);
        assert!(!layer.locked);
        assert_eq!(layer.linetype, LineType::Continuous);
    }

    #[test]
    fn set_layer_properties_redo_after_undo_reapplies() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = SetLayerProperties::new(id).linetype(LineType::Center);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.layers().get(id).unwrap().linetype, LineType::Center);
    }

    #[test]
    fn set_layer_properties_missing_layer_fails() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        // 追加してすぐ削除し、存在しない ID を用意する。
        let ghost = ctx.add_layer(Layer::new("GHOST", AciColor::WHITE));
        ctx.remove_layer(ghost).unwrap();

        let mut cmd = SetLayerProperties::new(ghost).color(AciColor::RED);
        let result = cmd.execute(&mut ctx);
        assert_eq!(result, Err(CadError::LayerNotFound));
    }

    #[test]
    fn hidden_layer_still_hides_and_disables_entity() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("HIDDEN", AciColor::WHITE));
        let mut cmd = SetLayerProperties::new(id).visible(false);
        cmd.execute(&mut ctx).unwrap();

        let e = line_entity(id);
        assert!(!ctx.layers().is_entity_visible(&e));
        assert!(!ctx.layers().is_entity_editable(&e));
    }

    #[test]
    fn locked_layer_still_visible_but_not_editable() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("LOCKED", AciColor::WHITE));
        let mut cmd = SetLayerProperties::new(id).locked(true);
        cmd.execute(&mut ctx).unwrap();

        let e = line_entity(id);
        assert!(ctx.layers().is_entity_visible(&e));
        assert!(!ctx.layers().is_entity_editable(&e));
    }

    // ---- RenameLayer -----------------------------------------------------

    #[test]
    fn rename_layer_execute_updates_name_and_by_name_map() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = RenameLayer::new(id, "STRUCTURE");
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.layers().get(id).unwrap().name, "STRUCTURE");
        assert_eq!(ctx.layers().by_name("WALL"), None);
        assert_eq!(ctx.layers().by_name("STRUCTURE"), Some(id));
    }

    #[test]
    fn rename_layer_undo_restores_name_and_by_name_map() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = RenameLayer::new(id, "STRUCTURE");
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.layers().get(id).unwrap().name, "WALL");
        assert_eq!(ctx.layers().by_name("STRUCTURE"), None);
        assert_eq!(ctx.layers().by_name("WALL"), Some(id));
    }

    #[test]
    fn rename_layer_redo_after_undo_renames_again() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let mut cmd = RenameLayer::new(id, "STRUCTURE");
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.layers().get(id).unwrap().name, "STRUCTURE");
        assert_eq!(ctx.layers().by_name("STRUCTURE"), Some(id));
    }

    #[test]
    fn rename_layer_zero_is_rejected() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = RenameLayer::new(LayerId::ZERO, "NOT_ZERO");
        let result = cmd.execute(&mut ctx);

        assert!(matches!(result, Err(CadError::NotEditable(_))));
        assert_eq!(ctx.layers().get(LayerId::ZERO).unwrap().name, "0");
    }

    #[test]
    fn rename_layer_to_existing_other_name_is_rejected() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let a = ctx.add_layer(Layer::new("A", AciColor::WHITE));
        let _b = ctx.add_layer(Layer::new("B", AciColor::WHITE));

        let mut cmd = RenameLayer::new(a, "B");
        let result = cmd.execute(&mut ctx);

        assert!(matches!(result, Err(CadError::NotEditable(_))));
        assert_eq!(ctx.layers().get(a).unwrap().name, "A", "変更されないこと");
    }

    #[test]
    fn rename_layer_to_own_name_is_a_noop() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let a = ctx.add_layer(Layer::new("A", AciColor::WHITE));

        let mut cmd = RenameLayer::new(a, "A");
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.layers().get(a).unwrap().name, "A");
        assert_eq!(ctx.layers().by_name("A"), Some(a));
    }

    /// `RenameLayer` の成否と `LayerTable::check_rename` が、どの候補名でも一致すること。
    /// （判定の二重管理を防ぐ。`RenameLayer` が判定を `check_rename` に任せている証拠でもある）
    #[test]
    fn rename_layer_agrees_with_check_rename_for_every_candidate() {
        let candidates = [
            "A",
            "B",
            "0",
            "b",
            "B ",
            " B",
            "",
            " ",
            "C",
            "A ",
            "レイヤ",
            "ＡＢ",
        ];
        for target_name in ["A", "0"] {
            for candidate in candidates {
                let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
                let mut ctx =
                    EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
                let a = ctx.add_layer(Layer::new("A", AciColor::WHITE));
                let _b = ctx.add_layer(Layer::new("B", AciColor::WHITE));
                let target = if target_name == "0" { LayerId::ZERO } else { a };

                let expected = ctx.layers().check_rename(target, candidate);
                let actual = RenameLayer::new(target, candidate).execute(&mut ctx);
                assert_eq!(
                    expected.is_ok(),
                    actual.is_ok(),
                    "{target_name} -> {candidate:?}"
                );
                assert_eq!(
                    expected.err(),
                    actual.err(),
                    "{target_name} -> {candidate:?}"
                );
            }
        }
    }

    #[test]
    fn rename_layer_missing_layer_fails() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("GHOST", AciColor::WHITE));
        ctx.remove_layer(id).unwrap();

        let mut cmd = RenameLayer::new(id, "ANYTHING");
        let result = cmd.execute(&mut ctx);
        assert_eq!(result, Err(CadError::LayerNotFound));
    }

    // ---- DeleteLayer -----------------------------------------------------

    #[test]
    fn delete_layer_execute_removes_layer_and_its_entities() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let e1 = ctx.add_entity(line_entity(id));
        let e2 = ctx.add_entity(line_entity(id));
        let survivor = ctx.add_entity(line_entity(LayerId::ZERO));

        let mut cmd = DeleteLayer::new(id);
        cmd.execute(&mut ctx).unwrap();

        assert!(ctx.layers().get(id).is_none());
        assert!(!ctx.entities().contains(e1));
        assert!(!ctx.entities().contains(e2));
        assert!(ctx.entities().contains(survivor), "他レイヤの要素は残る");
    }

    #[test]
    fn delete_layer_undo_restores_layer_and_entities_with_same_ids() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::RED));
        let e1 = ctx.add_entity(line_entity(id));
        let e2 = ctx.add_entity(line_entity(id));

        let mut cmd = DeleteLayer::new(id);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        let layer = ctx.layers().get(id).expect("レイヤが元の ID で戻る");
        assert_eq!(layer.name, "WALL");
        assert_eq!(layer.color, AciColor::RED);
        assert!(
            ctx.entities().contains(e1) && ctx.entities().contains(e2),
            "エンティティが元の ID で戻ること"
        );
        assert_eq!(ctx.layers().by_name("WALL"), Some(id));
    }

    #[test]
    fn delete_layer_redo_after_undo_removes_again() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let e1 = ctx.add_entity(line_entity(id));

        let mut cmd = DeleteLayer::new(id);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert!(ctx.layers().get(id).is_none());
        assert!(!ctx.entities().contains(e1));
    }

    #[test]
    fn delete_layer_zero_is_rejected() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = DeleteLayer::new(LayerId::ZERO);
        let result = cmd.execute(&mut ctx);

        assert!(matches!(result, Err(CadError::NotEditable(_))));
        assert!(ctx.layers().get(LayerId::ZERO).is_some());
    }

    #[test]
    fn delete_current_layer_is_rejected() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let id = layers.insert(Layer::new("WALL", AciColor::WHITE));
        layers.set_current(id);
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);

        let mut cmd = DeleteLayer::new(id);
        let result = cmd.execute(&mut ctx);

        assert!(matches!(result, Err(CadError::NotEditable(_))));
        assert!(ctx.layers().get(id).is_some(), "拒否されたので残っている");
    }

    #[test]
    fn delete_layer_missing_layer_fails() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("GHOST", AciColor::WHITE));
        ctx.remove_layer(id).unwrap();

        let mut cmd = DeleteLayer::new(id);
        let result = cmd.execute(&mut ctx);
        assert_eq!(result, Err(CadError::LayerNotFound));
    }

    // ---- MoveEntitiesToLayer -----------------------------------------------

    #[test]
    fn move_entities_to_layer_execute_changes_layer() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let dest = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let a = ctx.add_entity(line_entity(LayerId::ZERO));
        let b = ctx.add_entity(line_entity(LayerId::ZERO));

        let mut cmd = MoveEntitiesToLayer::new(vec![a, b], dest);
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.entities().get(a).unwrap().layer, dest);
        assert_eq!(ctx.entities().get(b).unwrap().layer, dest);
    }

    #[test]
    fn move_entities_to_layer_undo_restores_original_layers() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let dest = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let a = ctx.add_entity(line_entity(LayerId::ZERO));

        let mut cmd = MoveEntitiesToLayer::new(vec![a], dest);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();

        assert_eq!(ctx.entities().get(a).unwrap().layer, LayerId::ZERO);
    }

    #[test]
    fn move_entities_to_layer_redo_after_undo_moves_again() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let dest = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let a = ctx.add_entity(line_entity(LayerId::ZERO));

        let mut cmd = MoveEntitiesToLayer::new(vec![a], dest);
        cmd.execute(&mut ctx).unwrap();
        cmd.undo(&mut ctx).unwrap();
        cmd.execute(&mut ctx).unwrap();

        assert_eq!(ctx.entities().get(a).unwrap().layer, dest);
    }

    #[test]
    fn move_entities_to_layer_missing_destination_fails_and_leaves_document_unchanged() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let ghost = ctx.add_layer(Layer::new("GHOST", AciColor::WHITE));
        ctx.remove_layer(ghost).unwrap();
        let a = ctx.add_entity(line_entity(LayerId::ZERO));

        let mut cmd = MoveEntitiesToLayer::new(vec![a], ghost);
        let result = cmd.execute(&mut ctx);

        assert_eq!(result, Err(CadError::LayerNotFound));
        assert_eq!(ctx.entities().get(a).unwrap().layer, LayerId::ZERO);
    }

    #[test]
    fn move_entities_to_layer_missing_entity_leaves_document_unchanged() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let dest = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let survivor = ctx.add_entity(line_entity(LayerId::ZERO));
        let doomed = ctx.add_entity(line_entity(LayerId::ZERO));
        ctx.remove_entity(doomed).unwrap();

        let mut cmd = MoveEntitiesToLayer::new(vec![survivor, doomed], dest);
        let result = cmd.execute(&mut ctx);

        assert_eq!(result, Err(CadError::EntityNotFound));
        assert_eq!(
            ctx.entities().get(survivor).unwrap().layer,
            LayerId::ZERO,
            "失敗したので移動していないこと"
        );
    }

    // ---- LineType ----------------------------------------------------------

    #[test]
    fn linetype_dash_pattern_continuous_is_empty() {
        assert!(LineType::Continuous.dash_pattern_px().is_empty());
    }

    #[test]
    fn linetype_dash_pattern_others_are_nonempty() {
        assert!(!LineType::Dashed.dash_pattern_px().is_empty());
        assert!(!LineType::Center.dash_pattern_px().is_empty());
        assert!(!LineType::Hidden.dash_pattern_px().is_empty());
    }

    #[test]
    fn linetype_dxf_names() {
        assert_eq!(LineType::Continuous.dxf_name(), "CONTINUOUS");
        assert_eq!(LineType::Dashed.dxf_name(), "DASHED");
        assert_eq!(LineType::Center.dxf_name(), "CENTER");
        assert_eq!(LineType::Hidden.dxf_name(), "HIDDEN");
    }

    #[test]
    fn linetype_all_has_four_distinct_variants() {
        let all = LineType::all();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], LineType::Continuous);
        let mut sorted = all.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 4, "重複がないこと");
    }

    #[test]
    fn resolve_linetype_inherits_from_layer() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));
        let mut set = SetLayerProperties::new(id).linetype(LineType::Hidden);
        set.execute(&mut ctx).unwrap();

        let e = line_entity(id);
        assert_eq!(ctx.layers().resolve_linetype(&e), LineType::Hidden);
    }

    #[test]
    fn resolve_linetype_defaults_to_continuous_for_new_layer() {
        let (mut entities, mut layers, mut groups, mut definitions) = new_parts();
        let mut ctx = EditCtx::new(&mut entities, &mut layers, &mut groups, &mut definitions);
        let id = ctx.add_layer(Layer::new("WALL", AciColor::WHITE));

        let e = line_entity(id);
        assert_eq!(ctx.layers().resolve_linetype(&e), LineType::Continuous);
    }
}
