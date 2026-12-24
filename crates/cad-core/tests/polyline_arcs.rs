//! ポリラインの円弧の区間が、コマンド・コンポーネント・スナップを通しても正しいこと。
//!
//! 1 つずつの計算は `geom` の単体テストが見ている。ここでは公開 API だけを使い、
//! 図面に置いた形が操作のあとでどこを通るかを、手で計算した点で確かめる。

use std::f64::consts::{FRAC_PI_2, PI};

use cad_core::command::{
    AddEntities, CopyEntities, DefineComponent, DeleteEntities, ExplodeEntities, InsertInstance,
    MirrorCopyEntities, MirrorEntities, MoveEntities, ReplaceGeometries, RotateCopyEntities,
    RotateEntities, ScaleCopyEntities, ScaleEntities, SetBinding, SetDefinitionParams,
    SetInstanceOverride, StretchEntities,
};
use cad_core::component::{resolve, Binding, ParamDecl, Placement, Slot};
use cad_core::expr::{parse, Value};
use cad_core::geom::{Aabb, Line, Point2, PolyVertex, Polyline, Segment, Vec2};
use cad_core::snap::{detect, SnapKind, SnapModes, SnapQuery, SpatialIndex};
use cad_core::{Command, Document, Entity, EntityId, Geometry, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn bent(vertices: &[(f64, f64, f64)], closed: bool) -> Geometry {
    Geometry::Polyline(Polyline::with_bulges(
        vertices
            .iter()
            .map(|&(x, y, bulge)| PolyVertex::new(p(x, y), bulge))
            .collect(),
        closed,
    ))
}

/// 長穴。右の半円は (12, 2) を、左の半円は (-2, 2) を通る。
fn slot() -> Geometry {
    bent(
        &[
            (0.0, 0.0, 0.0),
            (10.0, 0.0, 1.0),
            (10.0, 4.0, 0.0),
            (0.0, 4.0, 1.0),
        ],
        true,
    )
}

fn entity(geom: Geometry) -> Entity {
    Entity::new(geom, LayerId::ZERO)
}

fn doc_with(geoms: Vec<Geometry>) -> Document {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(entity).collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("追加できるはず");
    doc
}

/// 図面の中身（ID・描画順・形・属性）の写し。
fn contents(doc: &Document) -> Vec<(EntityId, Entity)> {
    doc.entities()
        .iter()
        .map(|(id, e)| (id, e.clone()))
        .collect()
}

/// 図形だけの写し。複写や分解の Redo は図形を新しい ID で作り直すので、ID は比べない。
fn shapes(doc: &Document) -> Vec<Entity> {
    contents(doc).into_iter().map(|(_, e)| e).collect()
}

/// 円弧の区間の中点の一覧。
fn arc_middles(geom: &Geometry) -> Vec<Point2> {
    let Geometry::Polyline(poly) = geom else {
        panic!("ポリラインのはず: {geom:?}")
    };
    poly.segments()
        .filter_map(|s| match s {
            Segment::Arc(a) => Some(a.midpoint()),
            Segment::Line(_) => None,
        })
        .collect()
}

fn assert_points(actual: &[Point2], expected: &[Point2], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: {actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!(a.eq_tol(*e), "{what}: {a:?} != {e:?}");
    }
}

// ---- 編集と Undo / Redo --------------------------------------------------------

/// どの編集でも弧が正しい側へふくらみ、Undo で 1 ビットも違わずに戻り、Redo で同じ結果になる。
#[test]
fn every_edit_moves_the_arcs_and_undoes_exactly() {
    let axis = Line::new(p(20.0, 0.0), p(20.0, 1.0));
    let upper = Aabb::new(p(-1.0, 3.0), p(11.0, 5.0));
    let o = Point2::ORIGIN;
    // (名前、対象から作るコマンド、最後の図形の半円の中点。右・左の順)
    type Build = Box<dyn Fn(Vec<EntityId>) -> Box<dyn Command>>;
    let edits: Vec<(&str, Build, [Point2; 2])> = vec![
        (
            "移動",
            Box::new(|t| Box::new(MoveEntities::new("T", t, Vec2::new(1.0, 2.0)))),
            [p(13.0, 4.0), p(-1.0, 4.0)],
        ),
        (
            "複写",
            Box::new(|t| Box::new(CopyEntities::new("T", t, Vec2::new(1.0, 2.0)))),
            [p(13.0, 4.0), p(-1.0, 4.0)],
        ),
        (
            "回転",
            Box::new(move |t| Box::new(RotateEntities::new("T", t, o, FRAC_PI_2))),
            [p(-2.0, 12.0), p(-2.0, -2.0)],
        ),
        (
            "回転して複写",
            Box::new(move |t| Box::new(RotateCopyEntities::new("T", t, o, PI))),
            [p(-12.0, -2.0), p(2.0, -2.0)],
        ),
        (
            "尺度",
            Box::new(move |t| Box::new(ScaleEntities::new("T", t, o, 0.5))),
            [p(6.0, 1.0), p(-1.0, 1.0)],
        ),
        (
            "尺度をかけて複写",
            Box::new(move |t| Box::new(ScaleCopyEntities::new("T", t, o, 3.0))),
            [p(36.0, 6.0), p(-6.0, 6.0)],
        ),
        (
            "鏡像",
            Box::new(move |t| Box::new(MirrorEntities::new("T", t, axis))),
            [p(28.0, 2.0), p(42.0, 2.0)],
        ),
        (
            "鏡像を複写",
            Box::new(move |t| Box::new(MirrorCopyEntities::new("T", t, axis))),
            [p(28.0, 2.0), p(42.0, 2.0)],
        ),
        (
            // 上の 2 頂点を 4 上げる。半円は直径 8 に育つ。
            "引き伸ばし",
            Box::new(move |t| {
                Box::new(StretchEntities::new(
                    "T",
                    t,
                    vec![upper],
                    Vec2::new(0.0, 4.0),
                ))
            }),
            [p(14.0, 4.0), p(-4.0, 4.0)],
        ),
        (
            // 右の半円を、時計回りの浅い弧へ替える（弧の高さ 2 × 0.5 = 1）。
            "形の置き換え",
            Box::new(|t| {
                let Geometry::Polyline(mut poly) = slot() else {
                    unreachable!()
                };
                poly.vertices[1].bulge = -0.5;
                Box::new(ReplaceGeometries::one("T", t[0], Geometry::Polyline(poly)))
            }),
            [p(9.0, 2.0), p(-2.0, 2.0)],
        ),
    ];
    for (what, build, middles) in edits {
        let mut doc = doc_with(vec![slot()]);
        let before = contents(&doc);
        doc.apply(build(vec![before[0].0]))
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let after = shapes(&doc);
        let last = after.last().expect("あるはず");
        assert_points(&arc_middles(&last.geom), &middles, what);

        doc.undo().expect("戻せるはず");
        assert_eq!(contents(&doc), before, "{what}: Undo");
        doc.redo().expect("やり直せるはず");
        assert_eq!(shapes(&doc), after, "{what}: Redo");
    }
}

/// 分解と削除も、円弧の区間ごと元へ戻る。
#[test]
fn exploding_and_deleting_undo_exactly() {
    for explode in [true, false] {
        let mut doc = doc_with(vec![slot()]);
        let before = contents(&doc);
        let targets = vec![before[0].0];
        if explode {
            doc.apply(Box::new(ExplodeEntities::new("T", targets)))
        } else {
            doc.apply(Box::new(DeleteEntities::new("T", targets)))
        }
        .expect("できるはず");
        let after = shapes(&doc);
        let arcs = after
            .iter()
            .filter(|e| matches!(e.geom, Geometry::Arc(_)))
            .count();
        let expected = if explode { (4, 2) } else { (0, 0) };
        assert_eq!((after.len(), arcs), expected);

        doc.undo().expect("戻せるはず");
        assert_eq!(contents(&doc), before);
        doc.redo().expect("やり直せるはず");
        assert_eq!(shapes(&doc), after);
    }
}

/// 閉じる・開くの切り替え。頂点 2 つでも、ふくらみがあれば閉じられる。
#[test]
fn closing_and_opening_through_a_replacement() {
    let half = [(-3.0, 0.0, 1.0), (3.0, 0.0, 0.0)];
    let mut doc = doc_with(vec![bent(&half, false)]);
    let id = contents(&doc)[0].0;
    let Geometry::Polyline(open) = bent(&half, false) else {
        unreachable!()
    };
    doc.apply(Box::new(ReplaceGeometries::one(
        "T",
        id,
        Geometry::Polyline(open.clone().with_closed(true)),
    )))
    .expect("半円を閉じられるはず");

    // 直線だけの 2 頂点は、行って戻るだけの線になるので閉じられない（今までどおり）。
    let mut doc = doc_with(vec![bent(&[(-3.0, 0.0, 0.0), (3.0, 0.0, 0.0)], false)]);
    let id = contents(&doc)[0].0;
    let straight = Polyline::new(vec![p(-3.0, 0.0), p(3.0, 0.0)], true);
    assert!(doc
        .apply(Box::new(ReplaceGeometries::one(
            "T",
            id,
            Geometry::Polyline(straight),
        )))
        .is_err());
}

// ---- コンポーネントの中 ---------------------------------------------------------

/// 長穴の定義を 1 つ作り、`placement` に置いた図面。
fn doc_with_slot_component(placement: Placement) -> Document {
    let mut doc = Document::new();
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "長穴",
        Point2::ORIGIN,
        vec![entity(slot())],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("長穴").expect("あるはず");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        placement,
        LayerId::ZERO,
    )))
    .expect("配置");
    doc
}

