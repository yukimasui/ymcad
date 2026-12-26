//! つまみを引いている間に、付いてくる寸法も見せる図面の大きさ。

use cad_core::command::paste::expanded_weight;
use cad_core::Document;

/// 見せる図面の重さ（配置を中身に展開し、頂点なども数えたもの）。毎フレーム全部の図形を見るので、これより
/// 重い図面では、離したときにだけ付いてくる。
const LIMIT: usize = 10_000;

/// 付いてくる寸法を、毎フレーム求めてよい大きさの図面か。
pub(super) fn is_small(doc: &Document) -> bool {
    // どの図形も重さは 1 以上なので、数だけで断れるときは、中身をたどらない。
    doc.entities().len() <= LIMIT && expanded_weight(doc, LIMIT).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{AddEntities, DefineComponent, DeleteEntities, InsertInstance};
    use cad_core::component::Placement;
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, Geometry, LayerId};

    fn line(y: i32) -> Entity {
        let (a, b) = (
            Point2::new(0.0, f64::from(y)),
            Point2::new(9.0, f64::from(y)),
        );
        Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO)
    }

    fn add(doc: &mut Document, count: i32) {
        let lines = (0..count).map(line).collect();
        doc.apply(Box::new(AddEntities::many("TEST", lines)))
            .unwrap();
    }

    /// 配置は、入れ子の中身まで展開して数える。配置そのものも 1 つに数える。
    #[test]
    fn placed_parts_count_as_their_contents() {
        let mut doc = Document::new();
        add(&mut doc, 100);
        for (name, places) in [("内", 9), ("外", 10)] {
            let all: Vec<Entity> = doc.entities().iter().map(|(_, e)| e.clone()).collect();
            let ids = doc.entities().ids().collect();
            let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, all);
            doc.apply(Box::new(DeleteEntities::new("ERASE", ids)))
                .unwrap();
            doc.apply(Box::new(define)).unwrap();
            let id = doc.definitions().by_name(name).unwrap();
            for _ in 0..places {
                let at = Placement::at(Point2::ORIGIN);
                let put = InsertInstance::new("INSERT", id, at, LayerId::ZERO);
                doc.apply(Box::new(put)).unwrap();
            }
        }
        // 外 10 個 ×（自分 1 + 内 9 個 ×（自分 1 + 線 100 本））。
        assert_eq!(doc.entities().len(), 10);
        assert!(is_small(&doc));
        add(&mut doc, 10_000 - 10 * (1 + 9 * 101));
        assert!(is_small(&doc), "ちょうど上限");
        add(&mut doc, 1);
        assert!(!is_small(&doc));
    }
}
