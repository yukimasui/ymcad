//! 文字が、コマンド・コンポーネント・スナップを通しても正しいこと。公開 API だけを使う。
//!
//! 字の並びや範囲の計算は `text` の単体テストが見ている。

use std::f64::consts::{FRAC_PI_2, PI};

use cad_core::command::{
    AddEntities, CreateGroup, DefineComponent, ExplodeEntities, InsertInstance, MirrorCopyEntities,
    MirrorEntities, MoveEntities, RotateEntities, ScaleEntities, SetBinding, StretchEntities,
};
use cad_core::component::{place, resolve, unplace, Binding, Placement, Slot};
use cad_core::expr::parse;
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Aabb, Line, Point2, Vec2};
use cad_core::snap::{detect, SnapKind, SnapModes, SnapQuery, SpatialIndex};
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{AciColor, ColorSpec, Command, Document, Entity, EntityId, Geometry, LayerId, Text};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn doc_with(texts: Vec<Text>) -> (Document, Vec<EntityId>) {
    let mut doc = Document::new();
    let entities = texts
        .into_iter()
        .map(|t| Entity::new(Geometry::Text(t), LayerId::ZERO))
        .collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("追加できるはず");
    let ids = doc.entities().ids().collect();
    (doc, ids)
}

fn text_of(doc: &Document, id: EntityId) -> Text {
    match &doc.entities().get(id).expect("あるはず").geom {
        Geometry::Text(t) => t.clone(),
        other => panic!("文字のはず: {other:?}"),
    }
}

/// 図面の中身（ID・描画順・形・属性）の写し。
fn contents(doc: &Document) -> Vec<(EntityId, Entity)> {
    doc.entities()
        .iter()
        .map(|(id, e)| (id, e.clone()))
        .collect()
}

/// 角の順を気にせず、枠が同じ場所か。
fn same_place(a: &Text, b: [Point2; 4]) -> bool {
    let frame = a.frame();
    b.iter().all(|q| frame.iter().any(|p| p.eq_tol(*q)))
}

/// 位置 (10, 20)・高さ 3 の、右揃え・上揃えの 2 行の文字。
fn note() -> Text {
    Text {
        align: TextAlign::new(HAlign::Right, VAlign::Top),
        ..Text::new(p(10.0, 20.0), 3.0, "注記 A\n二行目")
    }
}

/// どの編集でも、文字の位置・向き・高さが決まりどおりになり、Undo で 1 ビットも違わずに戻る。
#[test]
fn every_edit_moves_the_text_and_undoes_exactly() {
    type Build = Box<dyn Fn(Vec<EntityId>) -> Box<dyn Command>>;
    let o = Point2::ORIGIN;
    let vertical = Line::new(p(50.0, 0.0), p(50.0, 1.0));
    let around = Aabb::new(p(9.0, 19.0), p(11.0, 21.0));
    let beside = Aabb::new(p(0.0, 0.0), p(5.0, 100.0));
    let v = Vec2::new(1.0, 2.0);
    // (名前、コマンド、期待する位置・高さ・向き)
    let edits: Vec<(&str, Build, Point2, f64, f64)> = vec![
        (
            "移動",
            Box::new(move |t| Box::new(MoveEntities::new("T", t, v))),
            p(11.0, 22.0),
            3.0,
            0.0,
        ),
        (
            "回転",
            Box::new(move |t| Box::new(RotateEntities::new("T", t, o, FRAC_PI_2))),
            p(-20.0, 10.0),
            3.0,
            FRAC_PI_2,
        ),
        (
            "尺度",
            Box::new(move |t| Box::new(ScaleEntities::new("T", t, o, 0.5))),
            p(5.0, 10.0),
            1.5,
            0.0,
        ),
        (
            "鏡像",
            Box::new(move |t| Box::new(MirrorEntities::new("T", t, vertical))),
            p(90.0, 20.0),
            3.0,
            0.0,
        ),
        (
            "引き伸ばし（位置が範囲の中）",
            Box::new(move |t| Box::new(StretchEntities::new("T", t, vec![around], v))),
            p(11.0, 22.0),
            3.0,
            0.0,
        ),
        (
            "引き伸ばし（位置が範囲の外）",
            Box::new(move |t| Box::new(StretchEntities::new("T", t, vec![beside], v))),
            p(10.0, 20.0),
            3.0,
            0.0,
        ),
    ];
    for (name, build, position, height, rotation) in edits {
        let (mut doc, ids) = doc_with(vec![note()]);
        let before = contents(&doc);
        doc.apply(build(ids.clone())).expect(name);
        let after = contents(&doc);
        let t = text_of(&doc, ids[0]);
        assert!(t.position.eq_tol(position), "{name}: {:?}", t.position);
        assert!(eq_len(t.height, height), "{name}");
        assert!(eq_angle(t.rotation, rotation), "{name}: {}", t.rotation);
        assert_eq!(t.content, note().content);
        if after != before {
            doc.undo().expect(name);
            assert_eq!(contents(&doc), before, "{name} の Undo");
            doc.redo().expect(name);
            assert_eq!(contents(&doc), after, "{name} の Redo");
        }
    }
}

