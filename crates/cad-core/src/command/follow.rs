//! 図形を動かしたとき、その図形を測っている寸法も一緒に動かす。
//!
//! 寸法と図形の結び付きは持たない（保存形式を増やさず、よそから来た寸法でも効くように）。測る点が
//! **動く前の図形の点とぴったり重なっていた**ら、その図形を測っているとみなす（ADR-0069）。

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::{Command, EditCtx};
use crate::component::{resolve, DefinitionTable};
use crate::dimension::{DimShape, Dimension};
use crate::document::Document;
use crate::entity::{EntityId, EntityStore, Geometry};
use crate::error::Result;
use crate::geom::tolerance::{eq_angle, eq_len, len_tolerance};
use crate::geom::{Point2, Segment, Vec2};
use crate::layer::LayerTable;

/// 中のコマンドで形が変わる図形（[`Command::reshapes`]）を測っている寸法を、同じ 1 操作で動かす。
///
/// 中のコマンドの対象に入っている寸法は、そちらが動かすので触らない。ロックしたレイヤの寸法も動かさない。
#[derive(Debug)]
pub struct FollowDimensions {
    inner: Box<dyn Command>,
    /// 動かした寸法の、動かす前の形。
    originals: Vec<(EntityId, Geometry)>,
    left: Arc<AtomicUsize>,
}

impl FollowDimensions {
    /// `inner` に、寸法が付いてくる動きを足す。
    #[must_use]
    pub fn new(inner: Box<dyn Command>) -> Self {
        Self {
            inner,
            originals: Vec::new(),
            left: Arc::default(),
        }
    }

    /// 行き先が決まらず動かせなかった寸法の数が、実行した後に入る所。
    #[must_use]
    pub fn left(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.left)
    }
}

impl Command for FollowDimensions {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.originals.clear();
        self.left.store(0, Ordering::Relaxed);
        let targets: BTreeSet<EntityId> = self.inner.reshapes().into_iter().collect();
        if targets.is_empty() {
            return self.inner.execute(ctx);
        }
        let dims = other_dimensions(ctx.entities(), ctx.layers(), &targets);
        if dims.is_empty() {
            return self.inner.execute(ctx);
        }
        let marks = |ctx: &EditCtx<'_>| -> Vec<Marks> {
            let of = |id: &EntityId| {
                let geom = ctx.entities().get(*id).map(|e| &e.geom);
                geom.map_or_else(Marks::default, |g| Marks::of(g, ctx.definitions()))
            };
            targets.iter().map(of).collect()
        };
        let before = marks(ctx);
        self.inner.execute(ctx)?;
        let after = marks(ctx);

        let moves = Moves::between(&before, &after);
        let mut plans: Vec<Plan> = dims
            .into_iter()
            .filter_map(|(id, dim)| Plan::new(id, dim, &moves))
            .collect();
        let tables = (ctx.entities(), ctx.definitions());
        mark_kept(&mut plans, tables, &targets, (&before, &after));
        for plan in plans {
            // 測る点が 1 つに重なるなど、寸法にならない動きには付いていかない。
            let new = match plan.followed(&moves) {
                Follow::Stays => continue,
                Follow::Goes(new) if new == plan.dim => continue,
                Follow::Goes(new) if new.validate().is_ok() => new,
                Follow::Goes(_) | Follow::Lost => {
                    self.left.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            };
            if let Ok(entity) = ctx.entity_mut(plan.id) {
                let new = Geometry::Dimension(Box::new(new));
                self.originals
                    .push((plan.id, std::mem::replace(&mut entity.geom, new)));
            }
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, geom) in self.originals.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        self.inner.undo(ctx)
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn reshapes(&self) -> Vec<EntityId> {
        self.inner.reshapes()
    }

    fn turns(&self) -> Vec<EntityId> {
        self.inner.turns()
    }
}

/// `targets` に入っていない、動かしてよい寸法。
fn other_dimensions(
    entities: &EntityStore,
    layers: &LayerTable,
    targets: &BTreeSet<EntityId>,
) -> Vec<(EntityId, Dimension)> {
    let is_locked = |layer| layers.get(layer).is_some_and(|l| l.locked);
    entities
        .iter()
        .filter(|(id, entity)| !targets.contains(id) && !is_locked(entity.layer))
        .filter_map(|(id, entity)| match &entity.geom {
            Geometry::Dimension(d) => Some((id, (**d).clone())),
            _ => None,
        })
        .collect()
}

/// 図形の点と円。動く前と後で同じ番号のものを比べられるよう、形が変わっても並びと数は変わらない。
#[derive(Debug, Default)]
struct Marks {
    /// 端点・中心・四半円点と、それが図形の点か（弧の上に無い四半円点は、図形の点ではない）。
    points: Vec<(Point2, bool)>,
    /// 円（円弧も）の中心と半径。
    circles: Vec<Option<(Point2, f64)>>,
}

