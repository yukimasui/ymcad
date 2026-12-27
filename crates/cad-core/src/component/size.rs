//! 展開すると図形が多くなりすぎる配置（ADR-0093）。
//!
//! 入れ子は 1 段ごとに掛け算で増えるので、数 KB のファイルでも、中身は何億にもなる。展開するとメモリが
//! 尽きるので、[`MAX_CONTENTS`] を超える配置は、**どこでも、中身を囲む枠 1 つとして扱う**（描く・選ぶ・範囲・
//! スナップが食い違わないように、展開する 1 か所 `expand` で差し替える）。
//!
//! 1 つずつは多すぎなくても、並べれば同じことになる。見えている配置の中身を合わせて [`MAX_SHOWN`] を超える
//! 図面では、いちばん多くを占める部品から枠にする（[`FrameLimit`]）。
//!
//! ここにある計算は、中身を展開しない。同じ深さにある同じ定義は 1 回だけ見る。

use std::collections::{BTreeMap, BTreeSet};

use super::shown::hides_itself;
use super::{place, DefinitionId, DefinitionTable, Instance, MAX_NESTING_DEPTH};
use crate::entity::{Entity, Geometry};
use crate::expr::Value;
use crate::geom::{Aabb, HatchFill, Line, Point2, Polyline};
use crate::layer::LayerTable;

/// 配置 1 つを展開した図形の数（[`extra_weight`] を足したもの）の上限。
///
/// 線分なら 190 MB ほど。DXF の `INSERT` から増やす図形の数の上限も同じ値にしている。
pub const MAX_CONTENTS: usize = 1_000_000;

/// 図面の見えている配置を全部展開した図形の数（[`extra_weight`] を足したもの）の上限。
///
/// 描く控えと切る境目が、それぞれ 1 組ずつ持つ。この数の線分で、アプリ全体が 1.2 GB ほどになる（ADR-0093 決定 7 に
/// 測った値）。ずっと多く使う塗りの境目には、別の上限がある（`cad-app` の `enclosed.rs`）。
pub const MAX_SHOWN: usize = 4_000_000;

/// 枠にした配置の図形の数（[`frame`]）。中身がこれより多くなければ、枠にしても軽くならない。
const FRAME_SHAPES: usize = 3;

/// 折れ線は、この数の頂点ごとに、図形 1 つぶん多く数える（[`MAX_CONTENTS`] と比べるとき）。
///
/// 図形の数だけでは、頂点の多い折れ線を並べた 700 バイトの DXF で、上限に届く前にメモリが尽きる。
/// 円も、縦横の倍率が違うと 70 頂点ほどの折れ線になる。
pub(crate) const VERTICES_PER_ENTITY: usize = 16;

/// 文字は、中身のこの数のバイトごとに、図形 1 つぶん多く数える（[`MAX_CONTENTS`] と比べるとき）。
///
/// 1 字ごとに字の線を全部たどって範囲を求めるので、頂点より時間がかかる。10 万字の文字を並べた 300 KB の
/// DXF で、1 秒ほど。
pub(crate) const BYTES_PER_ENTITY: usize = 4;

/// 図形の数の上限と比べるときに、図形 1 つに加えて数えるぶん。
pub(crate) fn extra_weight(geom: &Geometry) -> usize {
    match geom {
        Geometry::Polyline(p) => p.vertices.len() / VERTICES_PER_ENTITY,
        Geometry::Text(t) => t.content.len() / BYTES_PER_ENTITY,
        Geometry::Hatch(h) => {
            let vertices: usize = h.loops.iter().map(|l| l.vertices.len()).sum();
            let dashes: usize = match &h.fill {
                HatchFill::Solid => 0,
                HatchFill::Lines(lines) => lines.iter().map(|l| 1 + l.dashes.len()).sum(),
            };
            (vertices + dashes) / VERTICES_PER_ENTITY
        }
        _ => 0,
    }
}

/// 配置を枠だけで見せる境目。どの定義の配置を枠にするかを決める（ADR-0093）。
///
/// 図面から決まる。描く・選ぶ・範囲・スナップ・切る・塗る・印刷で同じ図面の同じ値を使うので、食い違わない。
/// 図面が変わらない間（動かしている間など）は変わらない。同じ定義の配置は、いつも同じ扱いになる。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameLimit {
    /// 中身は [`MAX_CONTENTS`] までなのに、図面の合計が多すぎるので枠にする定義。配置 1 つだけを見るとき
    /// （既定の値）は空。
    framed: BTreeSet<DefinitionId>,
}

