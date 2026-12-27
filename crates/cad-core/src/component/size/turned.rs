//! 中身を展開せずに求める、図面の範囲。

use std::collections::BTreeMap;

use super::super::{place, DefinitionId, DefinitionTable, Instance, Placement, MAX_NESTING_DEPTH};
use super::{extra_weight, key_of, Extents, MAX_CONTENTS};
use crate::entity::{Entity, Geometry};
use crate::geom::{Aabb, Point2, Vec2};

/// `entities` をちょうど囲む範囲。作図線は数えない。
///
/// 中身を展開しないので、図形の多い図面でもメモリを使わない。向きの違う置き方が何十万もあるときだけ、残りは
/// 入れ子を囲む四角ごと回して囲むので、大きめになる。
///
/// 反転を重ねた中の文字は、わずかにずれる（最大で対角の 0.55%）。
pub(crate) fn bbox_without_expanding<'e>(
    entities: impl Iterator<Item = &'e Entity>,
    defs: &DefinitionTable,
) -> Aabb {
    within(entities, defs, MAX_CONTENTS)
}

/// [`bbox_without_expanding`]。向きごとに見る図形の数を `most` までにする。
pub(super) fn within<'e>(
    entities: impl Iterator<Item = &'e Entity>,
    defs: &DefinitionTable,
    most: usize,
) -> Aabb {
    let keeps = |_: &Entity| true;
    let mut turned = Turned {
        defs,
        rough: Extents::new(defs, &keeps),
        known: BTreeMap::new(),
        left: most,
    };
    let plain = Placement::at(Point2::ORIGIN);
    entities.fold(Aabb::EMPTY, |all, entity| {
        all.union(turned.of_entity(entity, Point2::ORIGIN, plain, 0))
    })
}

/// 向き（倍率・回転・反転）ごとの、定義の中身の範囲。
///
/// 向きを変えると範囲も変わるので、四角を回さずに、外側の向きまで合わせてから囲む。同じ向きなら、どこに
/// 置いても形は同じなので、1 回だけ見る。
struct Turned<'a, F> {
    defs: &'a DefinitionTable,
    rough: Extents<'a, F>,
    /// (入れ子の深さ, 定義, 上書き, 倍率, 回転, 反転) → 定義の基点を原点に置いたときの範囲。
    known: BTreeMap<(usize, DefinitionId, String, u64, u64, bool), Aabb>,
    /// あといくつ図形を見てよいか。
    left: usize,
}

impl<F: Fn(&Entity) -> bool> Turned<'_, F> {
    /// 基点が `origin` の定義にある `entity` を、`outer` で置いたときの範囲。
    fn of_entity(
        &mut self,
        entity: &Entity,
        origin: Point2,
        outer: Placement,
        depth: usize,
    ) -> Aabb {
        match &entity.geom {
            Geometry::Xline(_) => Aabb::EMPTY,
            Geometry::Instance(inner) => {
                let turn = then(outer, inner.placement);
                let b = self.of_contents(inner, turn, depth);
                let by = turned(inner.placement.origin - origin, outer);
                if b.is_empty() {
                    b
                } else {
                    Aabb::new(
                        outer.origin + by + b.min.to_vec(),
                        outer.origin + by + b.max.to_vec(),
                    )
                }
            }
            geom => place(geom, origin, outer).bbox(self.defs),
        }
    }

    /// `inst` の中身を、`turn` の向きで原点に置いたときの範囲。
    fn of_contents(&mut self, inst: &Instance, turn: Placement, depth: usize) -> Aabb {
        let id = inst.definition;
        let Some(def) = self.defs.get(id).filter(|_| depth < MAX_NESTING_DEPTH) else {
            return Aabb::EMPTY;
        };
        let overrides = key_of(&inst.overrides);
        let (scale, rotation) = (turn.scale.to_bits(), turn.rotation.to_bits());
        let key = (depth, id, overrides, scale, rotation, turn.flipped);
        if let Some(b) = self.known.get(&key) {
            return *b;
        }
        if self.left == 0 {
            let turned = Instance {
                placement: turn,
                ..inst.clone()
            };
            return self.rough.placed(&turned, depth).unwrap_or(Aabb::EMPTY);
        }
        let contents = def.contents(&inst.overrides);
        let looked: usize = contents.iter().map(|e| 1 + extra_weight(&e.geom)).sum();
        self.left = self.left.saturating_sub(1 + def.bindings.len() + looked);
        let b = contents.iter().fold(Aabb::EMPTY, |all, entity| {
            all.union(self.of_entity(entity, def.origin, turn, depth + 1))
        });
        self.known.insert(key, b);
        b
    }
}

/// `inner` で置いたものを、さらに `outer` で置いたときの向き。場所は原点。
fn then(outer: Placement, inner: Placement) -> Placement {
    // 反転の中では、回る向きが逆になる。
    let inner_turn = if outer.flipped {
        -inner.rotation
    } else {
        inner.rotation
    };
    Placement {
        origin: Point2::ORIGIN,
        // `-0.0` と `0.0` を同じ向きにする。
        rotation: outer.rotation + inner_turn + 0.0,
        scale: outer.scale * inner.scale,
        flipped: outer.flipped != inner.flipped,
    }
}

/// `v` を `outer` の向きにする（[`place`] と同じ順）。
fn turned(v: Vec2, outer: Placement) -> Vec2 {
    let y = if outer.flipped { -v.y } else { v.y };
    (Vec2::new(v.x, y) * outer.scale).rotated(outer.rotation)
}
