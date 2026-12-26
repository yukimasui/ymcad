//! 塗り（`Geometry::Hatch`）を、図面・保存・分解・書き出しを通して確かめる。

use cad_core::command::{
    AddEntities, DefineComponent, ExplodeEntities, InsertInstance, SetBinding, SetDefinitionParams,
    StretchEntities,
};
use cad_core::component::{resolve, Binding, ParamDecl, Placement, Slot};
use cad_core::expr::{parse, Value};
use cad_core::geom::{
    tolerance::EPS_LEN, Aabb, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2,
};
use cad_core::native::{read, write};
use cad_core::{ColorSpec, Document, Entity, Geometry, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// ほかの数に出てこない座標。バイト列の中で、壊す場所を探すのに使う。
const MARK: f64 = 123_456.75;

fn ring() -> Vec<Polyline> {
    let hole = |x| PolyVertex::new(p(x, 5.0), 1.0);
    vec![
        Polyline::rectangle(p(0.0, 0.0), p(10.0, 10.0)),
        Polyline::with_bulges(vec![hole(7.0), hole(3.0)], true),
    ]
}

fn striped() -> Hatch {
    let dashed = HatchLine {
        angle: 0.7,
        base: p(0.1, 0.2),
        offset: Vec2::new(-0.3, 1.1),
        dashes: vec![1.0, -0.25, 0.0, -0.25],
    };
    let plain = HatchLine::parallel(p(MARK, 0.0), 0.0, 2.0);
    Hatch::new(ring(), HatchFill::Lines(vec![dashed, plain])).unwrap()
}

fn solid() -> Hatch {
    Hatch::new(ring(), HatchFill::Solid).unwrap()
}

fn doc_with(geoms: Vec<Geometry>) -> Document {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .unwrap();
    doc
}

fn geoms(doc: &Document) -> Vec<Geometry> {
    doc.entities().iter().map(|(_, e)| e.geom.clone()).collect()
}

fn line(x: f64) -> Geometry {
    Geometry::Line(Line::new(p(x, 0.0), p(x, 5.0)))
}

/// 塗りを 1 つと、その後ろの線に式を結んだ部品。
fn doc_with_component(hatch: Hatch) -> Document {
    let mut doc = doc_with(vec![line(50.0)]);
    let contents = [Geometry::Hatch(hatch), line(20.0)].map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "塗った部品",
        Point2::ORIGIN,
        contents.to_vec(),
    )))
    .unwrap();
    let id = doc.definitions().by_name("塗った部品").unwrap();
    let width = ParamDecl::number("幅", 20.0);
    doc.apply(Box::new(SetDefinitionParams::new("PARAM", id, vec![width])))
        .unwrap();
    doc.apply(Box::new(SetBinding::new(
        "BIND",
        id,
        Binding::new(1, Slot::LineAx, parse("幅").unwrap()),
    )))
    .unwrap();
    let placed = Placement::new(p(30.0, -4.0), 0.5, 2.0, true).unwrap();
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        id,
        placed,
        LayerId::ZERO,
    )))
    .unwrap();
    doc
}

#[test]
fn hatches_survive_a_round_trip_bit_for_bit() {
    for doc in [
        doc_with(vec![Geometry::Hatch(solid()), Geometry::Hatch(striped())]),
        doc_with_component(striped()),
    ] {
        let bytes = write::write_to_bytes(&doc);
        let (back, warnings) = read::read_with_warnings(&bytes).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(geoms(&back), geoms(&doc));
        assert_eq!(write::write_to_bytes(&back), bytes);
        for end in 0..bytes.len() {
            assert!(read::read_from_bytes(&bytes[..end]).is_err());
        }
    }
}

#[test]
fn a_version_6_file_cannot_hold_a_hatch() {
    let mut bytes = write::write_to_bytes(&doc_with(vec![line(1.0)]));
    bytes[8..12].copy_from_slice(&6u32.to_le_bytes());
    assert!(read::read_from_bytes(&bytes).is_ok());
    let mut bytes = write::write_to_bytes(&doc_with(vec![Geometry::Hatch(solid())]));
    bytes[8..12].copy_from_slice(&6u32.to_le_bytes());
    assert!(read::read_from_bytes(&bytes).is_err());
}

