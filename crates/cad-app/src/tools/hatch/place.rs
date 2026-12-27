//! これから塗る所に、もう塗りがあるか（ADR-0062 決定 9・13・14）。
//!
//! 塗りは縁の線と結び付いていないので、線を動かしても前の形のまま残る。塗り直したときに古い塗りが下に
//! 残らないよう、ほとんど重なる塗りがあれば、足さずにそれを差し替える。

use std::cell::OnceCell;
use std::collections::HashSet;

use cad_core::geom::region::join_width_around;
use cad_core::geom::tolerance::{eq_angle, CURVE_FIT_RATIO};
use cad_core::geom::{fill, Aabb, Hatch, HatchFill, Point2, Polyline, Segment};
use cad_core::{EntityId, Geometry, LayerId};

use super::super::ToolCtx;
use crate::hatch_patterns::HatchPattern;

/// 前の塗りと新しい塗りの、合わせた広さのうち重なる分がこれ以上なら、同じ所を塗り直しているとみなす。
///
/// 柱や壁を動かした部屋は入り、壁を外して倍の広さになった部屋や、隣の部屋は入らない。
const REFILL_SHARE: f64 = 0.8;

/// 前の塗りと新しい塗りの、狭いほうの広さのうち重なる分がこれ以上なら、重ねて塗ったことを知らせる。
///
/// 壁を大きく動かした部屋は入り、縁がわずかに掛かっただけの隣の部屋は入らない。
const STACKED_SHARE: f64 = 0.5;

/// 塗ろうとしている所の、いまの様子。
#[derive(Clone, Debug)]
pub(super) enum Place {
    /// まだ塗っていない。
    Empty,
    /// 前の塗りを残して重ねる。
    Over(Under),
    /// 前の塗りと、差し替えた後の形。
    Filled(EntityId, Hatch, Swap),
    /// もうこの塗りが、同じ模様で塗っている。
    Same(EntityId),
}

/// 前の塗りを差し替えずに残す理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Under {
    /// 別のレイヤにある。
    OtherLayer,
    /// ロックしたレイヤにある。
    Locked,
}

/// 前の塗りの、何が変わるか。
#[derive(Clone, Copy, Debug)]
pub(super) enum Swap {
    /// 模様・角度・間隔。
    Pattern,
    /// 塗りつぶしが模様に、または模様が塗りつぶしに。
    Kind,
    /// 縁の形。
    Shape,
}

/// 図面にある塗り 1 つ。
struct Old<'a> {
    id: EntityId,
    hatch: &'a Hatch,
    bounds: Aabb,
    layer: LayerId,
    is_editable: bool,
}

/// 差し替える相手の候補。
type Found<'a, 'd> = Option<(&'a Old<'d>, Overlap)>;

/// 図面にある塗り。見えない塗りと、コンポーネントの編集中はその中身でない塗りは、数えない。
pub(super) struct Drawn<'a>(Vec<Old<'a>>);

impl<'a> Drawn<'a> {
    pub(super) fn new(ctx: &ToolCtx<'a>) -> Self {
        let layers = ctx.doc.layers();
        let entities = ctx.doc.entities().iter();
        let hatches = entities.filter_map(|(id, e)| {
            let Geometry::Hatch(hatch) = &e.geom else {
                return None;
            };
            let is_outside = ctx.editing.is_some_and(|session| !session.contains(id));
            (layers.is_entity_visible(e) && !is_outside).then(|| Old {
                id,
                hatch,
                bounds: hatch.bbox(),
                layer: e.layer,
                is_editable: layers.is_entity_editable(e),
            })
        });
        Self(hatches.collect())
    }

