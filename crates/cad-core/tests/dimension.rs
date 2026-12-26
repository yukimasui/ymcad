//! 寸法が、コマンド・コンポーネント・保存・スナップを通しても正しいこと。公開 API だけを使う。
//!
//! 値の書き方や線の並びは `dimension` の単体テストが見ている。

use std::f64::consts::{FRAC_PI_2, PI};

use cad_core::command::{
    AddEntities, CreateGroup, DefineComponent, ExplodeEntities, InsertInstance, MirrorEntities,
    MoveEntities, RotateEntities, ScaleEntities, StretchEntities,
};
use cad_core::component::{place, resolve, unplace, Placement};
use cad_core::dimension::{ArrowShape, TextPlace};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Aabb, Line, Point2, Vec2};
use cad_core::native::{read, write};
use cad_core::snap::{detect, SnapKind, SnapModes, SnapQuery, SpatialIndex};
use cad_core::{
    AciColor, CadError, ColorSpec, Command, DimShape, DimStyle, Dimension, Document, Entity,
    EntityId, Geometry, LayerId,
};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn geometry(d: Dimension) -> Geometry {
    Geometry::Dimension(Box::new(d))
}

/// (10, 20) から (50, 50) まで。長さ 50 の斜めの線を、水平・垂直・平行に測る 3 つと、半径・直径・角度。
fn every_kind() -> Vec<Dimension> {
    let (a, b) = (p(10.0, 20.0), p(50.0, 50.0));
    let (center, on) = (p(100.0, 0.0), p(106.0, 8.0));
    let linear = |angle, line_at| DimShape::Linear {
        a,
        b,
        angle,
        line_at,
    };
    let shapes = [
        linear(None, p(10.0, 32.5)),
        linear(Some(0.0), p(30.0, 60.0)),
        linear(Some(FRAC_PI_2), p(60.0, 30.0)),
        DimShape::Radius { center, on },
        DimShape::Diameter { center, on },
        DimShape::Angular {
            vertex: p(0.0, -50.0),
            a: p(20.0, -50.0),
            b: p(0.0, -30.0),
            arc_at: p(20.0, -30.0),
        },
    ];
    shapes
        .map(|shape| Dimension::new(shape, DimStyle::default()))
        .to_vec()
}

fn doc_with(dims: Vec<Dimension>) -> (Document, Vec<EntityId>) {
    let mut doc = Document::new();
    let entities = dims
        .into_iter()
        .map(|d| Entity {
            color: ColorSpec::Aci(AciColor(3)),
            ..Entity::new(geometry(d), LayerId::ZERO)
        })
        .collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("追加できるはず");
    let ids = doc.entities().ids().collect();
    (doc, ids)
}

fn dimension_of(geom: &Geometry) -> &Dimension {
    match geom {
        Geometry::Dimension(d) => d,
        other => panic!("寸法のはず: {other:?}"),
    }
}

/// 図面の中身（ID・描画順・形・属性）の写し。
fn contents(doc: &Document) -> Vec<(EntityId, Entity)> {
    doc.entities()
        .iter()
        .map(|(id, e)| (id, e.clone()))
        .collect()
}

fn labels(doc: &Document) -> Vec<String> {
    doc.entities()
        .iter()
        .map(|(_, e)| dimension_of(&e.geom).label())
        .collect()
}

