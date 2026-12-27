//! 図面ドキュメント。
//!
//! エンティティ・レイヤ・Undo 履歴を束ねる。

use std::path::{Path, PathBuf};

use crate::command::{Applied, Command, EditCtx, UndoStack};
use crate::component::{shown_parts, DefinitionTable, FrameLimit};
use crate::entity::EntityStore;
use crate::error::{CadError, Result};
use crate::geom::Aabb;
use crate::group::GroupTable;
use crate::layer::{LayerId, LayerTable};
use crate::settings::DrawingSettings;

/// 1 つの図面。
///
/// # 変更経路は 3 つだけ
///
/// [`apply`](Self::apply) / [`undo`](Self::undo) / [`redo`](Self::redo) 以外に
/// エンティティを変更する手段を **意図的に用意していない**。
/// 現在レイヤだけは、図形を変えないので [`set_current_layer`](Self::set_current_layer) で切り替える。
/// `entities_mut` や `DerefMut` を生やすと、その瞬間に Undo の正しさが失われる。
#[derive(Debug)]
pub struct Document {
    entities: EntityStore,
    layers: LayerTable,
    groups: GroupTable,
    definitions: DefinitionTable,
    settings: DrawingSettings,
    history: UndoStack,
    revision: u64,
    /// いまの中身の番号。適用するたびに新しい番号になり、取り消し・やり直しでは**元の番号に戻る**
    /// （[`Self::revision`] は戻らずに増える）。
    state: u64,
    /// `path` のファイルと同じ中身の番号。無ければ、どこまで戻しても未保存（[`Self::mark_unsaved`]）。
    saved: Option<u64>,
    path: Option<PathBuf>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// レイヤ `"0"` だけを持つ空の図面。
    #[must_use]
    pub fn new() -> Self {
        DocumentCopy {
            entities: EntityStore::new(),
            layers: LayerTable::new(),
            groups: GroupTable::new(),
            definitions: DefinitionTable::new(),
            settings: DrawingSettings::default(),
        }
        .into_document()
    }

    /// 中身だけの写し。
    #[must_use]
    pub fn copy(&self) -> DocumentCopy {
        DocumentCopy {
            entities: self.entities.clone(),
            layers: self.layers.clone(),
            groups: self.groups.clone(),
            definitions: self.definitions.clone(),
            settings: self.settings,
        }
    }

    // ---- 参照 -------------------------------------------------------------

    /// エンティティ。
    #[must_use]
    pub fn entities(&self) -> &EntityStore {
        &self.entities
    }

    /// レイヤ。
    #[must_use]
    pub fn layers(&self) -> &LayerTable {
        &self.layers
    }

    /// グループ。
    #[must_use]
    pub fn groups(&self) -> &GroupTable {
        &self.groups
    }

    /// コンポーネント定義。
    #[must_use]
    pub fn definitions(&self) -> &DefinitionTable {
        &self.definitions
    }

    /// 図面の設定。
    #[must_use]
    pub fn settings(&self) -> &DrawingSettings {
        &self.settings
    }

    /// Undo 履歴。
    #[must_use]
    pub fn history(&self) -> &UndoStack {
        &self.history
    }