    /// `hatch` で塗ろうとしている所の様子。`taken` … 同じ 1 手の中で、もうほかの所のものにした塗り。
    ///
    /// まったく同じ所の、同じ種類の塗りは、レイヤが違っても差し替える。それ以外（ほとんど重なる・種類が違う）は、
    /// 現在レイヤの塗りだけ。レイヤを分けて塗る壁の外側と内側や、地の色と模様は、どちらも残す。
    pub(super) fn place_of(
        &self,
        hatch: &Hatch,
        ctx: &ToolCtx<'_>,
        taken: &HashSet<EntityId>,
    ) -> Place {
        let new = Shape::of(&hatch.loops);
        let is_solid = |h: &Hatch| h.fill == HatchFill::Solid;
        // 塗りつぶしと模様が重ねてあれば、差し替えるのは同じ種類のほう。どちらも、同じ所のものが先、次に
        // 上に見えているもの。
        let (mut alike, mut other): (Found, Found) = (None, None);
        let mut under = None;
        for old in &self.0 {
            let Some(overlap) = new.overlap(&old.hatch.loops, old.bounds) else {
                continue;
            };
            if taken.contains(&old.id) {
                continue;
            }
            let is_alike = is_solid(old.hatch) == is_solid(hatch);
            let is_same_place = overlap == Overlap::Same;
            if is_alike && is_same_place && has_same_look(old.hatch, hatch, ctx) {
                return Place::Same(old.id);
            }
            if old.layer != ctx.layer && !(is_alike && is_same_place) {
                under = Some(Under::OtherLayer);
                continue;
            }
            if !old.is_editable {
                under = Some(Under::Locked);
                continue;
            }
            let found = if is_alike { &mut alike } else { &mut other };
            if is_same_place || found.is_none_or(|(_, o)| o != Overlap::Same) {
                *found = Some((old, overlap));
            }
        }
        let changes_kind = alike.is_none();
        let Some((old, overlap)) = alike.or(other) else {
            return under.map_or(Place::Empty, Place::Over);
        };
        let loops = match overlap {
            Overlap::Same => old.hatch.loops.clone(),
            Overlap::Most => hatch.loops.clone(),
        };
        // 模様を選び直していなければ、前の間隔と目地の位置のまま。
        let fill = if has_same_look(old.hatch, hatch, ctx) {
            old.hatch.fill.clone()
        } else {
            hatch.fill.clone()
        };
        let swap = match overlap {
            Overlap::Most => Swap::Shape,
            Overlap::Same if changes_kind => Swap::Kind,
            Overlap::Same => Swap::Pattern,
        };
        Place::Filled(old.id, Hatch { loops, fill }, swap)
    }

    /// `hatch` で塗った後に、下に残る前の塗り。`gone` … 差し替えたもの。
    ///
    /// 同じ現在レイヤの、同じ種類の塗りだけを数える。地の色と模様や、レイヤを分けた塗りは、わざと重ねている。
    pub(super) fn left_under<'s>(
        &'s self,
        hatch: &'s Hatch,
        ctx: &ToolCtx<'_>,
        gone: &'s HashSet<EntityId>,
    ) -> impl Iterator<Item = EntityId> + 's {
        let new = Shape::of(&hatch.loops);
        let ring_boxes: Vec<_> = hatch.loops.iter().map(Polyline::bbox).collect();
        let is_solid = hatch.fill == HatchFill::Solid;
        let layer = ctx.layer;
        let alike = self.0.iter().filter(move |old| {
            let is_alike = (old.hatch.fill == HatchFill::Solid) == is_solid;
            is_alike && old.layer == layer && old.is_editable && !gone.contains(&old.id)
        });
        let stacked = alike.filter(move |old| new.is_stacked_on(&ring_boxes, old));
        stacked.map(|old| old.id)
    }
}

/// 前の塗り `old` と、これから塗る `new` の模様が同じに見えるか。
///
/// 間隔は、利用者が決めたのでなければ、いまの表示の大きさから選んだ値。違っていても、変えたいのではない。
fn has_same_look(old: &Hatch, new: &Hatch, ctx: &ToolCtx<'_>) -> bool {
    if old.fill == new.fill {
        return true;
    }
    let (Some((was, _)), Some((now, _))) = (old.pattern(), new.pattern()) else {
        return false;
    };
    !ctx.hatch.is_spacing_typed
        && eq_angle(was, now)
        && HatchPattern::of(old) == Some(ctx.hatch.pattern)
}

/// 前の塗りとの重なり方。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlap {
    /// 同じ所。
    Same,
    /// ほとんどが重なる。
    Most,
}

/// これから塗る所。
struct Shape<'a> {
    loops: &'a [Polyline],
    bounds: Aabb,
    area: OnceCell<Option<f64>>,
}

impl<'a> Shape<'a> {
    fn of(loops: &'a [Polyline]) -> Self {
        let bounds = loops.iter().fold(Aabb::EMPTY, |b, l| b.union(l.bbox()));
        Self {
            loops,
            bounds,
            area: OnceCell::new(),
        }
    }

    /// `old` の上に重なるか。`ring_boxes` … 輪それぞれの範囲。
    fn is_stacked_on(&self, ring_boxes: &[Aabb], old: &Old<'_>) -> bool {
        let shared = shared_box_area(&self.bounds, &old.bounds);
        if shared <= 0.0 {
            return false;
        }
        let new_area = *self.area.get_or_init(|| fill::area(self.loops));
        let Some((new_area, old_area)) = new_area.zip(fill::area(&old.hatch.loops)) else {
            return false;
        };
        let enough = STACKED_SHARE * new_area.min(old_area);
        if shared < enough {
            return false;
        }
        // 離れた所の穴は、重なる分を変えない。柱が何千本あっても軽いように、先に外す。
        let near = self.loops.iter().zip(ring_boxes);
        let near = near.filter(|(_, b)| shared_box_area(b, &old.bounds) > 0.0);
        let near: Vec<_> = near.map(|(l, _)| l.clone()).collect();
        let both: Vec<_> = near.iter().chain(&old.hatch.loops).cloned().collect();
        let areas = fill::area(&near).zip(fill::area(&both));
        // 偶奇で塗るので、輪を全部合わせると、片方だけに入る所の面積になる。
        areas.is_some_and(|(near, differs)| near + old_area - differs >= 2.0 * enough)
    }

