//! 作図の描き方（Issue #129、ADR-0086）: CIRCLE の 3 点と接する円、ARC の中心・両端・続き、
//! RECTANGLE の幅と高さ・中心・傾き、POLYGON。
//!
//! 計算そのものは `cad-core` の `geom::construct` が確かめている。ここで固定するのは、どの入力で
//! どの形になるか・見えている形とできる形が同じこと・断るときに直し方が分かること。

use super::*;
use cad_core::geom::tolerance::{eq_angle, eq_len, is_zero_len};
use cad_core::geom::{Arc, Circle, Polyline};
use std::f64::consts::FRAC_PI_2;

const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 横線 (0,0)-(100,0) と縦線 (0,0)-(0,100) と、中心 (50,50)・半径 10 の円。
fn corner() -> (Session, Document) {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["L", "0,0", "100,0"]);
    esc(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["L", "0,0", "0,100"]);
    esc(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["C", "50,50", "10"]);
    (s, doc)
}

fn feed(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for t in texts {
        s.handle_submission(Submission::Text((*t).to_owned()), doc);
    }
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn esc(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Cancel, doc);
}

/// カーソルを動かしてからのクリック。
fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.set_cursor(Some(p(x, y)));
    s.handle_click(p(x, y), false, PICK, doc, &mut selection::ScanAll);
}

fn last(doc: &Document) -> Geometry {
    let last = doc.entities().iter().last();
    last.expect("図形がある").1.geom.clone()
}

fn circle(doc: &Document) -> Circle {
    match last(doc) {
        Geometry::Circle(c) => c,
        other => panic!("円のはず: {other:?}"),
    }
}

fn arc(doc: &Document) -> Arc {
    match last(doc) {
        Geometry::Arc(a) => a,
        other => panic!("円弧のはず: {other:?}"),
    }
}

fn polyline(doc: &Document) -> Polyline {
    match last(doc) {
        Geometry::Polyline(poly) => poly,
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

fn last_error(s: &Session) -> String {
    let errors = s.cmdline.history().filter(|l| l.kind == LineKind::Error);
    errors.last().map(|l| l.text.clone()).unwrap_or_default()
}

fn assert_circle(c: Circle, x: f64, y: f64, radius: f64) {
    let is_same = c.center.eq_tol(p(x, y)) && eq_len(c.radius, radius);
    assert!(is_same, "{c:?}（({x}, {y}) 半径 {radius} のはず）");
}

/// 頂点が、順番どおりに `want` か。
fn assert_corners(poly: &Polyline, want: &[(f64, f64)]) {
    let got: Vec<Point2> = poly.points().collect();
    let is_same =
        got.len() == want.len() && got.iter().zip(want).all(|(g, (x, y))| g.eq_tol(p(*x, *y)));
    assert!(poly.closed && is_same, "{got:?}（{want:?} のはず）");
}

/// 見えている形を `cursor` でクリックすると、そのとおりの図形が 1 つでき、1 回の取り消しで消える。
fn click_makes_what_is_shown(s: &mut Session, doc: &mut Document, cursor: Point2) {
    s.set_cursor(Some(cursor));
    let shown = s.preview(Some(cursor), doc);
    let count = doc.entities().len();
    click(s, doc, cursor.x, cursor.y);
    assert_eq!(doc.entities().len(), count + 1, "{}", last_error(s));
    assert!(shown.contains(&last(doc)), "{shown:?} と {:?}", last(doc));
    assert!(!s.has_active_tool());
    doc.undo().expect("取り消せる");
    assert_eq!(doc.entities().len(), count);
}

// ---- CIRCLE ------------------------------------------------------------------

#[test]
fn a_circle_through_three_points() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["C", "3P", "0,0"]);
    assert_eq!(s.preview(Some(p(5.0, 5.0)), &doc).len(), 1, "2 点目まで");
    feed(&mut s, &mut doc, &["0,0"]);
    assert_eq!(last_error(&s), "同じ点が指定されました");
    feed(&mut s, &mut doc, &["10,0", "20,0"]);
    assert!(last_error(&s).contains("一直線"), "{}", last_error(&s));
    click_makes_what_is_shown(&mut s, &mut doc, p(5.0, 5.0));
    feed(&mut s, &mut doc, &["C", "3P", "0,0", "10,0", "5,5"]);
    assert_circle(circle(&doc), 5.0, 0.0, 5.0);
}

