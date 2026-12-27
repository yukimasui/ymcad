//! 囲まれた所の使い回しと、待ち方。

use cad_core::command::{AddEntities, DefineComponent};
use cad_core::component::{Instance, Placement};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2, Polyline};
use cad_core::{Document, Entity, Geometry, LayerId};

use super::{fill, Arc, Duration, Enclosed, Ordering, MANY};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn add(doc: &mut Document, points: &[Point2], closed: bool) {
    let shape = Polyline::new(points.to_vec(), closed);
    let entity = Entity::new(Geometry::Polyline(shape), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("TEST", entity)))
        .expect("追加できるはず");
}

/// (0,0)〜(100,100) の部屋。
fn room() -> Document {
    let mut doc = Document::new();
    let corners = [p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0), p(0.0, 100.0)];
    add(&mut doc, &corners, true);
    doc
}

fn shown_area(enclosed: &Enclosed) -> Option<f64> {
    fill::area(enclosed.under_cursor()?.loops())
}

/// 同じ部屋の中を動く間は探し直さない。出れば消え、間仕切りを足せば、動かさなくても狭くなる。
#[test]
fn the_region_is_searched_again_only_when_needed() {
    let mut doc = room();
    let enclosed = Enclosed::default();
    for x in [10.0, 20.0, 30.0] {
        enclosed.follow(Some(p(x, 50.0)), &doc, 0.0);
        assert!(shown_area(&enclosed).is_some_and(|a| eq_len(a, 10_000.0)));
    }
    assert_eq!(enclosed.runs(), 1);

    add(&mut doc, &[p(40.0, 0.0), p(40.0, 100.0)], false);
    enclosed.follow(Some(p(30.0, 50.0)), &doc, 0.0);
    assert!(shown_area(&enclosed).is_some_and(|a| eq_len(a, 4000.0)));

    enclosed.follow(Some(p(-10.0, 50.0)), &doc, 0.0);
    assert!(enclosed.under_cursor().is_none());
    enclosed.follow(None, &doc, 0.0);
    assert!(enclosed.under_cursor().is_none());
}