/// 反転・回転・尺度をかけた配置の中でも、見えている弧の上で選べてスナップできる。
#[test]
fn arcs_inside_a_flipped_component_are_hit_and_snapped() {
    // 反転は回転の前にかかる（x が反転）。続けて 90 度回し、2 倍して (100, 0) へ置く。
    let placement = Placement::new(p(100.0, 0.0), FRAC_PI_2, 2.0, true).expect("配置");
    let doc = doc_with_slot_component(placement);
    let (_, instance) = &contents(&doc)[0];
    let Geometry::Instance(inst) = &instance.geom else {
        panic!("インスタンスのはず")
    };
    let shape = &resolve(inst, doc.definitions())[0];
    // どの向きに置かれたかは、配置の決まりを通して求める（右の半円の中点と中心）。
    let to_world = |q: Point2| {
        let probe = Geometry::Line(Line::new(q, q + Vec2::X));
        let Geometry::Line(l) = cad_core::component::place(&probe, Point2::ORIGIN, inst.placement)
        else {
            unreachable!()
        };
        l.a
    };
    let (middle, center) = (to_world(p(12.0, 2.0)), to_world(p(10.0, 2.0)));
    assert!(middle.dist(center) > 3.9, "弧の半径は 4 のはず");
    assert!(arc_middles(shape).iter().any(|m| m.eq_tol(middle)));
    assert!(instance.geom.dist_to(doc.definitions(), middle) < 0.001);
    // 弦の中点は弧から離れている。
    assert!(instance.geom.dist_to(doc.definitions(), center) > 3.9);

    let index = SpatialIndex::build(&doc);
    let find = |cursor: Point2, kind: SnapKind| {
        let query = SnapQuery {
            cursor,
            radius: 0.5,
            modes: SnapModes::all(),
            from: None,
        };
        detect(&doc, &index, &query)
            .into_iter()
            .find(|c| c.kind == kind)
            .map(|c| c.point)
    };
    let near = |q: Point2| q + Vec2::new(0.1, -0.1);
    for (at, kind) in [
        (middle, SnapKind::Midpoint),
        (center, SnapKind::Center),
        (to_world(p(10.0, 4.0)), SnapKind::Endpoint),
    ] {
        let found = find(near(at), kind).unwrap_or_else(|| panic!("{kind:?} が無い"));
        assert!(found.eq_tol(at), "{kind:?}: {found:?} != {at:?}");
    }
    let on_arc = find(near(middle), SnapKind::Nearest).expect("最近点");
    assert!(instance.geom.dist_to(doc.definitions(), on_arc) < 0.001);
}