/// 2 本の線と半径。4 つの隅のうち、指した側。
#[test]
fn a_circle_touching_two_lines_with_a_radius() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    assert_eq!(s.held_parts(&doc).len(), 1, "指した線に印");
    click(&mut s, &mut doc, 40.0, 0.0);
    assert!(last_error(&s).contains("重なって"), "{}", last_error(&s));
    click(&mut s, &mut doc, 0.0, 30.0);
    assert_eq!(s.held_parts(&doc).len(), 2);
    feed(&mut s, &mut doc, &["0"]);
    assert!(last_error(&s).contains("0 より大きい"));
    // マウスだけでも決まる。カーソルを通り、見えている円になる。
    click_makes_what_is_shown(&mut s, &mut doc, p(8.0, 4.0));
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    feed(&mut s, &mut doc, &["6*2"]);
    assert_circle(circle(&doc), 12.0, 12.0, 12.0);
}

/// 線と円。小さすぎる半径は、いくつ以上なら届くかを言う。
#[test]
fn a_radius_that_cannot_reach_says_how_large_it_must_be() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 50.0, 0.0);
    click(&mut s, &mut doc, 50.0, 40.0);
    feed(&mut s, &mut doc, &["5"]);
    assert!(last_error(&s).contains("20 以上"), "{}", last_error(&s));
    assert!(s.has_active_tool());
    feed(&mut s, &mut doc, &["20"]);
    assert_circle(circle(&doc), 50.0, 20.0, 20.0);
}

/// 平行な 2 本の間では、半径は 1 つしかない。聞かずに描き、そう言う。
#[test]
fn between_parallel_lines_the_radius_is_not_asked() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["L", "0,30", "100,30"]);
    esc(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 60.0, 0.0);
    click(&mut s, &mut doc, 60.0, 30.0);
    assert!(!s.has_active_tool());
    assert_circle(circle(&doc), 60.0, 15.0, 15.0);
    let told = s.cmdline.history().last().expect("知らせる");
    assert!(told.text.contains("15 に決まる"), "{}", told.text);
}

/// 3 つに接する円。乗せただけで見え、クリックするとそのとおりになる。
#[test]
fn a_circle_touching_three_shapes() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["C", "TTT"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    // 何も指していない所のクリックは断るので、描けるように見せない。
    assert_eq!(s.preview(Some(p(20.0, 20.0)), &doc), []);
    let at = p(43.0, 43.0);
    let id = doc.entities().iter().last().expect("円").0;
    let target = ClickTarget::Entity { id, at };
    let shown = s.entity_preview(&target, &doc, &mut Boundaries::default());
    let shown = shown.expect("できる").expect("見える");
    click(&mut s, &mut doc, at.x, at.y);
    let made = circle(&doc);
    assert_eq!(shown.added, vec![Geometry::Circle(made)]);
    assert!(eq_len(made.center.x, made.radius) && eq_len(made.center.y, made.radius));
    let gap = made.center.dist(p(50.0, 50.0));
    assert!(eq_len(gap, made.radius + 10.0), "{made:?}");
}

/// 接する相手にできない図形と、何も無い所。
#[test]
fn only_lines_and_circles_can_be_touched() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["T", "200,200", "ABC"]);
    enter(&mut s, &mut doc);
    esc(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 300.0, 300.0);
    assert!(
        last_error(&s).contains("上をクリック"),
        "{}",
        last_error(&s)
    );
    let text = doc.entities().iter().last().expect("文字").0;
    let target = ClickTarget::Entity {
        id: text,
        at: p(200.0, 200.0),
    };
    let refused = s.entity_preview(&target, &doc, &mut Boundaries::default());
    assert!(refused.expect_err("断る").contains("線分・作図線"));
}

// ---- ARC ---------------------------------------------------------------------