impl Marks {
    fn of(geom: &Geometry, defs: &DefinitionTable) -> Self {
        let mut marks = Self::default();
        marks.add(geom, defs);
        marks
    }

    fn shifted(&self, by: Vec2) -> Self {
        let points = self.points.iter().map(|(p, is_on)| (*p + by, *is_on));
        let circles = self.circles.iter().map(|c| c.map(|(p, r)| (p + by, r)));
        Self {
            points: points.collect(),
            circles: circles.collect(),
        }
    }

    fn add(&mut self, geom: &Geometry, defs: &DefinitionTable) {
        match geom {
            Geometry::Line(l) => self.points.extend([(l.a, true), (l.b, true)]),
            Geometry::Circle(c) => self.add_circle(c.center, c.radius, |_| true),
            Geometry::Arc(a) => {
                self.points
                    .extend([(a.start_point(), true), (a.end_point(), true)]);
                self.add_circle(a.center, a.radius, |p| {
                    a.contains_angle((p - a.center).angle())
                });
            }
            Geometry::Polyline(p) => {
                self.points
                    .extend(p.vertices.iter().map(|v| (v.point, true)));
                for segment in p.segments() {
                    match segment {
                        Segment::Arc(a) => self.add_circle(a.center(), a.radius(), |p| {
                            a.point_at(a.closest_param(p).clamp(0.0, 1.0)).eq_tol(p)
                        }),
                        // 曲がった区間が直線になっても、番号がずれないように場所を取っておく。
                        Segment::Line(l) => {
                            self.points.extend([(l.a, false); 5]);
                            self.circles.push(None);
                        }
                    }
                }
            }
            Geometry::Instance(i) => {
                self.points.push((i.placement.origin, true));
                for part in resolve(i, defs) {
                    self.add(&part, defs);
                }
            }
            Geometry::Xline(_) | Geometry::Text(_) | Geometry::Dimension(_) => {}
        }
    }

    fn add_circle(&mut self, center: Point2, radius: f64, is_on: impl Fn(Point2) -> bool) {
        self.circles.push(Some((center, radius)));
        self.points.push((center, true));
        let axes = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
        self.points.extend(axes.map(|(x, y)| {
            let p = center + Vec2::new(x, y) * radius;
            (p, is_on(p))
        }));
    }
}

/// 図形の点と円が、どこからどこへ動いたか。
#[derive(Debug)]
struct Moves {
    /// 動いた点。動く前の x の順。
    points: Vec<Moved>,
    circles: Vec<[(Point2, f64); 2]>,
    /// 図形ごとの、点の動く前と後。
    shapes: Vec<Vec<[Point2; 2]>>,
}

/// 動いた点 1 つ。
#[derive(Clone, Copy, Debug)]
struct Moved {
    from: Point2,
    by: Vec2,
    /// 図形が丸ごと平行移動したか。
    is_whole: bool,
    /// [`Moves::shapes`] の番号。
    shape: usize,
}

impl Moves {
    fn between(before: &[Marks], after: &[Marks]) -> Self {
        let mut moves = Self {
            points: Vec::new(),
            circles: Vec::new(),
            shapes: Vec::new(),
        };
        for (shape, (old, new)) in before.iter().zip(after).enumerate() {
            let points = || old.points.iter().zip(&new.points);
            let shift = points().next().map_or(Vec2::ZERO, |(o, n)| n.0 - o.0);
            let is_whole = points().all(|(o, n)| (o.0 + shift).eq_tol(n.0));
            let moved = points().filter(|(o, n)| o.1 && o.0 != n.0);
            moves.points.extend(moved.map(|(o, n)| Moved {
                from: o.0,
                by: n.0 - o.0,
                is_whole,
                shape,
            }));
            let on_shape = points().filter(|(o, _)| o.1);
            moves
                .shapes
                .push(on_shape.map(|(o, n)| [o.0, n.0]).collect());
            let circles = old.circles.iter().zip(&new.circles);
            moves
                .circles
                .extend(circles.filter_map(|(old, new)| Some([(*old)?, (*new)?])));
        }
        moves.points.sort_by(|a, b| a.from.x.total_cmp(&b.from.x));
        moves
    }

