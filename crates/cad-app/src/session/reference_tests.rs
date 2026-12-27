//! ROTATE・SCALE の `R`（今の向き・長さから決める）の `Session` での振る舞い（Issue #129、ADR-0088）。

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

/// (10,0)-(50,30) の線（長さ 50）を選んだところ。
fn drawing() -> (Session, Document) {
    let mut doc = Document::new();
    let line = Geometry::Line(Line::new(p(10.0, 0.0), p(50.0, 30.0)));
    let line = Entity::new(line, LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("LINE", line)))
        .expect("描ける");
    let mut s = Session::new();
    s.select_all(&doc);
    (s, doc)
}

fn lines(doc: &Document) -> Vec<(Point2, Point2)> {
    let all = doc.entities().iter();
    all.map(|(_, e)| match &e.geom {
        Geometry::Line(l) => (l.a, l.b),
        other => panic!("線分ではない: {other:?}"),
    })
    .collect()
}

fn is_line(line: (Point2, Point2), a: Point2, b: Point2) -> bool {
    line.0.eq_tol(a) && line.1.eq_tol(b)
}

/// 傾いた線を、線の上の 2 点と「0 度」で水平にする。測らなくてよい。元を残す `C` とも使える。
#[test]
fn a_slanted_line_is_made_level() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["RO", "10,0", "C", "R"]);
    click(&mut s, &mut doc, p(10.0, 0.0));
    click(&mut s, &mut doc, p(50.0, 30.0));
    s.cmdline.set_input_for_test("0");
    let far = p(0.0, 90.0);
    s.set_cursor(Some(far));
    let shown = s.preview(Some(far), &doc);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        s.readout(Some(far), &doc).as_deref(),
        Some("回転角 -36.8699°")
    );
    // 打ってからクリックしても、打った角度になる。
    click(&mut s, &mut doc, far);
    assert_eq!(s.active_command(), None);
    assert!(!s.cmdline.has_input(), "次へ漏れない");
    let made = lines(&doc);
    assert_eq!(made.len(), 2, "元も残る");
    assert!(is_line(made[1], p(10.0, 0.0), p(60.0, 0.0)), "{made:?}");
}

/// 真横・真上を指したとき、計算の丸めの分のずれを、カーソルのそばの角度に出さない。
#[test]
fn a_level_rotation_reads_as_zero() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["RO", "100.1,200.3"]);
    let noise = 200.3 * f64::EPSILON;
    for off in [-noise, 0.0, noise] {
        for (to, shown) in [
            (p(250.1, 200.3 + off), "回転角 0°"),
            (p(100.1 + off, 350.3), "回転角 90°"),
            (p(-49.9, 200.3 + off), "回転角 180°"),
            (p(100.1 + off, 50.3), "回転角 -90°"),
        ] {
            s.set_cursor(Some(to));
            assert_eq!(s.readout(Some(to), &doc).as_deref(), Some(shown), "{off:e}");
        }
    }
}

/// 元を残す `C` は、`R` の途中のどの段階でも打てる。
#[test]
fn the_original_can_be_kept_at_any_stage() {
    for (command, end) in [("RO", p(60.0, 0.0)), ("SC", p(90.0, 60.0))] {
        let value = if command == "RO" { "0" } else { "100" };
        let words = [command, "10,0", "R", "10,0", "50,30", value];
        for at in 3..words.len() {
            let (mut s, mut doc) = drawing();
            feed(&mut s, &mut doc, &words[..at]);
            assert!(s.prompt().ends_with("[コピー(C)]:"), "{}", s.prompt());
            feed(&mut s, &mut doc, &["C"]);
            assert!(s.prompt().ends_with("<コピー>:"), "{}", s.prompt());
            feed(&mut s, &mut doc, &words[at..]);
            let made = lines(&doc);
            assert_eq!(made[0], (p(10.0, 0.0), p(50.0, 30.0)), "元");
            assert_eq!(made.len(), 2, "{command} {at}");
            assert!(is_line(made[1], p(10.0, 0.0), end), "{made:?}");
        }
    }
}

/// 新しい向きは、基点から見た点でも決められる。今の角度は数でも打てる。
#[test]
fn the_new_direction_is_a_point_seen_from_the_base() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["RO", "10,0", "R", "0"]);
    click(&mut s, &mut doc, p(10.0, 80.0));
    let made = lines(&doc);
    assert!(is_line(made[0], p(10.0, 0.0), p(-20.0, 40.0)), "{made:?}");
    feed(&mut s, &mut doc, &["UNDO"]);
    assert_eq!(lines(&doc), [(p(10.0, 0.0), p(50.0, 30.0))]);
}

/// 測った長さを、打った長さにする。0 や、同じ 2 点は断って待つ。
#[test]
fn a_measured_length_becomes_the_typed_one() {
    let (mut s, mut doc) = drawing();
    feed(&mut s, &mut doc, &["SC", "10,0", "R", "0"]);
    assert!(s.prompt().starts_with("今の長さか"), "{}", s.prompt());
    feed(&mut s, &mut doc, &["10,0", "10,0"]);
    assert!(s.prompt().starts_with("長さを測る 2 点目"));
    feed(&mut s, &mut doc, &["50,30", "-5"]);
    assert!(s.prompt().starts_with("新しい長さか"));
    let at = p(110.0, 0.0);
    s.set_cursor(Some(at));
    assert_eq!(s.readout(Some(at), &doc).as_deref(), Some("尺度 2"));
    feed(&mut s, &mut doc, &["100"]);
    let made = lines(&doc);
    assert!(is_line(made[0], p(10.0, 0.0), p(90.0, 60.0)), "{made:?}");
}

/// ただの角度・尺度でも、打ちかけの数が仮の形に出て、クリックで決めてもその数になる。
#[test]
fn a_typed_number_wins_over_the_click() {
    for (command, number, end) in [("RO", "90", p(-20.0, 40.0)), ("SC", "2", p(90.0, 60.0))] {
        let (mut s, mut doc) = drawing();
        feed(&mut s, &mut doc, &[command, "10,0"]);
        s.cmdline.set_input_for_test(number);
        let far = p(500.0, 7.0);
        s.set_cursor(Some(far));
        let shown = s.preview(Some(far), &doc);
        click(&mut s, &mut doc, far);
        let made = lines(&doc);
        assert!(is_line(made[0], p(10.0, 0.0), end), "{command}: {made:?}");
        assert_eq!(shown, [Geometry::Line(Line::new(made[0].0, made[0].1))]);
    }
}
