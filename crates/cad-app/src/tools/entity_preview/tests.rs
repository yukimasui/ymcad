//! `entity_preview` のテスト（GPU なし）。
//!
//! いちばん大事なのは「プレビュー == クリックの結果」。プレビューを計算してから、同じ所を実際に
//! クリックし（なぞり）、残った形・伸びた形と照合する。相手には、インスタンス・作図線・非表示・ロックの
//! レイヤを混ぜる（相手の条件がずれると、どこかで結果が食い違って落ちる）。

use std::f64::consts::PI;

use cad_core::command::{
    AddEntities, AddLayer, DefineComponent, InsertInstance, Picked, SetLayerProperties,
};
use cad_core::component::Placement;
use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Segment, Vec2, Xline};
use cad_core::layer::AciColor;
use cad_core::{Document, Entity, EntityId, Geometry, LayerId};

use super::*;
use crate::selection::Picker;
use crate::session::{ClickTarget, Session};
use crate::test_util::Lcg;
use crate::trace::Trace;

fn seg(x0: f64, y0: f64, x1: f64, y1: f64) -> Line {
    Line::new(Point2::new(x0, y0), Point2::new(x1, y1))
}

fn add(doc: &mut Document, geoms: Vec<(Geometry, LayerId)>) -> Vec<EntityId> {
    let before: Vec<EntityId> = doc.entities().ids().collect();
    let entities = geoms
        .into_iter()
        .map(|(g, layer)| Entity::new(g, layer))
        .collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("追加できるはず");
    new_ids(doc, &before)
}

fn new_ids(doc: &Document, before: &[EntityId]) -> Vec<EntityId> {
    doc.entities()
        .ids()
        .filter(|id| !before.contains(id))
        .collect()
}

fn add_layer(doc: &mut Document, name: &str) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name, AciColor::WHITE)))
        .expect("レイヤを足せるはず");
    doc.layers().by_name(name).expect("足したはず")
}

/// `command`（"TRIM" / "EXTEND"）を実行中の `Session` で、`id` を `at` でクリックしたときのプレビュー。
fn preview(
    command: &str,
    doc: &mut Document,
    boundaries: &mut Boundaries,
    id: EntityId,
    at: Point2,
) -> Option<EntityPreview> {
    let mut s = Session::new();
    s.start_command_from_ui(command, doc);
    assert_eq!(s.active_command(), Some(command), "前提");
    let shown = s.entity_preview(&ClickTarget::Entity { id, at }, doc, boundaries);
    shown.ok().flatten()
}

/// いつも決まった図形を拾う。重なった所でも、狙った図形をクリックできる。
struct Always(EntityId);

impl Picker for Always {
    fn pick_usable(
        &mut self,
        _: &Document,
        _: Point2,
        _: f64,
        _: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        Some(self.0)
    }

    fn pick_usable_locked(
        &mut self,
        _: &Document,
        _: Point2,
        _: f64,
        _: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        Some(self.0)
    }
}

/// `command` を始めて、クリックする（なぞる）。図面が変わったか。
fn act(command: &str, shift: bool, doc: &mut Document, picked: &[Picked], traced: bool) -> bool {
    let mut s = Session::new();
    s.start_command_from_ui(command, doc);
    let before = doc.revision();
    if traced {
        s.handle_trace(picked.to_vec(), shift, doc);
    } else {
        let (id, at) = &picked[0];
        s.handle_click(at[0], shift, 1.0, doc, &mut Always(*id));
    }
    doc.revision() != before
}

// ---- 境界の条件 -------------------------------------------