/// MIRROR した文字は、鏡像の場所を占めたまま、読める向きになる。元を残しても、消しても。
#[test]
fn mirrored_texts_stay_readable() {
    let axes = [
        Line::new(p(0.0, 0.0), p(1.0, 0.0)),
        Line::new(p(0.0, 0.0), p(0.0, 1.0)),
        Line::new(p(3.0, 0.0), p(4.0, 2.0)),
    ];
    for axis in axes {
        for degrees in [0.0_f64, 45.0, 90.0, -80.0] {
            let source = Text {
                rotation: degrees.to_radians(),
                ..note()
            };
            let reflect = |q: Point2| {
                let foot = axis.point_at(axis.closest_param(q));
                foot + (foot - q)
            };
            let expected = source.frame().map(reflect);
            let (mut doc, ids) = doc_with(vec![source.clone()]);
            doc.apply(Box::new(MirrorCopyEntities::new("M", ids.clone(), axis)))
                .expect("鏡像の複写");
            let copy = doc.entities().ids().last().expect("複写");
            doc.apply(Box::new(MirrorEntities::new("M", ids.clone(), axis)))
                .expect("鏡像");
            for id in [copy, ids[0]] {
                let t = text_of(&doc, id);
                assert!(t.is_upright(), "{degrees} 度");
                assert!(same_place(&t, expected), "{degrees} 度: {t:?}");
            }
        }
    }
}

/// 反転したインスタンスの中でも、定義で読める文字は読め、わざと逆さまに置いた文字は逆さまのまま。
/// 定義へ書き戻すと元の文字になる。
#[test]
fn texts_inside_a_flipped_component_keep_their_reading_direction() {
    let upside_down = Text {
        rotation: PI,
        ..note()
    };
    let origin = p(1.0, 2.0);
    for (text, readable) in [(note(), true), (upside_down, false)] {
        for degrees in [0.0_f64, 30.0] {
            let placement = Placement::new(p(5.0, 6.0), degrees.to_radians(), 2.0, true).unwrap();
            let before = Geometry::Text(text.clone());
            let placed = place(&before, origin, placement);
            let Geometry::Text(t) = &placed else {
                panic!("文字のはず")
            };
            assert_eq!(t.is_upright(), readable, "{degrees} 度");
            assert!(eq_len(t.height, 6.0));
            // 占める場所は、線をそのまま反転したときと同じ。
            let edge = |a, b| Geometry::Line(Line::new(a, b));
            let [bl, br, tr, tl] = text.frame();
            let corners =
                [edge(bl, br), edge(tr, tl)].map(|g| match place(&g, origin, placement) {
                    Geometry::Line(l) => [l.a, l.b],
                    _ => unreachable!(),
                });
            let corners = [corners[0][0], corners[0][1], corners[1][0], corners[1][1]];
            assert!(same_place(t, corners), "{degrees} 度");

            let Geometry::Text(back) = unplace(&placed, origin, placement) else {
                panic!("文字のはず")
            };
            assert!(back.position.eq_tol(text.position) && back.align == text.align);
            assert!(eq_angle(back.rotation, text.rotation) && eq_len(back.height, text.height));
        }
    }
}

