//! 図面が成り立つための条件（ADR-0067）。
//!
//! 次のどれかが図面に入ると、描かれない・途中で打ち切られる・**保存したファイルが開けない**、のどれかになる。
//!
//! - 存在しないレイヤ・グループ・コンポーネント定義への参照
//! - 自分自身を（直接・間接に）含むコンポーネント定義
//! - 範囲外の値（倍率が 0 の配置、単位ベクトルでない作図線の方向、深すぎる式）
//!
//! **条件はこのモジュールだけに書く。** 見るのは図面に入れるとき … 新しく作る物
//! （`command/edit_ctx/created.rs`）、定義の中身の差し替え（[`EditCtx::replace_definition_contents`]）、
//! その場の変形（`command/transform.rs`）。
//!
//! 長さ 0 の線分や半径 0 の円は止めない。描けて、保存でき、開けるので、外から読んだ図面を
//! 読めなくするほうが困る（図形の形の検査は [`Geometry::validate`]）。

use std::collections::BTreeSet;

use crate::command::EditCtx;
use crate::component::{would_create_cycle, Binding, DefinitionId, DefinitionTable};
use crate::entity::{Entity, Geometry};
use crate::error::{CadError, Result};
use crate::expr::{Expr, MAX_LEVELS};

/// 図形を図面（または定義の中身）に入れてよいか。
///
/// # Errors
///
/// レイヤ・グループ・定義が無い、値が範囲外の場合。
pub(crate) fn check_entity(entity: &Entity, ctx: &EditCtx<'_>) -> Result<()> {
    if ctx.layers().get(entity.layer).is_none() {
        return Err(CadError::LayerNotFound);
    }
    if entity.group.is_some_and(|g| ctx.groups().get(g).is_none()) {
        return Err(CadError::GroupNotFound);
    }
    check_geometry(&entity.geom, ctx.definitions())
}

/// 図形の参照先と値。**ここで通るものは、`.ymc` の読み手も断らない。**
///
/// # Errors
///
/// インスタンスの定義が無い、配置か作図線の方向が範囲外の場合。
pub(crate) fn check_geometry(geom: &Geometry, defs: &DefinitionTable) -> Result<()> {
    match geom {
        Geometry::Instance(i) => {
            if defs.get(i.definition).is_none() {
                return Err(CadError::DefinitionNotFound);
            }
            geom.validate()
        }
        Geometry::Xline(_) => geom.validate(),
        // 読み手はどんな値でも受け取る（モジュールドキュメント）。
        Geometry::Line(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Polyline(_) => {
            Ok(())
        }
    }
}

/// 定義の中身と束縛にしてよいか。`target` は差し替える定義（これから作るなら `None`）。
///
/// # Errors
///
/// 中身のどれかが [`check_entity`] に通らない、束縛が [`check_binding`] に通らない、
/// 中身から `target` へ戻れる場合。
pub(crate) fn check_contents(
    target: Option<DefinitionId>,
    entities: &[Entity],
    bindings: &[Binding],
    ctx: &EditCtx<'_>,
) -> Result<()> {
    for entity in entities {
        check_entity(entity, ctx)?;
    }
    for binding in bindings {
        check_binding(binding, entities)?;
    }
    // これから作る定義は、まだ誰も参照していないので循環しない。
    let Some(target) = target else {
        return Ok(());
    };
    let defs = ctx.definitions();
    let inner: BTreeSet<DefinitionId> = entities.iter().filter_map(referenced).collect();
    match inner
        .into_iter()
        .find(|i| would_create_cycle(target, *i, defs))
    {
        Some(inner) => Err(cycle(target, inner, defs)),
        None => Ok(()),
    }
}

/// 束縛の指す先があり、スロットが図形に合い、式が深すぎないか。
///
/// # Errors
///
/// どれかに当たる場合。通すと、解決のたびに黙って無視される束縛や、開けないファイルになる式が残る。
pub(crate) fn check_binding(binding: &Binding, entities: &[Entity]) -> Result<()> {
    if !binding.fits(entities) {
        return Err(CadError::DegenerateGeometry(
            "束縛が指す図形が無いか、スロットが図形の種類に合いません",
        ));
    }
    check_expr(&binding.expr)
}

/// 式の入れ子が、`.ymc` の読み手が受け取る深さに収まるか。
///
/// # Errors
///
/// [`MAX_LEVELS`] 段より深い場合。
pub(crate) fn check_expr(expr: &Expr) -> Result<()> {
    if expr.nests_deeper_than(MAX_LEVELS) {
        return Err(CadError::NotEditable(
            "式が長すぎるか、入れ子が深すぎます（式を分けてください）",
        ));
    }
    Ok(())
}

/// 図形がインスタンスなら、参照している定義。
fn referenced(entity: &Entity) -> Option<DefinitionId> {
    match &entity.geom {
        Geometry::Instance(i) => Some(i.definition),
        _ => None,
    }
}

fn cycle(outer: DefinitionId, inner: DefinitionId, defs: &DefinitionTable) -> CadError {
    let name = |id| defs.get(id).map(|d| d.name.clone()).unwrap_or_default();
    CadError::DefinitionCycle {
        outer: name(outer),
        inner: name(inner),
    }
}
