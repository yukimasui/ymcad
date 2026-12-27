use super::*;
use cad_core::command::{AddEntities, CreateGroup, Ungroup};
use cad_core::geom::{Line, PolyVertex, Polyline, Vec2, Xline};
use cad_core::{Entity, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(a: Point2, b: Point2) -> Geometry {
    Geometry::Line(Line::new(a, b))
}

fn drawing(geoms: Vec<Geometry>) -> (Document, Vec<EntityId>) {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .unwrap();
    let ids = doc.entities().ids().collect();
    (doc, ids)
}

fn group(doc: &mut Document, name: &str, ids: &[EntityId]) {
    doc.apply(Box::new(CreateGroup::new("GROUP", name, ids.to_vec())))
        .unwrap();
}

fn select(ids: &[EntityId]) -> Selection {
    let mut selection = Selection::new();
    ids.iter().for_each(|id| selection.insert(*id));
    selection
}

fn shown(doc: &Document, selection: &Selection, pick_tolerance: f64) -> Vec<Grip> {
    ShownGrips::default()
        .get(doc, selection, Vec::new(), pick_tolerance)
        .to_vec()
}

fn is_group(g: &Grip) -> bool {
    matches!(g.handle, Handle::Group(_))
}

/// 丸ごと選んだグループは、範囲の真ん中に 1 つだけ。一部だけなら一員ごと。
#[test]
fn a_whole_group_has_one_grip_in_the_middle() {
    let (mut doc, ids) = drawing(vec![
        line(p(0.0, 0.0), p(100.0, 0.0)),
        line(p(0.0, 0.0), p(0.0, 60.0)),
        line(p(200.0, 0.0), p(300.0, 0.0)),
    ]);
    group(&mut doc, "組", &ids[..2]);

    let grips = shown(&doc, &select(&ids), 1.0);
    let (whole, own): (Vec<Grip>, Vec<Grip>) = grips.into_iter().partition(is_group);
    assert_eq!(whole.len(), 2, "一員の数だけ同じ所に重なる: {whole:?}");
    assert!(whole.iter().all(|g| g.at == p(50.0, 30.0)), "{whole:?}");
    assert_eq!(own.len(), 3, "外の線分の両端と中点: {own:?}");
    assert!(own.iter().all(|g| g.id == ids[2]));

    group(&mut doc, "大きい組", &ids);
    for some in [&ids[..1], &ids[..2]] {
        let part = shown(&doc, &select(some), 1.0);
        assert!(!part.iter().any(is_group), "一部だけ: {part:?}");
        assert!(part.iter().any(|g| g.handle == Handle::LineEnd));
    }
}

/// 作図線だけのグループは範囲が無いので、最初の作図線の通過点に置く。混ざっていれば範囲のあるものの真ん中。
#[test]
fn a_group_of_construction_lines_uses_the_first_origin() {
    let xline = |at| Geometry::Xline(Xline::new(at, Vec2::new(1.0, 0.0)).unwrap());
    let (mut doc, ids) = drawing(vec![xline(p(7.0, 8.0)), xline(p(1.0, 2.0))]);
    group(&mut doc, "組", &ids);
    let grips = shown(&doc, &select(&ids), 1.0);
    assert!(grips.iter().all(|g| is_group(g) && g.at == p(7.0, 8.0)));

    let (mut doc, ids) = drawing(vec![xline(p(7.0, 8.0)), line(p(0.0, 0.0), p(4.0, 0.0))]);
    group(&mut doc, "組", &ids);
    let grips = shown(&doc, &select(&ids), 1.0);
    assert!(grips.iter().all(|g| is_group(g) && g.at == p(2.0, 0.0)));
}

/// 細かい曲線は間引く。両端は必ず残り、残ったものは離れていて、寄れば全部出る。
#[test]
fn crowded_grips_are_thinned_until_zoomed_in() {
    let vertices = (0..=60).map(|i| PolyVertex::new(p(f64::from(i), 0.0), 0.5));
    let mut curve = Polyline::new(vec![p(0.0, 0.0), p(1.0, 0.0)], false);
    curve.vertices = vertices.collect();
    let (doc, ids) = drawing(vec![Geometry::Polyline(curve)]);
    let selection = select(&ids);

    let far = shown(&doc, &selection, 1.5);
    let handles: Vec<Handle> = far.iter().map(|g| g.handle).collect();
    assert!(handles.contains(&Handle::Vertex(0)) && handles.contains(&Handle::Vertex(60)));
    assert!((8..=12).contains(&far.len()), "{far:?}");
    for (i, a) in far.iter().enumerate() {
        for b in &far[i + 1..] {
            assert!(a.at.dist(b.at) >= 1.5 * SPACING, "{a:?} {b:?}");
        }
    }

    let near = shown(&doc, &selection, 0.05);
    assert_eq!(near.len(), 61 + 60, "寄ると頂点と辺の点が全部出る");
}

/// 端点どうしは近くても残す。中点は端点に譲る。重なった点は、束で掴むので一緒に残る。
#[test]
fn ends_always_stay_and_shared_points_stay_together() {
    let (doc, ids) = drawing(vec![
        line(p(0.0, 0.0), p(3.0, 0.0)),
        line(p(3.0, 0.0), p(3.0, 100.0)),
        Geometry::Polyline(Polyline::new(
            vec![p(100.0, 0.0), p(3.0, 0.0), p(3.0, -100.0)],
            false,
        )),
    ]);
    let grips = shown(&doc, &select(&ids), 1.0);
    let of = |id| {
        let own = grips.iter().filter(|g| g.id == id);
        own.map(|g| g.handle).collect::<Vec<_>>()
    };
    assert_eq!(of(ids[0]), [Handle::LineStart, Handle::LineEnd]);
    assert_eq!(of(ids[1]).len(), 3, "長い線分は中点も出る");
    assert!(of(ids[2]).contains(&Handle::Vertex(1)), "共有点の頂点");
}

/// 同じ状態なら作り直さず、図面・選択・縮尺のどれかが変われば作り直す。
#[test]
fn the_list_is_reused_until_something_changes() {
    let (mut doc, ids) = drawing(vec![
        line(p(0.0, 0.0), p(100.0, 0.0)),
        line(p(0.0, 0.0), p(0.0, 60.0)),
    ]);
    group(&mut doc, "組", &ids);
    let mut selection = select(&ids);
    let cache = ShownGrips::default();
    let first = cache.get(&doc, &selection, Vec::new(), 1.0);
    assert!(Rc::ptr_eq(
        &first,
        &cache.get(&doc, &selection, Vec::new(), 1.0)
    ));

    let zoomed = cache.get(&doc, &selection, Vec::new(), 2.0);
    assert!(!Rc::ptr_eq(&first, &zoomed), "縮尺");

    let id = doc.groups().iter().next().unwrap().0;
    doc.apply(Box::new(Ungroup::new("UNGROUP", id))).unwrap();
    let ungrouped = cache.get(&doc, &selection, Vec::new(), 2.0);
    assert!(!ungrouped.iter().any(is_group), "図面");

    selection.remove(ids[0]);
    let fewer = cache.get(&doc, &selection, Vec::new(), 2.0);
    assert!(fewer.iter().all(|g| g.id == ids[1]), "選択");
}

/// とても遠い座標や、とても狭い間隔でも落ちない。
#[test]
fn extreme_places_do_not_break_the_thinning() {
    let far = f64::from(u32::MAX) * f64::from(u32::MAX) * f64::from(u32::MAX);
    let (doc, ids) = drawing(vec![line(p(-far, -far), p(far, far))]);
    for tolerance in [f64::MIN_POSITIVE, 1.0, far] {
        assert!(shown(&doc, &select(&ids), tolerance).len() >= 2);
    }
}

/// 真ん中がほかのグループや図形の点と重なっても、一緒には掴まない。
#[test]
fn a_group_is_not_bundled_with_what_happens_to_overlap() {
    let across = |half: f64| {
        [
            line(p(-half, 0.0), p(half, 0.0)),
            line(p(0.0, -half), p(0.0, half)),
        ]
    };
    let mut geoms = across(10.0).to_vec();
    geoms.extend(across(20.0));
    geoms.push(line(p(0.0, 0.0), p(50.0, 50.0)));
    let (mut doc, ids) = drawing(geoms);
    group(&mut doc, "小", &ids[..2]);
    group(&mut doc, "大", &ids[2..4]);
    let mut selection = select(&ids);
    let held = |doc: &Document, selection: &Selection| {
        let grips = shown(doc, selection, 1.0);
        let hit = super::super::hit(&grips, Point2::ORIGIN, 1.0).expect("当たる");
        hit.grips().iter().map(|g| g.id).collect::<Vec<_>>()
    };
    assert_eq!(held(&doc, &selection), [ids[4]], "線分の端点");
    selection.remove(ids[4]);
    assert_eq!(held(&doc, &selection), [ids[3], ids[2]], "後から作ったほう");
}

/// 画面で短い辺では、途中のグリップを出さない（Issue #87）。拾い半径は 6px。頂点だけが残り、当てやすい。
#[test]
fn short_edges_have_no_grip_in_the_middle() {
    let edges = |side: f64| {
        let square = Polyline::rectangle(p(0.0, 0.0), p(side, side));
        let (doc, ids) = drawing(vec![Geometry::Polyline(square)]);
        let shown = shown(&doc, &select(&ids), 6.0);
        let edges = shown.iter().filter(|g| matches!(g.handle, Handle::Edge(_)));
        (edges.count(), shown.len())
    };
    assert_eq!(edges(24.0), (0, 4));
    assert_eq!(edges(47.0), (0, 4), "頂点と 24px も離れない");
    assert_eq!(edges(49.0), (4, 8));
}