    /// 図面全体の境界ボックス。非表示のレイヤの図形も入る。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        self.entities.bbox(&self.definitions)
    }

    /// 見えている図形（[`shown_parts`]）の境界ボックス。全体表示に使う。見えるものが無ければ
    /// [`Aabb::EMPTY`]。
    ///
    /// 作図線は、[`Self::bbox`] と同じく数えない。コンポーネントの中身の作図線も、それだけを除く。
    #[must_use]
    pub fn shown_bbox(&self) -> Aabb {
        let (defs, layers, limit) = (&self.definitions, &self.layers, self.frame_limit());
        let entities = self.entities.iter();
        let shown = entities.flat_map(|(_, e)| shown_parts(e, defs, layers, &limit));
        shown
            .filter(|part| part.geom.is_bounded(defs))
            .fold(Aabb::EMPTY, |all, part| all.union(part.geom.bbox(defs)))
    }

    /// コンポーネントの配置を枠だけで見せる境目（ADR-0093）。見えている中身を扱うものは、全部これに従う。
    ///
    /// 呼ぶたびに図形を全部数える。図形ごとや毎フレームには求めず、版番号をキーに控える
    /// （空間インデックスが持っている。[`SpatialIndex::frame_limit`](crate::snap::SpatialIndex::frame_limit)）。
    #[must_use]
    pub fn frame_limit(&self) -> FrameLimit {
        let entities = self.entities.iter().map(|(_, e)| e);
        FrameLimit::of(entities, &self.definitions, &self.layers)
    }

    /// 変更のたびに増える版番号。
    ///
    /// `cad-app` 側の空間インデックスや描画キャッシュはこの値をキーにして
    /// 無効化を判断する。Undo/Redo でも増えるので、巻き戻しでもキャッシュが正しく捨てられる。
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 保存されていない変更があるか。**取り消し・やり直しで、保存したときの図面に戻れば `false`**
    /// （ADR-0079）。
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.state)
    }

    /// 関連づけられたファイルパス。
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    // ---- 変更 -------------------------------------------------------------

    /// コマンドを適用し、成功したら履歴に積む。
    ///
    /// 失敗した場合は履歴に積まず、版番号も進めない。
    ///
    /// # Errors
    ///
    /// コマンドの `execute` が失敗した場合。
    pub fn apply(&mut self, mut command: Box<dyn Command>) -> Result<()> {
        {
            let mut ctx = EditCtx::of_document(
                &mut self.entities,
                &mut self.layers,
                &mut self.groups,
                &mut self.definitions,
                &mut self.settings,
            );
            command.execute(&mut ctx)?;
            let out = ctx.out_of_range();
            if !out.is_empty() {
                command.undo(&mut ctx)?;
                // 前の版で作った図面には、始めから収まっていない図形がありうる。レイヤなどは変えられるようにする。
                if out.iter().any(|id| ctx.is_in_range(*id)) {
                    return Err(CadError::TooLarge);
                }
                command.execute(&mut ctx)?;
            }
        }
        self.revision += 1;
        // 版番号は戻らないので、中身の番号に使っても重ならない。
        let (before, after) = (self.state, self.revision);
        self.state = after;
        self.history.push(Applied {
            command,
            before,
            after,
        });
        Ok(())
    }

    /// 直前の操作を取り消す。取り消した操作の名前を返す。
    ///
    /// # Errors
    ///
    /// コマンドの `undo` が失敗した場合。このときコマンドは履歴に残したままにする。
    pub fn undo(&mut self) -> Result<Option<&'static str>> {
        let Some(mut applied) = self.history.pop_for_undo() else {
            return Ok(None);
        };
        let name = applied.command.name();

        let result = {
            let mut ctx = EditCtx::of_document(
                &mut self.entities,
                &mut self.layers,
                &mut self.groups,
                &mut self.definitions,
                &mut self.settings,
            );
            applied.command.undo(&mut ctx)
        };

        match result {
            Ok(()) => {
                self.revision += 1;
                self.state = applied.before;
                self.history.push_undone(applied);
                Ok(Some(name))
            }
            Err(e) => {
                // 取り消せなかったものは Undo 列へ戻す。
                self.history.push_back_done(applied);
                Err(e)
            }
        }
    }

    /// 取り消した操作をやり直す。やり直した操作の名前を返す。
    ///
    /// # Errors
    ///
    /// コマンドの `execute` が失敗した場合。その先の操作も、もうやり直せない。
    pub fn redo(&mut self) -> Result<Option<&'static str>> {
        let Some(mut applied) = self.history.pop_for_redo() else {
            return Ok(None);
        };
        let name = applied.command.name();

        let result = {
            let mut ctx = EditCtx::of_document(
                &mut self.entities,
                &mut self.layers,
                &mut self.groups,
                &mut self.definitions,
                &mut self.settings,
            );
            applied.command.execute(&mut ctx)
        };

        match result {
            Ok(()) => {
                self.revision += 1;
                self.state = applied.after;
                self.history.push_back_done(applied);
                Ok(Some(name))
            }
            Err(e) => {
                // その先は、やり直せなかった操作の後の図面に対するもの。続けると 1 手欠けた図面になり、
                // 番号だけは保存したときに戻るので、未保存とも言わない。
                self.history.forget_undone();
                Err(e)
            }
        }
    }

    /// 現在レイヤを切り替える。`.ymc` にはこれも書く。
    ///
    /// **取り消しの 1 手にも、未保存の変更にもしない**（ADR-0082）。版番号は進む。
    ///
    /// # Errors
    ///
    /// 存在しないレイヤの場合 [`CadError::LayerNotFound`]。
    pub fn set_current_layer(&mut self, id: LayerId) -> Result<()> {
        if self.layers.get(id).is_none() {
            return Err(CadError::LayerNotFound);
        }
        if self.layers.current() != id {
            self.revision += 1;
        }
        self.layers.set_current(id);
        Ok(())
    }

    /// Undo 履歴を捨てる。
    ///
    /// 履歴が無くなって初めて、削除済みスロットを安全に回収できる。
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.entities.shrink_after_history_cleared();
    }

    /// いまの中身を、保存済みとして印をつける。
    pub fn mark_saved(&mut self, path: Option<PathBuf>) {
        self.saved = Some(self.state);
        if path.is_some() {
            self.path = path;
        }
    }

    /// 保存していない変更がある状態にし、保存先を `path` にする（`None` は保存先なし）。次に保存するまで、
    /// 取り消しで戻しても未保存のまま。
    ///
    /// `path` のファイルを開き直しても同じ図面にならないときに使う（自動保存から開いた図面と、
    /// コンポーネントの編集を終えられないまま保存した図面）。
    pub fn mark_unsaved(&mut self, path: Option<PathBuf>) {
        self.saved = None;
        self.path = path;
    }
}