    /// `old`（範囲は `old_bounds`）を塗り直すことになるか。
    fn overlap(&self, old: &[Polyline], old_bounds: Aabb) -> Option<Overlap> {
        // 塗りが何千あっても軽いように、範囲で分かるものを先に外す。
        let shared = shared_box_area(&self.bounds, &old_bounds);
        if shared <= 0.0 {
            return None;
        }
        let new_area = (*self.area.get_or_init(|| fill::area(self.loops)))?;
        if shared < REFILL_SHARE * new_area {
            return None;
        }
        let old_area = fill::area(old)?;
        if new_area.min(old_area) < REFILL_SHARE * new_area.max(old_area) {
            return None;
        }
        // 偶奇で塗るので、輪を全部合わせると、片方だけに入る所の面積になる。
        let both: Vec<_> = self.loops.iter().chain(old).cloned().collect();
        let differs = fill::area(&both)?;
        let total = new_area + old_area;
        if total - differs < REFILL_SHARE * (total + differs) {
            return None;
        }
        let points = self.loops.iter().chain(old).flat_map(Polyline::points);
        let slack = join_width_around(points);
        let is_same = lies_along(self.loops, old, slack) && lies_along(old, self.loops, slack);
        Some(if is_same {
            Overlap::Same
        } else {
            Overlap::Most
        })
    }
}

/// 2 つの範囲の、重なる所の面積。
fn shared_box_area(a: &Aabb, b: &Aabb) -> f64 {
    let width = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
    let height = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
    width.max(0.0) * height.max(0.0)
}

/// `path` の縁の区間の始まりと真ん中が、どれも `other` の線の上にあるか。
///
/// 並んだ柱が共有する辺は、`path` の中で 2 つの輪が通る。塗った所の縁ではないので、`other` に無くてよい。
fn lies_along(path: &[Polyline], other: &[Polyline], slack: f64) -> bool {
    let other: Vec<_> = other.iter().flat_map(Polyline::segments).collect();
    let mut last = 0;
    let rings: Vec<Vec<_>> = path.iter().map(|l| l.segments().collect()).collect();
    rings.iter().enumerate().all(|(i, ring)| {
        points_along(ring).all(|p| {
            let is_shared = || {
                let others = rings.iter().enumerate().filter(|(j, _)| *j != i);
                let mut sides = others.flat_map(|(_, ring)| ring);
                sides.any(|s| s.dist_to(p) <= slack)
            };
            find_near(p, &other, &mut last, slack) || is_shared()
        })
    })
}

/// 2 つの輪が、同じ線をたどるか。それぞれの範囲を添えて渡す。二重に描かれた図形を見分ける。
///
/// 幅は輪の大きさに比例させる。端数を丸めた写しと重なっていても、間の細いすき間を塗らないように。
pub(super) fn is_same_ring(
    (a, a_bounds): (&Polyline, Aabb),
    (b, b_bounds): (&Polyline, Aabb),
) -> bool {
    let slack = a_bounds.size().len() * CURVE_FIT_RATIO;
    if a_bounds.min.dist(b_bounds.min) > slack || a_bounds.max.dist(b_bounds.max) > slack {
        return false;
    }
    let (a, b): (Vec<_>, Vec<_>) = (a.segments().collect(), b.segments().collect());
    let runs_along = |path: &[Segment], ring: &[Segment]| {
        let mut last = 0;
        points_along(path).all(|p| find_near(p, ring, &mut last, slack))
    };
    // 片方だけでは、くぼみのある輪と無い輪を見分けられない。
    runs_along(&a, &b) && runs_along(&b, &a)
}

fn points_along(path: &[Segment]) -> impl Iterator<Item = Point2> + '_ {
    path.iter().flat_map(|s| [s.start(), s.midpoint()])
}

/// `p` が `ring` のどれかの上にあるか。`last` … 前の点が乗っていた区間。
fn find_near(p: Point2, ring: &[Segment], last: &mut usize, slack: f64) -> bool {
    let count = ring.len();
    // 同じ線をたどっているなら、次の点は前の区間のすぐ隣にある。頂点が何千あっても、全部とは比べない。
    let mut around =
        (0..=count / 2).flat_map(|d| [(*last + d) % count, (*last + count - d) % count]);
    let found = around.find(|i| ring[*i].dist_to(p) <= slack);
    *last = found.unwrap_or(*last);
    found.is_some()
}