/// 中心 → 始点 → 終点。反時計回りが基本で、`R` で逆に回る。
#[test]
fn an_arc_from_its_center() {
    let start = ["A", "C", "0,0", "10,0"];
    for (end, sweep, from) in [
        (&["0,20"][..], 90.0, 0.0),
        (&["R", "0,20"], 270.0, 90.0),
        (&["R", "R", "0,20"], 90.0, 0.0),
        (&["30"], 30.0, 0.0),
        (&["-30"], 30.0, -30.0),
        (&["R", "30"], 30.0, -30.0),
        (&["360/8"], 45.0, 0.0),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &[&start[..], end].concat());
        let a = arc(&doc);
        assert!(
            a.center.eq_tol(p(0.0, 0.0)) && eq_len(a.radius, 10.0),
            "{end:?}: {a:?}"
        );
        assert!(
            eq_angle(a.sweep(), f64::to_radians(sweep)),
            "{end:?}: {a:?}"
        );
        assert!(
            eq_angle(a.start_angle, f64::to_radians(from)),
            "{end:?}: {a:?}"
        );
    }
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &start);
    for bad in ["0", "360", "-400"] {
        feed(&mut s, &mut doc, &[bad]);
        assert!(
            last_error(&s).contains("360 より小さい"),
            "{bad}: {}",
            last_error(&s)
        );
    }
    feed(&mut s, &mut doc, &["0,0"]);
    assert!(
        last_error(&s).contains("中心と重なって"),
        "{}",
        last_error(&s)
    );
    click_makes_what_is_shown(&mut s, &mut doc, p(-7.0, 3.0));
}

/// 両端 → 半径・中心角・通過点。どちらへふくらむかは、カーソルのある側。
#[test]
fn an_arc_from_its_ends() {
    let ends = ["A", "E", "0,0", "10,0"];
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &ends);
    feed(&mut s, &mut doc, &["3"]);
    assert!(last_error(&s).contains("5 以上"), "{}", last_error(&s));
    for (cursor, value, radius, above) in [
        (p(5.0, 1.0), "13", 13.0, true),
        (p(5.0, -1.0), "13", 13.0, false),
        (p(5.0, 20.0), "13", 13.0, true),
    ] {
        s.set_cursor(Some(cursor));
        feed(&mut s, &mut doc, &[value]);
        let a = arc(&doc);
        assert!(eq_len(a.radius, radius), "{a:?}");
        assert_eq!(a.mid_point().y > 0.0, above, "{cursor:?}: {a:?}");
        // 遠くを指していれば、長いほうの弧。
        assert_eq!(a.sweep() > std::f64::consts::PI, cursor.y > 10.0, "{a:?}");
        doc.undo().expect("取り消せる");
        feed(&mut s, &mut doc, &ends);
    }
    s.set_cursor(Some(p(5.0, -1.0)));
    feed(&mut s, &mut doc, &["A", "360"]);
    assert!(last_error(&s).contains("360 より小さい"));
    feed(&mut s, &mut doc, &["90"]);
    let a = arc(&doc);
    assert!(
        eq_angle(a.sweep(), FRAC_PI_2) && a.mid_point().y < 0.0,
        "{a:?}"
    );
    doc.undo().expect("取り消せる");
    feed(&mut s, &mut doc, &ends);
    click_makes_what_is_shown(&mut s, &mut doc, p(4.0, 7.0));
}

/// 始点の代わりの `Enter` で、直前の線の終わりから、折れずに続く。
#[test]
fn an_arc_continues_the_last_line() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["A"]);
    enter(&mut s, &mut doc);
    assert!(
        last_error(&s).contains("まだありません"),
        "{}",
        last_error(&s)
    );
    assert!(s.has_active_tool());
    esc(&mut s, &mut doc);

    feed(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["A"]);
    enter(&mut s, &mut doc);
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)));
    feed(&mut s, &mut doc, &["30,0"]);
    assert!(last_error(&s).contains("まっすぐ先"), "{}", last_error(&s));
    click_makes_what_is_shown(&mut s, &mut doc, p(20.0, 10.0));
    feed(&mut s, &mut doc, &["A"]);
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["20,10"]);
    let a = arc(&doc);
    assert!(
        a.center.eq_tol(p(10.0, 10.0)) && eq_len(a.radius, 10.0),
        "{a:?}"
    );

    // 円弧からは、カーソルに近いほうの端から続く。
    for (cursor, start, to, center) in [
        (p(22.0, 12.0), p(20.0, 10.0), "0,10", p(10.0, 10.0)),
        (p(9.0, -1.0), p(10.0, 0.0), "0,10", p(10.0, 10.0)),
    ] {
        s.set_cursor(Some(cursor));
        feed(&mut s, &mut doc, &["A"]);
        enter(&mut s, &mut doc);
        assert_eq!(s.last_point().map(|q| q.eq_tol(start)), Some(true));
        feed(&mut s, &mut doc, &[to]);
        let a = arc(&doc);
        assert!(a.center.eq_tol(center), "{a:?}");
        doc.undo().expect("取り消せる");
    }
}

// ---- RECTANGLE ---------------------------------------------------------------

