//! BREAK（図形の一部を消す・分ける）の `Session` での振る舞い（Issue #129、ADR-0087）。

use super::*;
use cad_core::command::{
    AddEntities, CreateGroup, DefineComponent, InsertInstance, ReplaceGeometries, SetBinding,
    SetDefinitionParams,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Circle, Line, Polyline, Xline};
use cad_core::{Entity, LayerId};

const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Geometry {
    Geometry::Line(Line::new(p(ax, ay), p(bx, by)))
}

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

/// カーソルを動かしてからクリックする（`snapped` に吸い付いた点を `at` にする）。
fn click(s: &mut Session, doc: &mut Document, at: Point2) {
    s.set_cursor(Some(at));
    s.handle_click(at, false, PICK, doc, &mut selection::ScanAll);
}

fn drawing(geoms: impl IntoIterator<Item = Geometry>) -> (Session, Document) {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("LINE", entities.collect())))
        .expect("描ける");
    (Session::new(), doc)
}

fn shapes(doc: &Document) -> Vec<Geometry> {
    doc.entities().iter().map(|(_, e)| e.geom.clone()).collect()
}

fn removed(s: &Session, doc: &Document, at: Point2) -> Vec<Geometry> {
    s.outcome(Some(at), doc).expect("見えている").removed
}

/// 見えていた所だけが消え、続けて別の線も切れる。Undo 1 回で 1 か所戻る。
#[test]
fn what_was_shown_is_what_disappears() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0)]);
    let id = doc.entities().ids().next().expect("ある");
    feed(&mut s, &mut doc, "BR");
    click(&mut s, &mut doc, p(20.0, 0.2));
    // カーソルが線から離れていても、線の上に落とした所まで。
    assert_eq!(
        removed(&s, &doc, p(50.0, 30.0)),
        [line(20.0, 0.0, 50.0, 0.0)]
    );
    click(&mut s, &mut doc, p(50.0, 30.0));
    let halves = [line(0.0, 0.0, 20.0, 0.0), line(50.0, 0.0, 100.0, 0.0)];
    assert_eq!(shapes(&doc), halves);
    assert!(doc.entities().get(id).is_some(), "先頭は元の線");

    // 長さで。指したほうへ、その長さだけ消える。
    click(&mut s, &mut doc, p(60.0, 0.0));
    s.set_cursor(Some(p(90.0, 5.0)));
    feed(&mut s, &mut doc, "10");
    assert_eq!(doc.entities().len(), 3);
    assert_eq!(shapes(&doc)[2], line(70.0, 0.0, 100.0, 0.0));
    assert_eq!(s.active_command(), Some("BREAK"));
    s.handle_submission(Submission::Empty, &mut doc);
    assert_eq!(s.active_command(), None);
    doc.undo().expect("戻せる");
    assert_eq!(shapes(&doc), halves);
}

/// 円は短いほうが消え、`R` で反対側になる。クリックする前に見える。
#[test]
fn the_other_side_of_a_circle_can_be_chosen() {
    let circle = Geometry::Circle(Circle::new(p(0.0, 0.0), 10.0));
    let (mut s, mut doc) = drawing([circle]);
    feed(&mut s, &mut doc, "BR");
    click(&mut s, &mut doc, p(10.0, 0.0));
    let to = p(0.0, 10.0);
    let sweep = |g: &Geometry| match g {
        Geometry::Arc(a) => a.sweep().to_degrees(),
        other => panic!("円弧でない: {other:?}"),
    };
    assert!(eq_len(sweep(&removed(&s, &doc, to)[0]), 90.0));
    feed(&mut s, &mut doc, "R");
    assert!(eq_len(sweep(&removed(&s, &doc, to)[0]), 270.0));
    click(&mut s, &mut doc, to);
    assert!(eq_len(sweep(&shapes(&doc)[0]), 90.0));
}

/// 1 点で分ける。何も消えず、グループは両方が引き継ぐ。
#[test]
fn splitting_keeps_everything_and_the_group() {
    let path = Polyline::new(vec![p(0.0, 0.0), p(40.0, 0.0), p(40.0, 30.0)], false);
    let (mut s, mut doc) = drawing([Geometry::Polyline(path)]);
    let id = doc.entities().ids().next().expect("ある");
    doc.apply(Box::new(CreateGroup::new("GROUP", "柱", vec![id])))
        .expect("まとめられる");
    feed(&mut s, &mut doc, "BR");
    feed(&mut s, &mut doc, "S");
    click(&mut s, &mut doc, p(40.0, 10.0));
    let length = |g: &Geometry| match g {
        Geometry::Polyline(p) => p.length(),
        other => panic!("{other:?}"),
    };
    let lengths: Vec<f64> = shapes(&doc).iter().map(length).collect();
    assert!(eq_len(lengths[0], 50.0) && eq_len(lengths[1], 20.0));
    let groups: Vec<_> = doc.entities().iter().map(|(_, e)| e.group).collect();
    assert!(groups[0].is_some() && groups[0] == groups[1]);
}

