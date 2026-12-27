//! 丸め・面取りの「元の角」・部品の形・角の手前で切れた線に、寸法が付いてくること（Issue #153）。

use super::tests::{dim, drawing, follow, geoms, label, length, line, p};
use super::*;
use crate::command::{
    DefineComponent, InsertInstance, MoveEntities, ReplaceGeometries, SetBinding,
    SetDefinitionContents, SetDefinitionParams, SetInstanceOverride, StretchEntities,
};
use crate::component::{Binding, ParamDecl, Placement, Slot};
use crate::entity::Entity;
use crate::expr::{parse, Value};
use crate::geom::corner::{all_corners, between, CornerKind};
use crate::geom::{Aabb, Line, Polyline};
use crate::layer::LayerId;

const FILLET: CornerKind = CornerKind::Fillet { radius: 10.0 };
const CHAMFER: CornerKind = CornerKind::Chamfer { d1: 10.0, d2: 5.0 };

/// 100 × 60 の外形を測る寸法。下と右。
fn outline() -> [Geometry; 2] {
    let corner = p(100.0, 0.0);
    [
        length(p(0.0, 0.0), corner, p(0.0, -20.0)),
        length(corner, p(100.0, 60.0), p(120.0, 0.0)),
    ]
}

/// 右側だけを囲む範囲。
fn right_side() -> Vec<Aabb> {
    vec![Aabb::from_points([p(80.0, -5.0), p(105.0, 65.0)])]
}

fn left_by(doc: &mut Document, inner: impl Command + 'static) -> usize {
    let cmd = FollowDimensions::new(Box::new(inner));
    let left = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    left.load(Ordering::Relaxed)
}

fn labels(doc: &Document, ids: &[EntityId]) -> Vec<String> {
    ids.iter().map(|id| label(doc, *id)).collect()
}