/// 束縛した頂点が隣の頂点に重なって弧がつぶれても、落ちずに残りを描ける。
#[test]
fn a_bound_vertex_may_collapse_an_arc() {
    let mut doc = Document::new();
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "扉",
        Point2::ORIGIN,
        vec![entity(bent(
            &[(0.0, 0.0, 1.0), (4.0, 0.0, 0.0), (0.0, 5.0, 0.5)],
            true,
        ))],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("扉").expect("あるはず");
    doc.apply(Box::new(SetDefinitionParams::new(
        "PARAM",
        def,
        vec![ParamDecl::number("幅", 4.0)],
    )))
    .expect("宣言");
    doc.apply(Box::new(SetBinding::new(
        "BIND",
        def,
        Binding::new(0, Slot::PolylineVx(1), parse("幅").expect("解析")),
    )))
    .expect("束縛");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::at(Point2::ORIGIN),
        LayerId::ZERO,
    )))
    .expect("配置");
    let id = contents(&doc)[0].0;

    // 幅を変えると、ふくらみはそのままで弧が育つ。弧の中点は弦の中点から半径ぶん下。
    for (width, middles) in [
        (4.0, 2),
        (10.0, 2),
        (0.0, 1), // 先頭の弧がつぶれ、閉じる区間の弧だけが残る。
        (-6.0, 2),
    ] {
        doc.apply(Box::new(SetInstanceOverride::set(
            "PARAM",
            id,
            "幅",
            Value::Number(width),
        )))
        .expect("上書き");
        let instance = &contents(&doc)[0].1.geom;
        let Geometry::Instance(inst) = instance else {
            panic!("インスタンスのはず")
        };
        let shape = &resolve(inst, doc.definitions())[0];
        let found = arc_middles(shape);
        assert_eq!(found.len(), middles, "幅 {width}: {found:?}");
        if middles == 2 {
            assert!(
                found[0].eq_tol(p(width / 2.0, -width / 2.0)),
                "幅 {width}: {:?}",
                found[0]
            );
        }

        // 描く・選ぶ・拾うに使う計算が、有限の値を返す。
        let defs = doc.definitions();
        let bounds = instance.bbox(defs);
        assert!(bounds.min.x.is_finite() && bounds.max.y.is_finite());
        assert!(instance.dist_to(defs, p(1.0, 1.0)).is_finite());
        let index = SpatialIndex::build(&doc);
        let query = SnapQuery {
            cursor: Point2::ORIGIN,
            radius: 50.0,
            modes: SnapModes::all(),
            from: Some(p(3.0, 3.0)),
        };
        assert!(detect(&doc, &index, &query)
            .iter()
            .all(|c| c.point.x.is_finite() && c.point.y.is_finite()));
    }
}