/// 幅と高さ。伸びる側はカーソルのある側で、片方だけなら、もう片方はカーソルの所まで。
#[test]
fn a_rectangle_from_its_width_and_height() {
    let values = |width, height| dimension::DimValues {
        width,
        height,
        ..dimension::DimValues::default()
    };
    for (cursor, v, far) in [
        (p(20.0, 9.0), values(Some(8.0), Some(5.0)), (9.0, 6.0)),
        (p(-20.0, 9.0), values(Some(8.0), Some(5.0)), (-7.0, 6.0)),
        (p(-20.0, -9.0), values(Some(8.0), Some(5.0)), (-7.0, -4.0)),
        (p(20.0, -9.0), values(Some(8.0), None), (9.0, -9.0)),
        (p(20.0, -9.0), values(None, Some(5.0)), (20.0, -4.0)),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["REC", "1,1"]);
        s.set_cursor(Some(cursor));
        s.handle_submission(Submission::Dimension(v), &mut doc);
        let (x, y) = far;
        assert_corners(&polyline(&doc), &[(1.0, 1.0), (x, 1.0), (x, y), (1.0, y)]);
    }
    // 欄の無いとき（動的入力がオフ）の数値 1 つは幅。
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "0,0"]);
    s.set_cursor(Some(p(-3.0, 4.0)));
    feed(&mut s, &mut doc, &["5*2"]);
    assert_corners(
        &polyline(&doc),
        &[(0.0, 0.0), (-10.0, 0.0), (-10.0, 4.0), (0.0, 4.0)],
    );
    // カーソルが無ければ、片方だけでは決まらない。
    feed(&mut s, &mut doc, &["REC", "0,0"]);
    s.set_cursor(None);
    feed(&mut s, &mut doc, &["5"]);
    assert!(
        last_error(&s).contains("幅と高さを両方"),
        "{}",
        last_error(&s)
    );
    feed(&mut s, &mut doc, &["-5"]);
    assert!(
        last_error(&s).contains("0 より大きい"),
        "{}",
        last_error(&s)
    );
}

/// 中心から。幅と高さは、矩形全体の大きさ。
#[test]
fn a_rectangle_from_its_center() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "C", "10,10"]);
    click_makes_what_is_shown(&mut s, &mut doc, p(13.0, 12.0));
    feed(&mut s, &mut doc, &["REC", "C", "10,10"]);
    s.set_cursor(Some(p(50.0, 50.0)));
    let v = dimension::DimValues {
        width: Some(6.0),
        height: Some(4.0),
        ..dimension::DimValues::default()
    };
    s.handle_submission(Submission::Dimension(v), &mut doc);
    assert_corners(
        &polyline(&doc),
        &[(7.0, 8.0), (13.0, 8.0), (13.0, 12.0), (7.0, 12.0)],
    );
}

/// 傾けて。辺を決めてから、高さをカーソルか数値で決める。角丸も効く。
#[test]
fn a_tilted_rectangle() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "R", "0,0", "0,0"]);
    assert_eq!(last_error(&s), "同じ点が指定されました");
    feed(&mut s, &mut doc, &["4,3"]);
    feed(&mut s, &mut doc, &["8,6"]);
    assert!(last_error(&s).starts_with("面積が 0 の矩形です"));
    feed(&mut s, &mut doc, &["-2"]);
    assert!(
        last_error(&s).contains("側はカーソル"),
        "{}",
        last_error(&s)
    );
    click_makes_what_is_shown(&mut s, &mut doc, p(0.0, 5.0));
    for (cursor, third) in [(p(0.0, 5.0), (-2.0, 11.0)), (p(5.0, 0.0), (10.0, -5.0))] {
        feed(&mut s, &mut doc, &["REC", "R", "0,0", "4,3"]);
        s.set_cursor(Some(cursor));
        feed(&mut s, &mut doc, &["10"]);
        let got = polyline(&doc).vertices[2].point;
        assert!(got.eq_tol(p(third.0, third.1)), "{got:?}");
    }
    feed(&mut s, &mut doc, &["REC", "F", "1", "R", "0,0", "40,30"]);
    s.set_cursor(Some(p(0.0, 50.0)));
    feed(&mut s, &mut doc, &["10"]);
    assert_eq!(polyline(&doc).vertex_count(), 8, "角丸");
}

