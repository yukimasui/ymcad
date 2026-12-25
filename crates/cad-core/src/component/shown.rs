//! 画面に見えている図形と、その見た目（ADR-0077）。
//!
//! 描く・選ぶ・スナップする・全体を表示する、のどれもが「見えている図形」を相手にする。
//! 決まりを写すと食い違うので、ここに 1 つだけ置き、全部がここを通る。
//!
//! # インスタンスの中身の決まり
//!
//! 「外」は、中身を 1 つ外側で置いているインスタンス。ほかの CAD のブロックと同じ。
//!
//! | | レイヤ 0 の中身 | ほかのレイヤの中身 |
//! |---|---|---|
//! | 色 | 自分の指定。無ければ外の色 | 自分の指定。無ければ自分のレイヤの色 |
//! | 線種 | 外の線種 | 自分のレイヤの線種 |
//! | 表示 | 外と同じ | 自分のレイヤが非表示なら出ない |
//!
//! - 外が見えていなければ、中身は全部出ない。入れ子の途中のインスタンスも同じ
//! - 入れ子の「外の色」は、外のインスタンスそのものを、この表で解いた結果

use std::borrow::Cow;

use super::{expand, DefinitionTable, Instance, MAX_NESTING_DEPTH};
use crate::entity::{Entity, Geometry};
use crate::geom::Aabb;
use crate::layer::{AciColor, ColorSpec, LayerId, LayerTable, LineType};

/// 見えている図形の見た目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// 色の番号。背景に合わせた色は [`AciColor::rgb_on`]。
    pub color: AciColor,
    /// 線種。
    pub linetype: LineType,
}

impl Look {
    /// 図面に置いた図形の見た目。見えていなければ `None`。
    ///
    /// インスタンスでは、レイヤ 0 の中身がこれに従う。
    #[must_use]
    pub fn of(entity: &Entity, layers: &LayerTable) -> Option<Self> {
        layers.is_entity_visible(entity).then(|| Self {
            color: layers.resolve_color(entity),
            linetype: layers.resolve_linetype(entity),
        })
    }

    /// `self` の見た目で置いたインスタンスの、中身 `entity` の見た目。見えていなければ `None`。
    fn inside(self, entity: &Entity, layers: &LayerTable) -> Option<Self> {
        if entity.layer != LayerId::ZERO {
            return Self::of(entity, layers);
        }
        let color = match entity.color {
            ColorSpec::Aci(own) => own,
            ColorSpec::ByLayer => self.color,
        };
        Some(Self { color, ..self })
    }
}

/// 見えている図形 1 つ。インスタンスは中身に展開してあり、`geom` がインスタンスのことは無い。
#[derive(Clone, Debug, PartialEq)]
pub struct ShownPart<'a> {
    /// 形。インスタンスの中身は、置いた先の座標になっている。
    pub geom: Cow<'a, Geometry>,
    /// 見た目。
    pub look: Look,
}

/// `entity` の見えている図形。インスタンスなら見えている中身、それ以外はその図形 1 つ。
///
/// 見えるものが無ければ空。インスタンスの展開は、毎フレーム全部の図形に行うには重いので、`cad-app` は
/// 結果をためておく（`resolved.rs`）。
pub fn shown_parts<'a>(
    entity: &'a Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> impl Iterator<Item = ShownPart<'a>> {
    let (itself, contents) = match (Look::of(entity, layers), &entity.geom) {
        (None, _) => (None, Vec::new()),
        (Some(outer), Geometry::Instance(inst)) => {
            (None, shown_contents(inst, outer, defs, layers))
        }
        (Some(look), geom) => {
            let geom = Cow::Borrowed(geom);
            (Some(ShownPart { geom, look }), Vec::new())
        }
    };
    itself.into_iter().chain(contents)
}

/// `outer` の見た目で置いた `inst` の、見えている中身。
///
/// 図面にまだ無いインスタンス（ラバーバンド）を描くのに使う。図面にあるものは [`shown_parts`]。
#[must_use]
pub fn shown_contents(
    inst: &Instance,
    outer: Look,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> Vec<ShownPart<'static>> {
    let mut out = Vec::new();
    let inside = |outer: Look, entity: &Entity| outer.inside(entity, layers);
    expand(inst, defs, 0, outer, &inside, &mut out);
    let part = |(entity, look): (Entity, Look)| ShownPart {
        geom: Cow::Owned(entity.geom),
        look,
    };
    out.into_iter().map(part).collect()
}

/// `entity` に、見えている図形が 1 つでもあるか。
///
/// [`shown_parts`] が空でないのと同じ。形を求めないので、全部の図形に聞いてもよい。
#[must_use]
pub fn is_shown(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> bool {
    fn any(
        geom: &Geometry,
        look: Look,
        depth: usize,
        defs: &DefinitionTable,
        layers: &LayerTable,
    ) -> bool {
        let Geometry::Instance(inst) = geom else {
            return true;
        };
        let def = defs
            .get(inst.definition)
            .filter(|_| depth < MAX_NESTING_DEPTH);
        def.is_some_and(|def| {
            def.entities.iter().any(|entity| {
                look.inside(entity, layers)
                    .is_some_and(|look| any(&entity.geom, look, depth + 1, defs, layers))
            })
        })
    }
    Look::of(entity, layers).is_some_and(|look| any(&entity.geom, look, 0, defs, layers))
}

/// `entity` の見えている図形の範囲。見えるものが無ければ `None`。
#[must_use]
pub fn shown_bbox(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> Option<Aabb> {
    let boxes = shown_parts(entity, defs, layers).map(|part| part.geom.bbox(defs));
    boxes.reduce(Aabb::union)
}

#[cfg(test)]
mod tests;
