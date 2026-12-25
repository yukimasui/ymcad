//! 図形を動かしたとき、その図形を測っている寸法も一緒に動かす。
//!
//! 寸法と図形の結び付きは持たない（保存形式を増やさず、よそから来た寸法でも効くように）。測る点が
//! **動く前の図形の点とぴったり重なっていた**ら、その図形を測っているとみなす（ADR-0069）。

use std::collections::BTreeSet;

use super::{Command, EditCtx};
use crate::component::{resolve, DefinitionTable};
use crate::dimension::{DimShape, Dimension};
use crate::entity::{EntityId, Geometry};
use crate::error::Result;
use crate::geom::tolerance::{eq_len, len_tolerance};
use crate::geom::{Point2, Segment, Vec2};

/// 中のコマンドで形が変わる図形（[`Command::reshapes`]）を測っている寸法を、同じ 1 操作で動かす。
///
/// 中のコマンドの対象に入っている寸法は、そちらが動かすので触らない。ロックしたレイヤの寸法も動かさない。
#[derive(Debug)]
pub struct FollowDimensions {
    inner: Box<dyn Command>,
    /// 動かした寸法の、動かす前の形。
    originals: Vec<(EntityId, Geometry)>,
}

impl FollowDimensions {
    /// `inner` に、寸法が付いてくる動きを足す。
    #[must_use]
    pub fn new(inner: Box<dyn Command>) -> Self {
        Self {
            inner,
            originals: Vec::new(),
        }
    }
}

impl Command for FollowDimensions {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.originals.clear();
        let targets: BTreeSet<EntityId> = self.inner.reshapes().into_iter().collect();
        if targets.is_empty() {
            return self.inner.execute(ctx);
        }
        let dims = other_dimensions(ctx, &targets);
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
        hold(&mut plans, ctx, &targets, (&before, &after));
        for plan in plans {
            let Some(new) = plan.followed(&moves) else {
                continue;
            };
            // 測る点が 1 つに重なるなど、寸法にならない動きには付いていかない。
            if new == plan.dim || new.validate().is_err() {
                continue;
            }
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
}

/// `targets` に入っていない、動かしてよい寸法。
fn other_dimensions(ctx: &EditCtx<'_>, targets: &BTreeSet<EntityId>) -> Vec<(EntityId, Dimension)> {
    let is_locked = |layer| ctx.layers().get(layer).is_some_and(|l| l.locked);
    ctx.entities()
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
    /// 動く前の x の順。動かなかった点も入る。
    points: Vec<(Point2, Point2)>,
    circles: Vec<[(Point2, f64); 2]>,
}

impl Moves {
    fn between(before: &[Marks], after: &[Marks]) -> Self {
        let mut moves = Self {
            points: Vec::new(),
            circles: Vec::new(),
        };
        for (old, new) in before.iter().zip(after) {
            let points = old.points.iter().zip(&new.points);
            let on_shape = points.filter(|(old, _)| old.1);
            moves
                .points
                .extend(on_shape.map(|(old, new)| (old.0, new.0)));
            let circles = old.circles.iter().zip(&new.circles);
            moves
                .circles
                .extend(circles.filter_map(|(old, new)| Some([(*old)?, (*new)?])));
        }
        moves.points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        moves
    }

