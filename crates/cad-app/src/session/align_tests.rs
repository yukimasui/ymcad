//! ALIGN（相手に合わせる）の `Session` での振る舞い（Issue #129、ADR-0088）。

use super::*;
use cad_core::command::AddEntities;
use cad_core::geom::Line;
use cad_core::LayerId;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn feed(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for text in texts {
        s.handle_submission(Submission::Text((*text).to_owned()), doc);
    }
}

fn click(s: &mut Session, doc: &mut Document, at: Point2) {
    s.set_cursor(Some(at));
    s.handle_click(at, false, 0.5, doc, &mut selection::ScanAll);
}

/// 横の線 (0,0)-(10,0) を選んだところ。
fn drawing() -> (Session, Document) {
    let mut doc = Document::new();
    let line = Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0)));
    let line = Entity::new(line, LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("LINE", line)))
        .expect("描ける");
    let mut s = Session::new();
    s.select_all(&doc);
    (s, doc)
}

fn is_line(geom: &Geometry, a: Point2, b: Point2) -> bool {
    matches!(geom, Geometry::Line(l) if l.a.eq_tol(a) && l.b.eq_tol(b))
}

fn only(doc: &Document) -> Geometry {
    let mut all = doc.entities().iter();
    all.next().expect("ある").1.geom.clone()
}

/// 2 組で、位置と向きが合う。`S` なら大きさも合い、2 点目も重なる。決める前に見える形と同じになり、
/// `Ctrl+Z` 1 回で元の座標に戻る。
#[test]
fn two_pairs_match_the_position_and_the_direction() {
    let (mut s, mut doc) = drawing();
    let before = only(&doc);
    for (sizes, end, readout) in [
        (false, p(50.0, 30.0), "回転角 90°"),
        (true, p(50.0, 40.0), "回転角 90°・尺度 2"),
    ] {
        feed(&mut s, &mut doc, &["AL"]);
        click(&mut s, &mut doc, p(0.0, 0.0));
        click(&mut s, &mut doc, p(50.0, 20.0));
        click(&mut s, &mut doc, p(10.0, 0.0));
        if sizes {
            feed(&mut s, &mut doc, &["S"]);
        }
        let to = p(50.0, 40.0);
        let shown = s.preview(Some(to), &doc);
        assert!(is_line(&shown[0], p(50.0, 20.0), end), "{shown:?}");
        assert_eq!(s.readout(Some(to), &doc).as_deref(), Some(readout));
        click(&mut s, &mut doc, to);
        assert_eq!(s.active_command(), None);
        assert!(is_line(&only(&doc), p(50.0, 20.0), end));
        feed(&mut s, &mut doc, &["UNDO"]);
        assert_eq!(only(&doc), before);
    }
}

/// 1 組なら `Enter` で動かすだけ。元が合っていれば、変更にしない。
#[test]
fn one_pair_only_moves() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["AL", "10,0", "10,7"]);
    s.handle_submission(Submission::Empty, &mut doc);
    assert_eq!(s.active_command(), None);
    assert!(is_line(&only(&doc), p(0.0, 7.0), p(10.0, 7.0)));

    let revision = doc.revision();
    feed(&mut s, &mut doc, &["AL", "0,7", "0,7", "10,7", "25,7"]);
    assert_eq!(s.active_command(), None);
    assert_eq!(doc.revision(), revision);
}

/// 向きの決まらない点は断って、そのまま待つ。
#[test]
fn a_second_point_on_the_first_is_refused() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["AL", "0,0", "5,5", "0,0"]);
    assert!(s.prompt().starts_with("合わせる元の 2 点目"));
    feed(&mut s, &mut doc, &["10,0", "5,5"]);
    assert!(s.prompt().starts_with("2 点目を向ける"));
    feed(&mut s, &mut doc, &["5,50"]);
    assert!(is_line(&only(&doc), p(5.0, 5.0), p(5.0, 15.0)));
}