/// 角を全部丸めた・面取りした矩形。MOVE で一緒に動き、STRETCH で実際の外形の値になる。1 回で戻る。
#[test]
fn a_rectangle_with_every_corner_cut_carries_its_dimensions() {
    // 30 は、短い辺が無くなって弧どうしがつながる大きさ。
    for kind in [FILLET, CHAMFER, CornerKind::Fillet { radius: 30.0 }] {
        let sharp = Polyline::rectangle(p(0.0, 0.0), p(100.0, 60.0));
        let cut = all_corners(&sharp, kind).unwrap();
        assert_eq!((cut.changed, cut.skipped), (4, 0), "{kind:?}");
        let (mut doc, ids) = drawing([vec![cut.first], outline().to_vec()].concat());
        let before = geoms(&doc);
        assert_eq!(dimensions_on(&doc, &ids[..1]), ids[1..], "{kind:?}");

        let by = Vec2::new(7.0, -3.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
        for (new, old) in geoms(&doc)[1..].iter().zip(outline()) {
            assert_eq!(*new, old.translated(by), "{kind:?}");
        }
        doc.undo().unwrap();
        assert_eq!(geoms(&doc), before);

        if kind != (CornerKind::Fillet { radius: 30.0 }) {
            let by = Vec2::new(50.0, 0.0);
            let cmd = StretchEntities::new("STRETCH", vec![ids[0]], right_side(), by);
            assert_eq!(left_by(&mut doc, cmd), 0);
            assert_eq!(labels(&doc, &ids[1..]), ["150", "60"], "{kind:?}");
            doc.undo().unwrap();
            assert_eq!(geoms(&doc), before);
        }
    }
}

/// 線で描いて右下の角だけを丸めた・面取りした部屋。下・右・上・左の壁と、間に挟んだもの。
fn room(kind: CornerKind) -> Vec<Geometry> {
    let (bottom, right) = (
        line(p(0.0, 0.0), p(100.0, 0.0)),
        line(p(100.0, 0.0), p(100.0, 60.0)),
    );
    let cut = between(&bottom, &right, p(50.0, 0.0), p(100.0, 30.0), kind).unwrap();
    vec![
        cut.first,
        cut.second.unwrap(),
        line(p(100.0, 60.0), p(0.0, 60.0)),
        line(p(0.0, 60.0), p(0.0, 0.0)),
        cut.bridge.unwrap(),
    ]
}

/// 線で描いた部屋の右下を丸めて右側を伸ばす。右の壁の寸法は縦のまま、値も変わらない。
#[test]
fn stretching_a_room_keeps_the_wall_beside_a_round_corner() {
    for kind in [FILLET, CHAMFER] {
        for by in [Vec2::new(50.0, 0.0), Vec2::new(-15.0, 0.0)] {
            let (mut doc, ids) = drawing([room(kind), outline().to_vec()].concat());
            let cmd = StretchEntities::new("STRETCH", ids[..5].to_vec(), right_side(), by);
            assert_eq!(left_by(&mut doc, cmd), 0, "{kind:?}");
            let wide = format!("{}", 100.0 + by.x);
            assert_eq!(labels(&doc, &ids[5..]), [&wide, "60"], "{kind:?}");
            assert_eq!(geoms(&doc)[6], outline()[1].translated(by), "{kind:?}");
        }
    }
}

/// 丸めた角のある部屋に触れた別の線の端を引いても、部屋の寸法は変わらない。
#[test]
fn a_line_touching_the_other_end_leaves_the_wall_alone() {
    let other = line(p(100.0, 60.0), p(150.0, 90.0));
    let shapes = [room(FILLET), outline().to_vec(), vec![other]].concat();
    let (mut doc, ids) = drawing(shapes);
    let pulled = line(p(110.0, 70.0), p(150.0, 90.0));
    let cmd = ReplaceGeometries::one("GRIP", ids[7], pulled);
    assert_eq!(left_by(&mut doc, cmd), 0);
    assert_eq!(geoms(&doc)[5..7], outline());
}

/// 丸めの弧だけを動かしても、2 本の辺の交点は変わらない。壁だけを引き離したら、元の角は無くなるので知らせる。
#[test]
fn a_corner_that_comes_apart_is_reported() {
    let (mut doc, ids) = drawing([room(FILLET), outline().to_vec()].concat());
    let by = Vec2::new(5.0, 5.0);
    let arc = MoveEntities::new("MOVE", vec![ids[4]], by);
    assert_eq!(left_by(&mut doc, arc), 0);
    doc.undo().unwrap();
    let wall = MoveEntities::new("MOVE", vec![ids[1]], by);
    assert_eq!(left_by(&mut doc, wall), 2);
    assert_eq!(geoms(&doc)[5..], outline());
}

/// 角を丸めた矩形の、弧の端を引く。辺が傾いて弧と折れたら、元の角は決まらない。触っていない辺の寸法は変えずに知らせる。
/// 辺を向きを変えずにずらしただけなら、弧が折れていても、外形の値になる。
#[test]
fn a_round_corner_that_bends_is_reported() {
    let sharp = Polyline::rectangle(p(0.0, 0.0), p(100.0, 60.0));
    let Geometry::Polyline(round) = all_corners(&sharp, FILLET).unwrap().first else {
        panic!("ポリラインのはず");
    };
    let at = |q: Point2| round.vertices.iter().position(|v| v.point.eq_tol(q));
    let ends = [p(100.0, 50.0), p(100.0, 10.0)].map(|q| at(q).unwrap());
    let moved = |which: &[usize], by: Vec2| {
        let mut new = round.clone();
        for i in which {
            new.vertices[*i].point = new.vertices[*i].point + by;
        }
        Geometry::Polyline(new)
    };
    let [bottom, right] = outline();
    let top = length(p(0.0, 60.0), p(100.0, 60.0), p(0.0, 80.0));
    let left = length(p(0.0, 0.0), p(0.0, 60.0), p(-20.0, 0.0));
    let old = [bottom, right, top, left];
    let shapes = [vec![Geometry::Polyline(round.clone())], old.to_vec()].concat();
    let (mut doc, ids) = drawing(shapes);
    let bent = moved(&ends[..1], Vec2::new(-6.0, 3.0));
    let cmd = ReplaceGeometries::one("GRIP", ids[0], bent);
    assert_eq!(left_by(&mut doc, cmd), 3, "左の辺の寸法には関係ない");
    assert_eq!(geoms(&doc)[1..], old);
    doc.undo().unwrap();

    let wider = moved(&ends, Vec2::new(20.0, 0.0));
    let cmd = ReplaceGeometries::one("GRIP", ids[0], wider);
    assert_eq!(left_by(&mut doc, cmd), 0);
    assert_eq!(labels(&doc, &ids[1..]), ["120", "60", "120", "60"]);
}

/// ばらばらの線と弧でも同じ。
#[test]
fn a_loose_round_corner_that_bends_is_reported() {
    let (mut doc, ids) = drawing([room(FILLET), outline().to_vec()].concat());
    let end = p(108.0, 14.0);
    let turn = |g: &Geometry, from: Point2| match g {
        Geometry::Line(l) if l.a.eq_tol(from) => line(end, l.b),
        Geometry::Line(l) => line(l.a, end),
        _ => panic!("線のはず"),
    };
    let wall = turn(&geoms(&doc)[1], p(100.0, 10.0));
    // 弧の始点は下の壁の端のまま、終点だけを動かす。
    let (from, mid) = (p(90.0, 0.0), p(104.0, 4.0));
    let arc = crate::geom::Arc::from_3_points(from, mid, end).unwrap();
    let both = vec![(ids[1], wall), (ids[4], Geometry::Arc(arc))];
    assert_eq!(left_by(&mut doc, ReplaceGeometries::new("GRIP", both)), 2);
    assert_eq!(geoms(&doc)[5..], outline());
}

/// 弧も面取りの線も挟んでいない延長の交点は、図形の点ではない。偶然そこにある寸法を引っぱらない。
#[test]
fn a_plain_extension_does_not_pull() {
    let measured = length(p(100.0, 0.0), p(100.0, 200.0), p(120.0, 0.0));
    let shapes = vec![
        line(p(0.0, 0.0), p(90.0, 0.0)),
        line(p(100.0, 10.0), p(100.0, 60.0)),
        measured.clone(),
    ];
    let (mut doc, ids) = drawing(shapes);
    let by = Vec2::new(20.0, 0.0);
    let both = MoveEntities::new("MOVE", ids[..2].to_vec(), by);
    assert_eq!(left_by(&mut doc, both), 0);
    assert_eq!(geoms(&doc)[2], measured);
}

/// 角の手前で切れた線を、頂点の側の端で引く。角度は、延ばした 2 本の新しい交点で測り直す。
#[test]
fn an_angle_follows_a_line_that_stops_short_of_the_corner() {
    let (a, b) = (p(100.0, 0.0), p(0.0, 100.0));
    let angle = dim(DimShape::Angular {
        vertex: p(0.0, 0.0),
        a,
        b,
        arc_at: p(20.0, 20.0),
    });
    let gap = p(50.0, 0.0);
    let shapes = vec![line(gap, a), line(p(0.0, 10.0), b), angle.clone()];
    let (mut doc, ids) = drawing(shapes);
    let pulled = |to| ReplaceGeometries::one("GRIP", ids[0], line(to, a));
    assert_eq!(left_by(&mut doc, pulled(p(50.0, 25.0))), 0);
    assert_eq!(label(&doc, ids[2]), "116.6°", "交点は (0, 50)");
    doc.undo().unwrap();
    // 線に沿って縮めるだけなら、角度の寸法はそのまま。
    assert_eq!(left_by(&mut doc, pulled(p(80.0, 0.0))), 0);
    assert_eq!(geoms(&doc)[2], angle);
    doc.undo().unwrap();
    // 平行になったら、交点が無いので知らせる。
    assert_eq!(left_by(&mut doc, pulled(p(100.0, 50.0))), 1);
    assert_eq!(geoms(&doc)[2], angle);
}

/// 幅を値で変えられる部品と、その幅を測る寸法。
fn part_with_a_width() -> (Document, crate::component::DefinitionId, [EntityId; 2]) {
    let mut doc = Document::new();
    let contents = [
        line(p(0.0, 0.0), p(100.0, 0.0)),
        line(p(0.0, 30.0), p(40.0, 30.0)),
    ];
    let contents = contents.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    let define = DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).unwrap();
    let def = doc.definitions().by_name("窓").unwrap();
    let width = vec![ParamDecl::number("幅", 100.0)];
    doc.apply(Box::new(SetDefinitionParams::new("PARAM", def, width)))
        .unwrap();
    let bind = Binding::new(0, Slot::LineBx, parse("幅").unwrap());
    doc.apply(Box::new(SetBinding::new("BIND", def, bind)))
        .unwrap();
    let at = Placement::at(p(10.0, 10.0));
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        at,
        LayerId::ZERO,
    )))
    .unwrap();
    let measured = length(p(10.0, 10.0), p(110.0, 10.0), p(0.0, 60.0));
    let add = crate::command::AddEntities::one("DIM", Entity::new(measured, LayerId::ZERO));
    doc.apply(Box::new(add)).unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    (doc, def, [ids[0], ids[1]])
}

