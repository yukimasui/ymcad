//! 囲まれた所の使い回しと、待ち方。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Point2, Polyline};
use cad_core::{Document, Entity, Geometry, LayerId};

use super::{fill, Enclosed};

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
