//! つまみを引いている間に、付いてくる寸法も見せる図面の大きさ。

use std::collections::BTreeMap;

use cad_core::component::DefinitionTable;
use cad_core::{DefinitionId, Document, Entity, Geometry};

/// 見せる図面の大きさ（配置を中身に展開した、図形の数）。毎フレーム全部の図形を見るので、これより多い
/// 図面では、離したときにだけ付いてくる。
const LIMIT: usize = 10_000;

/// 付いてくる寸法を、毎フレーム求めてよい大きさの図面か。
pub(super) fn is_small(doc: &Document) -> bool {
    if doc.entities().len() > LIMIT {
        return false;
    }
    let mut known = BTreeMap::new();
    let shapes = doc.entities().iter().map(|(_, e)| e);
    size(shapes, doc.definitions(), &mut known) <= LIMIT
}

/// 展開した図形の数。`known` … 数え終えた定義の大きさ（同じ定義を、配置のたびに数え直さない）。
fn size<'a>(
    shapes: impl Iterator<Item = &'a Entity>,
    defs: &DefinitionTable,
    known: &mut BTreeMap<DefinitionId, usize>,
) -> usize {
    let mut total = 0_usize;
    for shape in shapes {
        let one = match &shape.geom {
            Geometry::Instance(inst) => {
                let id = inst.definition;
                if let Some(size) = known.get(&id) {
                    *size
                } else {
                    // 自分を含む定義は作れないが、あっても終わるように、先に入れておく。
                    known.insert(id, 1);
                    let inside = defs.get(id).map_or(&[][..], |d| &d.entities);
                    let size = size(inside.iter(), defs, known);
                    known.insert(id, size);
                    size
                }
            }
            _ => 1,
        };
        // 空の配置も、見て回る手間は 1 つぶんある。
        total = total.saturating_add(one.max(1));
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{AddEntities, DefineComponent, DeleteEntities, InsertInstance};
    use cad_core::component::Placement;
    use cad_core::geom::{Line, Point2};
    use cad_core::LayerId;

    /// 配置は、入れ子の中身まで展開して数える。
    #[test]
    fn placed_parts_count_as_their_contents() {
        let mut doc = Document::new();
        let line = |i: i32| {
            let line = Line::new(
                Point2::new(0.0, f64::from(i)),
                Point2::new(9.0, f64::from(i)),
            );
            Entity::new(Geometry::Line(line), LayerId::ZERO)
        };
        let add = AddEntities::many("TEST", (0..100).map(line).collect());
        doc.apply(Box::new(add)).unwrap();
        let count = |doc: &Document| {
            let shapes = doc.entities().iter().map(|(_, e)| e);
            size(shapes, doc.definitions(), &mut BTreeMap::new())
        };
        for (name, places) in [("内", 9), ("外", 10)] {
            let all: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
            let ids = doc.entities().ids().collect();
            let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, all);
            doc.apply(Box::new(DeleteEntities::new("ERASE", ids)))
                .unwrap();
            doc.apply(Box::new(define)).unwrap();
            let id = doc.definitions().by_name(name).unwrap();
            for _ in 0..places {
                let put =
                    InsertInstance::new("INSERT", id, Placement::at(Point2::ORIGIN), LayerId::ZERO);
                doc.apply(Box::new(put)).unwrap();
            }
        }
        assert_eq!((doc.entities().len(), count(&doc)), (10, 9_000));
        assert!(is_small(&doc));
        let add = AddEntities::many("TEST", (0..1000).map(line).collect());
        doc.apply(Box::new(add)).unwrap();
        assert!(is_small(&doc), "ちょうど上限");
        doc.apply(Box::new(AddEntities::one("TEST", line(0))))
            .unwrap();
        assert!(!is_small(&doc));
    }
}