/// どの編集でも値と読む向きが正しく、Undo で 1 ビットも違わずに戻り、Redo で同じになる。
#[test]
fn every_edit_keeps_the_value_right_and_undoes_exactly() {
    type Build = Box<dyn Fn(Vec<EntityId>) -> Box<dyn Command>>;
    let o = Point2::ORIGIN;
    let axis = Line::new(p(5.0, 0.0), p(20.0, 7.0));
    let end = Aabb::new(p(49.0, 49.0), p(51.0, 51.0));
    let same = ["50", "40", "30", "R10", "φ20", "90°"];
    let edits: Vec<(&str, Build, [&str; 6])> = vec![
        (
            "移動",
            Box::new(|t| Box::new(MoveEntities::new("T", t, Vec2::new(1.0e4, -3.0)))),
            same,
        ),
        (
            "回転",
            Box::new(move |t| Box::new(RotateEntities::new("T", t, o, 2.5))),
            same,
        ),
        (
            "180 度",
            Box::new(move |t| Box::new(RotateEntities::new("T", t, o, PI))),
            same,
        ),
        (
            "鏡像",
            Box::new(move |t| Box::new(MirrorEntities::new("T", t, axis))),
            same,
        ),
        (
            "尺度",
            Box::new(move |t| Box::new(ScaleEntities::new("T", t, o, 2.0))),
            ["100", "80", "60", "R20", "φ40", "90°"],
        ),
        (
            "伸ばす",
            Box::new(move |t| {
                Box::new(StretchEntities::new(
                    "T",
                    t,
                    vec![end],
                    Vec2::new(20.0, 50.0),
                ))
            }),
            ["100", "60", "80", "R10", "φ20", "90°"],
        ),
    ];
    for (name, build, expected) in edits {
        let (mut doc, ids) = doc_with(every_kind());
        let before = contents(&doc);
        doc.apply(build(ids)).expect(name);
        let after = contents(&doc);
        assert_eq!(labels(&doc), expected, "{name}");
        for (_, e) in &after {
            let text = dimension_of(&e.geom).parts().text;
            assert!(text.is_upright(), "{name}");
            assert!(eq_len(text.height, 2.5), "{name}");
        }
        doc.undo().expect("戻せる");
        assert_eq!(contents(&doc), before, "{name}");
        doc.redo().expect("やり直せる");
        assert_eq!(contents(&doc), after, "{name}");
    }
}

/// 全種類の寸法を、グループにも、コンポーネントの中にも入れた図面。
fn full_doc() -> Document {
    let mut dims = every_kind();
    dims[0].text = Some("4-<>\n“現場” 合わせ".to_owned());
    dims[1].text_at = Some(p(1.0 / 3.0, 61.0));
    dims[2].style = DimStyle {
        text_height: 1.0 / 3.0,
        arrow_size: 0.7,
        ext_offset: 0.0,
        ext_overrun: 1.0 / 7.0,
        text_gap: 0.9,
        text_place: TextPlace::Between,
        scale: 100.0,
        decimals: 3,
        angle_decimals: 0,
        trim_zeros: false,
        thousands: true,
        measure_factor: 0.1,
        arrow: ArrowShape::Oblique,
    };
    for (d, arrow) in
        dims[3..]
            .iter_mut()
            .zip([ArrowShape::Open, ArrowShape::Dot, ArrowShape::None])
    {
        d.style.arrow = arrow;
    }
    let (mut doc, ids) = doc_with(dims.clone());
    doc.apply(Box::new(CreateGroup::new(
        "GROUP",
        "寸法",
        ids[..2].to_vec(),
    )))
    .expect("グループ");
    let inner = dims
        .into_iter()
        .map(|d| Entity::new(geometry(d), LayerId::ZERO));
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "部品",
        p(1.0, 2.0),
        inner.collect(),
    )))
    .expect("定義");
    let def = doc.definitions().by_name("部品").expect("あるはず");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::new(p(300.0, 0.0), 0.5, 2.0, true).expect("配置"),
        LayerId::ZERO,
    )))
    .expect("配置");
    doc
}

#[test]
fn dimensions_survive_a_round_trip() {
    let doc = full_doc();
    let bytes = write::write_to_bytes(&doc);
    let loaded = read::read_from_bytes(&bytes).expect("読める");
    assert_eq!(contents(&doc), contents(&loaded));
    let definitions = |doc: &Document| -> Vec<Vec<Entity>> {
        let all = doc.definitions().iter();
        all.map(|(_, d)| d.entities.clone()).collect()
    };
    assert_eq!(definitions(&doc), definitions(&loaded));
    assert_eq!(bytes, write::write_to_bytes(&loaded));

    // 途中で切れたファイルは、どこで切れても断る。
    for n in 0..bytes.len() {
        assert!(read::read_from_bytes(&bytes[..n]).is_err(), "{n} バイト");
    }
}