/// 横の線分 1 本と、それを縦に横切る境界 1 つだけの図面。境界の置き方を変えて試す。
fn crossing(kind: &str) -> (Document, EntityId) {
    let mut doc = Document::new();
    let target = add(
        &mut doc,
        vec![(Geometry::Line(seg(0.0, 0.0, 10.0, 0.0)), LayerId::ZERO)],
    )[0];
    let vertical = Geometry::Line(seg(5.0, -5.0, 5.0, 5.0));
    match kind {
        "plain" => {
            add(&mut doc, vec![(vertical, LayerId::ZERO)]);
        }
        "locked" => {
            let layer = add_layer(&mut doc, "LOCKED");
            add(&mut doc, vec![(vertical, layer)]);
            doc.apply(Box::new(SetLayerProperties::new(layer).locked(true)))
                .expect("ロックできるはず");
        }
        "hidden" => {
            let layer = add_layer(&mut doc, "HIDDEN");
            add(&mut doc, vec![(vertical, layer)]);
            doc.apply(Box::new(SetLayerProperties::new(layer).visible(false)))
                .expect("隠せるはず");
        }
        "instance" => {
            // 中身が縦の線分 1 本の部品を、同じ位置に置く（#60）。
            doc.apply(Box::new(DefineComponent::new(
                "COMPONENT",
                "縦",
                Point2::ORIGIN,
                vec![Entity::new(vertical, LayerId::ZERO)],
            )))
            .expect("定義を作れるはず");
            let def = doc.definitions().by_name("縦").expect("作ったはず");
            doc.apply(Box::new(InsertInstance::new(
                "INSERT",
                def,
                Placement::at(Point2::ORIGIN),
                LayerId::ZERO,
            )))
            .expect("配置できるはず");
        }
        other => panic!("{other}"),
    }
    (doc, target)
}

/// ロックされたレイヤの図形とインスタンスの中身は境界になり、非表示のレイヤの図形はならない。
/// プレビューの有無と、実行の成否が一致する。
#[test]
fn boundaries_follow_the_same_rules_as_the_command() {
    for (kind, expected) in [
        ("plain", true),
        ("locked", true),
        ("hidden", false),
        ("instance", true),
    ] {
        for command in ["TRIM", "EXTEND"] {
            let (mut doc, target) = crossing(kind);
            // TRIM は右寄りを切る。EXTEND は右端が縦線より手前にあるよう短くした線で試す。
            let (id, at) = if command == "TRIM" {
                (target, Point2::new(8.0, 0.0))
            } else {
                let short = add(
                    &mut doc,
                    vec![(Geometry::Line(seg(0.0, 1.0, 3.0, 1.0)), LayerId::ZERO)],
                )[0];
                (short, Point2::new(2.5, 1.0))
            };
            let got = preview(command, &mut doc, &mut Boundaries::default(), id, at);
            assert_eq!(got.is_some(), expected, "{kind} {command}: プレビュー");
            let changed = act(command, false, &mut doc, &[(id, vec![at])], false);
            assert_eq!(changed, expected, "{kind} {command}: 実行");
        }
    }
}

/// 円は交わりが 2 つあれば切れる。伸ばす端は無い。
#[test]
fn a_circle_is_cut_but_not_extended() {
    let mut doc = Document::new();
    let ids = add(
        &mut doc,
        vec![
            (
                Geometry::Circle(Circle::new(Point2::ORIGIN, 5.0)),
                LayerId::ZERO,
            ),
            (Geometry::Line(seg(-10.0, 0.0, 10.0, 0.0)), LayerId::ZERO),
        ],
    );
    let at = Point2::new(0.0, 5.0);
    let mut boundaries = Boundaries::default();
    let cut = preview("TRIM", &mut doc, &mut boundaries, ids[0], at).expect("切れる");
    assert!(matches!(cut.removed[..], [Geometry::Arc(_)]));
    let grown = preview("EXTEND", &mut doc, &mut boundaries, ids[0], at);
    assert_eq!(grown, None);
}

/// TRIM / EXTEND 以外のツールは結果プレビューを出さない（既定の `None`）。
#[test]
fn other_tools_have_no_preview() {
    let (mut doc, target) = crossing("plain");
    let at = Point2::new(8.0, 0.0);
    assert!(preview("TRIM", &mut doc, &mut Boundaries::default(), target, at).is_some());
    let mut s = Session::new();
    s.start_command_from_ui("FILLET", &mut doc);
    assert!(s.wants_entity(), "前提: 図形を指す段階");
    assert_eq!(
        s.entity_preview(
            &ClickTarget::Entity { id: target, at },
            &doc,
            &mut Boundaries::default()
        ),
        Ok(None)
    );
}

