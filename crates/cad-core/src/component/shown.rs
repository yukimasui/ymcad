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
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::{
    expand, is_too_large, DefinitionId, DefinitionTable, FrameLimit, Instance, Sizes,
    MAX_NESTING_DEPTH,
};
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
    /// 多すぎる中身の代わりに出している、枠の線か（ADR-0093）。図面にある線ではないので、切る境目・塗りの
    /// 境目・測る線にはしない。
    pub is_frame: bool,
}

/// `entity` の見えている図形。インスタンスなら見えている中身、それ以外はその図形 1 つ。
///
/// 見えるものが無ければ空。インスタンスの展開は、毎フレーム全部の図形に行うには重いので、`cad-app` は
/// 結果をためておく（`resolved.rs`）。
///
/// `limit` は、図面の枠にする境目（[`Document::frame_limit`]）。図形ごとに求め直さず、まとめて 1 回求める。
///
/// [`Document::frame_limit`]: crate::document::Document::frame_limit
pub fn shown_parts<'a>(
    entity: &'a Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
    limit: &FrameLimit,
) -> impl Iterator<Item = ShownPart<'a>> {
    let (itself, contents) = match (Look::of(entity, layers), &entity.geom) {
        (None, _) => (None, Vec::new()),
        (Some(outer), Geometry::Instance(inst)) => {
            (None, shown_contents(inst, outer, defs, layers, limit))
        }
        (Some(look), geom) => {
            let part = ShownPart {
                geom: Cow::Borrowed(geom),
                look,
                is_frame: false,
            };
            (Some(part), Vec::new())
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
    limit: &FrameLimit,
) -> Vec<ShownPart<'static>> {
    let inside = |outer: Look, entity: &Entity| outer.inside(entity, layers);
    let expanded = expand(inst, defs, limit, outer, &inside);
    let is_frame = expanded.is_frame;
    let part = |(entity, look): (Entity, Look)| ShownPart {
        geom: Cow::Owned(entity.geom),
        look,
        is_frame,
    };
    expanded.shapes.into_iter().map(part).collect()
}

/// `entity` は、見えている中身が多すぎて、枠だけを見せる配置か（[`FrameLimit`]。ADR-0093）。
#[must_use]
pub fn is_shown_as_frame(
    entity: &Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
    limit: &FrameLimit,
) -> bool {
    let Geometry::Instance(inst) = &entity.geom else {
        return false;
    };
    let keeps = |inner: &Entity| !hides_itself(inner, layers);
    layers.is_entity_visible(entity)
        && limit.frames(
            inst.definition,
            Sizes::new(defs, &keeps).of(inst.definition, 0),
        )
}

/// 定義の中身 `entity` が、置いた側が見えていても、自分のレイヤのせいで見えないか。レイヤ 0 の中身は、
/// 外と一緒に見え隠れする。
pub(super) fn hides_itself(entity: &Entity, layers: &LayerTable) -> bool {
    entity.layer != LayerId::ZERO && !layers.is_entity_visible(entity)
}

/// `entity` が隠れているか。図形はあるのに、1 つも見えていない（レイヤを表示にすれば出てくる）。
///
/// 中身が 1 つも無いインスタンスは、隠れているのではないので `false`。形を求めないので、全部の図形に
/// 聞いてもよい。
#[must_use]
pub fn is_hidden(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> bool {
    let mut hidden = Hidden {
        defs,
        layers,
        known: BTreeMap::new(),
    };
    hidden.shows(&entity.geom, layers.is_entity_visible(entity), 0) == Some(false)
}

/// [`is_hidden`] の計算。
struct Hidden<'a> {
    defs: &'a DefinitionTable,
    layers: &'a LayerTable,
    /// (入れ子の深さ, 定義, 置いた側が見えているか) → [`Self::shows`]。入れ子の多い定義を、並べた数だけ
    /// たどり直さない。
    known: BTreeMap<(usize, DefinitionId, bool), Option<bool>>,
}