    /// `p` に重なっていた図形の点の動き。
    fn at(&self, p: Point2) -> impl Iterator<Item = Moved> + Clone + '_ {
        let here = near(&self.points, p, |m| m.from).iter().copied();
        here.filter(move |m| m.from.eq_tol(p))
    }

    /// 角の 1 辺（頂点 `vertex` と、線の上の点 `on`）を持つ図形が動いていれば、動いた後のその線の上の 2 点。
    /// 後ろの点が `on` の行き先。
    ///
    /// 頂点を持たない図形（角の手前で切れた線）は、`on` を持つ動かなかった図形が無いときだけ、その辺とみなす。
    fn side(&self, vertex: Point2, on: &Measured) -> Option<[Point2; 2]> {
        let (is_shared, on) = (on.is_shared, on.at);
        let dir = (on - vertex).normalized()?;
        self.at(vertex).chain(self.at(on)).find_map(|m| {
            let points = &self.shapes[m.shape];
            let of = |p: Point2| points.iter().find(|[old, _]| old.eq_tol(p));
            let to = of(on)?[1];
            if let Some([_, corner]) = of(vertex) {
                return Some([*corner, to]);
            }
            let is_other =
                |[old, _]: &&[Point2; 2]| !old.eq_tol(on) && eq_len(dir.cross(*old - on), 0.0);
            let other = points.iter().find(is_other).filter(|_| !is_shared)?;
            Some([other[1], to])
        })
    }
}

/// x の順に並んだ `sorted` のうち、`p` に重なるかもしれないもの。
fn near<T>(sorted: &[T], p: Point2, at: impl Fn(&T) -> Point2) -> &[T] {
    // `eq_len` の幅は両方の値で決まるので、少し広く取る。
    let reach = 2.0 * len_tolerance(p.x, p.x);
    let from = sorted.partition_point(|t| at(t).x < p.x - reach);
    let len = sorted[from..].partition_point(|t| at(t).x <= p.x + reach);
    &sorted[from..from + len]
}

/// 測る点 1 つ。
#[derive(Debug)]
struct Measured {
    at: Point2,
    /// 動いた図形の点に乗っているなら、その動き。
    moved: Option<Moved>,
    /// 動かなかった図形の点にも乗っているか。
    is_kept: bool,
    /// その動かなかった図形が、この寸法のほかの測る点も持っているか。
    is_shared: bool,
}

impl Measured {
    /// 図形に付いていった先。
    ///
    /// 動かなかった図形にも乗っている点は、その図形が同じ寸法のほかの点も持っているか、触れただけの図形が
    /// 丸ごと動いたのなら、動かなかった図形のものとする。
    fn to(&self) -> Point2 {
        let stays = |m: &Moved| self.is_shared || (self.is_kept && m.is_whole);
        let by = self
            .moved
            .filter(|m| !stays(m))
            .map_or(Vec2::ZERO, |m| m.by);
        self.at + by
    }
}

/// 寸法の行き先。
#[derive(Debug)]
enum Follow {
    Stays,
    Goes(Dimension),
    /// 測っていた図形は動いたが、どこを測ればよいか決まらない。
    Lost,
}

/// 寸法 1 つと、その測る点。
#[derive(Debug)]
struct Plan {
    id: EntityId,
    dim: Dimension,
    points: Vec<Measured>,
    /// 測る点に触れている、動いた図形が、全部同じだけ平行移動していれば、その動き。
    shift: Option<Vec2>,
}

impl Plan {
    /// 動いた図形を測っていなければ `None`。
    fn new(id: EntityId, dim: Dimension, moves: &Moves) -> Option<Self> {
        let measured = |at| Measured {
            at,
            // 行き先が違えば、端だけ動いた図形を先にする。
            moved: moves
                .at(at)
                .find(|m| !m.is_whole)
                .or_else(|| moves.at(at).next()),
            is_kept: false,
            is_shared: false,
        };
        let points: Vec<_> = dim.shape.measured_points();
        let points: Vec<_> = points.into_iter().map(measured).collect();
        let is_round = matches!(
            dim.shape,
            DimShape::Radius { .. } | DimShape::Diameter { .. }
        );
        let is_measuring = if is_round {
            !moves.circles.is_empty()
        } else {
            points.iter().any(|p| p.moved.is_some())
        };
        let mut moved = points.iter().flat_map(|p| moves.at(p.at));
        let first = moved.next();
        let shift = first
            .filter(|first| first.is_whole && moved.all(|m| m.is_whole && m.by.eq_tol(first.by)));
        is_measuring.then(|| Self {
            id,
            dim,
            shift: shift.map(|m| m.by),
            points,
        })
    }

    /// 図形に付いていった後の寸法。
    fn followed(&self, moves: &Moves) -> Follow {
        if let DimShape::Radius { center, on } | DimShape::Diameter { center, on } = self.dim.shape
        {
            let new = follow_circle(&self.dim, center, on, moves);
            return new.map_or(Follow::Stays, Follow::Goes);
        }
        // どこにも乗らない点（丸めた角や、切った線の元の端を測る点）を置いていくと、図形の形は変わって
        // いないのに値が変わる。
        let is_moved = |p: &Measured| p.moved.is_some();
        let is_own = |p: &Measured| is_moved(p) && !p.is_kept;
        let is_together = self.points.iter().all(|p| is_moved(p) || !p.is_kept)
            && (self.points.iter().any(is_own) || self.points.iter().all(is_moved));
        if let Some(by) = self.shift.filter(|_| is_together) {
            return Follow::Goes(self.dim.translated(by));
        }
        if matches!(self.dim.shape, DimShape::Angular { .. }) {
            return follow_angle(&self.dim, &self.points, moves);
        }
        let to: Vec<Point2> = self.points.iter().map(Measured::to).collect();
        Follow::Goes(self.dim.with_measured(&to))
    }
}