// ---- プレビューと実行結果の一致（乱数） --------------------------------------------

/// 線分を中心に、円・円弧・ポリライン・作図線・インスタンスを混ぜ、一部を非表示・ロックのレイヤに置く。
/// 返り値は図面と、対象にする図形（表示中）の ID。
fn random_drawing(rng: &mut Lcg) -> (Document, Vec<EntityId>) {
    let mut doc = Document::new();
    let locked = add_layer(&mut doc, "LOCKED");
    let hidden = add_layer(&mut doc, "HIDDEN");

    // 長い 2 本の線分の部品。インスタンスを置くと、いろいろな線分を横切る。
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "十字",
        Point2::ORIGIN,
        vec![
            Entity::new(Geometry::Line(seg(-40.0, 0.0, 40.0, 0.0)), LayerId::ZERO),
            Entity::new(Geometry::Line(seg(0.0, -40.0, 0.0, 40.0)), LayerId::ZERO),
        ],
    )))
    .expect("定義を作れるはず");
    let def = doc.definitions().by_name("十字").expect("作ったはず");

    let mut geoms = Vec::new();
    let mut is_target = Vec::new();
    for _ in 0..40 {
        let c = Point2::new(rng.next_f64(-50.0, 50.0), rng.next_f64(-50.0, 50.0));
        let r = rng.next_f64(5.0, 30.0);
        let a0 = rng.next_f64(0.0, 2.0 * PI);
        let kind = rng.below(10);
        let geom = match kind {
            0..=4 => Geometry::Line(Line::new(c, c + Vec2::polar(a0, rng.next_f64(10.0, 70.0)))),
            5 => Geometry::Circle(Circle::new(c, r)),
            6 => Geometry::Arc(Arc::new(c, r, a0, a0 + rng.next_f64(0.5, 4.0))),
            7 => {
                // 半分は円弧の区間つき（弧も境界になる）。
                let arcs = rng.next_f64(0.0, 1.0) < 0.5;
                let vertices = (0..4)
                    .map(|_| {
                        let d = Vec2::new(rng.next_f64(-30.0, 30.0), rng.next_f64(-30.0, 30.0));
                        let bulge = if arcs { rng.next_f64(-2.0, 2.0) } else { 0.0 };
                        PolyVertex::new(c + d, bulge)
                    })
                    .collect();
                Geometry::Polyline(Polyline::with_bulges(vertices, rng.below(2) == 0))
            }
            8 if rng.below(3) == 0 => {
                Geometry::Xline(Xline::new(c, Vec2::from_angle(a0)).expect("単位ベクトル"))
            }
            _ => Geometry::Instance(cad_core::component::Instance::new(
                def,
                Placement::new(c, a0, 1.0, false).expect("有効な配置"),
            )),
        };
        let layer = match rng.below(8) {
            0 => locked,
            1 => hidden,
            _ => LayerId::ZERO,
        };
        is_target.push(!matches!(geom, Geometry::Instance(_)) && layer == LayerId::ZERO);
        geoms.push((geom, layer));
    }
    let ids = add(&mut doc, geoms);
    doc.apply(Box::new(SetLayerProperties::new(locked).locked(true)))
        .expect("ロックできるはず");
    doc.apply(Box::new(SetLayerProperties::new(hidden).visible(false)))
        .expect("隠せるはず");
    let targets = ids
        .into_iter()
        .zip(is_target)
        .filter_map(|(id, t)| t.then_some(id))
        .collect();
    (doc, targets)
}

/// 長さ。
fn length(geom: &Geometry) -> f64 {
    match geom {
        Geometry::Line(l) => l.length(),
        Geometry::Circle(c) => 2.0 * PI * c.radius,
        Geometry::Arc(a) => a.length(),
        Geometry::Polyline(p) => p.length(),
        // 作図線は切れない・伸ばせないので、同じ長さのままでよい。
        _ => 0.0,
    }
}