impl Hidden<'_> {
    /// 見えている図形が 1 つでもあるか。図形が 1 つも無ければ `None`。`is_visible` は `geom` が見えて
    /// いるか、`depth` は、その入れ子の深さ。
    fn shows(&mut self, geom: &Geometry, is_visible: bool, depth: usize) -> Option<bool> {
        let Geometry::Instance(inst) = geom else {
            return Some(is_visible);
        };
        let def = self.defs.get(inst.definition)?;
        if depth >= MAX_NESTING_DEPTH {
            return None;
        }
        let key = (depth, inst.definition, is_visible);
        if let Some(any) = self.known.get(&key) {
            return *any;
        }
        // 「無い」「隠れている」「見えている」の順に大きい。いちばん大きいものを返す。
        let mut any = None;
        for entity in &def.entities {
            let inner = is_visible && !hides_itself(entity, self.layers);
            any = any.max(self.shows(&entity.geom, inner, depth + 1));
            // 残りを見ても、これより大きくならない。
            if any == Some(is_visible) {
                break;
            }
        }
        self.known.insert(key, any);
        any
    }
}

/// `entity` の見えている図形の範囲。見えるものが無ければ `None`。
#[must_use]
pub fn shown_bbox(
    entity: &Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
    limit: &FrameLimit,
) -> Option<Aabb> {
    let boxes = shown_parts(entity, defs, layers, limit).map(|part| part.geom.bbox(defs));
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

/// 図形を、インスタンスは中身に展開した数で数える。
///
/// 展開はしない。同じ定義は 1 回だけ数えて使い回すので、続けて数えるときは、同じものを使う。
#[derive(Debug)]
pub struct ShapeCounter<'a> {
    defs: &'a DefinitionTable,
    layers: &'a LayerTable,
    /// (入れ子の深さ, 定義) → 見えている側に置いたときの中身。
    known: BTreeMap<(usize, DefinitionId), Rc<ShapeCount>>,
}

impl<'a> ShapeCounter<'a> {
    /// 図面の定義とレイヤで数える。
    #[must_use]
    pub fn new(defs: &'a DefinitionTable, layers: &'a LayerTable) -> Self {
        Self {
            defs,
            layers,
            known: BTreeMap::new(),
        }
    }

    /// 図面に置いた `entity` を数える。
    pub fn count(&mut self, entity: &Entity) -> ShapeCount {
        let mut counted = ShapeCount::default();
        let hides = !self.layers.is_entity_visible(entity);
        self.add(&mut counted, entity, hides, 0);
        counted
    }

    /// `entity` を `sum` に足す。`hides` は、置いた側が見えていても `entity` は見えないか。
    fn add(&mut self, sum: &mut ShapeCount, entity: &Entity, hides: bool, depth: usize) {
        let Geometry::Instance(inst) = &entity.geom else {
            sum.total = sum.total.saturating_add(1);
            if hides {
                sum.hidden = sum.hidden.saturating_add(1);
                sum.hidden_by.insert(entity.layer);
            }
            return;
        };
        let contents = self.contents(inst.definition, depth);
        if contents.total == 0 {
            return;
        }
        let hidden = if hides {
            contents.total
        } else {
            contents.hidden
        };
        sum.total = sum.total.saturating_add(contents.total);
        sum.hidden = sum.hidden.saturating_add(hidden);
        sum.hidden_by.extend(&contents.hidden_by);
        if hides {
            sum.hidden_by.insert(entity.layer);
        }
    }

    fn contents(&mut self, id: DefinitionId, depth: usize) -> Rc<ShapeCount> {
        if let Some(contents) = self.known.get(&(depth, id)) {
            return Rc::clone(contents);
        }
        let mut contents = ShapeCount::default();
        if depth < MAX_NESTING_DEPTH {
            for entity in self.defs.get(id).iter().flat_map(|def| &def.entities) {
                let hides = hides_itself(entity, self.layers);
                self.add(&mut contents, entity, hides, depth + 1);
            }
        }
        let contents = Rc::new(contents);
        self.known.insert((depth, id), Rc::clone(&contents));
        contents
    }
}

/// `entities` の図形を、インスタンスは中身に展開した数で数える（[`ShapeCounter`]）。
///
/// 見えなくなった理由を言葉で伝えるのに使う。描く・選ぶの判定は [`shown_parts`] と [`is_hidden`]。
#[must_use]
pub fn count_shapes<'a>(
    entities: impl IntoIterator<Item = &'a Entity>,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> ShapeCount {
    let mut counter = ShapeCounter::new(defs, layers);
    let mut all = ShapeCount::default();
    for entity in entities {
        let counted = counter.count(entity);
        all.total = all.total.saturating_add(counted.total);
        all.hidden = all.hidden.saturating_add(counted.hidden);
        all.hidden_by.extend(counted.hidden_by);
    }
    all
}

