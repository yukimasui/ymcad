//! 中身の多い部品（ADR-0093）に付けた寸法が、部品に付いてくること。

use std::time::{Duration, Instant};

use super::tests::{length, line, p};
use super::*;
use crate::command::{
    AddEntities, DefineComponent, EnterDefinitionEdit, ExitDefinitionEdit, MoveEntities,
    SetDefinitionContents,
};
use crate::component::{shown_bbox, Instance, Placement, MAX_SHOWN};
use crate::entity::Entity;
use crate::layer::LayerId;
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