/// 図形の上の点。端から端までの、おおよそ `t` の所。
fn point_on(geom: &Geometry, t: f64) -> Point2 {
    match geom {
        Geometry::Line(l) => l.point_at(t),
        Geometry::Circle(c) => c.center + Vec2::polar(2.0 * PI * t, c.radius),
        Geometry::Arc(a) => {
            let turn = (a.end_angle - a.start_angle).rem_euclid(2.0 * PI);
            a.center + Vec2::polar(a.start_angle + turn * t, a.radius)
        }
        Geometry::Polyline(p) => {
            let parts: Vec<Geometry> = p
                .segments()
                .map(|s| match s {
                    Segment::Line(l) => Geometry::Line(l),
                    Segment::Arc(a) => Geometry::Arc(a.to_arc().expect("弧")),
                })
                .collect();
            let i = (0..parts.len())
                .rev()
                .find(|i| t * usize_to_f64(parts.len()) >= usize_to_f64(*i))
                .unwrap_or(0);
            let rest = t * usize_to_f64(parts.len()) - usize_to_f64(i);
            point_on(&parts[i], rest.min(1.0))
        }
        Geometry::Xline(x) => x.origin,
        other => panic!("対象にしない図形: {other:?}"),
    }
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).expect("小さい数"))
}

fn shapes(doc: &Document) -> Vec<(EntityId, Geometry)> {
    let entities = doc.entities().iter();
    entities.map(|(id, e)| (id, e.geom.clone())).collect()
}

/// プレビューと、実際に変わったところが同じか。変わる前（`before`）と後の図形だけから調べる。
fn check(before: &[(EntityId, Geometry)], doc: &Document, shown: &EntityPreview, what: &str) {
    let after = shapes(doc);
    let total = |list: &[(EntityId, Geometry)]| list.iter().map(|(_, g)| length(g)).sum::<f64>();
    let sum = |list: &[Geometry]| list.iter().map(length).sum::<f64>();
    let expected = total(before) - sum(&shown.removed) + sum(&shown.added);
    assert!((total(&after) - expected).abs() < 0.001, "長さ: {what}");

    let defs = doc.definitions();
    let changed: Vec<&Geometry> = after
        .iter()
        .filter(|now| !before.contains(now))
        .map(|(_, g)| g)
        .collect();
    let old: Vec<&Geometry> = before
        .iter()
        .filter(|was| !after.contains(was))
        .map(|(_, g)| g)
        .collect();
    let on = |list: &[&Geometry], p: Point2| list.iter().any(|g| g.dist_to(defs, p) < 0.001);
    // 切り口（端や頂点）は残る側にもあるので、避ける。
    for t in [0.13, 0.47, 0.87] {
        for gone in &shown.removed {
            let p = point_on(gone, t);
            assert!(on(&old, p) && !on(&changed, p), "消えていない所: {what}");
        }
        for new in &shown.added {
            assert!(on(&changed, point_on(new, t)), "伸びていない所: {what}");
        }
    }
}

/// 乗せて見えたものと、クリックした結果が同じ。見えないのは、断られるときだけ。`Shift` を押していても同じ。
#[test]
fn the_preview_matches_the_click() {
    let (mut cut, mut grown, mut refused) = (0, 0, 0);
    for seed in 1..=16 {
        let mut rng = Lcg::new(seed);
        let (mut doc, targets) = random_drawing(&mut rng);
        let mut boundaries = Boundaries::default();
        for id in targets {
            for _ in 0..4 {
                let geom = &doc.entities().get(id).expect("ある").geom;
                let at = point_on(geom, rng.next_f64(0.0, 1.0));
                let command = ["TRIM", "EXTEND"][usize::from(rng.below(2) == 0)];
                let shift = rng.below(3) == 0;
                let what = format!("seed {seed} {command} shift {shift} {geom:?} {at:?}");
                let mut s = Session::new();
                s.start_command_from_ui(command, &mut doc);
                s.set_shift(shift);
                let target = ClickTarget::Entity { id, at };
                let shown = s.entity_preview(&target, &doc, &mut boundaries);
                assert_ne!(shown, Ok(None), "見え方か理由のどちらかが出る: {what}");
                let shown = shown.ok().flatten();
                let before = shapes(&doc);
                let changed = act(command, shift, &mut doc, &[(id, vec![at])], false);
                assert_eq!(changed, shown.is_some(), "{what}");
                let Some(shown) = shown else {
                    refused += 1;
                    continue;
                };
                let trims = (command == "TRIM") != shift;
                assert_eq!(shown.added.is_empty(), trims, "{what}");
                assert_eq!(shown.removed.is_empty(), !trims, "{what}");
                if trims {
                    cut += 1;
                } else {
                    grown += 1;
                }
                check(&before, &doc, &shown, &what);
                doc.undo().expect("戻せるはず");
                assert_eq!(shapes(&doc), before, "元どおり: {what}");
            }
        }
    }
    assert!(
        cut > 200 && grown > 50 && refused > 50,
        "{cut} {grown} {refused}"
    );
}