impl FrameLimit {
    /// `entities` を図面に並べたときの境目。図面のものは [`Document::frame_limit`]。
    ///
    /// 全部の配置の中身を合わせて [`MAX_SHOWN`] を超えたら、図面の中で占める数（中身の数 × 置いた数）の多い
    /// 定義から順に枠にして、収まったらやめる。図形 1 つずつは配置の数を数えるだけなので、10 万図形でも
    /// すぐに終わる。
    ///
    /// [`Document::frame_limit`]: crate::document::Document::frame_limit
    #[must_use]
    pub fn of<'e>(
        entities: impl IntoIterator<Item = &'e Entity>,
        defs: &DefinitionTable,
        layers: &LayerTable,
    ) -> Self {
        let mut placed: BTreeMap<DefinitionId, usize> = BTreeMap::new();
        for entity in entities {
            if let Geometry::Instance(inst) = &entity.geom {
                if layers.is_entity_visible(entity) {
                    *placed.entry(inst.definition).or_default() += 1;
                }
            }
        }
        let keeps = |inner: &Entity| !hides_itself(inner, layers);
        let mut sizes = Sizes::new(defs, &keeps);
        // (占める数, 中身の数, 定義)。上限を超える部品は、いつも枠なので数えない。
        let shares = placed.into_iter().map(|(id, count)| {
            let size = sizes.of(id, 0);
            (size.saturating_mul(count), size, id)
        });
        let mut shares: Vec<_> = shares
            .filter(|(_, size, _)| *size <= MAX_CONTENTS)
            .collect();
        let mut total: usize = shares.iter().map(|(share, ..)| share).sum();
        let mut framed = BTreeSet::new();
        if total > MAX_SHOWN {
            // 枠より軽いものは、枠にしても減らない。
            shares.retain(|(_, size, _)| *size > FRAME_SHAPES);
            shares.sort_unstable_by(|a, b| b.cmp(a));
            for (share, size, id) in shares {
                framed.insert(id);
                total -= share - share / size * FRAME_SHAPES;
                if total <= MAX_SHOWN {
                    break;
                }
            }
        }
        Self { framed }
    }

    /// 定義 `id` の配置を、枠だけにするか。`size` は、中身の数。
    pub(super) fn frames(&self, id: DefinitionId, size: usize) -> bool {
        size > MAX_CONTENTS || self.framed.contains(&id)
    }
}

/// 定義の、展開した後の図形の数（[`extra_weight`] を足したもの）。
pub(super) struct Sizes<'a, F> {
    defs: &'a DefinitionTable,
    /// 数える中身（見えているものだけ、など）。
    keeps: &'a F,
    /// (入れ子の深さ, 定義) → 数。深さで打ち切るので、同じ定義でも深さごとに違う。
    known: BTreeMap<(usize, DefinitionId), usize>,
}

impl<'a, F: Fn(&Entity) -> bool> Sizes<'a, F> {
    pub(super) fn new(defs: &'a DefinitionTable, keeps: &'a F) -> Self {
        Self {
            defs,
            keeps,
            known: BTreeMap::new(),
        }
    }

    /// 深さ `depth` に置いた定義の、図形の数。1 つも無ければ 0。[`MAX_CONTENTS`] を超えたら、そこで
    /// 数えるのをやめる。
    pub(super) fn of(&mut self, id: DefinitionId, depth: usize) -> usize {
        let Some(def) = self.defs.get(id).filter(|_| depth < MAX_NESTING_DEPTH) else {
            return 0;
        };
        if let Some(size) = self.known.get(&(depth, id)) {
            return *size;
        }
        let mut size: usize = 0;
        let mut empty = 0;
        // 同じ物を並べることが多いので、直前のものは引き直さない。
        let mut last = None;
        for entity in def.entities.iter().filter(|e| (self.keeps)(e)) {
            if size > MAX_CONTENTS {
                break;
            }
            let more = match &entity.geom {
                Geometry::Instance(inner) => match last {
                    Some((id, more)) if id == inner.definition => more,
                    _ => {
                        let more = self.of(inner.definition, depth + 1);
                        last = Some((inner.definition, more));
                        more
                    }
                },
                geom => 1 + extra_weight(geom),
            };
            empty += usize::from(more == 0);
            size = size.saturating_add(more);
        }
        // 出す図形があれば、この定義は配置ごとにたどる。式を求める手間と、空の入れ子を飛ばす手間も数える。
        if size > 0 {
            size = size.saturating_add(def.bindings.len() + empty);
        }
        self.known.insert((depth, id), size);
        size
    }
}

