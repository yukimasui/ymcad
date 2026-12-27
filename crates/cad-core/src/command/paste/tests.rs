//! 図形を、要るものごと別の図面へ写す（ADR-0064）。

use super::*;
use crate::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, InsertInstance, SetBinding,
    SetDefinitionContents, SetDefinitionParams, SetLayerProperties,
};
use crate::component::{shown_parts, Binding, ParamDecl, Placement, Slot, Value};
use crate::dimension::{DimShape, DimStyle, Dimension};
use crate::expr::Expr;
use crate::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Xline};
use crate::layer::{AciColor, ColorSpec, LineType};
use crate::native::{read::read_from_bytes, write::write_to_bytes};
use crate::text::{Text, TextAlign};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn on(layer: LayerId, geom: Geometry) -> Entity {
    Entity::new(geom, layer)
}

fn line(x: f64) -> Entity {
    on(
        LayerId::ZERO,
        Geometry::Line(Line::new(p(x, 0.0), p(x, 1.0))),
    )
}

fn run(doc: &mut Document, command: impl Command + 'static) {
    doc.apply(Box::new(command)).unwrap();
}

fn add_layer(doc: &mut Document, name: &str, color: AciColor) -> LayerId {
    run(doc, AddLayer::new(name, color));
    doc.layers().by_name(name).unwrap()
}

fn define(doc: &mut Document, name: &str, contents: Vec<Entity>) -> DefinitionId {
    run(
        doc,
        DefineComponent::new("TEST", name, Point2::ORIGIN, contents),
    );
    doc.definitions().by_name(name).unwrap()
}

fn insert(doc: &mut Document, def: DefinitionId, at: Point2) {
    run(
        doc,
        InsertInstance::new("TEST", def, Placement::at(at), LayerId::ZERO),
    );
}

fn all(doc: &Document) -> Vec<EntityId> {
    doc.entities().ids().collect()
}

/// `source` の全部を、クリップボードと同じ道（小さな図面 → バイト列 → 図面）で `target` へ写す。
fn copy_over(source: &Document, target: &mut Document, delta: Vec2) -> Result<()> {
    let clip = read_from_bytes(&write_to_bytes(&extract(source, &all(source))?))?;
    target.apply(Box::new(PasteEntities::new(
        "PASTE",
        &clip,
        &all(&clip),
        delta,
    )?))
}

/// 図面に見えているもの（コンポーネントは展開する）。形・色・線種。
fn looks(doc: &Document) -> Vec<String> {
    let entities = doc.entities().iter();
    let parts = entities
        .flat_map(|(_, e)| shown_parts(e, doc.definitions(), doc.layers(), &doc.frame_limit()));
    parts.map(|part| format!("{part:?}")).collect()
}

/// `doc` の中身。取り消しで元に戻ったかを比べる。
fn state(doc: &Document) -> Vec<u8> {
    write_to_bytes(doc)
}

