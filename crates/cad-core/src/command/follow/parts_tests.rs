//! 中身の多い部品（ADR-0093）に付けた寸法が、部品に付いてくること。

use std::time::{Duration, Instant};

use super::tests::{length, line, p};
use super::*;
use crate::command::{
    AddEntities, DefineComponent, EnterDefinitionEdit, ExitDefinitionEdit, MoveEntities,
    SetDefinitionContents, SetDefinitionParams, SetInstanceOverride,
};
use crate::component::{shown_bbox, Instance, ParamDecl, Placement, MAX_SHOWN};
use crate::entity::Entity;
use crate::expr::Value;
use crate::layer::LayerId;
use crate::snap::test_util::Lcg;
use crate::text::Text;

fn define(doc: &mut Document, name: &str, contents: Vec<Geometry>) -> DefinitionId {
    let contents = contents.into_iter().map(entity).collect();
    let define = DefineComponent::new("TEST", name, Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).unwrap();
    doc.definitions().by_name(name).unwrap()
}

fn entity(geom: Geometry) -> Entity {
    Entity::new(geom, LayerId::ZERO)
}

fn put(id: DefinitionId, at: Point2) -> Geometry {
    Geometry::Instance(Instance::new(id, Placement::at(at)))
}

/// 足した図形の ID。
fn add(doc: &mut Document, geoms: Vec<Geometry>) -> Vec<EntityId> {
    let before = doc.entities().len();
    let geoms = geoms.into_iter().map(entity).collect();
    doc.apply(Box::new(AddEntities::many("TEST", geoms)))
        .unwrap();
    doc.entities().ids().skip(before).collect()
}

/// 線 1 本を 10 個ずつ、6 段重ねた部品（100 万の図形）。
fn million(doc: &mut Document) -> DefinitionId {
    let mut id = define(doc, "段0", vec![line(p(0.0, 0.0), p(1.0, 1.0))]);
    let mut step = 2.0;
    for level in 1..=6 {
        let ten = (0..10).map(|n| put(id, p(f64::from(n) * step, 0.0)));
        id = define(doc, &format!("段{level}"), ten.collect());
        step *= 10.0;
    }
    id
}

fn measured(geom: &Geometry) -> Vec<Point2> {
    match geom {
        Geometry::Dimension(d) => d.shape.measured_points(),
        other => panic!("寸法のはず: {other:?}"),
    }
}

fn is_moved_by(old: &Geometry, new: &Geometry, by: Vec2) -> bool {
    let mut both = measured(old).into_iter().zip(measured(new));
    both.all(|(a, b)| (a + by).eq_tol(b))
}