/// 部品の値・定義の既定値を変えると、測っている寸法の値も変わる。1 回で両方戻る。
#[test]
fn changing_a_part_changes_its_dimension() {
    let (mut doc, def, [part, measured]) = part_with_a_width();
    let before = geoms(&doc);
    let wider = SetInstanceOverride::set("PARAM", part, "幅", Value::Number(180.0));
    assert_eq!(left_by(&mut doc, wider), 0);
    assert_eq!(label(&doc, measured), "180");
    doc.undo().unwrap();
    assert_eq!(geoms(&doc), before);

    let params = vec![ParamDecl::number("幅", 70.0)];
    let cmd = SetDefinitionParams::new("PARAM", def, params);
    assert_eq!(reshaped_by(&doc, &cmd), [part]);
    assert_eq!(left_by(&mut doc, cmd), 0);
    assert_eq!(label(&doc, measured), "70");
    doc.undo().unwrap();
    assert_eq!(geoms(&doc), before);
}

/// 中身の並びが変わる編集では、ほかの図形の点へ飛び移らない。測っていた点が無くなったら知らせる。
#[test]
fn rebuilding_a_part_never_jumps_to_another_shape() {
    for (kept, left) in [(1, 1), (0, 0)] {
        let (mut doc, def, [_, measured]) = part_with_a_width();
        let entities = doc.definitions().get(def).unwrap().entities.clone();
        let added = Entity::new(line(p(5.0, 5.0), p(6.0, 6.0)), LayerId::ZERO);
        let contents = vec![entities[kept].clone(), added];
        let cmd = SetDefinitionContents::new("EDIT", def, Point2::ORIGIN, contents);
        assert_eq!(left_by(&mut doc, cmd), left);
        assert_eq!(label(&doc, measured), "100");
    }
}