/// 動かなかった図形の点にも乗っている測る点に、印を付ける。
///
/// 対象に入っていても動かなかった点（STRETCH で囲まなかった側）は、動かなかった図形の点と同じに扱う。
fn mark_kept(
    plans: &mut [Plan],
    (entities, defs): (&EntityStore, &DefinitionTable),
    targets: &BTreeSet<EntityId>,
    (before, after): (&[Marks], &[Marks]),
) {
    let points = plans.iter().enumerate().flat_map(|(plan, p)| {
        let points = p.points.iter().enumerate();
        points.map(move |(i, m)| (m.at, plan, i))
    });
    let mut points: Vec<(Point2, usize, usize)> = points.collect();
    if points.is_empty() {
        return;
    }
    points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    // 図形 1 つの、動かなかった点に乗っている測る点。
    let mut hits: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut check = |still: &mut dyn Iterator<Item = Point2>| {
        hits.clear();
        for p in still {
            let here = near(&points, p, |q| q.0).iter();
            hits.extend(here.filter(|q| q.0.eq_tol(p)).map(|q| (q.1, q.2)));
        }
        for (plan, i) in &hits {
            let of_plan = hits.range((*plan, 0)..=(*plan, usize::MAX));
            let point = &mut plans[*plan].points[*i];
            point.is_kept = true;
            point.is_shared |= of_plan.count() > 1;
        }
    };
    for (old, new) in before.iter().zip(after) {
        let points = old.points.iter().zip(&new.points);
        let still = points.filter(|(old, new)| old.1 && old.0 == new.0);
        check(&mut still.map(|(old, _)| old.0));
    }
    for (id, entity) in entities.iter() {
        if !targets.contains(&id) {
            let marks = Marks::of(&entity.geom, defs);
            check(&mut marks.points.iter().filter(|p| p.1).map(|p| p.0));
        }
    }
}

/// `ids` の図形に乗っている寸法。`ids` を丸ごと動かしたときに、一緒に動くはずのもの（`ids` に入っているもの、
/// ロックしたレイヤのものは除く）。
///
/// 回転・尺度・鏡像では寸法は付いてこないので、置いていかれるものを知らせるのに使う。
#[must_use]
pub fn dimensions_on(doc: &Document, ids: &[EntityId]) -> Vec<EntityId> {
    let targets: BTreeSet<EntityId> = ids.iter().copied().collect();
    let dims = other_dimensions(doc.entities(), doc.layers(), &targets);
    if dims.is_empty() {
        return Vec::new();
    }
    let geoms = targets.iter().filter_map(|id| doc.entities().get(*id));
    let before: Vec<Marks> = geoms
        .map(|e| Marks::of(&e.geom, doc.definitions()))
        .collect();
    // 動いた量は結果に響かないので、図面の大きさに合わせて、どの点も必ず動く量にする。
    let size = before.iter().flat_map(|m| &m.points);
    let size = size.fold(1.0, |s: f64, (p, _)| s.max(p.x.abs()).max(p.y.abs()));
    let after: Vec<Marks> = before
        .iter()
        .map(|m| m.shifted(Vec2::new(size, 0.0)))
        .collect();
    let moves = Moves::between(&before, &after);
    let plan = |(id, dim)| Plan::new(id, dim, &moves);
    let mut plans: Vec<Plan> = dims.into_iter().filter_map(plan).collect();
    let tables = (doc.entities(), doc.definitions());
    mark_kept(&mut plans, tables, &targets, (&before, &after));
    let is_left = |p: &&Plan| match p.followed(&moves) {
        Follow::Stays => false,
        Follow::Goes(new) => new != p.dim,
        Follow::Lost => true,
    };
    plans.iter().filter(is_left).map(|p| p.id).collect()
}

/// 半径・直径。円の大きさが変わったら、測る点を新しい円の上へ移し、文字もそのぶん動かす。
fn follow_circle(dim: &Dimension, center: Point2, on: Point2, moves: &Moves) -> Option<Dimension> {
    let radius = center.dist(on);
    let is_measured = |[(c, r), _]: &&[(Point2, f64); 2]| c.eq_tol(center) && eq_len(*r, radius);
    let [(from, old), (to, new)] = *moves.circles.iter().find(is_measured)?;
    let to = center + (to - from);
    let mut moved = dim.with_measured(&[to, on + (to - center)]);
    if !eq_len(old, new) {
        let out = (on - center) * (new / old - 1.0);
        match &mut moved.shape {
            DimShape::Radius { on, .. } | DimShape::Diameter { on, .. } => *on += out,
            DimShape::Linear { .. } | DimShape::Angular { .. } => {}
        }
        moved.text_at = moved.text_at.map(|p| p + out);
    }
    Some(moved)
}