/// `entity` の図形ごとに、それを隠しているレイヤを `f` へ渡す（見えていれば空）。インスタンスは中身に
/// 展開する。順番は、定義の中身の順。
///
/// `counter` は、図形の無い入れ子を見分けて飛ばすのに使う。10 個ずつ 12 段重ねただけで、空の入れ子は
/// 1 兆個になる。
fn each_shape(entity: &Entity, counter: &mut ShapeCounter<'_>, f: &mut dyn FnMut(&[LayerId])) {
    /// `hiding` は、外側のインスタンスを隠しているレイヤ。
    fn walk(
        entity: &Entity,
        depth: usize,
        hiding: &mut Vec<LayerId>,
        counter: &mut ShapeCounter<'_>,
        f: &mut dyn FnMut(&[LayerId]),
    ) {
        let (defs, layers) = (counter.defs, counter.layers);
        if let Geometry::Instance(inst) = &entity.geom {
            if counter.contents(inst.definition, depth).total == 0 {
                return;
            }
        }
        let hides = match depth {
            0 => !layers.is_entity_visible(entity),
            _ => hides_itself(entity, layers),
        };
        if hides {
            hiding.push(entity.layer);
        }
        if let Geometry::Instance(inst) = &entity.geom {
            let def = defs.get(inst.definition);
            for inner in def.iter().flat_map(|def| &def.entities) {
                if depth < MAX_NESTING_DEPTH {
                    walk(inner, depth + 1, hiding, counter, f);
                }
            }
        } else {
            f(hiding);
        }
        if hides {
            hiding.pop();
        }
    }
    walk(entity, 0, &mut Vec::new(), counter, f);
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
    if let Geometry::Instance(inst) = &instance.geom {
        if is_too_large(inst, defs) {
            return count_lost_nested(instance, inst, contents, defs, layers);
        }
    }
    let mut counter = ShapeCounter::new(defs, layers);
    let mut was_visible = Vec::new();
    each_shape(instance, &mut counter, &mut |hiding| {
        was_visible.push(hiding.is_empty());
    });
    // 同じ順にたどれば、同じ図形どうしになる。
    let mut was_visible = was_visible.into_iter();
    let mut lost = ShapeCount::default();
    for entity in contents {
        each_shape(entity, &mut counter, &mut |hiding| {
            lost.total += 1;
            if was_visible.next() == Some(true) && !hiding.is_empty() {
                lost.hidden += 1;
                lost.hidden_by.extend(hiding);
            }
        });
    }
    lost
}

/// [`count_lost`] の、中身が多すぎて 1 つずつは比べられないとき。`contents` は、入れ子を配置のまま含む
/// 定義の中身に限る（多すぎる配置は分解できないので、ほかの形にはならない）。
///
/// 入れ子の中どうしの見え方は、外へ出しても変わらない。変わるのは、レイヤ 0 の中身が、置いた側に従わなく
/// なったぶんだけ。
fn count_lost_nested<'a>(
    instance: &Entity,
    inst: &Instance,
    contents: impl IntoIterator<Item = &'a Entity>,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> ShapeCount {
    let mut counter = ShapeCounter::new(defs, layers);
    let mut lost = ShapeCount::default();
    let was_placed_visible = layers.is_entity_visible(instance);
    let inside = defs.get(inst.definition).map_or(&[][..], |d| &d.entities);
    for (before, after) in inside.iter().zip(contents) {
        // 見えなくするレイヤを除いて数えるので、`after` の置いた側は見えているものとする。
        let mut counted = ShapeCount::default();
        counter.add(&mut counted, after, false, 0);
        lost.total = lost.total.saturating_add(counted.total);
        let was_visible = was_placed_visible && !hides_itself(before, layers);
        let shown = counted.total - counted.hidden;
        if was_visible && shown > 0 && !layers.is_entity_visible(after) {
            lost.hidden = lost.hidden.saturating_add(shown);
            lost.hidden_by.insert(after.layer);
        }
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
