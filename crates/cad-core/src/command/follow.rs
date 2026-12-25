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
        let dims = other_dimensions(ctx, &targets);
        if targets.is_empty() || dims.is_empty() {
            return self.inner.execute(ctx);
        }
        let shapes = |ctx: &EditCtx<'_>| -> Vec<Option<Geometry>> {
            let geom = |id: &EntityId| ctx.entities().get(*id).map(|e| e.geom.clone());
            targets.iter().map(geom).collect()
        };
        let before = shapes(ctx);
        self.inner.execute(ctx)?;

        let mut moves = Moves::default();
        for (old, new) in before.iter().zip(shapes(ctx)) {
            if let (Some(old), Some(new)) = (old, new) {
                moves.add(old, &new, ctx.definitions());
            }
        }
        moves.sort();
        for (id, dim) in dims {
            let Some(new) = moves.follow(&dim) else {
                continue;
            };
            // 測る点が 1 つに重なるなど、寸法にならない動きには付いていかない。
            if new == dim || new.validate().is_err() {
                continue;
            }
            if let Ok(entity) = ctx.entity_mut(id) {
                let new = Geometry::Dimension(Box::new(new));
                self.originals
                    .push((id, std::mem::replace(&mut entity.geom, new)));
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

/// 図形の点と円が、どこからどこへ動いたか。
#[derive(Debug, Default)]
struct Moves {
    /// 端点・中心・四半円点の、動く前と後。[`Moves::sort`] の後は、動く前の x の順。
    points: Vec<(Point2, Point2)>,
    /// 円（円弧も）の中心と半径の、動く前と後。
    circles: Vec<[(Point2, f64); 2]>,
}

impl Moves {
    fn add(&mut self, old: &Geometry, new: &Geometry, defs: &DefinitionTable) {
        match (old, new) {
            (Geometry::Line(o), Geometry::Line(n)) => {
                self.points.extend([(o.a, n.a), (o.b, n.b)]);
            }
            (Geometry::Circle(o), Geometry::Circle(n)) => {
                self.add_circle((o.center, o.radius), (n.center, n.radius));
            }
            (Geometry::Arc(o), Geometry::Arc(n)) => {
                self.add_circle((o.center, o.radius), (n.center, n.radius));
                let ends = [(o.start_angle, n.start_angle), (o.end_angle, n.end_angle)];
                self.points.extend(ends.map(|(from, to)| {
                    (
                        o.center + Vec2::polar(from, o.radius),
                        n.center + Vec2::polar(to, n.radius),
                    )
                }));
            }
            (Geometry::Polyline(o), Geometry::Polyline(n)) => {
                let ends = o.vertices.iter().zip(&n.vertices);
                self.points.extend(ends.map(|(o, n)| (o.point, n.point)));
                for (o, n) in o.segments().zip(n.segments()) {
                    if let (Segment::Arc(o), Segment::Arc(n)) = (o, n) {
                        self.add_circle((o.center(), o.radius()), (n.center(), n.radius()));
                    }
                }
            }
            (Geometry::Instance(o), Geometry::Instance(n)) => {
                self.points.push((o.placement.origin, n.placement.origin));
                for (o, n) in resolve(o, defs).iter().zip(&resolve(n, defs)) {
                    self.add(o, n, defs);
                }
            }
            _ => {}
        }
    }

    fn add_circle(&mut self, old: (Point2, f64), new: (Point2, f64)) {
        self.circles.push([old, new]);
        self.points.push((old.0, new.0));
        let axes = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
        self.points.extend(axes.map(|(x, y)| {
            let dir = Vec2::new(x, y);
            (old.0 + dir * old.1, new.0 + dir * new.1)
        }));
    }

    fn sort(&mut self) {
        self.points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    }

    /// `p` に重なっていた図形の点の行き先。重なっていなければ `None`。
    ///
    /// 動いた点と動かない点が重なっていたら、動いたほう。
    fn destination(&self, p: Point2) -> Option<Point2> {
        // `eq_len` の幅は両方の値で決まるので、少し広く取ってから確かめる。
        let reach = 2.0 * len_tolerance(p.x, p.x);
        let from = self.points.partition_point(|(old, _)| old.x < p.x - reach);
        let mut found = None;
        for (old, new) in &self.points[from..] {
            if old.x > p.x + reach {
                break;
            }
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

    /// 図形に付いていった後の寸法。付いていくものが無ければ `None`。
    fn follow(&self, dim: &Dimension) -> Option<Dimension> {
        match dim.shape {
            DimShape::Linear { a, b, .. } => {
                let to = [self.destination(a), self.destination(b)];
                to.iter()
                    .any(Option::is_some)
                    .then(|| dim.with_measured(&[to[0].unwrap_or(a), to[1].unwrap_or(b)]))
            }
            DimShape::Radius { center, on } | DimShape::Diameter { center, on } => {
                self.follow_circle(dim, center, on)
            }
            DimShape::Angular { vertex, a, b, .. } => self.follow_angle(dim, [vertex, a, b]),
        }
    }

    /// 半径・直径。円の大きさが変わったら、測る点を新しい円の上へ移し、文字もそのぶん動かす。
    fn follow_circle(&self, dim: &Dimension, center: Point2, on: Point2) -> Option<Dimension> {
        let radius = center.dist(on);
        let is_measured =
            |[(c, r), _]: &&[(Point2, f64); 2]| c.eq_tol(center) && eq_len(*r, radius);
        let [(from, old), (to, new)] = *self.circles.iter().find(is_measured)?;
        let to = center + (to - from);
        let mut moved = dim.with_measured(&[to, on + (to - center)]);
        if !eq_len(old, new) {
            let out = (on - center) * (new / old - 1.0);
            match &mut moved.shape {
                DimShape::Radius { on, .. } | DimShape::Diameter { on, .. } => *on = *on + out,
                DimShape::Linear { .. } | DimShape::Angular { .. } => {}
            }
            moved.text_at = moved.text_at.map(|p| p + out);
        }
        Some(moved)
    }

    /// 角度。頂点は 2 本の線を延ばした交点のこともあり、図形の点とは限らない。そのときは、頂点が
    /// どこへ行くか分かる動き（全体の平行移動・線に沿った伸び縮み）にだけ付いていく。
    fn follow_angle(&self, dim: &Dimension, points: [Point2; 3]) -> Option<Dimension> {
        let [vertex, a, b] = points;
        let to = points.map(|p| self.destination(p));
        if to.iter().all(Option::is_none) {
            return None;
        }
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
}