/// 図面の中身だけの写し（[`Document::copy`]）。ID も現在レイヤも元の図面と同じ。
///
/// 図面をいじって試す・別のスレッドで書き出すのに使う。`Document` は Undo 履歴のコマンドを
/// 抱えているので、複製もスレッドをまたぐこともできない。写しは履歴・版番号・保存先を持たず、
/// 図面に戻しても（[`Self::into_document`]）元の図面には影響しない。
#[derive(Debug, Clone)]
pub struct DocumentCopy {
    entities: EntityStore,
    layers: LayerTable,
    groups: GroupTable,
    definitions: DefinitionTable,
    settings: DrawingSettings,
}

impl DocumentCopy {
    /// この中身を持つ、履歴も保存先も無い図面にする。
    #[must_use]
    pub fn into_document(self) -> Document {
        let Self {
            entities,
            layers,
            groups,
            definitions,
            settings,
        } = self;
        Document {
            entities,
            layers,
            groups,
            definitions,
            settings,
            history: UndoStack::default(),
            revision: 0,
            state: 0,
            saved: Some(0),
            path: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{
        AddEntities, AddLayer, DefineComponent, DeleteEntities, DeleteLayer, InsertInstance,
        MacroCommand, SetLayerProperties,
    };
    use crate::component::Placement;
    use crate::entity::{Entity, Geometry};
    use crate::geom::{Line, Point2, Xline};
    use crate::layer::AciColor;

    fn line(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x, 1.0))),
            LayerId::ZERO,
        )
    }

    fn add(doc: &mut Document, x: f64) {
        doc.apply(Box::new(AddEntities::one("LINE", line(x))))
            .unwrap();
    }

    #[test]
    fn new_document_is_clean_and_empty() {
        let d = Document::new();
        assert!(d.entities().is_empty());
        assert!(!d.is_dirty());
        assert_eq!(d.revision(), 0);
        assert_eq!(d.layers().current(), LayerId::ZERO);
    }

    #[test]
    fn apply_marks_dirty_and_bumps_revision() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        assert_eq!(d.entities().len(), 1);
        assert!(d.is_dirty());
        assert_eq!(d.revision(), 1);
    }

    #[test]
    fn undo_and_redo_restore_entity_count() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        add(&mut d, 1.0);
        assert_eq!(d.entities().len(), 2);

        assert_eq!(d.undo().unwrap(), Some("LINE"));
        assert_eq!(d.entities().len(), 1);

        assert_eq!(d.redo().unwrap(), Some("LINE"));
        assert_eq!(d.entities().len(), 2);
    }

    /// やり直しに失敗したら、その先もやり直せない。続けてやり直すと 1 手欠けた図面になるのに、
    /// 保存したときの図面と同じだと答えてしまう。
    #[test]
    fn a_failed_redo_ends_the_redoing() {
        /// 初回は通り、やり直すと失敗する。
        #[derive(Debug, Default)]
        struct FailsAgain {
            done: bool,
        }
        impl Command for FailsAgain {
            fn execute(&mut self, _: &mut EditCtx<'_>) -> Result<()> {
                if std::mem::replace(&mut self.done, true) {
                    return Err(CadError::EntityNotFound);
                }
                Ok(())
            }
            fn undo(&mut self, _: &mut EditCtx<'_>) -> Result<()> {
                Ok(())
            }
            fn name(&self) -> &'static str {
                "TEST"
            }
        }
        let mut d = Document::new();
        add(&mut d, 0.0);
        d.apply(Box::new(FailsAgain::default())).unwrap();
        add(&mut d, 1.0);
        d.mark_saved(None);
        while d.undo().unwrap().is_some() {}
        assert_eq!(d.redo().unwrap(), Some("LINE"));
        d.redo().unwrap_err();
        assert!(!d.history().can_redo());
        assert_eq!(d.redo().unwrap(), None);
        assert_eq!(d.entities().len(), 1);
        assert!(d.is_dirty(), "保存した図面とは違う");
    }

    /// 無いレイヤは断り、何も変えない。
    #[test]
    fn a_missing_layer_cannot_be_made_current() {
        let mut d = Document::new();
        d.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .unwrap();
        let wall = d.layers().by_name("壁").unwrap();
        d.undo().unwrap();
        let revision = d.revision();
        assert_eq!(d.set_current_layer(wall), Err(CadError::LayerNotFound));
        assert_eq!(d.layers().current(), LayerId::ZERO);
        assert_eq!(d.revision(), revision);
    }

    /// レイヤの削除を取り消し、そのレイヤを現在レイヤにしてからでも、やり直せる。もう一度取り消すと、
    /// また現在レイヤになる。その先の操作もやり直せる。
    #[test]
    fn deleting_a_layer_can_be_redone_after_making_it_current() {
        let mut d = Document::new();
        d.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .unwrap();
        let wall = d.layers().by_name("壁").unwrap();
        d.apply(Box::new(DeleteLayer::new(wall))).unwrap();
        add(&mut d, 0.0);
        d.undo().unwrap();
        d.undo().unwrap();
        d.set_current_layer(wall).unwrap();

        assert_eq!(d.redo().unwrap(), Some("LAYER_DELETE"));
        assert_eq!(d.layers().current(), LayerId::ZERO);
        assert_eq!(d.redo().unwrap(), Some("LINE"));
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(d.layers().current(), wall);
    }

    /// 写しは ID も現在レイヤも同じで、図面に戻していじっても元の図面は変わらないこと。
    #[test]
    fn a_copy_keeps_the_ids_and_is_detached_from_the_drawing() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        add(&mut d, 1.0);
        let ids: Vec<_> = d.entities().ids().collect();
        d.apply(Box::new(DeleteEntities::new("ERASE", vec![ids[0]])))
            .unwrap();
        d.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .unwrap();
        let wall = d.layers().by_name("壁").unwrap();
        d.set_current_layer(wall).unwrap();
        d.mark_saved(Some(PathBuf::from("/tmp/a.ymc")));
        let revision = d.revision();

        let mut copied = d.copy().into_document();
        assert_eq!(copied.entities().ids().collect::<Vec<_>>(), [ids[1]]);
        assert_eq!(copied.layers().current(), wall);
        assert!(copied.history().is_empty() && copied.path().is_none());

        // 消したスロットは使い回さない（写しでも、番号の大小で新しさが分かる）。
        add(&mut copied, 2.0);
        let added = copied.entities().ids().last().unwrap();
        assert!(added.index() > ids[1].index());
        copied
            .apply(Box::new(DeleteEntities::new("ERASE", vec![ids[1]])))
            .unwrap();
        assert_eq!(d.entities().ids().collect::<Vec<_>>(), [ids[1]]);
        assert_eq!((d.revision(), d.is_dirty()), (revision, false));
    }

    /// 写しは別のスレッドへ渡せること（自動保存が書き込みのスレッドへ渡す）。
    #[test]
    fn a_copy_can_be_sent_to_another_thread() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        let copy = d.copy();
        let drawn = std::thread::spawn(move || copy.into_document().entities().len());
        assert_eq!(drawn.join().unwrap(), 1);
    }

    /// Undo/Redo でも版番号が進むこと（キャッシュ無効化が効くために必要）。
    #[test]
    fn undo_redo_bump_revision() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        let r1 = d.revision();
        d.undo().unwrap();
        assert!(d.revision() > r1);
        let r2 = d.revision();
        d.redo().unwrap();
        assert!(d.revision() > r2);
    }

    /// 削除 → Undo でエンティティ ID が完全に一致すること。これが崩れると
    /// Undo スタックに残る他コマンドの参照が壊れる。
    #[test]
    fn delete_undo_preserves_entity_ids() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        add(&mut d, 1.0);
        let before: Vec<_> = d.entities().ids().collect();

        d.apply(Box::new(DeleteEntities::new("ERASE", before.clone())))
            .unwrap();
        assert!(d.entities().is_empty());

        d.undo().unwrap();
        let after: Vec<_> = d.entities().ids().collect();
        assert_eq!(before, after, "Undo 後も同じ EntityId であること");
    }

    /// 「削除 → Undo → 別の操作 → Undo」でも参照が壊れないこと。
    #[test]
    fn undo_chain_keeps_references_valid() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        let target = d.entities().ids().next().unwrap();

        d.apply(Box::new(DeleteEntities::new("ERASE", vec![target])))
            .unwrap();
        d.undo().unwrap();

        // 元の ID がまだ生きているので、同じ ID を指すコマンドが通る。
        d.apply(Box::new(DeleteEntities::new("ERASE", vec![target])))
            .unwrap();
        assert!(d.entities().is_empty());
        d.undo().unwrap();
        assert!(d.entities().contains(target));
    }

    #[test]
    fn undo_redo_on_empty_history_is_noop() {
        let mut d = Document::new();
        assert_eq!(d.undo().unwrap(), None);
        assert_eq!(d.redo().unwrap(), None);
        assert_eq!(d.revision(), 0);
    }

    /// 新しい操作を適用したら Redo 列は捨てられること。
    #[test]
    fn apply_clears_redo_branch() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        d.undo().unwrap();
        assert!(d.history().can_redo());

        add(&mut d, 5.0);
        assert!(!d.history().can_redo());
    }

    /// 失敗したコマンドは履歴に積まれず、文書も変わらないこと。
    #[test]
    fn failed_command_is_not_recorded() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        let id = d.entities().ids().next().unwrap();
        d.apply(Box::new(DeleteEntities::new("ERASE", vec![id])))
            .unwrap();

        let revision = d.revision();
        let depth = d.history().len();

        // 既に消えている ID を消そうとする。
        let err = d
            .apply(Box::new(DeleteEntities::new("ERASE", vec![id])))
            .unwrap_err();
        assert_eq!(err, CadError::EntityNotFound);
        assert_eq!(d.revision(), revision, "失敗時に版番号を進めない");
        assert_eq!(d.history().len(), depth, "失敗時に履歴へ積まない");
    }

    /// 一部が失敗する削除は、成功した分も巻き戻して原状復帰すること。
    #[test]
    fn partially_failing_delete_rolls_back() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        add(&mut d, 1.0);
        let ids: Vec<_> = d.entities().ids().collect();

        // 1 つ目は生きているが 2 つ目は存在しない ID を混ぜる。
        let dead = {
            let mut d2 = Document::new();
            d2.apply(Box::new(AddEntities::one("LINE", line(0.0))))
                .unwrap();
            let dead_id = d2.entities().ids().next().unwrap();
            d2.apply(Box::new(DeleteEntities::new("ERASE", vec![dead_id])))
                .unwrap();
            dead_id
        };

        let err = d
            .apply(Box::new(DeleteEntities::new("ERASE", vec![ids[0], dead])))
            .unwrap_err();
        assert_eq!(err, CadError::EntityNotFound);
        assert_eq!(
            d.entities().len(),
            2,
            "失敗した削除で要素が減っていないこと"
        );
    }

    #[test]
    fn macro_command_undoes_in_reverse() {
        let mut d = Document::new();
        d.apply(Box::new(MacroCommand::new(
            "RECTANGLE",
            vec![
                Box::new(AddEntities::one("LINE", line(0.0))),
                Box::new(AddEntities::one("LINE", line(1.0))),
            ],
        )))
        .unwrap();
        assert_eq!(d.entities().len(), 2);

        assert_eq!(d.undo().unwrap(), Some("RECTANGLE"));
        assert!(d.entities().is_empty(), "まとめて 1 回で取り消せること");

        d.redo().unwrap();
        assert_eq!(d.entities().len(), 2);
    }

    /// 履歴の上限を超えても壊れないこと。指示書の要求は最低 100。
    #[test]
    fn history_depth_is_at_least_100() {
        const { assert!(UndoStack::DEFAULT_LIMIT >= 100) };

        let mut d = Document::new();
        for i in 0..(UndoStack::DEFAULT_LIMIT + 10) {
            add(&mut d, f64::from(u16::try_from(i).unwrap()));
        }
        assert_eq!(d.history().len(), UndoStack::DEFAULT_LIMIT);

        // 上限ぶんは確実に巻き戻せる。
        for _ in 0..UndoStack::DEFAULT_LIMIT {
            assert!(d.undo().unwrap().is_some());
        }
        assert_eq!(d.undo().unwrap(), None);
    }

    #[test]
    fn mark_saved_clears_dirty() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        assert!(d.is_dirty());
        d.mark_saved(Some(PathBuf::from("/tmp/a.dxf")));
        assert!(!d.is_dirty());
        assert_eq!(d.path().unwrap().to_str().unwrap(), "/tmp/a.dxf");
    }

    /// 保存したときの図面に戻れば、未保存でなくなる。取り消しでも、やり直しでも。
    #[test]
    fn coming_back_to_the_saved_drawing_is_not_a_change() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        d.undo().unwrap();
        assert!(!d.is_dirty(), "何もしていない図面に戻った");

        add(&mut d, 0.0);
        d.mark_saved(Some(PathBuf::from("/tmp/a.ymc")));
        add(&mut d, 1.0);
        d.undo().unwrap();
        assert!(!d.is_dirty(), "保存した所へ取り消した");
        d.undo().unwrap();
        assert!(d.is_dirty(), "保存した所より前");
        d.redo().unwrap();
        assert!(!d.is_dirty(), "保存した所へやり直した");

        // 戻してから別のことをすると、保存した図面にはもう戻れない。手の数が同じになっても違う。
        d.undo().unwrap();
        add(&mut d, 2.0);
        assert!(d.is_dirty());
        d.undo().unwrap();
        d.redo().unwrap();
        assert!(d.is_dirty());
    }

    /// 失敗した操作では変わらない。[`Document::mark_unsaved`] の後は、どこまで戻しても未保存。
    #[test]
    fn what_never_matches_the_file_stays_unsaved() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        let id = d.entities().ids().next().unwrap();
        d.apply(Box::new(DeleteEntities::new("ERASE", vec![id])))
            .unwrap();
        d.mark_saved(None);
        let gone = DeleteEntities::new("ERASE", vec![id]);
        d.apply(Box::new(gone)).unwrap_err();
        assert!(!d.is_dirty(), "断られた操作は変更ではない");

        d.mark_unsaved(None);
        while d.undo().unwrap().is_some() {
            assert!(d.is_dirty());
        }
        while d.redo().unwrap().is_some() {
            assert!(d.is_dirty());
        }
    }

    #[test]
    fn mark_unsaved_sets_the_path_without_touching_the_drawing() {
        let mut d = Document::new();
        add(&mut d, 0.0);
        d.mark_saved(Some(PathBuf::from("/tmp/old.ymc")));
        let revision = d.revision();
        d.mark_unsaved(Some(PathBuf::from("/tmp/a.ymc")));
        assert!(d.is_dirty());
        assert_eq!(d.path(), Some(Path::new("/tmp/a.ymc")));
        assert_eq!((d.revision(), d.entities().len()), (revision, 1));
        d.mark_unsaved(None);
        assert_eq!(d.path(), None, "保存先なしにもできる");
    }

    #[test]
    fn bbox_tracks_entities() {
        let mut d = Document::new();
        assert!(d.bbox().is_empty());
        add(&mut d, 0.0);
        add(&mut d, 10.0);
        let b = d.bbox();
        assert!(b.contains(Point2::new(0.0, 0.0)));
        assert!(b.contains(Point2::new(10.0, 1.0)));
    }

    /// 見えている範囲。隠したレイヤの図形も、コンポーネントの中の隠した図形も入らない。
    #[test]
    fn shown_bbox_leaves_out_what_is_hidden() {
        let mut d = Document::new();
        assert!(d.shown_bbox().is_empty());

        d.apply(Box::new(AddLayer::new("寸法", AciColor::WHITE)))
            .unwrap();
        let notes = d.layers().by_name("寸法").unwrap();
        let on_notes = |x| {
            let mut entity = line(x);
            entity.layer = notes;
            entity
        };
        // 作図線は無限に伸びるので、隠していなくても範囲には数えない。
        let guide = Geometry::Xline(Xline::horizontal(Point2::ORIGIN));
        let contents = vec![line(3.0), on_notes(50.0), Entity::new(guide, LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        d.apply(Box::new(define)).unwrap();
        let part = d.definitions().by_name("部品").unwrap();
        let at = Placement::at(Point2::new(10.0, 0.0));
        d.apply(Box::new(InsertInstance::new(
            "INSERT",
            part,
            at,
            LayerId::ZERO,
        )))
        .unwrap();
        d.apply(Box::new(AddEntities::one("LINE", on_notes(100.0))))
            .unwrap();

        let span = |d: &Document| (d.shown_bbox().min.x, d.shown_bbox().max.x);
        assert_eq!(span(&d), (13.0, 100.0));
        let set_visible = |d: &mut Document, layer, on| {
            let props = SetLayerProperties::new(layer).visible(on);
            d.apply(Box::new(props)).unwrap();
        };
        set_visible(&mut d, notes, false);
        assert_eq!(span(&d), (13.0, 13.0));
        set_visible(&mut d, LayerId::ZERO, false);
        assert!(d.shown_bbox().is_empty());
        assert!(!d.bbox().is_empty(), "隠しても、図面からは無くならない");
    }

    /// 図形を、確かめずに書き換えるコマンド。
    #[derive(Debug)]
    struct Rewrite(crate::EntityId, Entity);

    impl Command for Rewrite {
        fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
            std::mem::swap(ctx.entity_mut(self.0)?, &mut self.1);
            Ok(())
        }

        fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
            self.execute(ctx)
        }

        fn name(&self) -> &'static str {
            "REWRITE"
        }
    }

    /// どのコマンドでも、座標が f64 に収まらない形にはできない。元に戻り、取り消しの 1 手にもならない。
    /// 始めから収まっていない図形（前の版で作った図面にありうる）は、ほかの所なら変えられる。
    #[test]
    fn no_command_can_leave_a_shape_out_of_range() {
        for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            let mut d = Document::new();
            add(&mut d, 0.0);
            let id = d.entities().iter().next().unwrap().0;
            let before = d.entities().get(id).unwrap().clone();
            let huge = Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(bad, 0.0))),
                LayerId::ZERO,
            );
            let revision = d.revision();
            let refused = d.apply(Box::new(Rewrite(id, huge.clone())));
            assert_eq!(refused, Err(CadError::TooLarge));
            let refused = d.apply(Box::new(AddEntities::one("LINE", huge.clone())));
            assert_eq!(refused, Err(CadError::TooLarge));
            assert_eq!(d.entities().len(), 1);
            assert_eq!(d.entities().get(id), Some(&before));
            assert_eq!(d.revision(), revision);

            *d.entities.get_mut(id).unwrap() = huge.clone();
            let mut moved = huge;
            moved.color = crate::layer::ColorSpec::Aci(AciColor::RED);
            let color = moved.color;
            d.apply(Box::new(Rewrite(id, moved))).unwrap();
            assert_eq!(d.entities().get(id).unwrap().color, color);
            d.undo().unwrap();
            assert_ne!(d.entities().get(id).unwrap().color, color);
        }
    }

    /// 配置は、中身を大きくした座標まで見る。
    #[test]
    fn a_placement_is_checked_with_its_contents() {
        let mut d = Document::new();
        let contents = vec![line(100.0)];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        d.apply(Box::new(define)).unwrap();
        let part = d.definitions().by_name("部品").unwrap();
        for (scale, fits) in [(1e200, true), (1e305, true), (1e307, false), (1e308, false)] {
            let at = Placement::new(Point2::ORIGIN, 0.0, scale, false).unwrap();
            let insert = InsertInstance::new("INSERT", part, at, LayerId::ZERO);
            assert_eq!(d.apply(Box::new(insert)).is_ok(), fits, "{scale}");
        }
    }
}