/// 直交が入っていても、対角の点と向かいの辺には効かない。傾ける辺には効く。
#[test]
fn ortho_is_only_for_the_tilted_edge() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    for start in [&["REC", "0,0"][..], &["REC", "C", "0,0"]] {
        feed(&mut s, &mut doc, start);
        assert_eq!(s.tracking_base(), None, "{start:?}");
        esc(&mut s, &mut doc);
    }
    feed(&mut s, &mut doc, &["REC", "R", "1,2"]);
    assert_eq!(s.tracking_base(), Some(p(1.0, 2.0)));
    feed(&mut s, &mut doc, &["5,2"]);
    assert_eq!(s.tracking_base(), None);
}

// ---- POLYGON -----------------------------------------------------------------

#[test]
fn a_polygon_from_its_center() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["POL"]);
    assert_eq!(s.active_command(), Some("POLYGON"));
    for bad in ["2", "1025", "4.5", "-3"] {
        feed(&mut s, &mut doc, &[bad]);
        assert!(
            last_error(&s).contains("3 〜 1024"),
            "{bad}: {}",
            last_error(&s)
        );
    }
    // 内接: 指した点が角。打った半径なら、下の辺が水平。
    feed(&mut s, &mut doc, &["4", "0,0"]);
    click_makes_what_is_shown(&mut s, &mut doc, p(3.0, 4.0));
    feed(&mut s, &mut doc, &["POL", "4", "0,0", "10,0"]);
    assert_corners(
        &polyline(&doc),
        &[(10.0, 0.0), (0.0, 10.0), (-10.0, 0.0), (0.0, -10.0)],
    );
    // 辺の数は覚えていて、いきなり中心を指せる。外接: 指した点が辺の真ん中。
    feed(&mut s, &mut doc, &["POL"]);
    assert!(s.prompt().contains("4 角形のまま"), "{}", s.prompt());
    feed(&mut s, &mut doc, &["0,0", "C", "10,0"]);
    assert_corners(
        &polyline(&doc),
        &[(10.0, 10.0), (-10.0, 10.0), (-10.0, -10.0), (10.0, -10.0)],
    );
    // 外接も覚えている。
    feed(&mut s, &mut doc, &["POL", "3", "0,0", "2"]);
    let made = polyline(&doc);
    let ys: Vec<f64> = made.points().map(|q| q.y).collect();
    let lowest = ys.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(eq_len(lowest, -2.0), "下の辺が水平で、円に触れる: {ys:?}");
    assert_eq!(ys.iter().filter(|y| eq_len(**y, lowest)).count(), 2);
    feed(&mut s, &mut doc, &["POL", "3", "0,0", "I", "2"]);
    let made = polyline(&doc);
    assert!(
        made.points().all(|q| eq_len(q.dist(p(0.0, 0.0)), 2.0)),
        "{made:?}"
    );
}

#[test]
fn a_polygon_from_an_edge() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["POL", "4", "E", "0,0"]);
    feed(&mut s, &mut doc, &["0,0"]);
    assert_eq!(last_error(&s), "同じ点が指定されました");
    click_makes_what_is_shown(&mut s, &mut doc, p(3.0, 1.0));
    feed(&mut s, &mut doc, &["POL", "E", "0,0"]);
    s.set_cursor(Some(p(50.0, 0.0)));
    feed(&mut s, &mut doc, &["10"]);
    assert_corners(
        &polyline(&doc),
        &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
    );
    assert!(is_zero_len(polyline(&doc).vertices[0].bulge));
}

/// 別名と、似た名前の候補。`PO` の先頭は、いままでどおり POLYLINE。
#[test]
fn pol_is_the_polygon_and_po_is_still_the_polyline() {
    let first = |typed: &str| tools::suggestions(typed).first().map(|c| c.name);
    assert_eq!(first("POL"), Some("POLYGON"));
    assert_eq!(first("PO"), Some("POLYLINE"));
    assert_eq!(first("POLY"), Some("POLYLINE"));
    assert_eq!(first("PL"), Some("POLYLINE"));
}

// ---- 言われたとおりにすると描ける・大きすぎる値 ----------------------------------

/// 断る知らせに出てきた下限を、そのまま打つと描ける。
#[test]
fn the_told_least_radius_draws_the_arc() {
    for (x, y) in [
        (20.0, 20.0),
        (10.0, 0.0),
        (1.0, 3.0),
        (0.001, 0.002),
        (7.7, 1234.5),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(
            &mut s,
            &mut doc,
            &["A", "E", "0,0", &format!("{x},{y}"), "0.0001"],
        );
        let why = last_error(&s);
        let least = why
            .split_once("届きません。")
            .and_then(|(_, rest)| rest.split_once(" 以上"));
        let least = least
            .unwrap_or_else(|| panic!("下限を言う: {why}"))
            .0
            .to_owned();
        feed(&mut s, &mut doc, &[&least]);
        assert_eq!(doc.entities().len(), 1, "{least}: {}", last_error(&s));
    }
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["A", "E", "0,0", "20,20", "14"]);
    assert!(
        last_error(&s).contains("14.1422 以上"),
        "{}",
        last_error(&s)
    );
}

