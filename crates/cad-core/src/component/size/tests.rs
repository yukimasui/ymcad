use std::time::Duration;

use super::*;
use crate::command::{AddEntities, AddLayer, DefineComponent, ExplodeEntities, SetLayerProperties};
use crate::component::{
    count_lost, count_shapes, is_hidden, is_shown_as_frame, is_too_large, resolve, shown_parts,
    Placement,
};
use crate::document::Document;
use crate::geom::tolerance::EPS_LEN;
use crate::layer::{AciColor, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(layer: LayerId) -> Entity {
    Entity::new(Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 1.0))), layer)
}

fn put(id: DefinitionId, placement: Placement) -> Entity {
    Entity::new(
        Geometry::Instance(Instance::new(id, placement)),
        LayerId::ZERO,
    )
}

fn define(doc: &mut Document, name: &str, contents: Vec<Entity>) -> DefinitionId {
    doc.apply(Box::new(DefineComponent::new(
        "TEST",
        name,
        Point2::ORIGIN,
        contents,
    )))
    .unwrap();
    doc.definitions().by_name(name).unwrap()
}

fn layer(doc: &mut Document, name: &str) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
        .unwrap();
    doc.layers().by_name(name).unwrap()
}

/// 中身 `leaf` を、1 段に 10 個ずつ（少しずつ回して）並べる入れ子を `levels` 段重ねた定義。
fn tree(doc: &mut Document, leaf: Vec<Entity>, levels: usize) -> DefinitionId {
    let mut id = define(doc, "段0", leaf);
    let mut step = 2.0;
    for level in 1..=levels {
        let ten = (0..10).map(|n| {
            let n = f64::from(n);
            put(
                id,
                Placement::new(p(n * step, 0.0), n * 0.1, 1.0, false).unwrap(),
            )
        });
        let ten = ten.collect();
        id = define(doc, &format!("段{level}"), ten);
        step *= 10.0;
    }
    id
}

fn add(doc: &mut Document, entity: Entity) -> crate::EntityId {
    doc.apply(Box::new(AddEntities::one("TEST", entity)))
        .unwrap();
    doc.entities().ids().last().unwrap()
}

/// ちょうど上限までは中身を出し、1 つでも超えたら枠にする。
#[test]
fn only_what_is_over_the_limit_becomes_a_frame() {
    let mut doc = Document::new();
    let million = tree(&mut doc, vec![line(LayerId::ZERO)], 6);
    let and_one = vec![
        put(million, Placement::at(p(5.0, 5.0))),
        line(LayerId::ZERO),
    ];
    let more = define(&mut doc, "1 つ多い", and_one);
    let defs = doc.definitions();
    let too_large = |id| is_too_large(&Instance::new(id, Placement::at(Point2::ORIGIN)), defs);
    assert!(!too_large(million));
    assert!(too_large(more));
}

/// 1 億の図形がある部品でも、描く・範囲・距離・数えるのどれも、すぐに終わる。
#[test]
fn a_hundred_million_shapes_are_handled_at_once() {
    let mut doc = Document::new();
    let id = tree(&mut doc, vec![line(LayerId::ZERO)], 8);
    let entity = put(id, Placement::at(p(10.0, 20.0)));
    let (defs, layers) = (doc.definitions(), doc.layers());
    let start = std::time::Instant::now();

    assert!(is_shown_as_frame(&entity, defs, layers));
    assert_eq!(shown_parts(&entity, defs, layers).count(), 3);
    let bbox = entity.bbox(defs);
    assert!(bbox.contains(p(10.0, 20.0)) && bbox.width() > 10_000_000.0);
    assert!(entity.geom.is_bounded(defs));
    assert!(entity.geom.dist_to(defs, bbox.center()) < bbox.width());
    let counted = count_shapes([&entity], defs, layers);
    assert_eq!((counted.total, counted.hidden), (100_000_000, 0));
    assert!(!is_hidden(&entity, defs, layers));

    // 展開すると、release でも何十秒もかかり、メモリが尽きる。
    assert!(start.elapsed() < Duration::from_secs(1));
}

/// 枠は、中身を 1 つずつ回して置いても、中身より小さくならない。
#[test]
fn the_frame_covers_the_contents() {
    let mut doc = Document::new();
    let small = tree(&mut doc, vec![line(LayerId::ZERO)], 3);
    let placement = Placement::new(p(7.0, -3.0), 0.7, 2.5, true).unwrap();
    let inst = Instance::new(small, placement);
    let defs = doc.definitions();
    let around = |geoms: &[Geometry]| {
        let boxes = geoms.iter().map(|g| g.bbox(defs));
        boxes.reduce(Aabb::union).unwrap()
    };
    let contents = around(&resolve(&inst, defs));
    let frame = around(&frame(&inst, defs, &|_: &Entity| true));
    assert!(frame.expanded(EPS_LEN).contains_aabb(&contents));
    // 大きすぎもしない。
    assert!(
        frame.width() < contents.width() * 2.0,
        "{frame:?} {contents:?}"
    );
}

