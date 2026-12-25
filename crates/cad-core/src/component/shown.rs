//! 画面に見えている図形と、その見た目（ADR-0077）。
//!
//! 描く・選ぶ・スナップする・全体を表示する、のどれもが「見えている図形」を相手にする。
//! 決まりを写すと食い違うので、ここに 1 つだけ置き、全部がここを通る。
//!
//! # インスタンスの中身の決まり
//!
//! 「外」は、中身を 1 つ外側で置いているインスタンス。
//!
//! | | レイヤ 0 の中身 | ほかのレイヤの中身 |
//! |---|---|---|
//! | 色 | 自分の指定。無ければ外の色 | 自分の指定。無ければ自分のレイヤの色 |
//! | 線種 | 外の線種 | 自分のレイヤの線種 |
//! | 表示 | 外と同じ | 自分のレイヤが非表示なら出ない |
//!
//! - 外が見えていなければ、中身は全部出ない。入れ子の途中のインスタンスも同じ
//! - 入れ子の「外の色」は、外のインスタンスそのものを、この表で解いた結果
//!
//! ほかの CAD のブロックと違うのは、置いた側に個別の色を付けたときだけ。レイヤ 0 の中身は、その色になる
//! （ほかの CAD では、「ブロックに従う」色の中身だけがその色になる。ymcad には、その色の指定が無い）。

use std::borrow::Cow;
use std::collections::BTreeSet;

use super::{expand, DefinitionTable, Instance, MAX_NESTING_DEPTH};
use crate::entity::{Entity, Geometry};
use crate::geom::Aabb;
use crate::layer::{AciColor, ColorSpec, Layer, LayerId, LayerTable, LineType};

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

/// `entity` が隠れているか。図形はあるのに、1 つも見えていない（レイヤを表示にすれば出てくる）。
///
/// 中身が 1 つも無いインスタンスは、隠れているのではないので `false`。形を求めないので、全部の図形に
/// 聞いてもよい。
#[must_use]
pub fn is_hidden(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> bool {
    /// `look` は `geom` の見た目（見えていなければ `None`）。返すのは、見えている図形が 1 つでも
    /// あるか。図形が 1 つも無ければ `None`。
    fn shows(
        geom: &Geometry,
        look: Option<Look>,
        depth: usize,
        defs: &DefinitionTable,
        layers: &LayerTable,
    ) -> Option<bool> {
        let Geometry::Instance(inst) = geom else {
            return Some(look.is_some());
        };
        let def = defs.get(inst.definition)?;
        if depth >= MAX_NESTING_DEPTH {
            return None;
        }
        // 「無い」「隠れている」「見えている」の順に大きい。いちばん大きいものを返す。
        let mut any = None;
        for entity in &def.entities {
            let inner = look.and_then(|outer| outer.inside(entity, layers));
            any = any.max(shows(&entity.geom, inner, depth + 1, defs, layers));
            // 残りを見ても、これより大きくならない。
            if any == Some(look.is_some()) {
                break;
            }
        }
        any
    }
    shows(&entity.geom, Look::of(entity, layers), 0, defs, layers) == Some(false)
}

/// `entity` の見えている図形の範囲。見えるものが無ければ `None`。
#[must_use]
pub fn shown_bbox(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> Option<Aabb> {
    let boxes = shown_parts(entity, defs, layers).map(|part| part.geom.bbox(defs));
    boxes.reduce(Aabb::union)
}

/// 図形の数と、そのうち見えていないもの（[`count_shapes`]）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShapeCount {
    /// 図形の数。インスタンスは中身を数える。
    pub total: usize,
    /// 見えていない図形の数。
    pub hidden: usize,
    /// 図形を隠しているレイヤ。全部を表示にすれば、数えた図形が全部見える。
    pub hidden_by: BTreeSet<LayerId>,
}

/// `entity` の図形ごとに、それを隠しているレイヤを `f` へ渡す（見えていれば空）。インスタンスは中身に
/// 展開する。順番は、定義の中身の順。
fn each_shape(
    entity: &Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
    f: &mut dyn FnMut(&[LayerId]),
) {
    /// `hiding` は、外側のインスタンスを隠しているレイヤ。
    fn walk(
        entity: &Entity,
        depth: usize,
        hiding: &mut Vec<LayerId>,
        defs: &DefinitionTable,
        layers: &LayerTable,
        f: &mut dyn FnMut(&[LayerId]),
    ) {
        // レイヤ 0 の中身は、外と一緒に見え隠れする。
        let has_own_layer = depth == 0 || entity.layer != LayerId::ZERO;
        let hides = has_own_layer && !layers.is_entity_visible(entity);
        if hides {
            hiding.push(entity.layer);
        }
        if let Geometry::Instance(inst) = &entity.geom {
            let def = defs.get(inst.definition);
            for inner in def.iter().flat_map(|def| &def.entities) {
                if depth < MAX_NESTING_DEPTH {
                    walk(inner, depth + 1, hiding, defs, layers, f);
                }
            }
        } else {
            f(hiding);
        }
        if hides {
            hiding.pop();
        }
    }
    walk(entity, 0, &mut Vec::new(), defs, layers, f);
}

/// `entities` の図形を、インスタンスは中身に展開して数える。
///
/// 見えなくなった理由を言葉で伝えるのに使う。描く・選ぶの判定は [`shown_parts`] と [`is_hidden`]。
#[must_use]
pub fn count_shapes<'a>(
    entities: impl IntoIterator<Item = &'a Entity>,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> ShapeCount {
    let mut counted = ShapeCount::default();
    for entity in entities {
        each_shape(entity, defs, layers, &mut |hiding| {
            counted.total += 1;
            counted.hidden += usize::from(!hiding.is_empty());
            counted.hidden_by.extend(hiding);
        });
    }
    counted
}

