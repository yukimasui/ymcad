//! 値を上書きした配置を入口に部品を編集したときの、その配置を測っている寸法（ADR-0069 決定 6）。
//!
//! 編集中の図面にあるのは既定の形なので、上書きした形を測る寸法は、編集中の動きには付いていけない。編集を終えて
//! 配置が戻ったときに、入る前の形と比べて合わせる。

use std::collections::BTreeSet;

use super::joint::{Joint, Spots};
use super::{Command, Following, Marks, Reshaped, Tables};
use crate::component::DefinitionTable;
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
    /// 外す前に図面にあった寸法。
    pub dimensions: &'a [(EntityId, Dimension)],
}

/// 入口の配置の、編集を終える前の控え。
pub(super) struct Entrance {
    id: EntityId,
    before: Marks,
    keeps_parts: bool,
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
    /// 編集を終える前に呼ぶ。`defs` は、中身を書き戻す前の定義。
    pub(super) fn new(cmd: &dyn Command, defs: &DefinitionTable) -> Option<Self> {
        let returned = cmd.returns()?;
        Some(Self {
            id: returned.id,
            before: Marks::of(returned.before, defs),
            keeps_parts: cmd.redefines().iter().all(|r| r.keeps_parts),
        })
    }

    /// 編集を終えた後の、配置に付いていった寸法と、付いていけなかった寸法の数。
    ///
    /// 編集中に動いた寸法は、もう一度は動かさない。どこから動いたのかが、もう分からない。配置の形と合って
    /// いなければ数える。
    pub(super) fn after(
        self,
        dimensions: &[(EntityId, Dimension)],
        (entities, defs): Tables<'_>,
        layers: &LayerTable,
    ) -> (Vec<(EntityId, Dimension)>, usize) {
        let is_locked = |id| {
            let layer = entities.get(id).and_then(|e| layers.get(e.layer));
            layer.is_none_or(|l| l.locked)
        };
        let get = |id| entities.get(id).map(|e| &e.geom);
        let now = get(self.id).map_or_else(Marks::default, |g| Marks::of(g, defs));
        let (was_on, is_on) = (Places::new(&self.before), Places::new(&now));
        let (mut untouched, mut left) = (Vec::new(), 0);
        for (id, old) in dimensions {
            let Some(dim) = dimension(entities, *id).filter(|_| !is_locked(*id)) else {
                continue;
            };
            let (from, to) = (old.shape.measured_points(), dim.shape.measured_points());
            if from == to {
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
        let targets = BTreeSet::from([self.id]);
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
        };
        let (followed, lost) = following.after((entities, defs), &get);
        (followed, left + lost)
    }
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
