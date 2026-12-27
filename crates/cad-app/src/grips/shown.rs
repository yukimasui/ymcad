//! 画面に出すグリップ（まとまりのグリップと、混み合った所の間引き。ADR-0045 の決定 12・13）。
//!
//! 描く（`render::draw_grips`）のも掴む（[`super::hit`]）のも、ここで作った同じ一覧を使う。
//! 別々に決めると、見えていない四角を掴んだり、見えている四角を掴めなかったりする。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use cad_core::component::{self, FrameLimit, Slot};
use cad_core::geom::{Aabb, Point2};
use cad_core::{Document, EntityId, Geometry, GroupId};

use super::{grips_of, Grip, Handle};
use crate::properties_bind::grip_is_bound;
use crate::selection::{self, Selection};

/// 間引く間隔。拾い半径（グリップを掴める四角の一辺の半分）の何倍か。
///
/// 4 倍で、掴める四角どうしの間に同じ幅のすき間が空く。すき間が無いと、楕円や自由曲線の線の上は
/// どこもグリップになり、線そのものをクリックできない。
const SPACING: f64 = 4.0;

/// 間引くときの順位。小さいものから残す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// 間引かない。両端と、図形やまとまりを丸ごと動かすもの。
    Always,
    /// 頂点。
    Corner,
    /// 辺や円周の途中の点。
    Between,
}

fn rank(geom: &Geometry, handle: Handle) -> Rank {
    match handle {
        Handle::LineStart
        | Handle::LineEnd
        | Handle::ArcStart
        | Handle::ArcEnd
        | Handle::CircleCenter
        | Handle::XlineOrigin
        | Handle::InstanceOrigin
        | Handle::TextOrigin
        | Handle::HatchMiddle
        | Handle::DimensionCenter
        | Handle::DimensionPoint(_)
        | Handle::Group(_) => Rank::Always,
        Handle::Vertex(i) => match geom {
            Geometry::Polyline(p) if !p.closed && (i == 0 || i + 1 == p.vertices.len()) => {
                Rank::Always
            }
            _ => Rank::Corner,
        },
        Handle::ArcCenter | Handle::DimensionLine(_) | Handle::DimensionText => Rank::Corner,
        Handle::LineMid
        | Handle::ArcMid
        | Handle::CircleQuadrant(_)
        | Handle::Edge(_)
        | Handle::Bulge(_) => Rank::Between,
    }
}

/// 式（束縛）の付いた図形と、式で決まる値。
pub type Bound = Vec<(EntityId, Vec<Slot>)>;

/// 選ばれている図形のグリップを、間引く前の順位つきで。`bound` の値が変わるグリップは出さない。
///
/// 選べる一員が全部選ばれているグループは、まとまりのグリップ 1 つ（[`Handle::Group`]）だけにする。
/// 一員ごとの点を掴めると、寸法から寸法線だけが抜けるように、まとまりが崩れる。
fn ranked(doc: &Document, selection: &Selection, bound: &Bound) -> Vec<(Grip, Rank)> {
    let wholes = whole_groups(doc, selection, bound);
    let mut out = Vec::new();
    for id in selection.iter() {
        if !selection::is_editable(doc, id) {
            continue;
        }
        let Some(entity) = doc.entities().get(id) else {
            continue;
        };
        if let Some((group, at)) = entity.group.and_then(|g| Some((g, *wholes.get(&g)?))) {
            // 一員の数だけ同じ位置に重ねる。束（[`super::GripGroup`]）になって、全員が一緒に動く。
            let handle = Handle::Group(group);
            out.push((Grip { id, handle, at }, Rank::Always));
            continue;
        }
        let slots = bound.iter().find(|(b, _)| *b == id);
        let slots = slots.map_or(&[][..], |(_, slots)| slots);
        let grips = grips_of(&entity.geom).into_iter();
        let grips = grips.filter(|(handle, _)| !grip_is_bound(&entity.geom, *handle, slots));
        out.extend(grips.map(|(handle, at)| (Grip { id, handle, at }, rank(&entity.geom, handle))));
    }
    out
}

/// 選べる一員が全部選ばれていて、それが 2 個以上のグループと、グリップを置く位置。
fn whole_groups(doc: &Document, selection: &Selection, bound: &Bound) -> BTreeMap<GroupId, Point2> {
    let wholes = selection::whole_groups_of(doc, selection);
    let mut selected: BTreeMap<GroupId, Vec<EntityId>> = BTreeMap::new();
    for id in selection
        .iter()
        .filter(|id| selection::is_editable(doc, *id))
    {
        let group = doc.entities().get(id).and_then(|e| e.group);
        if let Some(group) = group.filter(|g| wholes.contains(g)) {
            selected.entry(group).or_default().push(id);
        }
    }
    selected.retain(|_, ids| ids.len() >= 2 && !bound.iter().any(|(id, _)| ids.contains(id)));
    if selected.is_empty() {
        return BTreeMap::new();
    }
    let limit = doc.frame_limit();
    let place = |(group, ids): (GroupId, Vec<EntityId>)| Some((group, middle(doc, &ids, &limit)?));
    selected.into_iter().filter_map(place).collect()
}