/// 1 つの塗りが壊れていても、残りの図形は開ける。
#[test]
fn a_broken_hatch_is_dropped_with_a_reason() {
    let break_mark = |doc: &Document| {
        let mut bytes = write::write_to_bytes(doc);
        let mark = MARK.to_le_bytes();
        let at = bytes.windows(8).position(|w| w == mark).unwrap();
        bytes[at..at + 8].copy_from_slice(&f64::NAN.to_le_bytes());
        read::read_with_warnings(&bytes).unwrap()
    };

    let kept = Geometry::Hatch(solid());
    let doc = doc_with(vec![line(1.0), Geometry::Hatch(striped()), kept.clone()]);
    let (back, warnings) = break_mark(&doc);
    assert_eq!(geoms(&back), vec![line(1.0), kept]);
    assert_eq!(
        warnings,
        ["壊れた塗り 1 個を外しました（ジオメトリとして成立しません: 塗りの模様の線が使えません）"]
    );

    // 部品の中なら、後ろの図形の式の番号も詰める。
    let (back, warnings) = break_mark(&doc_with_component(striped()));
    assert_eq!(warnings.len(), 1);
    let (_, def) = back.definitions().iter().next().unwrap();
    assert_eq!(def.entities.len(), 1);
    assert_eq!(def.bindings.len(), 1);
    assert_eq!(def.bindings[0].entity, 0);
}

#[test]
fn a_hatch_inside_a_component_follows_the_placement() {
    let doc = doc_with_component(striped());
    let Some(Geometry::Instance(instance)) = geoms(&doc).pop() else {
        panic!("配置があるはず");
    };
    let parts = resolve(&instance, doc.definitions());
    let Geometry::Hatch(placed) = &parts[0] else {
        panic!("塗りがあるはず");
    };
    assert!((placed.area().unwrap() - 4.0 * striped().area().unwrap()).abs() < EPS_LEN * 1000.0);
    assert!(
        (placed.min_spacing().unwrap() - 2.0 * striped().min_spacing().unwrap()).abs() < EPS_LEN
    );
    // 線の数は、置いても変わらない（模様が輪に付いて動く）。
    assert_eq!(
        placed.pattern_lines().unwrap().len(),
        striped().pattern_lines().unwrap().len()
    );
}

#[test]
fn exploding_a_pattern_leaves_lines_and_keeps_solids() {
    let mut doc = doc_with(vec![Geometry::Hatch(striped()), Geometry::Hatch(solid())]);
    let ids: Vec<_> = doc.entities().ids().collect();
    doc.apply(Box::new(ExplodeEntities::new("EXPLODE", ids)))
        .unwrap();
    let after = geoms(&doc);
    assert!(after.contains(&Geometry::Hatch(solid())));
    let lines = after.iter().filter(|g| matches!(g, Geometry::Line(_)));
    let made = striped().pattern_lines().unwrap();
    // 点は長さが無いので、線としては残さない。
    let visible = made.iter().filter(|l| !l.is_degenerate()).count();
    assert_eq!(lines.count(), visible);
    assert_eq!(after.len(), visible + 1);
    doc.undo().unwrap();
    assert_eq!(doc.entities().len(), 2);
}