/// 吸い付いた点で切る。円の中心に吸い付いているときは、指した所で切る。
#[test]
fn the_snapped_point_is_used_only_when_it_is_on_the_shape() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0)]);
    feed(&mut s, &mut doc, "BR");
    feed(&mut s, &mut doc, "S");
    s.set_cursor(Some(p(30.0, 0.0)));
    s.set_snapped(Some(SnapKind::Intersection));
    s.handle_click(p(30.3, 0.2), false, PICK, &mut doc, &mut selection::ScanAll);
    assert_eq!(shapes(&doc)[0], line(0.0, 0.0, 30.0, 0.0));

    let circle = Geometry::Circle(Circle::new(p(0.0, 0.0), 0.4));
    let (mut s, mut doc) = drawing([circle]);
    feed(&mut s, &mut doc, "BR");
    s.set_cursor(Some(p(0.0, 0.0)));
    s.set_snapped(Some(SnapKind::Center));
    s.handle_click(p(0.0, 0.39), false, PICK, &mut doc, &mut selection::ScanAll);
    s.set_snapped(None);
    let Geometry::Arc(gone) = &removed(&s, &doc, p(-1.0, 0.0))[0] else {
        panic!("円弧")
    };
    assert!(eq_len(gone.start_angle, std::f64::consts::FRAC_PI_2));
}

/// 切れない図形は、乗せたときとクリックしたときに同じ理由を言う。
#[test]
fn shapes_that_cannot_be_cut_say_why() {
    let endless = Geometry::Xline(Xline::at_angle(p(0.0, 0.0), 0.0));
    let (mut s, mut doc) = drawing([endless]);
    let id = doc.entities().ids().next().expect("ある");
    feed(&mut s, &mut doc, "BR");
    let target = ClickTarget::Entity {
        id,
        at: p(3.0, 0.0),
    };
    let why = s.entity_preview(&target, &doc, &mut Boundaries::default());
    let why = why.expect_err("切れない");
    assert!(why.contains("片側だけ"), "{why}");
    click(&mut s, &mut doc, p(3.0, 0.0));
    let told = s.cmdline.history().any(|l| l.text.contains(&why));
    assert!(told);
    assert_eq!(s.active_command(), Some("BREAK"));
}

/// 編集中のコンポーネントの、式で長さの決まる線を切っても、書き戻したときに元の長さへ戻らない。
/// 式が外れたことは知らせる。
#[test]
fn cutting_a_line_driven_by_an_expression_stays_cut() {
    let mut doc = Document::new();
    let part = Entity::new(line(0.0, 0.0, 10.0, 0.0), LayerId::ZERO);
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "BOX",
        Point2::ORIGIN,
        vec![part],
    )))
    .expect("作れる");
    let def = doc.definitions().by_name("BOX").expect("ある");
    let width = ParamDecl::number("幅", 10.0);
    doc.apply(Box::new(SetDefinitionParams::new("PA", def, vec![width])))
        .expect("宣言できる");
    let expr = cad_core::expr::parse("幅").expect("読める");
    doc.apply(Box::new(SetBinding::new(
        "BIND",
        def,
        Binding::new(0, Slot::LineBx, expr),
    )))
    .expect("結べる");
    let placement = Placement::at(Point2::ORIGIN);
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        placement,
        LayerId::ZERO,
    )))
    .expect("置ける");

    let mut s = Session::new();
    feed(&mut s, &mut doc, "EDITCOMP");
    click(&mut s, &mut doc, p(5.0, 0.0));
    assert!(s.editing().is_some(), "前提: 編集中");
    feed(&mut s, &mut doc, "BR");
    click(&mut s, &mut doc, p(4.0, 0.0));
    click(&mut s, &mut doc, p(20.0, 0.0));
    let is_told = s
        .cmdline
        .history()
        .any(|l| l.kind == LineKind::Warning && l.text.contains("式が外れ"));
    assert!(is_told);
    s.handle_submission(Submission::Empty, &mut doc);
    feed(&mut s, &mut doc, "ENDCOMP");
    let def = doc.definitions().by_name("BOX").expect("ある");
    let parts = &doc.definitions().get(def).expect("ある").entities;
    let shapes: Vec<&Geometry> = parts.iter().map(|e| &e.geom).collect();
    assert_eq!(shapes, [&line(0.0, 0.0, 4.0, 0.0)]);
}