/// 中身が多すぎる部品の枠は、囲む線にしない（ADR-0093）。図面に無い対角線で、部屋が分かれてしまう。
#[test]
fn the_frame_of_a_heavy_part_is_not_a_wall() {
    let mut doc = room();
    let line = Geometry::Line(Line::new(p(0.0, 0.0), p(100.0, 100.0)));
    let mut contents = vec![Entity::new(line, LayerId::ZERO); 10];
    for level in 0..7 {
        let name = format!("段{level}");
        let define = DefineComponent::new("TEST", &*name, Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name(&name).expect("ある");
        let part = Geometry::Instance(Instance::new(def, Placement::at(Point2::ORIGIN)));
        contents = vec![Entity::new(part, LayerId::ZERO); 10];
    }
    let part = contents.remove(0);
    doc.apply(Box::new(AddEntities::one("TEST", part)))
        .expect("配置");
    let enclosed = Enclosed::default();
    enclosed.follow(Some(p(60.0, 30.0)), &doc, 0.0);
    assert!(shown_area(&enclosed).is_some_and(|a| eq_len(a, 10_000.0)));
}

/// 前に長くかかった図面では、カーソルが止まるまで探さない。
#[test]
fn a_heavy_drawing_waits_for_the_cursor_to_stop() {
    let doc = room();
    let enclosed = Enclosed::default();
    enclosed.follow(None, &doc, 0.0);
    enclosed.0.borrow_mut().is_heavy = true;
    for (x, now) in [(10.0, 1.0), (20.0, 1.05), (30.0, 1.1)] {
        let wait = enclosed.follow(Some(p(x, 50.0)), &doc, now);
        assert!(wait.is_some_and(|w| w > 0.0), "{now}");
    }
    assert_eq!(enclosed.runs(), 0);
    assert!(enclosed.follow(Some(p(30.0, 50.0)), &doc, 1.3).is_none());
    assert!(shown_area(&enclosed).is_some());
}

/// 開いている所のクリックは、すき間を覚える。次に囲まれた所をクリックするか、図面が変われば忘れる。
#[test]
fn a_gap_is_kept_until_the_next_search() {
    let mut doc = room();
    let corners = [p(200.0, 0.0), p(200.0, 50.0), p(300.0, 50.0), p(300.0, 0.0)];
    add(&mut doc, &corners, false);
    add(&mut doc, &[p(200.0, 0.0), p(290.0, 0.0)], false);
    let enclosed = Enclosed::default();
    assert!(enclosed.find(p(250.0, 25.0), &doc).is_err());
    assert!(enclosed.gap().is_some_and(|g| eq_len(g.width(), 10.0)));
    assert!(enclosed.find(p(50.0, 50.0), &doc).is_ok());
    assert!(enclosed.gap().is_none());

    assert!(enclosed.find(p(250.0, 25.0), &doc).is_err());
    add(&mut doc, &[p(290.0, 0.0), p(300.0, 0.0)], false);
    enclosed.follow(None, &doc, 0.0);
    assert!(enclosed.gap().is_none());
    assert!(enclosed.find(p(250.0, 25.0), &doc).is_ok());
}

/// 線の多い図面では、並べ終わるまで待たずに返る。並べている間に図面が変わったら、前の図面では答えない。
#[test]
fn a_large_drawing_is_prepared_in_the_background() {
    // 部屋と、離れた所のたくさんの短い線。
    let lines = |count: usize| {
        let far = (0..count).map(|i| {
            let x = 1000.0 + f64::from(u32::try_from(i).expect("小さい"));
            let line = Line::new(p(x, 1000.0), p(x, 1005.0));
            Entity::new(Geometry::Line(line), LayerId::ZERO)
        });
        Box::new(AddEntities::many("TEST", far.collect()))
    };
    let mut doc = room();
    doc.apply(lines(MANY)).expect("追加できるはず");
    let enclosed = Enclosed::default();
    let at = Some(p(30.0, 50.0));
    let follow = |doc: &Document| {
        while let Some(wait) = enclosed.follow(at, doc, 0.0) {
            assert!(
                !enclosed.is_open(),
                "分かるまでは、囲まれていないと言わない"
            );
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
        shown_area(&enclosed)
    };

    assert!(enclosed.follow(at, &doc, 0.0).is_some(), "待たせない");
    assert!(enclosed.under_cursor().is_none());
    let signal = || {
        let state = enclosed.0.borrow();
        Arc::clone(&state.building.as_ref().expect("並べている").stop.0)
    };
    let stopped = signal();
    add(&mut doc, &[p(40.0, 0.0), p(40.0, 100.0)], false);
    assert!(follow(&doc).is_some_and(|a| eq_len(a, 4000.0)));
    assert!(stopped.load(Ordering::Relaxed), "前の図面の分はやめさせる");

    // 並べている間のクリックは、並べ終わるのを待って答える。
    doc.undo().expect("戻せるはず");
    assert!(enclosed.follow(at, &doc, 0.0).is_some());
    let found = enclosed.find(p(30.0, 50.0), &doc).expect("囲まれている");
    assert!(fill::area(found.loops()).is_some_and(|a| eq_len(a, 10_000.0)));

    // 図面を入れ替えると、版番号が同じでも前の図面のものは使わない。
    let mut other = Document::new();
    add(
        &mut other,
        &[p(0.0, 0.0), p(50.0, 0.0), p(50.0, 100.0), p(0.0, 100.0)],
        true,
    );
    other.apply(lines(MANY)).expect("追加できるはず");
    let mut same = room();
    same.apply(lines(MANY)).expect("追加できるはず");
    assert_eq!(same.revision(), other.revision());
    enclosed.follow(at, &same, 0.0);
    let stopped = signal();
    enclosed.clear();
    assert!(
        stopped.load(Ordering::Relaxed),
        "使わなくなった分はやめさせる"
    );
    assert!(follow(&other).is_some_and(|a| eq_len(a, 5000.0)));
}
