//! 何か所にも同時に複写する（ARRAY、COPY の等間隔）。

use super::{Command, Created, EditCtx};
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::{Point2, Vec2};

/// 形を保ったままの動き。`from` のまわりに回して大きさを変えてから、`from` が `to` に来るように動かす。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// 動かす前の、基準の点。
    pub from: Point2,
    /// `from` の行き先。
    pub to: Point2,
    /// 回す角度 [rad]。反時計回りが正。
    pub angle: f64,
    /// 大きさの倍率。
    pub factor: f64,
}

impl Motion {
    /// 平行移動だけ。
    #[must_use]
    pub fn shift(v: Vec2) -> Self {
        Self {
            from: Point2::ORIGIN,
            to: Point2::ORIGIN + v,
            angle: 0.0,
            factor: 1.0,
        }
    }

    /// `center` のまわりに `angle` [rad] 回すだけ。
    #[must_use]
    pub fn turn(center: Point2, angle: f64) -> Self {
        Self {
            from: center,
            to: center,
            angle,
            factor: 1.0,
        }
    }

    /// 向きも大きさも変えないか。
    #[must_use]
    pub fn is_shift(&self) -> bool {
        self.angle == 0.0 && self.factor == 1.0
    }

    /// 動かした図形。変えないものは計算を通さず、座標に誤差を入れない。
    #[must_use]
    pub fn apply(&self, geom: &Geometry) -> Geometry {
        if self.is_shift() {
            return geom.translated(self.to - self.from);
        }
        let turned = geom.rotated(self.from, self.angle);
        let sized = if self.factor == 1.0 {
            turned
        } else {
            turned.scaled(self.from, self.factor)
        };
        if self.from == self.to {
            sized
        } else {
            sized.translated(self.to - self.from)
        }
    }
}

/// 選択した要素を、`places` の 1 か所ごとに複写する。元の要素は残る。
///
/// 複写は、元の要素のレイヤ・色・グループを引き継ぐ（[`CopyEntities`](super::CopyEntities) と同じ）。
#[derive(Debug)]
pub struct ArrayEntities {
    name: &'static str,
    sources: Vec<EntityId>,
    places: Vec<Motion>,
    /// 作った複製。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl ArrayEntities {
    /// 複製元と、置く所を指定して作る。`places` に元の位置は入れない。
    #[must_use]
    pub fn new(name: &'static str, sources: Vec<EntityId>, places: Vec<Motion>) -> Self {
        Self {
            name,
            sources,
            places,
            created: Created::new(),
        }
    }

    /// 適用後に作られた要素の ID。適用前は空。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        self.created.ids()
    }
}

impl Command for ArrayEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let mut copies = Vec::with_capacity(self.sources.len() * self.places.len());
        for place in &self.places {
            for id in &self.sources {
                let source = ctx.entities().get(*id).ok_or(CadError::EntityNotFound)?;
                copies.push(Entity {
                    geom: place.apply(&source.geom),
                    ..source.clone()
                });
            }
        }
        self.created.add_all(ctx, copies)
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, CreateGroup};
    use crate::geom::Line;
    use crate::{Document, LayerId};
    use std::f64::consts::FRAC_PI_2;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn drawing() -> (Document, EntityId) {
        let mut doc = Document::new();
        let line = Geometry::Line(Line::new(p(10.0, 0.0), p(12.0, 0.0)));
        let add = AddEntities::one("TEST", Entity::new(line, LayerId::ZERO));
        doc.apply(Box::new(add)).unwrap();
        let id = doc.entities().ids().next().unwrap();
        (doc, id)
    }

    fn lines(doc: &Document) -> Vec<Line> {
        let line = |e: &Entity| match e.geom {
            Geometry::Line(line) => line,
            _ => panic!("線分ではない"),
        };
        doc.entities().iter().map(|(_, e)| line(e)).collect()
    }

    fn assert_line(line: Line, a: Point2, b: Point2) {
        assert!(line.a.eq_tol(a) && line.b.eq_tol(b), "{line:?}");
    }

    #[test]
    fn copies_go_to_every_place_and_one_undo_takes_them_all_back() {
        let (mut doc, id) = drawing();
        let places = vec![
            Motion::shift(Vec2::new(0.0, 5.0)),
            Motion::turn(Point2::ORIGIN, FRAC_PI_2),
        ];
        doc.apply(Box::new(ArrayEntities::new("ARRAY", vec![id], places)))
            .unwrap();
        let made = lines(&doc);
        assert_eq!(made.len(), 3);
        assert_line(made[0], p(10.0, 0.0), p(12.0, 0.0));
        assert_line(made[1], p(10.0, 5.0), p(12.0, 5.0));
        assert_line(made[2], p(0.0, 10.0), p(0.0, 12.0));

        doc.undo().unwrap();
        assert_eq!(lines(&doc).len(), 1);
    }

    /// 回す・大きさを変える・動かすの順に掛かり、基準の点が行き先に来る。
    #[test]
    fn a_motion_turns_and_sizes_about_the_first_point_then_moves_it() {
        let motion = Motion {
            from: p(10.0, 0.0),
            to: p(100.0, 50.0),
            angle: FRAC_PI_2,
            factor: 3.0,
        };
        let line = Geometry::Line(Line::new(p(10.0, 0.0), p(12.0, 0.0)));
        let Geometry::Line(moved) = motion.apply(&line) else {
            panic!("種類が変わった");
        };
        assert_line(moved, p(100.0, 50.0), p(100.0, 56.0));
    }

    /// 複写は、COPY と同じく元のグループに入る。
    #[test]
    fn copies_stay_in_the_group_of_their_source() {
        let (mut doc, id) = drawing();
        doc.apply(Box::new(CreateGroup::new("GROUP", "組", vec![id])))
            .unwrap();
        let places = vec![Motion::shift(Vec2::new(0.0, 5.0))];
        doc.apply(Box::new(ArrayEntities::new("ARRAY", vec![id], places)))
            .unwrap();
        let group = doc.groups().by_name("組");
        assert!(group.is_some());
        assert!(doc.entities().iter().all(|(_, e)| e.group == group));
    }
}