/// 線・円・円弧・ポリライン（円弧つき）・文字・寸法・配置・作図線の全部を、別の図面へ同じ形で写せる。
#[test]
fn every_kind_of_shape_arrives_unchanged() {
    let mut source = Document::new();
    let wall = add_layer(&mut source, "壁　芯", AciColor::RED);
    run(
        &mut source,
        SetLayerProperties::new(wall).linetype(LineType::Center),
    );
    let door = define(&mut source, "ドア", vec![line(0.0), line(2.0)]);
    let text = Text {
        position: p(3.0, 4.0),
        height: 2.5,
        rotation: 0.5,
        align: TextAlign::default(),
        width_factor: 1.0,
        line_spacing: 1.0,
        wrap_width: None,
        content: "居間 1".to_owned(),
    };
    let dimension = Dimension {
        shape: DimShape::Linear {
            a: p(0.0, 0.0),
            b: p(10.0, 0.0),
            line_at: p(5.0, 3.0),
            angle: None,
        },
        text: Some("約 <>".to_owned()),
        text_at: None,
        style: DimStyle {
            text_height: 7.0,
            ..DimStyle::default()
        },
    };
    let shapes = vec![
        Geometry::Line(Line::new(p(0.1, 0.2), p(0.3, 1.0 / 3.0))),
        Geometry::Circle(Circle::new(p(1.0, 2.0), 3.0)),
        Geometry::Arc(Arc::new(p(1.0, 2.0), 3.0, 0.1, 2.0)),
        Geometry::Polyline(Polyline::with_bulges(
            vec![
                PolyVertex::new(p(0.0, 0.0), 0.5),
                PolyVertex::new(p(4.0, 0.0), 0.0),
                PolyVertex::new(p(4.0, 4.0), -1.0),
            ],
            true,
        )),
        Geometry::Text(text),
        Geometry::Dimension(Box::new(dimension)),
        Geometry::Xline(Xline::horizontal(p(0.0, 9.0))),
    ];
    let mut entities: Vec<Entity> = shapes.into_iter().map(|g| on(wall, g)).collect();
    entities[1].color = ColorSpec::Aci(AciColor(4));
    run(&mut source, AddEntities::many("TEST", entities));
    insert(&mut source, door, p(50.0, 0.0));

    let mut target = Document::new();
    let before = state(&target);
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    assert_eq!(looks(&target), looks(&source));
    let layer = target
        .layers()
        .by_name("壁　芯")
        .expect("日本語の名前のまま");
    assert_eq!(
        target.layers().get(layer),
        source.layers().get(wall),
        "色・線種も写る"
    );
    assert_eq!(
        target.settings(),
        &crate::settings::DrawingSettings::default()
    );
    assert_eq!(
        target.layers().current(),
        LayerId::ZERO,
        "今のレイヤは変えない"
    );

    // 足したレイヤ・定義も、取り消し 1 回で全部戻る。やり直しもできる。
    let pasted = state(&target);
    assert_eq!(target.undo().unwrap(), Some("PASTE"));
    assert_eq!(state(&target), before);
    target.redo().unwrap();
    assert_eq!(state(&target), pasted);
}

/// 要らないレイヤ・定義・グループは持っていかない。
#[test]
fn only_what_is_needed_is_taken() {
    let mut source = Document::new();
    let used = add_layer(&mut source, "使う", AciColor::RED);
    add_layer(&mut source, "使わない", AciColor::RED);
    let inner_layer = add_layer(&mut source, "中身", AciColor::RED);
    let mut handle = line(0.0);
    handle.layer = inner_layer;
    let handle = define(&mut source, "取っ手", vec![handle]);
    let instance = on(
        LayerId::ZERO,
        Geometry::Instance(crate::Instance::new(handle, Placement::at(p(1.0, 0.0)))),
    );
    let door = define(&mut source, "ドア", vec![line(0.0), instance]);
    define(&mut source, "窓", vec![line(0.0)]);
    let mut other = line(5.0);
    other.layer = used;
    run(
        &mut source,
        AddEntities::many("TEST", vec![other, line(9.0)]),
    );
    insert(&mut source, door, p(50.0, 0.0));
    let ids = all(&source);

    let clip = extract(&source, &[ids[2], ids[0]]).unwrap();
    let names = |doc: &Document| -> (Vec<String>, Vec<String>) {
        (
            doc.layers().iter().map(|(_, l)| l.name.clone()).collect(),
            doc.definitions()
                .iter()
                .map(|(_, d)| d.name.clone())
                .collect(),
        )
    };
    let (layers, definitions) = names(&clip);
    assert_eq!(layers, ["0", "使う", "中身"]);
    assert_eq!(definitions, ["取っ手", "ドア"], "入れ子の中のものも要る");
    assert_eq!(clip.entities().len(), 2);
    assert!(clip.history().is_empty() && !clip.is_dirty());
}

/// 同じ名前で、色か線種の違うレイヤだけを知らせる。はじめからあるレイヤ 0 も、元の色で比べる。
#[test]
fn layers_that_look_different_are_reported() {
    let mut source = Document::new();
    let red = add_layer(&mut source, "赤", AciColor::RED);
    let new = add_layer(&mut source, "新", AciColor::RED);
    let blue = || SetLayerProperties::new(LayerId::ZERO).color(AciColor(5));
    run(&mut source, blue());
    let on_layer = |layer| Entity { layer, ..line(0.0) };
    let entities = vec![on_layer(LayerId::ZERO), on_layer(red), on_layer(new)];
    run(&mut source, AddEntities::many("TEST", entities));
    let clip = extract(&source, &all(&source)).unwrap();
    let paste = PasteEntities::new("PASTE", &clip, &all(&clip), Vec2::ZERO).unwrap();

    let changed = |doc: &Document| -> Vec<String> {
        let changes = paste.layer_changes(doc);
        changes.iter().map(|(l, _)| l.name.clone()).collect()
    };

    let mut target = Document::new();
    let theirs = add_layer(&mut target, "赤", AciColor::RED);
    assert_eq!(changed(&target), ["0"], "無いレイヤは元の色で作る");
    run(&mut target, blue());
    assert!(changed(&target).is_empty());
    let dashed = SetLayerProperties::new(theirs).linetype(LineType::Dashed);
    run(&mut target, dashed);
    assert_eq!(changed(&target), ["赤"]);
}