/// 図面のインスタンス `instance` を、その定義の中身 `contents` に置き換えたら見えなくなった図形。
/// 前から隠れていたものは数えず、`hidden_by` は、見えなくしたレイヤだけになる。
///
/// `contents` は、定義の中身の順なら、入れ子を配置のまま含んでいても、中身に展開してあってもよい。
///
/// 前後の、隠れている数の差では求められない。レイヤ 0 の中身が見えなくなるのと同時に、隠したレイヤに
/// 置いた入れ子の中身が見えるようになると、打ち消し合う。
#[must_use]
pub fn count_lost<'a>(
    instance: &Entity,
    contents: impl IntoIterator<Item = &'a Entity>,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> ShapeCount {
    let mut was_visible = Vec::new();
    each_shape(instance, defs, layers, &mut |hiding| {
        was_visible.push(hiding.is_empty());
    });
    // 同じ順にたどれば、同じ図形どうしになる。
    let mut was_visible = was_visible.into_iter();
    let mut lost = ShapeCount::default();
    for entity in contents {
        each_shape(entity, defs, layers, &mut |hiding| {
            lost.total += 1;
            if was_visible.next() == Some(true) && !hiding.is_empty() {
                lost.hidden += 1;
                lost.hidden_by.extend(hiding);
            }
        });
    }
    lost
}

/// 図形 `contents` を、それを中身にしたインスタンスに置き換えるとき、見た目を変えないために置くレイヤ。
/// どこに置いても同じに見えるなら `None`。
///
/// レイヤ 0 の図形は中身になると置いた側に従うので、1 つでもあればレイヤ 0。無ければどこでもよいが、
/// 全部が同じレイヤならそのレイヤにする。
#[must_use]
pub fn layer_keeping_looks(contents: &[Entity]) -> Option<LayerId> {
    let first = contents.first()?.layer;
    if contents.iter().any(|e| e.layer == LayerId::ZERO) {
        return Some(LayerId::ZERO);
    }
    contents.iter().all(|e| e.layer == first).then_some(first)
}

/// 選んだ図形 `contents` を、それを中身にしたインスタンスに置き換えるときの、インスタンスのレイヤ。
/// `contents` が空なら `None`。
///
/// [`layer_keeping_looks`] で決まらなければ、現在レイヤ `current`。ただし、現在レイヤが非表示なら
/// 置いたとたんに全部消え、ロック中なら選べなくなるので、先頭の図形のレイヤに置く（選べた図形の
/// レイヤは、見えていて編集できる）。
#[must_use]
pub fn layer_to_replace(
    contents: &[Entity],
    current: LayerId,
    layers: &LayerTable,
) -> Option<LayerId> {
    let first = contents.first()?.layer;
    let is_current_usable = layers.get(current).is_some_and(Layer::is_editable);
    let anywhere = if is_current_usable { current } else { first };
    Some(layer_keeping_looks(contents).unwrap_or(anywhere))
}

#[cfg(test)]
mod tests;
