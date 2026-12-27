//! 配置を入口に部品を編集したときの、その配置を測っている寸法（ADR-0069 決定 6）。
//!
//! 編集を終えて配置が戻ると、式の付いた所は式の値へ戻るので、置いてあった中身と形が変わる。寸法は編集中に
//! 中身の図形へ付いていっているので、終える直前の中身と、戻った配置を比べて合わせる。
//!
//! 値を上書きした配置では、編集中の図面にあるのは既定の形で、上書きした形を測る寸法は編集中の動きに付いて
//! いけない。入る前の形と比べて合わせる。

use std::collections::BTreeSet;

use super::joint::{Joint, Spots};
use super::{limit_of, other_dimensions, Command, Following, Marks, Parts, Reshaped, Tables};
use crate::component::{is_framed, place, resolve, unplace, FrameLimit, MAX_CONTENTS};
use crate::dimension::{DimShape, Dimension};
use crate::entity::{EntityId, EntityStore, Geometry};
use crate::geom::tolerance::eq_len;
use crate::geom::Point2;
use crate::layer::LayerTable;

/// 図面に戻すコンポーネントの配置（[`Command::returns`]）。
#[derive(Clone, Copy, Debug)]
pub struct Returned<'a> {
    /// 戻す配置。
    pub id: EntityId,
    /// 外す前の形。
    pub before: &'a Geometry,
    /// 何と比べて寸法を合わせるか。
    pub since: Since<'a>,
}

