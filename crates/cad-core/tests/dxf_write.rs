//! DXF の書き出しが、ほかの CAD で同じに見える形になっていること（ADR-0076）。
//!
//! 名前と文字コードの検査は `src/dxf/write/names.rs` にある。
//!
//! トレランスのマジックナンバー禁止規約はこのファイルにも適用される。

use std::collections::HashSet;

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, InsertInstance, SetLayerProperties,
};
use cad_core::dxf::write;
use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};
use cad_core::{
    AciColor, ColorSpec, Document, Entity, EntityId, Geometry, Instance, LayerId, Placement,
};

// ---- 図面を組み立てるヘルパー -------------------------------------------------

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(a: Point2, b: Point2) -> Geometry {
    Geometry::Line(Line::new(a, b))
}

fn add_layer(doc: &mut Document, name: &str, color: u8) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name, AciColor(color))))
        .unwrap();
    doc.layers().by_name(name).unwrap()
}

/// 名前が ASCII だけで、線種は実線だけ、コンポーネントの無い図面。図形の種類は全部ある。
fn plain() -> Document {
    let mut doc = Document::new();
    let wall = add_layer(&mut doc, "Wall", 1);
    let grid = add_layer(&mut doc, "grid line-1", 5);
    doc.apply(Box::new(
        SetLayerProperties::new(grid).visible(false).locked(true),
    ))
    .unwrap();
    let xline = Xline::new(p(1.0, 2.0), Vec2::new(3.0, 4.0)).unwrap();
    let open = Polyline::new(vec![p(0.0, 0.0), p(1.0, 2.0), p(3.0, 1.0)], false);
    let bent = vec![
        PolyVertex::new(p(20.0, 0.0), 0.0),
        PolyVertex::new(p(26.0, 0.0), 1.0),
        PolyVertex::new(p(26.0, 4.0), -0.25),
        PolyVertex::new(p(20.0, 4.0), 1.0 / 3.0),
    ];
    let mut entities = vec![
        Entity::new(line(p(-0.1, 0.0), p(10.0, 1.0 / 3.0)), LayerId::ZERO),
        Entity::new(Geometry::Circle(Circle::new(p(5.0, 5.0), 2.5)), wall),
        Entity::new(Geometry::Arc(Arc::new(p(1.0, 1.0), 3.0, 0.25, 2.75)), wall),
        Entity::new(Geometry::Xline(xline), grid),
        Entity::new(Geometry::Polyline(open), LayerId::ZERO),
        Entity::new(Geometry::Polyline(Polyline::with_bulges(bent, true)), wall),
    ];
    entities[1].color = ColorSpec::Aci(AciColor(4));
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().take(2).collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "ring", ids)))
        .unwrap();
    doc
}

/// [`plain`] に、パラメータの無いコンポーネントと、それを入れ子にしたものを足した図面。
fn plain_with_components() -> Document {
    let mut doc = plain();
    let wall = doc.layers().by_name("Wall").unwrap();
    let door = vec![
        Entity::new(line(p(0.0, 0.0), p(4.0, 0.0)), wall),
        Entity::new(
            Geometry::Circle(Circle::new(p(2.0, 0.0), 1.0)),
            LayerId::ZERO,
        ),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "Door",
        p(1.0, 0.0),
        door,
    )))
    .unwrap();
    let door = doc.definitions().by_name("Door").unwrap();
    let turned = Placement::new(p(8.0, 0.0), 0.5, 2.0, true).unwrap();
    let place = |at| Geometry::Instance(Instance::new(door, at));
    let unit = vec![
        Entity::new(place(turned), LayerId::ZERO),
        Entity::new(place(Placement::at(p(0.0, 5.0))), wall),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "unit A",
        Point2::ORIGIN,
        unit,
    )))
    .unwrap();
    let unit = doc.definitions().by_name("unit A").unwrap();
    let turned = Placement::new(p(50.0, 10.0), 1.25, 0.5, true).unwrap();
    for (def, at, layer) in [
        (door, Placement::at(p(30.0, 0.0)), wall),
        (unit, turned, LayerId::ZERO),
    ] {
        doc.apply(Box::new(InsertInstance::new("INSERT", def, at, layer)))
            .unwrap();
    }
    doc
}

/// グループコードと値の組。
fn pairs(text: &str) -> Vec<(i32, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let (pairs, []) = lines.as_chunks::<2>() else {
        panic!("行の数が奇数")
    };
    let pairs = pairs.iter();
    pairs.map(|[code, v]| (code.parse().unwrap(), *v)).collect()
}

// ---- 前の書き方と同じであること -------------------------------------------------

/// 変える理由の無い図面は、ADR-0076 より前の書き手とバイト単位で同じ。
#[test]
fn a_plain_drawing_is_written_as_before() {
    let before = include_bytes!("data/plain_before_adr0076.dxf");
    assert_eq!(write::write_to_string(&plain()).bytes(), &before[..]);
}

/// 値を変えていないコンポーネントは、番号（グループコード 5 と `$HANDSEED`）のほかは前と同じ。
#[test]
fn components_are_written_as_before_except_for_handles() {
    let before = include_str!("data/components_before_adr0076.dxf");
    let after = write::write_to_string(&plain_with_components()).text;
    let without_handles = |text| {
        let mut pairs = pairs(text);
        pairs.retain(|(code, v)| *code != 5 && *v != "$HANDSEED");
        pairs
    };
    assert_eq!(without_handles(&after), without_handles(before));
}

// ---- 番号（グループコード 5） ---------------------------------------------------

/// 番号はファイルの中で重ならず、`$HANDSEED` はどの番号よりも大きい。図面の図形の番号は変わらない。
#[test]
fn handles_are_unique_in_the_file() {
    let doc = plain_with_components();
    let text = write::write_to_string(&doc).text;
    let handles = |text| {
        let codes = pairs(text).into_iter().filter(|(code, _)| *code == 5);
        let handles = codes.map(|(_, v)| u64::from_str_radix(v, 16).unwrap());
        handles.collect::<Vec<_>>()
    };
    let all = handles(&text);
    assert_eq!(all.len(), 1 + 4 + doc.entities().len());
    assert_eq!(all.iter().max(), Some(&all[0]), "$HANDSEED: {all:?}");
    assert_eq!(
        all.iter().collect::<HashSet<_>>().len(),
        all.len(),
        "{all:?}"
    );
    let (_, entities) = text.split_once("\nENTITIES\n0\n").unwrap();
    let ids = doc.entities().ids();
    let want: Vec<u64> = ids.map(|id| u64::from(id.index()) + 1).collect();
    assert_eq!(handles(&format!("0\n{entities}")), want);
}