/// 同じ名前のレイヤは貼り先のものを使う。
#[test]
fn a_layer_of_the_same_name_keeps_the_look_of_the_target() {
    let mut source = Document::new();
    let wall = add_layer(&mut source, "壁", AciColor::RED);
    let mut entity = line(0.0);
    entity.layer = wall;
    run(&mut source, AddEntities::one("TEST", entity));

    let mut target = Document::new();
    add_layer(&mut target, "先", AciColor::WHITE);
    let wall = add_layer(&mut target, "壁", AciColor(3));
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    assert_eq!(target.layers().len(), 3);
    assert_eq!(target.layers().get(wall).unwrap().color, AciColor(3));
    let (_, pasted) = target.entities().iter().next().unwrap();
    assert_eq!(pasted.layer, wall);
}

/// 同じ名前で中身の違うコンポーネントは、別の名前で足す。形は変わらない。中身が同じならそれを使う。
#[test]
fn a_component_that_differs_gets_another_name() {
    let mut source = Document::new();
    let door = define(&mut source, "ドア", vec![line(0.0), line(3.0)]);
    let nested = on(
        LayerId::ZERO,
        Geometry::Instance(crate::Instance::new(door, Placement::at(p(1.0, 0.0)))),
    );
    let room = define(&mut source, "部屋", vec![nested, line(20.0)]);
    insert(&mut source, room, p(0.0, 0.0));
    insert(&mut source, door, p(5.0, 5.0));
    let names = |doc: &Document| -> Vec<String> {
        doc.definitions()
            .iter()
            .map(|(_, d)| d.name.clone())
            .collect()
    };

    let mut target = Document::new();
    define(&mut target, "ドア", vec![line(7.0)]);
    let room = define(&mut target, "部屋", vec![line(20.0)]);
    let renames = PasteEntities::new("PASTE", &source, &all(&source), Vec2::ZERO).unwrap();
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(
        renames.renames(&target).unwrap(),
        [pair("ドア", "ドア_2"), pair("部屋", "部屋_2")]
    );
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    assert_eq!(names(&target), ["ドア", "部屋", "ドア_2", "部屋_2"]);
    assert_eq!(looks(&target), looks(&source));
    assert_eq!(target.definitions().get(room).unwrap().entities.len(), 1);

    // もう一度貼っても増えない。
    copy_over(&source, &mut target, Vec2::new(100.0, 0.0)).unwrap();
    assert_eq!(names(&target).len(), 4);
    // 写し元へ戻しても、中身が同じなので増えない。
    let before = names(&source);
    let clip = extract(&source, &all(&source)).unwrap();
    copy_over(&clip, &mut source, Vec2::ZERO).unwrap();
    assert_eq!(names(&source), before);
}

/// 付け替える名前は、写すものの中にある名前とも重ならない。
#[test]
fn a_new_name_does_not_collide_with_another_pasted_one() {
    let mut source = Document::new();
    for (name, x) in [("ドア", 1.0), ("ドア_2", 2.0)] {
        let def = define(&mut source, name, vec![line(x)]);
        insert(&mut source, def, p(0.0, 0.0));
    }
    let mut target = Document::new();
    define(&mut target, "ドア", vec![line(9.0)]);
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    let names: Vec<&str> = target
        .definitions()
        .iter()
        .map(|(_, d)| d.name.as_str())
        .collect();
    assert_eq!(names, ["ドア", "ドア_3", "ドア_2"]);
    assert_eq!(looks(&target), looks(&source));
}