/// 角度。測っている線が動いたなら、動いた後の 2 本の交点を新しい頂点にする。
///
/// 測っている線がどれか分からないとき（線の途中を測っているなど）は、頂点が図形の点なら点ごとに、そうでなければ
/// 線に沿った伸び縮みにだけ付いていく。
fn follow_angle(dim: &Dimension, points: &[Measured], moves: &Moves) -> Follow {
    let [vertex, a, b] = points else {
        return Follow::Stays;
    };
    let sides = [a, b].map(|p| moves.side(vertex.at, p));
    if sides.iter().any(Option::is_some) {
        let [(p, a), (q, b)] = [(sides[0], a), (sides[1], b)]
            .map(|(side, on)| side.unwrap_or([vertex.at, on.to()]))
            .map(|[from, to]| (from, to));
        let (Some(u), Some(v)) = ((a - p).normalized(), (b - q).normalized()) else {
            return Follow::Lost;
        };
        let cross = u.cross(v);
        if eq_angle(cross, 0.0) {
            return Follow::Lost;
        }
        let corner = p + u * ((q - p).cross(v) / cross);
        return Follow::Goes(dim.with_measured(&[corner, a, b]));
    }
    // 頂点を共有する別の線だけが動いた。測っている角は変わっていない。
    if vertex.moved.is_some() && vertex.is_shared {
        return Follow::Stays;
    }
    let is_along = |p: &Measured| {
        let (old, new) = (p.at - vertex.at, p.to() - vertex.at);
        old.dot(new) > 0.0 && eq_len(old.cross(new) / old.len(), 0.0)
    };
    let is_corner = vertex.moved.is_some() || vertex.is_kept;
    if is_corner || (is_along(a) && is_along(b)) {
        Follow::Goes(dim.with_measured(&[vertex.to(), a.to(), b.to()]))
    } else {
        Follow::Lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, MoveEntities, ReplaceGeometries, SetLayerProperties};
    use crate::dimension::DimStyle;
    use crate::entity::Entity;
    use crate::geom::{Circle, Line, Polyline};
    use crate::layer::LayerId;
    use crate::Document;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn line(a: Point2, b: Point2) -> Geometry {
        Geometry::Line(Line::new(a, b))
    }

    fn dim(shape: DimShape) -> Geometry {
        Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())))
    }

    fn length(a: Point2, b: Point2, line_at: Point2) -> Geometry {
        dim(DimShape::Linear {
            a,
            b,
            angle: None,
            line_at,
        })
    }

    fn drawing(shapes: Vec<Geometry>) -> (Document, Vec<EntityId>) {
        let mut doc = Document::new();
        let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
        doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
            .unwrap();
        let ids = doc.entities().ids().collect();
        (doc, ids)
    }

    fn follow(doc: &mut Document, inner: impl Command + 'static) {
        doc.apply(Box::new(FollowDimensions::new(Box::new(inner))))
            .unwrap();
    }

    fn label(doc: &Document, id: EntityId) -> String {
        match &doc.entities().get(id).unwrap().geom {
            Geometry::Dimension(d) => d.label(),
            other => panic!("寸法のはず: {other:?}"),
        }
    }

    fn geoms(doc: &Document) -> Vec<Geometry> {
        doc.entities().iter().map(|(_, e)| e.geom.clone()).collect()
    }

    /// 端を動かすと、その端を測っている寸法の値が変わり、1 回で両方戻る。やり直しても同じ。
    #[test]
    fn a_length_follows_the_end_it_measures() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let elsewhere = length(p(0.0, 5.0), b + Vec2::new(0.0, 5.0), p(0.0, 40.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0)), elsewhere]);
        let before = geoms(&doc);
        let longer = line(a, p(150.0, 0.0));
        follow(&mut doc, ReplaceGeometries::one("GRIP", ids[0], longer));
        assert_eq!(label(&doc, ids[1]), "150");
        assert_eq!(label(&doc, ids[2]), "100", "重なっていない寸法は動かない");
        let after = geoms(&doc);
        doc.undo().unwrap();
        assert_eq!(geoms(&doc), before);
        doc.redo().unwrap();
        assert_eq!(geoms(&doc), after);
    }

    /// 動かない線の端が同じ点に重なっていても、動かした線に付いていく。
    #[test]
    fn the_moved_shape_wins_over_the_ones_left_behind() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let shapes = vec![
            line(b, p(200.0, 0.0)),
            line(a, b),
            length(a, b, p(0.0, 20.0)),
        ];
        let (mut doc, ids) = drawing(shapes);
        let up = Vec2::new(0.0, 30.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], up));
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(d.shape.measured_points(), vec![a + up, b + up]);

        // 同じ操作の対象どうしでも、並びによらず、動いたほうに付いていく。
        doc.undo().unwrap();
        let still = (ids[0], line(b, p(200.0, 0.0)));
        let longer = (ids[1], line(a, p(100.0, 50.0)));
        let both = ReplaceGeometries::new("GRIP", vec![still, longer]);
        follow(&mut doc, both);
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(d.shape.measured_points()[1], p(100.0, 50.0));
    }

    /// 一緒に選んだ寸法は 2 回動かない。
    #[test]
    fn a_dimension_moved_with_its_line_moves_once() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        let by = Vec2::new(7.0, 3.0);
        follow(&mut doc, MoveEntities::new("MOVE", ids.clone(), by));
        let expected = vec![line(a + by, b + by), length(a + by, b + by, p(7.0, 23.0))];
        assert_eq!(geoms(&doc), expected);

        // 線と寸法を一緒に置き換えるときは、渡された形のまま。
        doc.undo().unwrap();
        let shapes = [line(a, p(50.0, 0.0)), length(a, b, p(0.0, 60.0))];
        let both = ids.iter().copied().zip(shapes.clone()).collect();
        follow(&mut doc, ReplaceGeometries::new("GRIP", both));
        assert_eq!(geoms(&doc), shapes);
    }

    /// 円は、中心を動かせば付いていき、大きさを変えれば値が変わる。測る点は円のどこでもよい。
    #[test]
    fn a_circle_carries_its_diameter() {
        let circle = |c, r| Geometry::Circle(Circle::new(c, r));
        let c = p(10.0, 10.0);
        let on = c + Vec2::new(3.0, 4.0);
        let diameter = dim(DimShape::Diameter { center: c, on });
        let (mut doc, ids) = drawing(vec![circle(c, 5.0), diameter]);
        let to = p(30.0, 0.0);
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], circle(to, 10.0)),
        );
        assert_eq!(label(&doc, ids[1]), "φ20");
        let Geometry::Dimension(d) = &doc.entities().get(ids[1]).unwrap().geom else {
            panic!("寸法のはず");
        };
        let points = d.shape.measured_points();
        assert!(
            points[0].eq_tol(to) && points[1].eq_tol(p(36.0, 8.0)),
            "{points:?}"
        );
    }

    /// 角度は、線を傾ければ変わる。頂点が線の端でなくても、延ばした 2 本の新しい交点に移る。
    #[test]
    fn an_angle_follows_the_lines_it_measures() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = |vertex| {
            dim(DimShape::Angular {
                vertex,
                a,
                b,
                arc_at: p(20.0, 20.0),
            })
        };
        let tilted = p(100.0, 100.0);
        let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), angle(o)]);
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], line(o, tilted)),
        );
        assert_eq!(label(&doc, ids[2]), "45°");

        let gap = p(50.0, 0.0);
        let (mut doc, ids) = drawing(vec![line(gap, a), line(o, b), angle(o)]);
        doc.apply(Box::new(crate::command::DeleteEntities::new(
            "ERASE",
            vec![ids[1]],
        )))
        .unwrap();
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], line(gap, tilted)),
        );
        assert_eq!(label(&doc, ids[2]), "26.6°", "交点は (0, -100)");
        let far = line(gap, p(300.0, 0.0));
        doc.undo().unwrap();
        follow(&mut doc, ReplaceGeometries::one("GRIP", ids[0], far));
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(
            d.shape.measured_points()[1],
            p(300.0, 0.0),
            "伸ばすのには付いていく"
        );
    }

    /// 角の丸い矩形の角・ロックしたレイヤ。測る点が重なってしまう動きには、付いていかない。
    #[test]
    fn dimensions_that_cannot_follow_stay() {
        let rect = |w| Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(w, 50.0)));
        let top = length(p(0.0, 50.0), p(100.0, 50.0), p(0.0, 80.0));
        let (mut doc, ids) = drawing(vec![rect(100.0), top]);
        follow(
            &mut doc,
            ReplaceGeometries::one("PROPERTIES", ids[0], rect(80.0)),
        );
        assert_eq!(label(&doc, ids[1]), "80");

        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        let flat = line(a, a);
        let kept = geoms(&doc)[1].clone();
        // 線のほうは、長さ 0 が断られるなら何も変わらない。
        let _ = doc.apply(Box::new(FollowDimensions::new(Box::new(
            ReplaceGeometries::one("GRIP", ids[0], flat),
        ))));
        assert_eq!(geoms(&doc)[1], kept);

        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        doc.apply(Box::new(
            SetLayerProperties::new(LayerId::ZERO).locked(true),
        ))
        .unwrap();
        let by = Vec2::new(0.0, 5.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
        assert_eq!(geoms(&doc)[1], kept, "ロックしたレイヤ");
    }

    /// 角を共有する隣の図形だけを動かしても、動かない図形の寸法は変わらない（レビューで見つかった）。
    #[test]
    fn a_shape_left_behind_keeps_its_dimension() {
        let room =
            |x: f64, w: f64| Geometry::Polyline(Polyline::rectangle(p(x, 0.0), p(x + w, 2700.0)));
        let top = |x: f64, w: f64| length(p(x, 2700.0), p(x + w, 2700.0), p(x, 3300.0));
        for by in [Vec2::new(500.0, 0.0), Vec2::new(0.0, 300.0)] {
            let shapes = vec![room(0.0, 3600.0), room(3600.0, 2700.0)];
            let dims = vec![top(0.0, 3600.0), top(3600.0, 2700.0)];
            let (mut doc, ids) = drawing([shapes, dims].concat());
            let before = geoms(&doc);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
            assert_eq!(geoms(&doc)[2], before[2], "{by:?}: 部屋 1 の寸法");
            assert_eq!(
                geoms(&doc)[3],
                before[3].translated(by),
                "{by:?}: 部屋 2 の寸法"
            );
        }
        // 仕切りの線を動かすと、その端だけを共有する両隣の寸法は変わる。
        let whole = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(6300.0, 2700.0)));
        let wall = line(p(3600.0, 0.0), p(3600.0, 2700.0));
        let (mut doc, ids) = drawing(vec![whole, wall, top(0.0, 3600.0), top(3600.0, 2700.0)]);
        let by = Vec2::new(400.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(
            (label(&doc, ids[2]), label(&doc, ids[3])),
            ("4000".into(), "2300".into())
        );
    }

    /// つながった線の片方の端だけを引いても、もう片方の寸法は変わらない。
    #[test]
    fn pulling_one_of_two_joined_lines_changes_only_its_dimension() {
        let (a, b, c) = (p(0.0, 0.0), p(100.0, 0.0), p(200.0, 0.0));
        let below = p(0.0, -20.0);
        let shapes = vec![
            line(a, b),
            line(b, c),
            length(a, b, below),
            length(b, c, below),
        ];
        let (mut doc, ids) = drawing(shapes);
        let shorter = line(p(120.0, 0.0), c);
        // 動かない線を対象に入れても（同じ形での置き換え）、動かなかった点として扱う。
        let both = vec![(ids[0], line(a, b)), (ids[1], shorter)];
        follow(&mut doc, ReplaceGeometries::new("GRIP", both));
        assert_eq!(
            (label(&doc, ids[2]), label(&doc, ids[3])),
            ("100".into(), "80".into())
        );
    }

    /// 頂点に集まる 3 本目の線を動かしても、ほかの 2 本の角度は変わらない。
    #[test]
    fn a_third_line_at_the_corner_does_not_pull_the_angle() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = dim(DimShape::Angular {
            vertex: o,
            a,
            b,
            arc_at: p(20.0, 20.0),
        });
        let third = line(o, p(-50.0, -50.0));
        let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), third, angle.clone()]);
        let by = Vec2::new(-10.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[2]], by));
        assert_eq!(geoms(&doc)[3], angle);
        // 測っている線の先に、まっすぐ続く別の線。
        let (mut other, ids) = drawing(vec![
            line(o, a),
            line(o, b),
            line(a, p(200.0, 0.0)),
            angle.clone(),
        ]);
        let lifted = line(p(100.0, 40.0), p(200.0, 90.0));
        follow(&mut other, ReplaceGeometries::one("GRIP", ids[2], lifted));
        assert_eq!(geoms(&other)[3], angle);
        // 角を作る 2 本を一緒に動かせば付いてくる。
        follow(
            &mut doc,
            MoveEntities::new("MOVE", vec![ids[0], ids[1]], by),
        );
        assert_eq!(geoms(&doc)[3], angle.translated(by));
    }

    /// 弧の上に無い四半円点は、図形の点ではない。ドア（円弧）を動かしても、ちょうつがいの反対側の寸法は残る。
    #[test]
    fn a_quadrant_off_the_arc_is_not_a_point_of_it() {
        let hinge = p(100.0, 0.0);
        let quarter = std::f64::consts::FRAC_PI_2;
        let arc = Geometry::Arc(crate::geom::Arc::new(hinge, 80.0, 0.0, quarter));
        let bulge = (quarter / 4.0).tan();
        let mut door = Polyline::rectangle(p(180.0, 0.0), p(100.0, 80.0));
        door.closed = false;
        door.vertices.truncate(2);
        door.vertices[1].point = p(100.0, 80.0);
        door.vertices[0].bulge = bulge;
        for shape in [arc, Geometry::Polyline(door)] {
            let opposite = length(p(20.0, 0.0), p(20.0, 300.0), p(0.0, 0.0));
            let radius = length(hinge, p(180.0, 0.0), p(0.0, -30.0));
            let (mut doc, ids) = drawing(vec![shape, opposite.clone(), radius.clone()]);
            let by = Vec2::new(0.0, 40.0);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
            assert_eq!(geoms(&doc)[1], opposite);
            assert_eq!(geoms(&doc)[2], radius.translated(by), "弧の上の点と中心");
        }
    }

    /// 平行移動では、どこにも乗らない点（丸めた角・切った線の元の端）を置いていかない。値は変わらない。
    #[test]
    fn a_whole_move_never_changes_the_value() {
        let by = Vec2::new(-10.0, 0.0);
        let measured = length(p(0.0, 0.0), p(100.0, 0.0), p(0.0, -20.0));
        // 右下の角だけを丸めた矩形、右端を切った線。どちらも、寸法は元の角までを測っている。
        let mut rounded = Polyline::rectangle(p(0.0, 0.0), p(100.0, 60.0));
        rounded.vertices[1].point = p(90.0, 0.0);
        rounded.vertices.insert(
            2,
            crate::geom::PolyVertex {
                point: p(100.0, 10.0),
                bulge: 0.0,
            },
        );
        for shape in [Geometry::Polyline(rounded), line(p(0.0, 0.0), p(70.0, 0.0))] {
            let (mut doc, ids) = drawing(vec![shape, measured.clone()]);
            assert_eq!(dimensions_on(&doc, &ids[..1]), vec![ids[1]]);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
            assert_eq!(geoms(&doc)[1], measured.translated(by));
        }
    }

    /// 測っている線の角に触れた別の線だけを動かしても、値は変わらない。
    #[test]
    fn a_line_touching_the_corner_does_not_pull_the_length() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let measured = length(a, b, p(0.0, -20.0));
        let other = line(b, p(150.0, 40.0));
        let (mut doc, ids) = drawing(vec![line(a, b), other, measured.clone()]);
        assert_eq!(dimensions_on(&doc, &ids[1..2]), vec![]);
        let by = Vec2::new(20.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(geoms(&doc)[2], measured);
    }

    /// 触れた別の線だけを動かしても、どこにも乗らない点を測る寸法は持っていかれない。
    #[test]
    fn a_touching_line_does_not_carry_a_loose_point() {
        let (a, b) = (p(10.0, 0.0), p(100.0, 0.0));
        let measured = length(p(0.0, 0.0), b, p(0.0, -20.0));
        let (mut doc, ids) = drawing(vec![line(a, b), line(b, p(150.0, 40.0)), measured.clone()]);
        let by = Vec2::new(20.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(geoms(&doc)[2], measured);
    }

    /// 線で描いた部屋の左上の角を丸め、右側を伸ばす。右の壁は丸ごと、上の壁は端だけが動く。
    #[test]
    fn stretching_a_room_with_a_round_corner_changes_the_width() {
        let by = Vec2::new(50.0, 0.0);
        let (top, right) = (p(100.0, 60.0), p(100.0, 0.0));
        let walls = |by: Vec2| {
            [
                line(p(10.0, 60.0), top + by),
                line(top + by, right + by),
                line(right + by, p(0.0, 0.0)),
                line(p(0.0, 0.0), p(0.0, 50.0)),
            ]
        };
        for order in [[0, 1, 2, 3], [1, 0, 3, 2]] {
            let old = walls(Vec2::ZERO);
            let mut shapes: Vec<Geometry> = order.iter().map(|i| old[*i].clone()).collect();
            shapes.push(length(p(0.0, 60.0), top, p(0.0, 80.0)));
            let (mut doc, ids) = drawing(shapes);
            let new = walls(by);
            let new = ids.iter().zip(order).map(|(id, i)| (*id, new[i].clone()));
            let cmd = ReplaceGeometries::new("STRETCH", new.collect());
            follow(&mut doc, cmd);
            assert_eq!(label(&doc, ids[4]), "150");
        }
    }

    /// 測っている線を頂点の側の端で引くと、2 本の新しい交点が頂点になる。交点が無くなれば動かさず、数える。
    #[test]
    fn an_angle_moves_to_the_new_crossing() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = dim(DimShape::Angular {
            vertex: o,
            a,
            b,
            arc_at: p(20.0, 20.0),
        });
        for (end, expected, left) in [(p(0.0, 30.0), 106.7, 0), (p(100.0, 50.0), 90.0, 1)] {
            let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), angle.clone()]);
            let new = line(end, a);
            let cmd = ReplaceGeometries::one("GRIP", ids[0], new);
            let cmd = FollowDimensions::new(Box::new(cmd));
            let count = cmd.left();
            doc.apply(Box::new(cmd)).unwrap();
            assert_eq!(count.load(Ordering::Relaxed), left);
            let Geometry::Dimension(d) = &geoms(&doc)[2] else {
                panic!("寸法のはず");
            };
            assert!(
                (d.measured().to_degrees() - expected).abs() < 0.05,
                "{end:?}"
            );
            if left == 1 {
                assert_eq!(geoms(&doc)[2], angle);
            }
        }
    }
}