/// 戻した配置の寸法を、いつの形と比べて合わせるか。
#[derive(Clone, Copy, Debug)]
pub enum Since<'a> {
    /// 外す前。外す前に図面にあった寸法。
    Removed(&'a [(EntityId, Dimension)]),
    /// 戻す直前。配置の代わりに図面にある、中身の図形（配置の中身と同じ順）。
    Members(&'a [EntityId]),
}

/// 入口の配置の、編集を終える前の控え。
pub(super) struct Entrance {
    id: EntityId,
    before: Marks,
    keeps_parts: bool,
    /// 終えた後も同じものを使う（[`Parts`]）。
    limit: FrameLimit,
}

fn dimension(entities: &EntityStore, id: EntityId) -> Option<&Dimension> {
    match &entities.get(id)?.geom {
        Geometry::Dimension(d) => Some(d),
        _ => None,
    }
}

/// 半径・直径の寸法が測っている円。
fn circle(shape: &DimShape) -> Option<(Point2, f64)> {
    match shape {
        DimShape::Radius { center, on } | DimShape::Diameter { center, on } => {
            Some((*center, center.dist(*on)))
        }
        DimShape::Linear { .. } | DimShape::Angular { .. } => None,
    }
}

impl Entrance {
    /// 編集を終える前に呼ぶ。`tables` は、中身を書き戻す前のもの。寸法の無い図面では `None`。
    pub(super) fn new(cmd: &dyn Command, tables: Tables<'_>, layers: &LayerTable) -> Option<Self> {
        let returned = cmd.returns()?;
        let mut shapes = tables.0.iter().map(|(_, e)| &e.geom);
        if !shapes.any(|g| matches!(g, Geometry::Dimension(_))) {
            return None;
        }
        let limit = limit_of(tables, layers);
        let parts = Parts::new(tables.1, &limit);
        let (before, keeps_parts) = match returned.since {
            Since::Removed(_) => (
                Marks::of(returned.before, parts),
                cmd.redefines().iter().all(|r| r.keeps_parts),
            ),
            Since::Members(ids) => (members(returned.before, ids, (tables.0, parts))?, true),
        };
        Some(Self {
            id: returned.id,
            before,
            keeps_parts,
            limit,
        })
    }

    /// 編集を終えた後の、配置に付いていった寸法と、付いていけなかった寸法の数。
    ///
    /// 外す前と比べるときは、編集中に動いた寸法をもう一度は動かさない。どこから動いたのかが、もう分からない。
    /// 配置の形と合っていなければ数える。
    pub(super) fn after(
        self,
        since: Since<'_>,
        (entities, defs): Tables<'_>,
        layers: &LayerTable,
    ) -> (Vec<(EntityId, Dimension)>, usize) {
        let is_locked = |id| {
            let layer = entities.get(id).and_then(|e| layers.get(e.layer));
            layer.is_none_or(|l| l.locked)
        };
        let get = |id| entities.get(id).map(|e| &e.geom);
        let targets = BTreeSet::from([self.id]);
        let (mut untouched, mut left) = (Vec::new(), 0);
        let dimensions = match since {
            Since::Removed(dimensions) => dimensions,
            Since::Members(_) => {
                untouched = other_dimensions(entities, layers, &targets);
                &[]
            }
        };
        let now = get(self.id).map_or_else(Marks::default, |g| {
            Marks::of(g, Parts::new(defs, &self.limit))
        });
        // 編集中に入れた部品が重くて、枠だけになった。中身は無くなっていないので、寸法はそのままでよい。
        if self.before.is_frame != now.is_frame {
            return (Vec::new(), 0);
        }
        let (was_on, is_on) = (Places::new(&self.before), Places::new(&now));
        for (id, old) in dimensions {
            let Some(dim) = dimension(entities, *id).filter(|_| !is_locked(*id)) else {
                continue;
            };
            let (from, to) = (old.shape.measured_points(), dim.shape.measured_points());
            // 動かして元へ戻した寸法には、計算の誤差だけが残る。動いていないとみなす。
            let is_still =
                from.len() == to.len() && from.iter().zip(&to).all(|(p, q)| p.eq_tol(*q));
            if is_still {
                untouched.push((*id, dim.clone()));
            } else if circle(&old.shape).is_some_and(|c| was_on.has_circle(c)) {
                left += usize::from(!circle(&dim.shape).is_some_and(|c| is_on.has_circle(c)));
            } else {
                let mut ends = from.iter().zip(&to);
                left += usize::from(ends.any(|(p, q)| was_on.has(*p) && !is_on.has(*q)));
            }
        }
        if untouched.is_empty() {
            return (Vec::new(), left);
        }
        let joints = Joint::measured(entities, &untouched);
        let following = Following {
            lines: joints.iter().map(|j| j.lines(&get)).collect(),
            joints,
            reshaped: Reshaped {
                targets: targets.clone(),
                rebuilt: if self.keeps_parts {
                    BTreeSet::new()
                } else {
                    targets.clone()
                },
            },
            targets,
            dims: untouched,
            marks: vec![self.before],
            limit: self.limit,
        };
        let (followed, lost) = following.after((entities, defs), &get);
        (followed, left + lost)
    }
}

/// 配置 `instance` の中身として図面に置いてある図形 `ids` の点と円。[`Marks::of`] と同じ並び。
///
/// 定義に書き戻してから置き直すのと同じ計算を通す。戻った配置の形と、計算の誤差でも違わないように。
///
/// 配置が枠だけになるなら `None`。中身は見えていないので、比べない（ADR-0093）。
fn members(
    instance: &Geometry,
    ids: &[EntityId],
    (entities, tables): (&EntityStore, Parts<'_>),
) -> Option<Marks> {
    let defs = tables.defs;
    let Geometry::Instance(inst) = instance else {
        return None;
    };
    if is_framed(inst, defs, tables.limit) {
        return None;
    }
    let (origin, placement) = (defs.get(inst.definition)?.origin, inst.placement);
    let mut parts = Vec::with_capacity(ids.len());
    for id in ids {
        let back = unplace(&entities.get(*id)?.geom, origin, placement);
        let inside = match &back {
            Geometry::Instance(inner) => resolve(inner, defs),
            _ => vec![back],
        };
        parts.extend(inside.iter().map(|part| place(part, origin, placement)));
        // 編集中に増えて、枠になる。全部を開くと、メモリが足りなくなる。
        if parts.len() > MAX_CONTENTS {
            return None;
        }
    }
    let mut marks = Marks::default();
    marks.add_parts(placement.origin, parts, tables);
    Some(marks)
}

/// 図形の、測れる所。
struct Places {
    points: Spots<Point2>,
    circles: Vec<(Point2, f64)>,
}

impl Places {
    fn new(marks: &Marks) -> Self {
        Self {
            points: Spots::new(marks.still_points().collect(), |p| *p),
            circles: marks.circles.iter().flatten().copied().collect(),
        }
    }

    fn has(&self, p: Point2) -> bool {
        self.points.near(p).any(|q| q.eq_tol(p))
    }

    fn has_circle(&self, (center, radius): (Point2, f64)) -> bool {
        let mut circles = self.circles.iter();
        circles.any(|(c, r)| c.eq_tol(center) && eq_len(*r, radius))
    }
}

#[cfg(test)]
mod tests {
    use super::super::FollowDimensions;
    use super::*;
    use crate::command::{
        AddEntities, DefineComponent, EnterDefinitionEdit, ExitDefinitionEdit, InsertInstance,
        MoveEntities,
    };
    use crate::component::Placement;
    use crate::dimension::DimStyle;
    use crate::document::Document;
    use crate::entity::Entity;
    use crate::geom::{Circle, Line, Vec2};
    use crate::layer::LayerId;

    fn of(geom: &Geometry, doc: &Document) -> Marks {
        Marks::of(geom, Parts::new(doc.definitions(), &doc.frame_limit()))
    }

    /// 斜めに回し、倍率と反転を付けて置いた配置でも、動いていない所の寸法は 1 ビットも変わらない。
    #[test]
    fn a_dimension_on_a_turned_part_stays_exactly() {
        let p = Point2::new;
        let mut doc = Document::new();
        let line = Geometry::Line(Line::new(p(0.1, 0.2), p(70.3, 33.7)));
        let part = vec![Entity::new(line, LayerId::ZERO)];
        let define = DefineComponent::new("TEST", "部品", p(3.3, -7.1), part);
        doc.apply(Box::new(define)).unwrap();
        let def = doc.definitions().by_name("部品").unwrap();
        for (turn, scale, flipped) in [(0.7, 2.7, false), (-1.3, 0.3, true)] {
            let at = Placement::new(p(1234.5, -987.6), turn, scale, flipped).unwrap();
            let insert = InsertInstance::new("TEST", def, at, LayerId::ZERO);
            doc.apply(Box::new(insert)).unwrap();
            let (part, entity) = doc.entities().iter().last().unwrap();
            let entrance = (part, entity.clone());
            let marks = of(&entity.geom, &doc);
            let [.., a, b] = marks.points[..] else {
                panic!("線の両端があるはず");
            };
            let shape = DimShape::Linear {
                a: a.0,
                b: b.0,
                angle: None,
                line_at: a.0,
            };
            let dim = Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())));
            let add = AddEntities::one("TEST", Entity::new(dim.clone(), LayerId::ZERO));
            doc.apply(Box::new(add)).unwrap();
            let dim_id = doc.entities().ids().last().unwrap();

            doc.apply(Box::new(EnterDefinitionEdit::new("TEST", part)))
                .unwrap();
            let member = doc.entities().ids().last().unwrap();
            let exit = ExitDefinitionEdit::new("TEST", entrance, vec![member], vec![Some(0)]);
            let exit = FollowDimensions::new(Box::new(exit));
            let left = exit.left();
            doc.apply(Box::new(exit)).unwrap();
            assert_eq!(doc.entities().get(dim_id).unwrap().geom, dim);
            assert_eq!(left.load(std::sync::atomic::Ordering::Relaxed), 0);
        }
    }

    /// 倍率と反転を付けて置いた、編集していないほうの配置でも、動かした線の寸法は両端とも線に付いていき、
    /// 動いていない線と円の寸法は 1 ビットも変わらない。
    ///
    /// 置き直した点は計算の誤差だけずれる。それを「動いた」と数えると、角の寸法が、動いていない線のほうに残る。
    #[test]
    fn a_dimension_on_the_other_turned_part_follows_the_moved_line() {
        let p = Point2::new;
        let line = |a, b| Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO);
        let length = |[a, b]: [Point2; 2]| {
            let (angle, line_at) = (None, a);
            let shape = DimShape::Linear {
                a,
                b,
                angle,
                line_at,
            };
            Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())))
        };
        let measured = |doc: &Document, id| match &doc.entities().get(id).unwrap().geom {
            Geometry::Dimension(d) => d.shape.measured_points(),
            _ => panic!("寸法のはず"),
        };
        for (step, is_nested) in (0..36).flat_map(|i| [(i, false), (i, true)]) {
            let what = format!("{step} 番目の向き、入れ子 {is_nested}");
            let turn = 0.17 * f64::from(step) - 3.0;
            let mut doc = Document::new();
            let corner = p(200.0, 0.0);
            let circle = Geometry::Circle(Circle::new(p(61.0, 37.0), 13.0));
            let circle = Entity::new(circle, LayerId::ZERO);
            let part = vec![
                circle,
                line(Point2::ORIGIN, corner),
                line(corner, p(200.0, 80.0)),
            ];
            let define = DefineComponent::new("TEST", "部品", Point2::ORIGIN, part);
            doc.apply(Box::new(define)).unwrap();
            let def = doc.definitions().by_name("部品").unwrap();
            let mut insert = |def, at, turn, scale, flipped| {
                let at = Placement::new(at, turn, scale, flipped).unwrap();
                let insert = InsertInstance::new("TEST", def, at, LayerId::ZERO);
                doc.apply(Box::new(insert)).unwrap();
                doc.entities().iter().last().map(|(id, _)| id).unwrap()
            };
            let edited = insert(def, p(100.0, 100.0), turn, 0.8, true);
            let other = insert(def, p(600.0, 300.0), turn, 0.8, true);
            if is_nested {
                let inside = vec![doc.entities().get(other).unwrap().clone()];
                let define = DefineComponent::new("TEST", "親", p(550.0, 280.0), inside);
                doc.apply(Box::new(define)).unwrap();
            }
            let other = match doc.definitions().by_name("親") {
                None => other,
                Some(parent) => {
                    let at = Placement::new(p(900.0, -400.0), 0.4, 1.0, false).unwrap();
                    let insert = InsertInstance::new("TEST", parent, at, LayerId::ZERO);
                    doc.apply(Box::new(insert)).unwrap();
                    doc.entities().ids().last().unwrap()
                }
            };
            let lines = |doc: &Document| {
                let geom = &doc.entities().get(other).unwrap().geom;
                let points = of(geom, doc).points;
                let [.., a, b, c, d] = points[..] else {
                    panic!("線 2 本の両端があるはず");
                };
                [[a.0, b.0], [c.0, d.0]]
            };
            let dims = lines(&doc).map(|ends| {
                let add = AddEntities::one("TEST", Entity::new(length(ends), LayerId::ZERO));
                doc.apply(Box::new(add)).unwrap();
                doc.entities().ids().last().unwrap()
            });
            let geom = &doc.entities().get(other).unwrap().geom;
            let (center, radius) = of(geom, &doc).circles[0].unwrap();
            let on = center + Vec2::new(radius, 0.0);
            let shape = DimShape::Radius { center, on };
            let round = Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())));
            let add = AddEntities::one("TEST", Entity::new(round.clone(), LayerId::ZERO));
            doc.apply(Box::new(add)).unwrap();
            let round_id = doc.entities().ids().last().unwrap();
            let [still, _] = dims.map(|id| measured(&doc, id));

            let entrance = (edited, doc.entities().get(edited).unwrap().clone());
            let enter = EnterDefinitionEdit::new("TEST", edited);
            doc.apply(Box::new(enter)).unwrap();
            let mut members: Vec<EntityId> = doc.entities().ids().collect();
            let members = members.split_off(members.len() - 3);
            let by = Vec2::new(30.0, 20.0);
            let shift = MoveEntities::new("TEST", vec![members[2]], by);
            doc.apply(Box::new(FollowDimensions::new(Box::new(shift))))
                .unwrap();
            let kept = (0..3).map(Some).collect();
            let exit = ExitDefinitionEdit::new("TEST", entrance, members, kept);
            doc.apply(Box::new(FollowDimensions::new(Box::new(exit))))
                .unwrap();

            let [across, upright] = dims.map(|id| measured(&doc, id));
            assert_eq!(across, still, "{what}");
            assert_eq!(doc.entities().get(round_id).unwrap().geom, round, "{what}");
            let line = lines(&doc)[1];
            let is_on = upright.iter().zip(&line).all(|(p, q)| p.eq_tol(*q));
            assert!(is_on, "{what}: {upright:?} / {line:?}");
            assert!(eq_len(upright[0].dist(upright[1]), 64.0), "{what}");
        }
    }
}