/// パラメータ・束縛・個別の値も写る。式だけが違っても「中身が違う」とみなす。
#[test]
fn parameters_and_overrides_come_along() {
    let with_width = |default: f64| {
        let mut doc = Document::new();
        let door = define(&mut doc, "ドア", vec![line(0.0)]);
        let params = vec![ParamDecl::number("幅", default)];
        run(&mut doc, SetDefinitionParams::new("TEST", door, params));
        let binding = Binding::new(0, Slot::LineBx, Expr::Var("幅".to_owned()));
        run(&mut doc, SetBinding::new("TEST", door, binding));
        let mut instance = crate::Instance::new(door, Placement::at(p(0.0, 0.0)));
        instance
            .overrides
            .insert("幅".to_owned(), Value::Number(90.0));
        let plain = crate::Instance::new(door, Placement::at(p(0.0, 5.0)));
        let entities = [instance, plain].map(|i| on(LayerId::ZERO, Geometry::Instance(i)));
        run(&mut doc, AddEntities::many("TEST", entities.to_vec()));
        doc
    };
    let source = with_width(70.0);
    let mut target = Document::new();
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    assert_eq!(looks(&target), looks(&source));

    let mut target = with_width(80.0);
    copy_over(&source, &mut target, Vec2::ZERO).unwrap();
    assert!(target.definitions().by_name("ドア_2").is_some());
    assert_eq!(looks(&target)[2..], looks(&source)[..]);
}

/// グループは新しいまとまりになる。1 つだけ選んで写したものは、まとまりにしない。
#[test]
fn groups_become_new_groups() {
    let mut doc = Document::new();
    run(
        &mut doc,
        AddEntities::many("TEST", (0..4).map(|i| line(f64::from(i))).collect()),
    );
    let ids = all(&doc);
    run(
        &mut doc,
        CreateGroup::new("TEST", "グループ1", ids[..2].to_vec()),
    );
    run(&mut doc, CreateGroup::new("TEST", "柱", ids[2..].to_vec()));

    let clip = extract(&doc, &ids[..3]).unwrap();
    run(
        &mut doc,
        PasteEntities::new("PASTE", &clip, &all(&clip), Vec2::ZERO).unwrap(),
    );
    let groups: Vec<_> = doc.entities().iter().map(|(_, e)| e.group).collect();
    assert_eq!(groups[4], groups[5]);
    assert!(groups[4].is_some() && !groups[..4].contains(&groups[4]));
    assert_eq!(groups[6], None);
    assert_eq!(doc.groups().len(), 3);
    assert_eq!(
        doc.groups().get(groups[0].unwrap()).unwrap().name,
        "グループ1"
    );
}

/// 編集中のコンポーネント自身と、それを含むものは写せない。図面は変わらない。
#[test]
fn a_component_cannot_be_pasted_into_itself() {
    let mut doc = Document::new();
    let door = define(&mut doc, "ドア", vec![line(0.0)]);
    let nested = on(
        LayerId::ZERO,
        Geometry::Instance(crate::Instance::new(door, Placement::at(p(1.0, 0.0)))),
    );
    let room = define(&mut doc, "部屋", vec![nested]);
    insert(&mut doc, room, p(0.0, 0.0));
    let clip = extract(&doc, &all(&doc)).unwrap();
    let paste = || PasteEntities::new("PASTE", &clip, &all(&clip), Vec2::ZERO).unwrap();

    let before = state(&doc);
    let cycle = |inner: &str| CadError::DefinitionCycle {
        outer: "ドア".to_owned(),
        inner: inner.to_owned(),
    };
    assert_eq!(paste().inside(Some(door)).renames(&doc), Err(cycle("ドア")));
    assert_eq!(
        doc.apply(Box::new(paste().inside(Some(door)))),
        Err(cycle("ドア"))
    );
    assert_eq!(state(&doc), before);

    // 含んでいないものの中へは貼れる。写した後に中身が変わっていれば、別のコンポーネントになる。
    let window = define(&mut doc, "窓", vec![line(0.0)]);
    run(&mut doc, paste().inside(Some(window)));
    run(
        &mut doc,
        SetDefinitionContents::new("TEST", door, Point2::ORIGIN, vec![line(4.0)]),
    );
    run(&mut doc, paste().inside(Some(door)));
    assert!(doc.definitions().by_name("ドア_2").is_some());
}

