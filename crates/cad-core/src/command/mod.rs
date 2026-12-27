//! コマンドと Undo/Redo。
//!
//! **エンティティを変更できるのはこのモジュールの [`Command`] だけ。**
//! 詳しい理由と型による強制のしかたは [`EditCtx`] を参照。

pub mod align;
pub mod array;
pub mod basic;
pub mod component_ops;
pub mod edit_ctx;
pub mod edit_geometry;
mod follow;
pub mod group_ops;
pub mod join;
pub mod layer_ops;
pub mod match_props;
pub mod offset;
pub mod paste;
#[cfg(test)]
mod redo_ids_tests;
pub mod replace_geometry;
pub mod replace_with_parts;
mod rework;
mod settings_ops;
mod sharpen_corners;
pub mod stack;
pub mod stretch;
pub mod transform;

pub use align::AlignEntities;
pub use array::{ArrayEntities, Motion};
pub use basic::{AddEntities, DeleteEntities};
pub use component_ops::{
    DefineComponent, DefinitionContents, DeleteDefinition, EnterDefinitionEdit, ExitDefinitionEdit,
    InsertInstance, SetBinding, SetDefinitionContents, SetDefinitionParams, SetInstanceOverride,
};
pub(crate) use edit_ctx::Created;
pub use edit_ctx::EditCtx;
pub use edit_geometry::{
    CornerEntities, CornerKind, CornerTarget, CutEdges, ExtendEntities, Picked, TrimEntities,
};
pub use follow::{
    dimensions_after, dimensions_on, reshaped_by, FollowDimensions, Redefined, Returned, Since,
};
pub use group_ops::{CreateGroup, ExplodeEntities, Ungroup};
pub use join::JoinEntities;
pub use layer_ops::{
    AddLayer, DeleteLayer, LayerSwitch, MoveEntitiesToLayer, RenameLayer, SetLayerProperties,
    SwitchLayers,
};
pub use match_props::{matched, MatchProperties};
pub use offset::OffsetEntities;
pub use paste::PasteEntities;
pub use replace_geometry::ReplaceGeometries;
pub use replace_with_parts::ReplaceWithParts;
pub use settings_ops::SetDrawingSettings;
pub use sharpen_corners::SharpenCorners;
pub(crate) use stack::Applied;
pub use stack::UndoStack;
pub use stretch::StretchEntities;
pub use transform::{
    CopyEntities, MirrorCopyEntities, MirrorEntities, MoveEntities, RotateCopyEntities,
    RotateEntities, ScaleCopyEntities, ScaleEntities,
};

use crate::error::Result;

/// 取り消し可能な 1 操作。
///
/// # 実装時の契約
///
/// - `undo` は `execute` の直前の状態を **`EntityId` まで含めて** 完全に復元すること。
///   削除した要素は [`EditCtx::restore_entity`] で元の ID のまま戻す。
/// - `execute` は全部成功するか、何も変えずに失敗するかのどちらかであること
///   （途中まで適用して `Err` を返さない）。失敗したコマンドは履歴に積まれない。
/// - `execute` → `undo` → `execute` を繰り返しても同じ結果になること。
/// - **やり直し（`undo` の後の `execute`）では、初回と同じ ID で作ること。**
///   図形・レイヤ・グループ・コンポーネント定義のどれも。後のコマンドは作られた物を ID で指して
///   持っているので、ID が変わると後のコマンドのやり直しが失敗し、失敗したコマンドは履歴から消えて
///   二度と戻せない（Issue #92、ADR-0051）。
///   - 図面に物を作るコマンドは、`Created`（`command/edit_ctx/created.rs`）を通して作る
///   - 別のコマンドを中に持って作らせるコマンドは、**`undo` でも中のコマンドを捨てない**。
///     `execute` のたびに作り直すと、中のコマンドが覚えている初回の ID を失う
pub trait Command: std::fmt::Debug {
    /// 操作を適用する。
    ///
    /// # Errors
    ///
    /// 適用できない場合。このとき文書は変更前のままでなければならない。
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()>;

    /// 操作を取り消す。
    ///
    /// # Errors
    ///
    /// 取り消しに失敗した場合。通常は発生しない。
    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()>;

    /// コマンドラインや Undo 表示に出す名前（`"LINE"`, `"ERASE"` など）。
    fn name(&self) -> &'static str;

    /// **その場で形を変える**図形（作る・消すだけのものは入れない）。[`FollowDimensions`] が、測っている
    /// 寸法を探すのに使う。既定は空で、寸法は付いてこない。
    fn reshapes(&self) -> Vec<crate::entity::EntityId> {
        Vec::new()
    }

    /// 点の数が変わる図形の、前と同じ数の点を持つ形。実行した後に見る。[`FollowDimensions`] は点を番号で
    /// 突き合わせるので、変えた後の形の代わりにこれと比べる。
    fn compared(&self) -> Vec<(crate::entity::EntityId, crate::entity::Geometry)> {
        Vec::new()
    }

    /// **その場で回す・大きさを変える・裏返す**図形。測っている寸法は付いてこないので、置いていかれる寸法を
    /// 知らせるのに使う（[`dimensions_on`]）。
    fn turns(&self) -> Vec<crate::entity::EntityId> {
        Vec::new()
    }

    /// **中身や既定の値を変える定義**。その定義の配置は全部形が変わるので、[`FollowDimensions`] が
    /// [`Self::reshapes`] と同じように扱う。
    fn redefines(&self) -> Vec<Redefined> {
        Vec::new()
    }

    /// 外してあったコンポーネントの配置を図面に戻すなら、その配置と、寸法を合わせるのに比べる形。中身や
    /// 式の値で配置の形が変わるので、[`FollowDimensions`] が寸法を合わせる。
    fn returns(&self) -> Option<Returned<'_>> {
        None
    }
}

/// 複数のコマンドを 1 つの Undo 単位にまとめる。
///
/// コマンドに `&mut Document` を渡さずに複合操作を表現するための手段。
#[derive(Debug)]
pub struct MacroCommand {
    name: &'static str,
    commands: Vec<Box<dyn Command>>,
}

impl MacroCommand {
    /// 名前と子コマンドから作る。
    #[must_use]
    pub fn new(name: &'static str, commands: Vec<Box<dyn Command>>) -> Self {
        Self { name, commands }
    }
}

impl Command for MacroCommand {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (i, c) in self.commands.iter_mut().enumerate() {
            if let Err(e) = c.execute(ctx) {
                // 途中で失敗したら、成功した分を逆順に巻き戻して原状復帰する。
                for done in self.commands[..i].iter_mut().rev() {
                    let _ = done.undo(ctx);
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 適用と逆順に戻す。
        for c in self.commands.iter_mut().rev() {
            c.undo(ctx)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn reshapes(&self) -> Vec<crate::entity::EntityId> {
        self.commands.iter().flat_map(|c| c.reshapes()).collect()
    }

    fn compared(&self) -> Vec<(crate::entity::EntityId, crate::entity::Geometry)> {
        self.commands.iter().flat_map(|c| c.compared()).collect()
    }

    fn turns(&self) -> Vec<crate::entity::EntityId> {
        self.commands.iter().flat_map(|c| c.turns()).collect()
    }

    fn redefines(&self) -> Vec<Redefined> {
        self.commands.iter().flat_map(|c| c.redefines()).collect()
    }
}