/// 線の上の座標を打って始められる。画面で読んだ 4 桁の値でもよい。カーソルの吸い付いた点には引かれない。
#[test]
fn a_typed_point_on_a_line_starts_the_cut() {
    let slope = line(0.0, 0.0, 90.0, 30.0);
    let (mut s, mut doc) = drawing([line(0.0, 50.0, 100.0, 50.0), slope]);
    feed(&mut s, &mut doc, "BR");
    s.set_cursor(Some(p(50.0, 50.0)));
    s.set_snapped(Some(SnapKind::Midpoint));
    feed(&mut s, &mut doc, "20,50");
    s.set_snapped(None);
    s.set_cursor(Some(p(90.0, 40.0)));
    feed(&mut s, &mut doc, "15");
    assert_eq!(shapes(&doc)[0], line(0.0, 50.0, 20.0, 50.0));
    assert_eq!(shapes(&doc)[2], line(35.0, 50.0, 100.0, 50.0));

    feed(&mut s, &mut doc, "10,3.3333");
    let gone = removed(&s, &doc, p(90.0, 30.0));
    let Geometry::Line(gone) = &gone[0] else {
        panic!("線分: {gone:?}")
    };
    assert!((gone.a.x - 10.0).abs() < crate::properties::SHOWN_STEP);
    assert!(eq_len(gone.b.y, 30.0));
}

/// 打った座標に線が無い・いくつもある・切れない線だけのときは、それぞれの理由を言って待つ。
#[test]
fn a_typed_point_that_decides_nothing_is_refused() {
    let endless = Geometry::Xline(Xline::at_angle(p(0.0, 80.0), 0.0));
    let shapes = [
        line(0.0, 0.0, 100.0, 0.0),
        line(50.0, 0.0, 50.0, 40.0),
        endless,
    ];
    for (typed, why) in [
        ("30,1", "図形がありません"),
        ("50,0", "いくつも通る"),
        ("10,80", "片側だけ"),
    ] {
        let (mut s, mut doc) = drawing(shapes.clone());
        feed(&mut s, &mut doc, "BR");
        feed(&mut s, &mut doc, typed);
        let last = s.cmdline.history().last().expect("言う").text.clone();
        assert!(last.contains(why), "{typed}: {last}");
        assert_eq!(s.held_parts(&doc), [], "{typed}");
        assert_eq!(s.active_command(), Some("BREAK"));
    }
}

/// 2 点の中点から始められる。2 つ目の点に吸い付いていなくてもよい。中点に線が無ければ断る。
#[test]
fn the_middle_of_two_points_starts_the_cut() {
    for (y, is_on_line) in [(10.0, true), (12.0, false)] {
        let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0)]);
        feed(&mut s, &mut doc, "BR");
        feed(&mut s, &mut doc, "M2P");
        click(&mut s, &mut doc, p(20.0, -10.0));
        click(&mut s, &mut doc, p(40.0, y));
        assert_eq!(!s.held_parts(&doc).is_empty(), is_on_line, "{y}");
        if !is_on_line {
            let last = s.cmdline.history().last().expect("言う").text.clone();
            assert!(last.contains("そこに図形がありません"), "{last}");
            continue;
        }
        click(&mut s, &mut doc, p(50.0, 0.0));
        assert_eq!(shapes(&doc)[0], line(0.0, 0.0, 30.0, 0.0));
        assert_eq!(shapes(&doc)[1], line(50.0, 0.0, 100.0, 0.0));
    }
}

/// 1 点目を指した後に、パネルなどで同じ線の形が変わったら、見える形も変わる。前の形を使い回さない。
#[test]
fn a_line_changed_midway_is_worked_out_again() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0)]);
    let id = doc.entities().ids().next().expect("ある");
    feed(&mut s, &mut doc, "BR");
    click(&mut s, &mut doc, p(20.0, 0.0));
    let to = p(200.0, 0.0);
    assert_eq!(removed(&s, &doc, to), [line(20.0, 0.0, 100.0, 0.0)]);
    let longer = line(0.0, 0.0, 150.0, 0.0);
    let change = ReplaceGeometries::one("PROPERTIES", id, longer);
    s.apply_external(Box::new(change), &mut doc);
    assert_eq!(s.active_command(), Some("BREAK"), "前提: 続いている");
    assert_eq!(removed(&s, &doc, to), [line(20.0, 0.0, 150.0, 0.0)]);
}