/// まとまりのグリップの位置。見えている範囲の真ん中。作図線だけで範囲が無ければ、最初の作図線の通過点。
fn middle(doc: &Document, ids: &[EntityId], limit: &FrameLimit) -> Option<Point2> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let entities = || ids.iter().filter_map(|id| doc.entities().get(*id));
    let area = entities()
        .filter(|e| e.geom.is_bounded(defs))
        .filter_map(|e| component::shown_bbox(e, defs, layers, limit))
        .reduce(Aabb::union)
        .filter(|area| !area.is_empty());
    match area {
        Some(area) => Some(area.center()),
        None => entities()
            .flat_map(|e| grips_of(&e.geom))
            .map(|(_, at)| at)
            .next(),
    }
}

/// `spacing` より近い所に、順位が上のグリップ（同じ順位なら並びが先のもの）があるものを除く。
///
/// ちょうど重なっているもの（図形どうしの共有点）は、まとめて掴むものなので一緒に残す。順番に残すかを
/// 決めるので、結果は図面の中の位置と縮尺だけで決まり、画面を動かしても出たり消えたりしない。
fn thinned(mut grips: Vec<(Grip, Rank)>, spacing: f64) -> Vec<Grip> {
    grips.sort_by_key(|(_, rank)| *rank);
    // 図面から大きく外れた座標は端の値にまとまる。同じマスになるだけで、判定は距離でする。
    #[allow(clippy::cast_possible_truncation)]
    let along = |v: f64| (v / spacing).floor() as i64;
    let cell = |at: Point2| (along(at.x), along(at.y));
    let mut kept: HashMap<(i64, i64), Vec<Point2>> = HashMap::new();
    let mut out = Vec::new();
    for (grip, rank) in grips {
        let (cx, cy) = cell(grip.at);
        let (mut near, mut overlaps) = (false, false);
        for x in cx.saturating_sub(1)..=cx.saturating_add(1) {
            for y in cy.saturating_sub(1)..=cy.saturating_add(1) {
                for at in kept.get(&(x, y)).into_iter().flatten() {
                    near |= at.dist(grip.at) < spacing;
                    overlaps |= at.eq_tol(grip.at);
                }
            }
        }
        if near && !overlaps && rank != Rank::Always {
            continue;
        }
        if !overlaps {
            kept.entry((cx, cy)).or_default().push(grip.at);
        }
        out.push(grip);
    }
    out
}

/// 描くための一覧。まとまりのグリップは一員の数だけ同じ所に重なっているので、1 つにする。
#[must_use]
pub fn one_per_group(grips: &[Grip]) -> Vec<Grip> {
    let mut seen = BTreeSet::new();
    let is_first = |g: &&Grip| match g.handle {
        Handle::Group(group) => seen.insert(group),
        _ => true,
    };
    grips.iter().filter(is_first).copied().collect()
}

/// 一覧を作ったときの状態。同じなら作り直さない。
#[derive(Debug, PartialEq, Eq)]
struct Key {
    revision: u64,
    selection: u64,
    spacing: u64,
    bound: Bound,
}

/// 画面に出すグリップの一覧。
///
/// まとまりが丸ごと選ばれているかは図面全体を見ないと分からないので、図面・選択・縮尺が変わるまで
/// 使い回す（毎フレーム、描くときと当たりを見るときに聞かれる）。
#[derive(Debug, Default)]
pub struct ShownGrips {
    last: RefCell<Option<(Key, Rc<[Grip]>)>>,
    /// 図面と選択の版と、そのときの [`Self::count`]。
    count: Cell<Option<(u64, u64, usize)>>,
}

impl ShownGrips {
    /// 選択の数。丸ごと選ばれているグループは 1 つと数える。
    pub fn count(&self, doc: &Document, selection: &Selection) -> usize {
        let (revision, selected) = (doc.revision(), selection.revision());
        if let Some((r, s, count)) = self.count.get() {
            if (r, s) == (revision, selected) {
                return count;
            }
        }
        let wholes = selection::whole_groups_of(doc, selection);
        let group = |id| doc.entities().get(id).and_then(|e| e.group);
        let is_loose = |id: &EntityId| group(*id).is_none_or(|g| !wholes.contains(&g));
        let count = wholes.len() + selection.iter().filter(is_loose).count();
        self.count.set(Some((revision, selected, count)));
        count
    }

    /// 選ばれている図形の、画面に出すグリップ。`pick_tolerance` は拾い半径（モデル空間）。
    pub fn get(
        &self,
        doc: &Document,
        selection: &Selection,
        bound: Bound,
        pick_tolerance: f64,
    ) -> Rc<[Grip]> {
        let spacing = pick_tolerance * SPACING;
        let key = Key {
            revision: doc.revision(),
            selection: selection.revision(),
            spacing: spacing.to_bits(),
            bound,
        };
        let mut last = self.last.borrow_mut();
        if let Some((_, grips)) = last.as_ref().filter(|(k, _)| *k == key) {
            return Rc::clone(grips);
        }
        let grips: Rc<[Grip]> = thinned(ranked(doc, selection, &key.bound), spacing).into();
        *last = Some((key, Rc::clone(&grips)));
        grips
    }

    /// 図面を入れ替えた。前の図面の一覧を持ち続けないように捨てる。
    pub fn clear(&self) {
        self.last.replace(None);
        self.count.set(None);
    }
}

#[cfg(test)]
mod tests;