/// 細かすぎる模様は、塗りつぶしと違って「分解できない種類」ではないので、訳を言う。
#[test]
fn a_pattern_too_fine_to_explode_says_so() {
    let fine = HatchFill::Lines(vec![HatchLine::parallel(p(0.0, 0.0), 0.0, 0.000_01)]);
    let fine = Hatch::new(ring(), fine).unwrap();
    for (hatch, reason) in [(fine, "細かすぎて"), (solid(), "要素がありません")] {
        let mut doc = doc_with(vec![Geometry::Hatch(hatch)]);
        let ids: Vec<_> = doc.entities().ids().collect();
        let explode = ExplodeEntities::new("EXPLODE", ids);
        let error = doc.apply(Box::new(explode)).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
}

/// つぶれるまで伸ばしても、保存して開ける。
#[test]
fn a_hatch_stretched_flat_can_still_be_saved() {
    let mut doc = doc_with(vec![Geometry::Hatch(solid())]);
    let ids: Vec<_> = doc.entities().ids().collect();
    let right = Aabb::new(p(6.0, -1.0), p(11.0, 11.0));
    doc.apply(Box::new(StretchEntities::new(
        "STRETCH",
        ids,
        vec![right],
        Vec2::new(-10.0, 0.0),
    )))
    .unwrap();
    let back = read::read_from_bytes(&write::write_to_bytes(&doc)).unwrap();
    assert_eq!(geoms(&back), geoms(&doc));
}

#[test]
fn dxf_gets_a_block_of_lines_or_solids_under_the_other_shapes() {
    let mut red = Entity::new(Geometry::Hatch(striped()), LayerId::ZERO);
    red.color = ColorSpec::Aci(cad_core::AciColor(1));
    let mut doc = doc_with(vec![line(1.0)]);
    let filled = Entity::new(Geometry::Hatch(solid()), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::many("TEST", vec![red, filled])))
        .unwrap();
    let report = cad_core::dxf::write::write_to_string(&doc);
    let text = &report.text;
    let count = |what: &str| text.matches(&format!("\n0\n{what}\n")).count();
    assert_eq!(count("BLOCK"), 2);
    assert!(count("SOLID") > 10);
    assert_eq!(count("INSERT"), 2);
    // 後ろの図形ほど上に描かれる。
    let entities = text.find("ENTITIES").unwrap();
    let insert = text[entities..].find("\nINSERT\n").unwrap();
    let line = text[entities..].find("\nLINE\n").unwrap();
    assert!(insert < line);
    // 塗りつぶしは、先に描いた模様（赤）よりも下。
    let red = text[entities..].find("\n62\n1\n").unwrap();
    let second = insert + 1 + text[entities + insert + 1..].find("\nINSERT\n").unwrap();
    assert!(second < red && red < line);
    assert!(report.warnings.iter().any(|w| w.starts_with("塗り 2 個は")));
}

/// 部品の中でも、塗りは線より先に書く。
#[test]
fn dxf_puts_the_hatch_first_inside_a_block_too() {
    let mut doc = doc_with(vec![]);
    let contents = [line(1.0), Geometry::Hatch(solid())].map(|g| Entity::new(g, LayerId::ZERO));
    let define = DefineComponent::new("COMPONENT", "PART", Point2::ORIGIN, contents.to_vec());
    doc.apply(Box::new(define)).unwrap();
    let text = cad_core::dxf::write::write_to_string(&doc).text;
    let part = &text[text.find("\n2\nPART\n").unwrap()..];
    let [insert, line] = ["\nINSERT\n", "\nLINE\n"].map(|kind| part.find(kind).unwrap());
    assert!(insert < line);
}

#[test]
fn a_pattern_too_fine_for_dxf_leaves_its_outline() {
    let fine = HatchFill::Lines(vec![HatchLine::parallel(p(0.0, 0.0), 0.0, 0.000_01)]);
    let doc = doc_with(vec![Geometry::Hatch(Hatch::new(ring(), fine).unwrap())]);
    let report = cad_core::dxf::write::write_to_string(&doc);
    assert_eq!(report.text.matches("\n0\nPOLYLINE\n").count(), 2);
    assert_eq!(report.warnings.len(), 2);
}

/// 値を変えた配置が指す形に、塗りも入る。
#[test]
fn parameters_do_not_touch_the_hatch() {
    let doc = doc_with_component(solid());
    let (_, def) = doc.definitions().iter().next().unwrap();
    let mut instance = cad_core::Instance::new(
        doc.definitions().by_name("塗った部品").unwrap(),
        Placement::at(Point2::ORIGIN),
    );
    instance
        .overrides
        .insert("幅".to_owned(), Value::Number(7.0));
    let parts = resolve(&instance, doc.definitions());
    assert_eq!(parts[0], def.entities[0].geom);
}