/// 図形が無ければ断る。ずらす量のとおりに動く。重なりの順は選んだ順によらない。
#[test]
fn shapes_are_moved_and_keep_their_order() {
    let mut doc = Document::new();
    run(
        &mut doc,
        AddEntities::many("TEST", vec![line(0.0), line(1.0)]),
    );
    let ids = all(&doc);
    assert!(extract(&doc, &[]).is_err());
    let paste = PasteEntities::new(
        "PASTE",
        &doc,
        &[ids[1], ids[0], ids[1]],
        Vec2::new(10.0, 2.0),
    );
    run(&mut doc, paste.unwrap());
    let geoms: Vec<_> = doc.entities().iter().map(|(_, e)| e.geom.clone()).collect();
    let moved = |x: f64| line(x).translated(Vec2::new(10.0, 2.0)).geom;
    assert_eq!(geoms[2..], [moved(0.0), moved(1.0)]);
}

/// 入れ子で膨れ上がる図面は、展開せずに見つける。
#[test]
fn nested_components_are_counted_without_expanding() {
    nest(vec![line(0.0), line(1.0)], 10 * (10 * (2 + 1) + 1) + 1);
    // 図形が 1 つも無くても、たどる手間は同じ。
    nest(Vec::new(), 10 * (10 + 1) + 1);
}

/// `leaf` を 10 個ずつ入れ子にする。2 段で `two_levels` 個、12 段では数えきれない。
fn nest(leaf: Vec<Entity>, two_levels: usize) {
    let mut doc = Document::new();
    let mut inner = define(&mut doc, "0", leaf);
    for depth in 1..12 {
        let instance = crate::Instance::new(inner, Placement::at(p(0.0, 0.0)));
        let ten = vec![on(LayerId::ZERO, Geometry::Instance(instance)); 10];
        inner = define(&mut doc, &depth.to_string(), ten);
        if depth == 2 {
            insert(&mut doc, inner, p(0.0, 0.0));
            assert_eq!(expanded_weight(&doc, two_levels), Some(two_levels));
            assert_eq!(expanded_weight(&doc, two_levels - 1), None);
        }
    }
    insert(&mut doc, inner, p(0.0, 0.0));
    assert_eq!(expanded_weight(&doc, 1_000_000), None);
}

/// 頂点・文字・束縛の多い定義は、図形が 1 つでも、並べた数だけ重い。
#[test]
fn heavy_contents_weigh_more_than_their_count() {
    let mut doc = Document::new();
    let points = (0..100).map(|i| p(f64::from(i), 0.0));
    let polyline = Geometry::Polyline(Polyline::new(points.collect(), false));
    let text = Geometry::Text(Text::new(p(0.0, 0.0), 2.5, "あいう"));
    let contents = vec![on(LayerId::ZERO, polyline), on(LayerId::ZERO, text)];
    let def = define(&mut doc, "重い", contents.clone());
    for i in 0..3 {
        insert(&mut doc, def, p(f64::from(i), 0.0));
    }
    let plain = 1 + (1 + 100) + (1 + 3);
    assert_eq!(expanded_weight(&doc, 1_000), Some(3 * plain));

    let binding = Binding::new(0, Slot::PolylineVx(0), crate::expr::parse("1 + 2").unwrap());
    let bindings = vec![binding; 50];
    let bind =
        SetDefinitionContents::with_bindings("TEST", def, Point2::ORIGIN, contents, bindings);
    run(&mut doc, bind);
    assert_eq!(expanded_weight(&doc, 1_000), Some(3 * (plain + 50 * 3)));
    assert_eq!(expanded_weight(&doc, 3 * (plain + 50 * 3) - 1), None);

    // 選択肢は、配置ごとに先頭から探す。1 つ増やすと、並べた数だけ重くなる。
    let weight_with = |doc: &mut Document, choices: usize| {
        let options: Vec<String> = (0..choices).map(|i| format!("{i:04}")).collect();
        let param = ParamDecl::choice("型", options).unwrap();
        run(doc, SetDefinitionParams::new("TEST", def, vec![param]));
        expanded_weight(doc, 10_000).unwrap()
    };
    let few = weight_with(&mut doc, 10);
    assert_eq!(weight_with(&mut doc, 1_010), few + 3 * 1_000);
}