/// なぞっている間に見えたものと、離した結果が同じ。1 回の取り消しで全部戻る。
#[test]
fn the_preview_matches_the_trace() {
    let mut changed_many = 0;
    for seed in 21..=80 {
        let mut rng = Lcg::new(seed);
        let (mut doc, _) = random_drawing(&mut rng);
        let mut trace = Trace::new(&doc, Point2::new(-60.0, rng.next_f64(-50.0, 50.0)), None);
        for x in [-20.0, 20.0, 60.0] {
            let ids = doc.entities().ids().collect();
            trace.move_to(&doc, Point2::new(x, rng.next_f64(-50.0, 50.0)), |_, _| ids);
        }
        let mut one_by_one = Vec::new();
        for command in ["TRIM", "EXTEND"] {
            let mut s = Session::new();
            s.start_command_from_ui(command, &mut doc);
            one_by_one.push(trace.preview(&s, &doc, false, &mut Boundaries::default()));
        }
        let picked = trace.finish();
        for (command, drawn) in ["TRIM", "EXTEND"].into_iter().zip(one_by_one) {
            let what = format!("seed {seed} {command}");
            let mut s = Session::new();
            s.start_command_from_ui(command, &mut doc);
            let shown = s.trace_preview(&picked, &doc, &mut Boundaries::default());
            assert_eq!(shown, drawn, "画面に出すもの: {what}");
            let before = shapes(&doc);
            let changed = act(command, false, &mut doc, &picked, true);
            assert_eq!(changed, shown.is_some(), "{what}");
            let Some(shown) = shown else { continue };
            changed_many += usize::from(shown.removed.len() + shown.added.len() > 3);
            check(&before, &doc, &shown, &what);
            doc.undo().expect("戻せるはず");
            assert_eq!(shapes(&doc), before, "1 回で元どおり: {what}");
        }
    }
    assert!(changed_many > 60, "{changed_many}");
}

// ---- キャッシュ ---------------------------------------------------------------

/// 相手の一覧は、版番号が同じなら、対象が替わっても作り直さない。
#[test]
fn boundaries_are_reused_per_revision() {
    let (mut doc, target) = crossing("plain");
    let line = |y: f64| (Geometry::Line(seg(0.0, y, 10.0, y)), LayerId::ZERO);
    let other = add(&mut doc, vec![line(3.0)])[0];
    let mut b = Boundaries::default();
    let count = |b: &mut Boundaries, doc: &Document, id| b.of(doc).except(id).count();
    assert_eq!(count(&mut b, &doc, target), 2);
    assert_eq!(count(&mut b, &doc, other), 2);
    assert_eq!(b.built, 1, "対象が替わっても使い回す");
    add(&mut doc, vec![line(9.0)]);
    assert_eq!(count(&mut b, &doc, other), 3, "足した図形が入る");
    doc.undo().expect("戻せるはず");
    assert_eq!(count(&mut b, &doc, other), 2, "戻した図形は入らない");
    assert_eq!(b.built, 3, "Undo でも版番号は進む");
}