/// 部品の中の、線と弧でできた角も同じ。
#[test]
fn a_part_with_round_corners_carries_its_dimensions() {
    let mut doc = Document::new();
    let contents = room(FILLET).into_iter();
    let contents = contents.map(|g| Entity::new(g, LayerId::ZERO)).collect();
    let define = DefineComponent::new("COMPONENT", "部屋", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).unwrap();
    let def = doc.definitions().by_name("部屋").unwrap();
    let at = Placement::at(Point2::ORIGIN);
    let insert = InsertInstance::new("INSERT", def, at, LayerId::ZERO);
    doc.apply(Box::new(insert)).unwrap();
    let part: Vec<EntityId> = doc.entities().ids().collect();
    let dims = outline().map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    doc.apply(Box::new(crate::command::AddEntities::many("DIM", dims)))
        .unwrap();
    let turned = Placement::new(Point2::ORIGIN, 0.0, 2.0, false).unwrap();
    let bigger = Geometry::Instance(crate::component::Instance::new(def, turned));
    let cmd = ReplaceGeometries::one("PROPERTIES", part[0], bigger);
    assert_eq!(left_by(&mut doc, cmd), 0);
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    assert_eq!(labels(&doc, &ids[1..]), ["200", "120"]);
}

/// 線の並びが少しずつ変わっても、角の数え方は変わらない（探し方の確認）。
#[test]
fn joints_are_found_whichever_way_the_lines_run() {
    let flip = |g: &Geometry| match g {
        Geometry::Line(l) => Geometry::Line(Line::new(l.b, l.a)),
        g => g.clone(),
    };
    for kind in [FILLET, CHAMFER] {
        let shapes = room(kind);
        for turned in 0..8_u8 {
            let turn = |(i, g): (usize, &Geometry)| {
                let is_flipped = matches!(i, 0 | 1 | 4) && turned >> (i % 3) & 1 == 1;
                if is_flipped {
                    flip(g)
                } else {
                    g.clone()
                }
            };
            let shapes: Vec<Geometry> = shapes.iter().enumerate().map(turn).collect();
            let joints = Joint::among(shapes.iter().enumerate());
            // 面取りでは、面取りの線と左の壁の延長が、下の壁を挟んで交わる所なども挙がる。
            let here = joints.iter().filter(|j| j.at.eq_tol(p(100.0, 0.0)));
            assert_eq!(here.count(), 1, "{kind:?} {turned}");
        }
    }
}

/// 寸法 1 万個の図面で、つまみを引いている間に毎フレームかかる時間。
#[test]
#[ignore = "時間を測るだけ（--release で）"]
fn how_long_the_preview_takes() {
    let mut shapes = Vec::new();
    for i in 0..10_000_i32 {
        let at = Vec2::new(f64::from(i % 100), f64::from(i / 100)) * 10.0;
        let (a, b) = (Point2::ORIGIN + at, p(8.0, 0.0) + at);
        shapes.extend([line(a, b), length(a, b, p(0.0, 3.0) + at)]);
    }
    let (doc, ids) = drawing(shapes);
    let changed = [(ids[0], line(p(0.0, 0.0), p(9.0, 1.0)))];
    let start = std::time::Instant::now();
    for _ in 0..20 {
        assert_eq!(dimensions_after(&doc, &changed).len(), 1);
    }
    println!("1 回 {:?}", start.elapsed() / 20);
}