/// 図形の無い定義を並べた入れ子も、並べた数だけたどらない。描くものは無い。
#[test]
fn empty_parts_are_not_walked_one_by_one() {
    let mut doc = Document::new();
    let id = tree(&mut doc, Vec::new(), 12);
    let entity = put(id, Placement::at(Point2::ORIGIN));
    let (defs, layers) = (doc.definitions(), doc.layers());
    assert_eq!(shown_parts(&entity, defs, layers).count(), 0);
    assert_eq!(count_shapes([&entity], defs, layers).total, 0);
    assert!(
        !is_hidden(&entity, defs, layers),
        "隠れているのではなく、無い"
    );

    // 部品の中へ入ったときに見えなくなったものを比べるのも、1 つずつたどらない。
    let contents = vec![entity.clone(), line(LayerId::ZERO), entity];
    let outer = define(&mut doc, "空と線", contents.clone());
    let placed = put(outer, Placement::at(Point2::ORIGIN));
    let lost = count_lost(&placed, &contents, doc.definitions(), doc.layers());
    assert_eq!((lost.total, lost.hidden), (1, 0));
}

/// 多すぎるかは、見えているものだけで決める。全部隠れていれば、枠も出さない。
#[test]
fn hidden_contents_do_not_make_a_frame() {
    let mut doc = Document::new();
    let layer = layer(&mut doc, "下書き");
    let many = tree(&mut doc, vec![line(layer)], 8);
    let both = vec![
        put(many, Placement::at(Point2::ORIGIN)),
        line(LayerId::ZERO),
    ];
    let both = define(&mut doc, "両方", both);
    let [many, both] = [many, both].map(|id| put(id, Placement::at(Point2::ORIGIN)));

    let shown =
        |doc: &Document, e: &Entity| shown_parts(e, doc.definitions(), doc.layers()).count();
    assert_eq!((shown(&doc, &many), shown(&doc, &both)), (3, 3));
    doc.apply(Box::new(SetLayerProperties::new(layer).visible(false)))
        .unwrap();
    assert_eq!(shown(&doc, &many), 0);
    let (defs, layers) = (doc.definitions(), doc.layers());
    assert!(is_hidden(&many, defs, layers) && !is_hidden(&both, defs, layers));
    assert!(!is_shown_as_frame(&both, defs, layers));
    let counted = count_shapes([&both], defs, layers);
    assert_eq!((counted.total, counted.hidden), (100_000_001, 100_000_000));
    assert_eq!(counted.hidden_by.into_iter().collect::<Vec<_>>(), [layer]);
    assert_eq!(shown(&doc, &both), 1, "線は、見えない 1 億個を飛ばして出る");
}

/// 多すぎる部品は分解できない。枠に分解して、中身を失わない。
#[test]
fn a_frame_is_not_exploded_into_lines() {
    let mut doc = Document::new();
    let id = tree(&mut doc, vec![line(LayerId::ZERO)], 7);
    let plain = add(&mut doc, put(id, Placement::at(Point2::ORIGIN)));
    let before = doc.entities().len();
    let explode = ExplodeEntities::new("EXPLODE", vec![plain]);
    assert!(doc.apply(Box::new(explode)).is_err());
    assert_eq!(doc.entities().len(), before);
    assert!(doc.entities().contains(plain));
}

/// 多すぎる部品の中へ入ったとき、見えなくなった数も、開かずに分かる。
#[test]
fn what_is_lost_by_opening_a_large_part_is_counted() {
    let mut doc = Document::new();
    let layer = layer(&mut doc, "壁");
    let inner = tree(&mut doc, vec![line(LayerId::ZERO)], 8);
    let contents = vec![put(inner, Placement::at(Point2::ORIGIN)), line(layer)];
    let outer = define(&mut doc, "外", contents.clone());
    let mut placed = put(outer, Placement::at(Point2::ORIGIN));
    placed.layer = layer;
    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO).visible(false),
    ))
    .unwrap();
    let lost = count_lost(&placed, &contents, doc.definitions(), doc.layers());
    assert_eq!((lost.total, lost.hidden), (100_000_001, 100_000_000));
    assert_eq!(
        lost.hidden_by.into_iter().collect::<Vec<_>>(),
        [LayerId::ZERO]
    );
}
