//! 図形の見た目を、別の図形に写す（MATCHPROP）。

use super::{Command, EditCtx};
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::integrity::check_entity;

/// `target` に `source` の見た目を写したもの。形・位置・向き・中身は `target` のまま。
///
/// 写すのはレイヤと色。線種はレイヤが持つので、レイヤと一緒に写る。同じ種類どうしなら、文字の高さ・字の幅・
/// 行の間隔、寸法の見た目（文字と矢印の大きさ・形・桁など）、塗りの模様も写す。
#[must_use]
pub fn matched(source: &Entity, target: &Entity) -> Entity {
    let mut out = target.clone();
    out.layer = source.layer;
    out.color = source.color;
    match (&source.geom, &mut out.geom) {
        (Geometry::Text(from), Geometry::Text(to)) => {
            to.height = from.height;
            to.width_factor = from.width_factor;
            to.line_spacing = from.line_spacing;
        }
        (Geometry::Dimension(from), Geometry::Dimension(to)) => {
            // 測った長さに掛ける数は、見た目ではなく出る数字を変えるので、そのまま。
            let measure_factor = to.style.measure_factor;
            to.style = from.style;
            to.style.measure_factor = measure_factor;
        }
        (Geometry::Hatch(from), Geometry::Hatch(to)) => to.fill.clone_from(&from.fill),
        _ => {}
    }
    out
}

/// 図形を、見た目だけ変えたもの（[`matched`]）に差し替える。ID は変わらない。
#[derive(Debug)]
pub struct MatchProperties {
    name: &'static str,
    /// 差し替えるもの。適用した後は、差し替える前の図形が入る。
    swaps: Vec<(EntityId, Entity)>,
}

impl MatchProperties {
    /// 図形と、差し替えた後の姿を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, matched: Vec<(EntityId, Entity)>) -> Self {
        Self {
            name,
            swaps: matched,
        }
    }

    fn swap(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, other) in &mut self.swaps {
            std::mem::swap(ctx.entity_mut(*id)?, other);
        }
        Ok(())
    }
}

impl Command for MatchProperties {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 途中で失敗しないように、先に全部を確かめる。
        for (id, new) in &self.swaps {
            if !ctx.entities().contains(*id) {
                return Err(CadError::EntityNotFound);
            }
            check_entity(new, ctx)?;
        }
        self.swap(ctx)
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.swap(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, AddLayer};
    use crate::dimension::{DimShape, DimStyle, Dimension, TextPlace};
    use crate::geom::{Line, Point2};
    use crate::text::Text;
    use crate::{AciColor, ColorSpec, Document, LayerId};

    fn text(height: f64, content: &str) -> Entity {
        let text = Text::new(Point2::new(1.0, 2.0), height, content);
        Entity::new(Geometry::Text(text), LayerId::ZERO)
    }

    #[test]
    fn the_look_is_copied_but_not_the_content() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .unwrap();
        let wall = doc.layers().by_name("壁").unwrap();
        let mut source = text(5.0, "元");
        source.layer = wall;
        source.color = ColorSpec::Aci(AciColor(3));
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
        let before = vec![source.clone(), text(2.0, "相手"), line.clone()];
        doc.apply(Box::new(AddEntities::many("TEST", before.clone())))
            .unwrap();

        let entities = doc.entities();
        let targets = entities.iter().skip(1);
        let swaps = targets.map(|(id, e)| (id, matched(&source, e))).collect();
        doc.apply(Box::new(MatchProperties::new("MATCHPROP", swaps)))
            .unwrap();
        let after: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
        let mut expected = text(5.0, "相手");
        (expected.layer, expected.color) = (wall, source.color);
        assert_eq!(after[1], expected);
        assert_eq!((after[2].layer, after[2].color), (wall, source.color));
        assert_eq!(after[2].geom, line.geom);

        doc.undo().unwrap();
        let back: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
        assert_eq!(back, before);
    }

    /// 寸法の文字の位置（線の上・線の間）も写る。値と、手で動かした文字の場所は変わらない。
    #[test]
    fn the_text_place_of_a_dimension_is_copied() {
        let dimension = |length: f64, text_place: TextPlace| {
            let shape = DimShape::Linear {
                a: Point2::ORIGIN,
                b: Point2::new(length, 0.0),
                angle: None,
                line_at: Point2::new(0.0, 10.0),
            };
            let style = DimStyle {
                text_place,
                ..DimStyle::default()
            };
            Dimension::new(shape, style)
        };
        let entity = |dim: &Dimension| {
            let geom = Geometry::Dimension(Box::new(dim.clone()));
            Entity::new(geom, LayerId::ZERO)
        };
        for place in TextPlace::ALL {
            let source = entity(&dimension(100.0, place));
            for other in TextPlace::ALL {
                let moved = dimension(40.0, other).with_text_at(Point2::new(5.0, 30.0));
                let mut expected = moved.clone();
                expected.style.text_place = place;
                assert_eq!(matched(&source, &entity(&moved)), entity(&expected));
            }
        }
    }

    /// 1 つでも写せなければ、どれも変えない。
    #[test]
    fn nothing_changes_when_one_target_is_missing() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many(
            "TEST",
            vec![text(2.0, "a"), text(2.0, "b")],
        )))
        .unwrap();
        let ids: Vec<EntityId> = doc.entities().ids().collect();
        doc.apply(Box::new(crate::command::DeleteEntities::new(
            "ERASE",
            vec![ids[1]],
        )))
        .unwrap();
        let swaps = ids.iter().map(|id| (*id, text(9.0, "x"))).collect();
        let result = doc.apply(Box::new(MatchProperties::new("MATCHPROP", swaps)));
        assert_eq!(result, Err(CadError::EntityNotFound));
        let Geometry::Text(kept) = &doc.entities().get(ids[0]).unwrap().geom else {
            panic!("文字ではない");
        };
        assert_eq!(kept.content, "a");
    }
}