    /// `p` に重なっていた図形の点の行き先。重なっていなければ `None`。
    ///
    /// 動いた点と動かない点が重なっていたら、動いたほう。
    fn destination(&self, p: Point2) -> Option<Point2> {
        let mut found = None;
        for (old, new) in near(&self.points, p, |(old, _)| *old) {
            if old.eq_tol(p) {
                // 測る点が誤差のぶん動いて値が変わらないように、動いた量を足す。
                let to = p + (*new - *old);
                if to != p {
                    return Some(to);
                }
                found = Some(to);
            }
        }
        found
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

/// 寸法 1 つと、その測る点の行き先。
#[derive(Debug)]
struct Plan {
    id: EntityId,
    dim: Dimension,
    /// 測る点と行き先。行き先が `None` なら、動かした図形の点ではない。
    points: Vec<(Point2, Option<Point2>)>,
    /// 動かない図形も測っているので、付いていかない点。
    held: Vec<bool>,
}

impl Plan {
    /// 動く測る点が無ければ `None`。
    fn new(id: EntityId, dim: Dimension, moves: &Moves) -> Option<Self> {
        let is_moved = match dim.shape {
            DimShape::Radius { .. } | DimShape::Diameter { .. } => !moves.circles.is_empty(),
            DimShape::Linear { .. } | DimShape::Angular { .. } => dim
                .shape
                .measured_points()
                .into_iter()
                .any(|p| moves.destination(p).is_some_and(|to| to != p)),
        };
        let points: Vec<_> = dim.shape.measured_points();
        let points: Vec<_> = points
            .into_iter()
            .map(|p| (p, moves.destination(p)))
            .collect();
        is_moved.then(|| Self {
            id,
            dim,
            held: vec![false; points.len()],
            points,
        })
    }

    /// `i` 番目の点が動くなら、その点と、動かない測る点の組。
    fn pairs(&self) -> impl Iterator<Item = (usize, Point2, Point2)> + '_ {
        let is_moving = |(p, to): &(Point2, Option<Point2>)| to.is_some_and(|to| to != *p);
        let is_round = matches!(
            self.dim.shape,
            DimShape::Radius { .. } | DimShape::Diameter { .. }
        );
        let moving = self.points.iter().enumerate();
        moving
            .filter(move |(_, p)| !is_round && is_moving(p))
            .flat_map(move |(i, (p, _))| {
                let staying = self.points.iter().filter(move |q| !is_moving(q));
                staying.map(move |(q, _)| (i, *p, *q))
            })
    }

    /// 図形に付いていった後の寸法。付いていくものが無ければ `None`。
    fn followed(&self, moves: &Moves) -> Option<Dimension> {
        let to: Vec<Option<Point2>> = self
            .points
            .iter()
            .zip(&self.held)
            .map(|((p, to), held)| if *held { Some(*p) } else { *to })
            .collect();
        match self.dim.shape {
            DimShape::Linear { a, b, .. } => Some(
                self.dim
                    .with_measured(&[to[0].unwrap_or(a), to[1].unwrap_or(b)]),
            ),
            DimShape::Radius { center, on } | DimShape::Diameter { center, on } => {
                follow_circle(&self.dim, center, on, moves)
            }
            // 頂点を共有する別の線だけが動いた。測っている角は変わっていない。
            DimShape::Angular { .. } if self.held[0] => None,
            DimShape::Angular { vertex, a, b, .. } => follow_angle(&self.dim, [vertex, a, b], &to),
        }
    }
}

/// 動かない図形も測っている点に、付いていかない印を付ける。
///
/// 角を共有する隣の図形だけを動かしたとき、動かない図形の寸法が引っぱられて、黙って違う値になるのを防ぐ。
/// 動く測る点と動かない測る点の両方を、動かなかった点として持つ図形があれば、その図形の寸法とみなす。
/// 対象に入っていても動かなかった点（STRETCH で囲まなかった側）は、動かない図形の点と同じに扱う。
fn hold(
    plans: &mut [Plan],
    ctx: &EditCtx<'_>,
    targets: &BTreeSet<EntityId>,
    (before, after): (&[Marks], &[Marks]),
) {
    let mut pairs: Vec<(Point2, Point2, usize, usize)> = plans
        .iter()
        .enumerate()
        .flat_map(|(plan, p)| {
            p.pairs()
                .map(move |(i, moving, staying)| (moving, staying, plan, i))
        })
        .collect();
    if pairs.is_empty() {
        return;
    }
    pairs.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let mut check = |still: &[Point2]| {
        for p in still {
            for (moving, staying, plan, i) in near(&pairs, *p, |pair| pair.0) {
                if moving.eq_tol(*p) && still.iter().any(|q| q.eq_tol(*staying)) {
                    plans[*plan].held[*i] = true;
                }
            }
        }
    };
    let mut still = Vec::new();
    for (old, new) in before.iter().zip(after) {
        still.clear();
        let points = old.points.iter().zip(&new.points);
        let is_still = |(old, new): &(&(Point2, bool), &(Point2, bool))| old.1 && old.0 == new.0;
        still.extend(points.filter(is_still).map(|(old, _)| old.0));
        check(&still);
    }
    for (id, entity) in ctx.entities().iter() {
        if !targets.contains(&id) {
            still.clear();
            let marks = Marks::of(&entity.geom, ctx.definitions());
            still.extend(marks.points.iter().filter(|p| p.1).map(|p| p.0));
            check(&still);
        }
    }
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

/// 角度。`points` は頂点と両方の辺の点、`to` はその行き先。頂点は 2 本の線を延ばした交点のこともあり、
/// 図形の点とは限らない。そのときは、頂点がどこへ行くか分かる動き（全体の平行移動・線に沿った伸び縮み）に
/// だけ付いていく。
fn follow_angle(dim: &Dimension, points: [Point2; 3], to: &[Option<Point2>]) -> Option<Dimension> {
    let [vertex, a, b] = points;
    let (to_a, to_b) = (to[1].unwrap_or(a), to[2].unwrap_or(b));
    if let Some(to_vertex) = to[0] {
        return Some(dim.with_measured(&[to_vertex, to_a, to_b]));
    }
    let (by_a, by_b) = (to_a - a, to_b - b);
    if by_a.eq_tol(by_b) {
        return Some(dim.translated(by_a));
    }
    let is_along = |old: Point2, new: Point2| {
        let (old, new) = (old - vertex, new - vertex);
        old.dot(new) > 0.0 && eq_len(old.cross(new) / old.len(), 0.0)
    };
    (is_along(a, to_a) && is_along(b, to_b)).then(|| dim.with_measured(&[vertex, to_a, to_b]))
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

    /// 角度は、線を傾ければ変わる。頂点が線の端でないときは、傾けた線には付いていかない。
    #[test]
    fn an_angle_follows_only_when_its_corner_is_known() {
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
        assert_eq!(label(&doc, ids[2]), "90°", "頂点の行き先が分からない");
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
}