/// 多すぎる中身の代わりに出す、中身を囲む枠と、その対角線（置いた先の座標）。中身が無ければ空。
///
/// 枠は、ふつうは中身をちょうど囲む。ずれるのは、次のとき。
///
/// - 回して置いた入れ子は、入れ子を囲む四角ごと回して囲むので、少し大きくなる
/// - 作図線は端が無いので、通る点だけを囲む
/// - 値の上書きが違う配置が多すぎるときは、残りを既定の値の形で済ませる。値しだいで、大きくも小さくもなる
pub(super) fn frame(
    inst: &Instance,
    defs: &DefinitionTable,
    keeps: &impl Fn(&Entity) -> bool,
) -> Vec<Geometry> {
    let mut extents = Extents::new(defs, keeps);
    let (Some(def), Some(b)) = (defs.get(inst.definition), extents.of(inst, 0)) else {
        return Vec::new();
    };
    let (left_top, right_bottom) = (Point2::new(b.min.x, b.max.y), Point2::new(b.max.x, b.min.y));
    // 四角だけでは、もともとある図形と見分けられない。
    let geoms = [
        Geometry::Polyline(Polyline::rectangle(b.min, b.max)),
        Geometry::Line(Line::new(b.min, b.max)),
        Geometry::Line(Line::new(left_top, right_bottom)),
    ];
    geoms
        .iter()
        .map(|geom| place(geom, def.origin, inst.placement))
        .collect()
}

/// `entities` を全部含む範囲。中身を展開しないので、図形の多い図面でもすぐに求まる。
///
/// 作図線は数えない。部品を回して置いていれば、少し大きめになる（[`frame`]）。
pub(crate) fn rough_bbox<'e>(
    entities: impl Iterator<Item = &'e Entity>,
    defs: &DefinitionTable,
) -> Aabb {
    let keeps = |_: &Entity| true;
    let mut extents = Extents::new(defs, &keeps);
    entities.fold(Aabb::EMPTY, |all, entity| match &entity.geom {
        Geometry::Xline(_) => all,
        Geometry::Instance(inst) => extents.placed(inst, 0).map_or(all, |b| all.union(b)),
        geom => all.union(geom.bbox(defs)),
    })
}

/// 定義の中身の範囲。
struct Extents<'a, F> {
    defs: &'a DefinitionTable,
    keeps: &'a F,
    /// (入れ子の深さ, 定義, 上書き) → 範囲（定義の座標）。
    known: BTreeMap<(usize, DefinitionId, String), Option<Aabb>>,
    /// 式を求め直した中身の数。
    evaluated: usize,
}

impl<'a, F: Fn(&Entity) -> bool> Extents<'a, F> {
    fn new(defs: &'a DefinitionTable, keeps: &'a F) -> Self {
        Self {
            defs,
            keeps,
            known: BTreeMap::new(),
            evaluated: 0,
        }
    }

    /// `inst` を置いた先での、中身の範囲。
    fn placed(&mut self, inst: &Instance, depth: usize) -> Option<Aabb> {
        let b = self.of(inst, depth)?;
        let origin = self.defs.get(inst.definition)?.origin;
        let corners = Geometry::Polyline(Polyline::rectangle(b.min, b.max));
        Some(place(&corners, origin, inst.placement).bbox(self.defs))
    }

    /// `inst` の定義の座標での、中身の範囲。
    fn of(&mut self, inst: &Instance, depth: usize) -> Option<Aabb> {
        let id = inst.definition;
        let def = self.defs.get(id).filter(|_| depth < MAX_NESTING_DEPTH)?;
        // 上書きの違う配置が何万もあると、そのたびに求め直すことになる。多すぎれば、既定の値の形で済ませる。
        let no_overrides = BTreeMap::new();
        let is_affordable = self.evaluated <= MAX_CONTENTS;
        let overrides = if def.bindings.is_empty() || !is_affordable {
            &no_overrides
        } else {
            &inst.overrides
        };
        let key = (depth, id, key_of(overrides));
        if let Some(extent) = self.known.get(&key) {
            return *extent;
        }
        if !def.bindings.is_empty() {
            self.evaluated += def.entities.len() + def.bindings.len();
        }
        let mut extent: Option<Aabb> = None;
        for entity in def.contents(overrides).iter().filter(|e| (self.keeps)(e)) {
            let bbox = match &entity.geom {
                Geometry::Instance(inner) => self.placed(inner, depth + 1),
                // 端の無い線は、通る点だけを囲む。
                Geometry::Xline(x) => Some(Aabb::new(x.origin, x.origin)),
                geom => Some(geom.bbox(self.defs)),
            };
            let bbox = bbox.filter(|b| !b.is_empty());
            extent = match (extent, bbox) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            };
        }
        self.known.insert(key, extent);
        extent
    }
}

/// 上書きの値が同じかを比べる文字列。`f64` は、書いた文字列から元の値に戻る。
fn key_of(overrides: &BTreeMap<String, Value>) -> String {
    if overrides.is_empty() {
        String::new()
    } else {
        format!("{overrides:?}")
    }
}

#[cfg(test)]
mod tests;