/// 100 万個の部品が 10 個並ぶ図面で、枠の角に付けた寸法が、枠と一緒に付いてくる。寸法が 1 つあるだけで、
/// 全部の中身を開かない。
#[test]
fn a_dimension_on_a_frame_moves_with_it() {
    let mut doc = Document::new();
    let id = million(&mut doc);
    let parts = (0..10).map(|n| put(id, p(0.0, f64::from(n) * 5_000_000.0)));
    let ids = add(&mut doc, parts.collect());
    let start = Instant::now();
    let limit = doc.frame_limit();
    let part = doc.entities().get(ids[0]).unwrap();
    let frame = shown_bbox(part, doc.definitions(), doc.layers(), &limit).unwrap();
    let (left, right) = (frame.min, p(frame.max.x, frame.min.y));
    let dim = length(left, right, left - Vec2::new(0.0, 20.0));
    let on = add(&mut doc, vec![dim.clone()])[0];
    assert_eq!(dimensions_on(&doc, &ids[..1]), [on]);
    assert_eq!(dimensions_on(&doc, &ids[1..]), []);

    let by = Vec2::new(8.0, -3.0);
    let moved = |id: &EntityId| (*id, doc.entities().get(*id).unwrap().geom.translated(by));
    let moved: Vec<_> = ids.iter().map(moved).collect();
    let followed = dimensions_after(&doc, &moved);
    let followed: Vec<_> = followed
        .into_iter()
        .map(|d| Geometry::Dimension(Box::new(d)))
        .collect();
    assert!(followed.len() == 1 && is_moved_by(&dim, &followed[0], by));

    let cmd = FollowDimensions::new(Box::new(MoveEntities::new("MOVE", ids, by)));
    let left_behind = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    assert!(is_moved_by(&dim, &doc.entities().get(on).unwrap().geom, by));
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// 寸法の付いていない部品の中身は、動かすときに控えない。全部を控えると、動かす前と後の 2 組になる。
#[test]
fn only_the_parts_that_are_measured_are_kept() {
    let mut doc = Document::new();
    let (a, b) = (p(0.0, 0.0), p(1.0, 1.0));
    let id = define(&mut doc, "部品", vec![line(a, b)]);
    let parts = [0.0, 10.0, 20.0].map(|x| put(id, p(x, 0.0)));
    let ids = add(&mut doc, parts.to_vec());
    let by = Vec2::new(10.0, 0.0);
    add(&mut doc, vec![length(a + by, b + by, p(0.0, 5.0))]);

    let reshaped = Reshaped {
        targets: ids.into_iter().collect(),
        rebuilt: BTreeSet::new(),
    };
    let tables = (doc.entities(), doc.definitions());
    let before = Following::before(reshaped, tables, doc.layers()).unwrap();
    let kept: Vec<usize> = before.marks.iter().map(|m| m.parts.len()).collect();
    assert_eq!(kept, [0, 1, 0]);
}

/// 部品の中身を変えたせいで、図面の合計が上限を超えて枠になっても、中身に付けた寸法は動かず、置いて
/// いかれたとも言わない。
#[test]
fn a_part_that_turns_into_a_frame_leaves_its_dimensions_alone() {
    const PARTS: usize = 16;
    const TEXTS: usize = 20;
    // 文字は 4 バイトごとに図形 1 つ多く数える。線 1 本と合わせて、全部でちょうど上限。
    let text = |weight: usize| {
        let long = "a".repeat((weight - 1) * 4);
        Geometry::Text(Text::new(p(0.0, 5.0), 1.0, long))
    };
    let each = MAX_SHOWN / PARTS / TEXTS;
    let mut contents = vec![text(each); TEXTS - 1];
    contents.push(text(each - 1));
    let (a, b) = (p(0.0, 0.0), p(1.0, 1.0));
    let mut doc = Document::new();
    contents.push(line(a, b));
    let id = define(&mut doc, "部品", contents.clone());
    let at = |n: usize| p(0.0, 20.0 * f64::from(u8::try_from(n).unwrap()));
    add(&mut doc, (0..PARTS).map(|n| put(id, at(n))).collect());
    let dim = length(a, b, p(0.0, -5.0));
    let on = add(&mut doc, vec![dim.clone()])[0];
    assert_eq!(doc.frame_limit(), FrameLimit::default());

    contents.push(line(b, p(2.0, 0.0)));
    let more = contents.into_iter().map(entity).collect();
    let edit = SetDefinitionContents::new("BEDIT", id, Point2::ORIGIN, more);
    let cmd = FollowDimensions::new(Box::new(edit));
    let left_behind = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    assert_ne!(doc.frame_limit(), FrameLimit::default(), "枠になった");
    assert_eq!(doc.entities().get(on).unwrap().geom, dim);
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
}

/// 枠だけの部品の中を編集して終えても、枠の角に付けた寸法は動かず、置いていかれたとも言わない。全部の中身を
/// 開いて比べない。
#[test]
fn leaving_a_frame_does_not_open_its_contents() {
    let mut doc = Document::new();
    let id = million(&mut doc);
    let ten = (0..10).map(|n| put(id, p(0.0, f64::from(n) * 5_000_000.0)));
    let heavy = define(&mut doc, "重い", ten.collect());
    let part = add(&mut doc, vec![put(heavy, p(3.0, 4.0))])[0];
    let entrance = (part, doc.entities().get(part).unwrap().clone());
    let limit = doc.frame_limit();
    let frame = shown_bbox(&entrance.1, doc.definitions(), doc.layers(), &limit).unwrap();
    let dim = length(frame.min, frame.max, frame.min - Vec2::new(0.0, 20.0));
    let on = add(&mut doc, vec![dim.clone()])[0];

    let start = Instant::now();
    doc.apply(Box::new(EnterDefinitionEdit::new("TEST", part)))
        .unwrap();
    let mut members: Vec<EntityId> = doc.entities().ids().collect();
    let members = members.split_off(members.len() - 10);
    let kept = (0..10).map(Some).collect();
    let exit = ExitDefinitionEdit::new("TEST", entrance, members, kept);
    let cmd = FollowDimensions::new(Box::new(exit));
    let left_behind = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    assert_eq!(doc.entities().get(on).unwrap().geom, dim);
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// 軽い部品の中に重い部品を入れて編集を終え、枠だけになっても、中身に付けた寸法は動かず、置いていかれたとも
/// 言わない。同じ部品をほかに置いてある所も同じ。
#[test]
fn putting_a_huge_part_into_a_light_one_leaves_its_dimensions_alone() {
    let mut doc = Document::new();
    let id = million(&mut doc);
    let ten = (0..10).map(|n| put(id, p(0.0, f64::from(n) * 5_000_000.0)));
    let heavy = define(&mut doc, "重い", ten.collect());
    let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
    let light = define(&mut doc, "軽い", vec![line(a, b)]);
    let other = Vec2::new(0.0, 500.0);
    let parts = add(&mut doc, vec![put(light, a), put(light, a + other)]);
    let dim = length(a, b, p(0.0, -20.0));
    let dims = vec![dim.clone(), dim.translated(other)];
    let on = add(&mut doc, dims.clone());

    let entrance = (parts[0], doc.entities().get(parts[0]).unwrap().clone());
    let enter = EnterDefinitionEdit::new("TEST", parts[0]);
    doc.apply(Box::new(enter)).unwrap();
    let mut members = vec![doc.entities().ids().last().unwrap()];
    members.extend(add(&mut doc, vec![put(heavy, p(200.0, 100.0))]));
    let exit = ExitDefinitionEdit::new("TEST", entrance, members, vec![Some(0), None]);
    let cmd = FollowDimensions::new(Box::new(exit));
    let left_behind = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    for (id, dim) in on.iter().zip(&dims) {
        assert_eq!(&doc.entities().get(*id).unwrap().geom, dim);
    }
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
}

/// 値を上書きした配置でも同じ。編集中に動いた寸法は、入る前の形と比べるので、別に確かめる。
#[test]
fn a_moved_dimension_on_an_overridden_part_that_became_a_frame_is_not_left_behind() {
    let mut doc = Document::new();
    let id = million(&mut doc);
    let ten = (0..10).map(|n| put(id, p(0.0, f64::from(n) * 5_000_000.0)));
    let heavy = define(&mut doc, "重い", ten.collect());
    let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
    let light = define(&mut doc, "軽い", vec![line(a, b)]);
    let params = vec![ParamDecl::number("幅", 1.0)];
    doc.apply(Box::new(SetDefinitionParams::new("TEST", light, params)))
        .unwrap();
    let part = add(&mut doc, vec![put(light, a)])[0];
    let set = SetInstanceOverride::set("TEST", part, "幅", Value::Number(2.0));
    doc.apply(Box::new(set)).unwrap();
    let on = add(&mut doc, vec![length(a, b, p(0.0, -20.0))])[0];
    let Geometry::Dimension(before) = doc.entities().get(on).unwrap().geom.clone() else {
        panic!("寸法のはず");
    };

    let entrance = (part, doc.entities().get(part).unwrap().clone());
    doc.apply(Box::new(EnterDefinitionEdit::new("TEST", part)))
        .unwrap();
    let mut members = vec![doc.entities().ids().last().unwrap()];
    let by = Vec2::new(30.0, 40.0);
    let shift = MoveEntities::new("TEST", members.clone(), by);
    doc.apply(Box::new(FollowDimensions::new(Box::new(shift))))
        .unwrap();
    let moved = doc.entities().get(on).unwrap().geom.clone();
    assert!(
        is_moved_by(&Geometry::Dimension(before.clone()), &moved, by),
        "前提"
    );
    members.extend(add(&mut doc, vec![put(heavy, p(200.0, 100.0))]));
    let exit = ExitDefinitionEdit::new("TEST", entrance, members, vec![Some(0), None])
        .with_dimensions(vec![(on, *before)]);
    let cmd = FollowDimensions::new(Box::new(exit));
    let left_behind = cmd.left();
    doc.apply(Box::new(cmd)).unwrap();
    assert_eq!(doc.entities().get(on).unwrap().geom, moved);
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
}

/// 中身の並びが変わる部品の、前と後の突き合わせ。索引を使っても、全部を順に見たときと同じ答えになる。
#[test]
fn matching_changed_contents_agrees_with_looking_at_everything() {
    /// 全部を順に見る。
    fn slowly(old: &Marks, new: &Marks) -> (Vec<(Point2, Option<Point2>)>, Vec<Circles>) {
        let has = |p: Point2| new.points.iter().any(|(q, is_on)| *is_on && q.eq_tol(p));
        let points = old.still_points().map(|p| (p, has(p).then_some(p)));
        let circles = old.circles.iter().flatten().map(|old| {
            let is_same = |(c, r): &&(Point2, f64)| c.eq_tol(old.0) && eq_len(*r, old.1);
            let found = new.circles.iter().flatten().find(is_same);
            // 計算の誤差だけの違いは、動いていないとみなす（`Change::add_circle`）。
            (*old, found.map(|_| *old))
        });
        (points.collect(), circles.collect())
    }

    let mut rng = Lcg::new(114);
    let (mut kept, mut gone) = (0, 0);
    // 遠い所では、同じとみなす幅も広い。
    for far in [0.0, 1000.0, 1.0e6, 1.0e9, 1.0e13] {
        for _ in 0..200 {
            let width = len_tolerance(far, far);
            // 負の側では `-0.0` もできる。`0.0` と同じ場所として扱う。
            let sign = if rng.next_f64(0.0, 1.0) < 0.5 {
                -1.0
            } else {
                1.0
            };
            // 狭い格子に置いて、重なる点・許す幅の内と外・同じ中心の円をたくさん作る。
            let mut at = |step: f64| {
                // 半分は、ずらさずに置く。
                let step = if rng.next_f64(0.0, 1.0) < 0.5 {
                    step
                } else {
                    0.0
                };
                let mut one =
                    || (rng.next_f64(0.0, 4.0).floor() + far) + rng.next_f64(-1.5, 1.5) * step;
                p(one() * sign, one())
            };
            let mut marks = |step: f64| {
                let mut marks = Marks::default();
                for n in 0..12 {
                    marks.points.push((at(step), n % 5 != 0));
                    let (c, r) = (at(step), 1.0 + f64::from(n % 2));
                    marks.circles.push((n % 4 != 0).then_some((c, r)));
                }
                marks
            };
            let (old, new) = (marks(0.0), marks(width));
            let change = Change::between(&old, &new, false);
            assert_eq!((change.points, change.circles), slowly(&old, &new), "{far}");
            let (points, _) = slowly(&old, &new);
            kept += points.iter().filter(|p| p.1.is_some()).count();
            gone += points.iter().filter(|p| p.1.is_none()).count();
        }
    }
    assert!(kept > 100 && gone > 100, "前提: {kept} / {gone}");
}

/// 線が 10 万本の部品の中身を変えても、寸法を合わせるために固まらない。
#[test]
fn changing_the_contents_of_a_large_part_is_quick() {
    let mut doc = Document::new();
    let at = |n: u32| p(f64::from(n % 1000) * 3.0, f64::from(n / 1000) * 3.0);
    let lines = (0..100_000).map(|n| line(at(n), at(n) + Vec2::new(1.0, 1.0)));
    let mut lines: Vec<_> = lines.collect();
    let id = define(&mut doc, "部品", lines.clone());
    add(&mut doc, vec![put(id, Point2::ORIGIN)]);
    let dim = length(at(0), at(1), p(0.0, -5.0));
    let on = add(&mut doc, vec![dim.clone()])[0];
    lines.insert(0, line(p(-5.0, 0.0), p(-6.0, 0.0)));
    let lines = lines.into_iter().map(entity).collect();
    let edit = SetDefinitionContents::new("BEDIT", id, Point2::ORIGIN, lines);
    let cmd = FollowDimensions::new(Box::new(edit));
    let left_behind = cmd.left();
    let start = Instant::now();
    doc.apply(Box::new(cmd)).unwrap();
    // 1 点ずつ全部と比べると、リリースビルドでも 40 秒ほどかかる計算。
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(doc.entities().get(on).unwrap().geom, dim);
    assert_eq!(left_behind.load(Ordering::Relaxed), 0);
}