/// 打った値が大きすぎる・小さすぎるときは、その値のせいだと言う。
#[test]
fn a_value_that_makes_a_straight_arc_is_blamed() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["A", "E", "0,0", "10,0", "1e200"]);
    assert!(
        last_error(&s).contains("半径が大きすぎて"),
        "{}",
        last_error(&s)
    );
    feed(&mut s, &mut doc, &["A", "0.0000000001"]);
    assert!(
        last_error(&s).contains("この中心角では"),
        "{}",
        last_error(&s)
    );
    assert!(s.has_active_tool() && doc.entities().is_empty());
}

/// 打った値は有限でも、できる座標が無限大になる形は、図面に入れない。
#[test]
fn shapes_too_large_for_the_drawing_are_refused() {
    for (steps, why) in [
        (&["POL", "3", "0,0", "C", "1e308"][..], "半径が大きすぎます"),
        (
            &["POL", "4", "0,0", "C", "@1e308,1e308"],
            "半径が大きすぎます",
        ),
        (&["POL", "3", "E", "-1e308,0", "1e308,0"], "大きすぎて"),
        (&["REC", "C", "-1e308,0", "1e308,5"], "大きすぎて"),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, steps);
        assert!(doc.entities().is_empty(), "{steps:?}");
        assert!(s.has_active_tool(), "{steps:?}: 打ち直せる");
        assert!(
            last_error(&s).contains(why),
            "{steps:?}: {}",
            last_error(&s)
        );
        assert!(s
            .preview(Some(p(1.0, 1.0)), &doc)
            .iter()
            .all(|g| g.validate().is_ok()));
    }
}

/// ロックしたレイヤの線にも接する円を描ける。線は変わらない。
#[test]
fn locked_shapes_can_be_touched() {
    use cad_core::command::SetLayerProperties;
    let lock = || Box::new(SetLayerProperties::new(cad_core::LayerId::ZERO).locked(true));
    let (mut s, mut doc) = corner();
    s.apply_external(lock(), &mut doc);
    feed(&mut s, &mut doc, &["C", "TTR"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    feed(&mut s, &mut doc, &["12"]);
    assert_circle(circle(&doc), 12.0, 12.0, 12.0);
    feed(&mut s, &mut doc, &["C", "TTT"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    click(&mut s, &mut doc, 43.0, 43.0);
    assert_eq!(doc.entities().len(), 5, "{}", last_error(&s));
}

/// `T` でも `TTR` を始められる。
#[test]
fn t_starts_the_circle_by_two_touches_and_a_radius() {
    let (mut s, mut doc) = corner();
    feed(&mut s, &mut doc, &["C", "t"]);
    click(&mut s, &mut doc, 30.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    feed(&mut s, &mut doc, &["10"]);
    assert_circle(circle(&doc), 10.0, 10.0, 10.0);
}

/// 辺の数は、中心を指すまで打ち直せる。
#[test]
fn the_number_of_sides_can_be_retyped() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["POL", "8", "5", "2"]);
    assert!(last_error(&s).contains("整数"), "{}", last_error(&s));
    assert!(s.prompt().contains("5 角形の中心点"), "{}", s.prompt());
    feed(&mut s, &mut doc, &["0,0", "10"]);
    let made = doc.entities().iter().last().expect("描けた").1;
    assert!(matches!(&made.geom, Geometry::Polyline(p) if p.vertex_count() == 5));
}

/// 断るときは、次にどうすればよいかも言う。
#[test]
fn refusals_tell_what_to_do_next() {
    for (input, hint) in [
        (&["REC", "0,0", "10,0"][..], "離れた点"),
        (&["REC", "R", "0,0", "10,0", "5,0"], "辺から離れた点"),
        (&["C", "3P", "0,0", "10,0", "5,0"], "線から離れた点"),
        (&["A", "0,0", "10,0", "5,0"], "線から離れた点"),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, input);
        assert!(
            last_error(&s).contains(hint),
            "{input:?}: {}",
            last_error(&s)
        );
    }
}