/// コンポーネントの式で、文字の位置・高さ・角度を決められる。
#[test]
fn bindings_drive_the_text() {
    let mut doc = Document::new();
    let label = Entity::new(Geometry::Text(note()), LayerId::ZERO);
    doc.apply(Box::new(DefineComponent::new(
        "C",
        "名札",
        Point2::ORIGIN,
        vec![label],
    )))
    .unwrap();
    let def = doc.definitions().by_name("名札").unwrap();
    for (slot, expr) in [
        (Slot::TextX, "4"),
        (Slot::TextY, "5"),
        (Slot::TextHeight, "2 * 3"),
        (Slot::TextRotation, "90"),
    ] {
        let binding = Binding::new(0, slot, parse(expr).unwrap());
        doc.apply(Box::new(SetBinding::new("BIND", def, binding)))
            .unwrap();
    }
    let at = Placement::at(p(100.0, 0.0));
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        at,
        LayerId::ZERO,
    )))
    .unwrap();
    let id = doc.entities().ids().last().unwrap();
    let Geometry::Instance(inst) = &doc.entities().get(id).unwrap().geom else {
        panic!("配置のはず")
    };
    let shown = resolve(inst, doc.definitions());
    let [Geometry::Text(t)] = &shown[..] else {
        panic!("文字 1 つのはず: {shown:?}")
    };
    assert!(t.position.eq_tol(p(104.0, 5.0)) && eq_len(t.height, 6.0));
    assert!(eq_angle(t.rotation, FRAC_PI_2));
}

/// EXPLODE は、字の線を元のレイヤ・色・グループのポリラインにする。Undo で文字に戻る。
#[test]
fn exploding_turns_the_letters_into_polylines() {
    let mut doc = Document::new();
    let mut red = Entity::new(Geometry::Text(note()), LayerId::ZERO);
    red.color = ColorSpec::Aci(AciColor(3));
    doc.apply(Box::new(AddEntities::many("TEST", vec![red.clone(), red])))
        .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "G", ids.clone())))
        .unwrap();
    let before = contents(&doc);
    let strokes = note().strokes();
    doc.apply(Box::new(ExplodeEntities::new("EXPLODE", vec![ids[0]])))
        .unwrap();
    let parts: Vec<Entity> = doc
        .entities()
        .iter()
        .filter(|(id, _)| *id != ids[1])
        .map(|(_, e)| e.clone())
        .collect();
    assert_eq!(parts.len(), strokes.len());
    for (part, stroke) in parts.iter().zip(&strokes) {
        let Geometry::Polyline(line) = &part.geom else {
            panic!("ポリラインのはず")
        };
        assert!(!line.closed && line.points().eq(stroke.iter().copied()));
        assert_eq!(part.group, before[0].1.group);
        assert_eq!(part.color, ColorSpec::Aci(AciColor(3)));
    }
    doc.undo().unwrap();
    assert_eq!(contents(&doc), before);
}

/// スナップは、文字の位置だけに付く。
#[test]
fn only_the_anchor_snaps() {
    let (doc, _) = doc_with(vec![note()]);
    let index = SpatialIndex::build(&doc);
    let at = |cursor: Point2| -> Vec<_> {
        let query = SnapQuery {
            cursor,
            radius: 1.0,
            modes: SnapModes::all(),
            from: Some(p(0.0, 0.0).into()),
        };
        let found = detect(&doc, &index, &query).into_iter();
        found.map(|s| (s.kind, s.point)).collect()
    };
    assert_eq!(at(p(10.3, 20.2)), [(SnapKind::Insertion, p(10.0, 20.0))]);
    let far_from_the_anchor = note().strokes()[0][1];
    assert_eq!(at(far_from_the_anchor), []);
}