/// 寸法の並び。`tools/validate_ymc.py` もこの並びを読む。
#[test]
fn dimensions_are_written_in_the_documented_layout() {
    let shape = DimShape::Linear {
        a: p(1.0, 2.0),
        b: p(3.0, 4.0),
        angle: Some(0.5),
        line_at: p(5.0, 6.0),
    };
    let mut d = Dimension::new(shape, DimStyle::default());
    d.text = Some("φ<>".to_owned());
    d.text_at = Some(p(7.0, 8.0));
    let (doc, _) = doc_with(vec![d]);

    let mut expected = vec![8, 0];
    let numbers = |out: &mut Vec<u8>, list: &[f64]| {
        list.iter()
            .for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    };
    numbers(&mut expected, &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    expected.push(1);
    numbers(&mut expected, &[0.5]);
    expected.push(1);
    expected.extend_from_slice(&4u32.to_le_bytes());
    expected.extend_from_slice("φ<>".as_bytes());
    expected.push(1);
    numbers(&mut expected, &[7.0, 8.0]);
    numbers(&mut expected, &[2.5, 2.5, 1.0, 1.5, 0.6, 1.0, 1.0]);
    expected.extend_from_slice(&[0, 2, 1, 1]);
    let bytes = write::write_to_bytes(&doc);
    let is_there = bytes.windows(expected.len()).any(|w| w == expected);
    assert!(is_there, "{bytes:?}");

    // v5 と書いてあるのに寸法がある・知らない矢印は断る。
    let at = bytes
        .windows(expected.len())
        .position(|w| w == expected)
        .expect("ある");
    let cases: [(usize, u8, &str); 3] = [
        (8, 5, "未知の図形種別"),
        (at + 1, 9, "未知の寸法の種類"),
        (at + expected.len() - 4, 5, "未知の寸法の矢印"),
    ];
    for (at, new, why) in cases {
        let mut broken = bytes.clone();
        broken[at] = new;
        match read::read_from_bytes(&broken).expect_err(why) {
            CadError::Format { message, .. } => assert!(message.contains(why), "{message}"),
            other => panic!("形式エラーのはず: {other:?}"),
        }
    }
}

/// 図形を伸ばして測る点が重なった寸法は、値 0 のまま保存でき、開き直せる。
#[test]
fn a_collapsed_dimension_can_still_be_saved_and_opened() {
    let (mut doc, ids) = doc_with(every_kind()[..1].to_vec());
    let around = Aabb::new(p(49.0, 49.0), p(51.0, 51.0));
    let to_start = Vec2::new(-40.0, -30.0);
    let stretch = StretchEntities::new("T", ids, vec![around], to_start);
    doc.apply(Box::new(stretch)).expect("伸ばせる");
    assert_eq!(labels(&doc), ["0"]);
    let loaded = read::read_from_bytes(&write::write_to_bytes(&doc)).expect("読める");
    assert_eq!(contents(&doc), contents(&loaded));
}

/// 倍率つきで置いたコンポーネントの中の寸法は、置いた大きさの値を出し、字の大きさは変わらない。
/// 中身の編集で書き戻しても、元に戻る。
#[test]
fn a_dimension_inside_a_component_measures_the_placed_size() {
    let placement = Placement::new(p(5.0, 6.0), 1.0, 2.0, true).expect("配置");
    for (d, value) in every_kind()
        .into_iter()
        .zip(["100", "80", "60", "R20", "φ40", "90°"])
    {
        let original = geometry(d);
        let placed = place(&original, p(1.0, 1.0), placement);
        let seen = dimension_of(&placed);
        assert_eq!(seen.label(), value);
        assert!(seen.parts().text.is_upright());
        assert!(eq_len(seen.parts().text.height, 2.5));
        let back = unplace(&placed, p(1.0, 1.0), placement);
        let (back, original) = (dimension_of(&back).parts(), dimension_of(&original).parts());
        assert!(back.text.position.eq_tol(original.text.position));
        assert_eq!(back.lines.len(), original.lines.len());
        for (l, m) in back.lines.iter().zip(&original.lines) {
            assert!(l.a.eq_tol(m.a) && l.b.eq_tol(m.b), "{l:?} {m:?}");
        }
    }
    let doc = full_doc();
    let placed = doc.entities().iter().find_map(|(_, e)| match &e.geom {
        Geometry::Instance(i) => Some(resolve(i, doc.definitions())),
        _ => None,
    });
    assert_eq!(dimension_of(&placed.expect("ある")[4]).label(), "φ40");
}

/// 分解すると、線・円弧・矢印の輪郭・文字になり、レイヤ・色・グループを引き継ぐ。
#[test]
fn exploding_leaves_the_same_picture_in_plain_shapes() {
    let (mut doc, ids) = doc_with(every_kind());
    let mut parts = 0;
    for (_, e) in doc.entities().iter() {
        let p = dimension_of(&e.geom).parts();
        parts += p.lines.len() + p.arcs.len() + p.fills.len() + 1;
    }
    doc.apply(Box::new(CreateGroup::new("GROUP", "寸法", ids.clone())))
        .expect("グループ");
    let group = doc.entities().get(ids[0]).expect("ある").group;
    let before = doc.bbox();
    doc.apply(Box::new(ExplodeEntities::new("EXPLODE", ids)))
        .expect("分解できる");
    assert_eq!(doc.entities().iter().count(), parts);
    let after = doc.bbox();
    assert!(before.min.eq_tol(after.min) && before.max.eq_tol(after.max));
    let mut texts = 0;
    for (_, e) in doc.entities().iter() {
        assert_eq!(e.color, ColorSpec::Aci(AciColor(3)));
        assert!(group.is_some() && e.group == group);
        assert!(!matches!(e.geom, Geometry::Dimension(_)));
        texts += usize::from(matches!(e.geom, Geometry::Text(_)));
    }
    assert_eq!(texts, 6);
}

/// 測る点と寸法線の端に止まる。
#[test]
fn snaps_stop_on_the_measured_points_and_the_line_ends() {
    let (doc, _) = doc_with(every_kind()[1..2].to_vec());
    let index = SpatialIndex::build(&doc);
    for target in [p(10.0, 20.0), p(50.0, 50.0), p(10.0, 60.0), p(50.0, 60.0)] {
        let query = SnapQuery {
            cursor: target + Vec2::new(0.1, -0.1),
            radius: 1.0,
            modes: SnapModes::all(),
            from: None,
        };
        let found = detect(&doc, &index, &query);
        let hit = found
            .iter()
            .any(|c| c.kind == SnapKind::Endpoint && c.point.eq_tol(target));
        assert!(hit, "{target:?}: {found:?}");
    }
}

/// 外から指す直径の、反対側の端にも止まる（線も字も無い所なので、図形の範囲だけでは拾えない）。
#[test]
fn snaps_reach_the_far_end_of_an_outside_diameter() {
    let shape = DimShape::Diameter {
        center: p(0.0, 0.0),
        on: p(3.0, 0.0),
    };
    let mut d = Dimension::new(shape, DimStyle::default());
    d.text_at = Some(p(20.0, 0.0));
    let far = p(-3.0, 0.0);
    assert!(!d.bbox().contains(far));
    let (doc, _) = doc_with(vec![d]);
    let query = SnapQuery {
        cursor: far + Vec2::new(-0.1, 0.1),
        radius: 0.5,
        modes: SnapModes::all(),
        from: None,
    };
    let found = detect(&doc, &SpatialIndex::build(&doc), &query);
    assert!(found.iter().any(|c| c.point.eq_tol(far)), "{found:?}");
}
