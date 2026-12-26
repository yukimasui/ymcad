//! LENGTHEN（端を動かして長さを変える）の `Session` での振る舞い（Issue #129、ADR-0087）。

use super::*;
use cad_core::command::{
    AddEntities, DefineComponent, InsertInstance, SetBinding, SetDefinitionParams,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Arc, Circle, Line};
use cad_core::{DimShape, Dimension, Entity, LayerId};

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

/// カーソルで動かす。増える所・消える所が見え、見えたとおりになる。続けて別の端も動かせる。
#[test]
fn an_end_follows_the_cursor() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0)]);
    feed(&mut s, &mut doc, "LEN");
    click(&mut s, &mut doc, p(80.0, 0.0));
    let shown = s.outcome(Some(p(130.0, 20.0)), &doc).expect("見える");
    assert_eq!(shown.added, [line(100.0, 0.0, 130.0, 0.0)]);
    let told = s.readout(Some(p(130.0, 20.0)), &doc);
    assert_eq!(told.as_deref(), Some("全体 130"));
    click(&mut s, &mut doc, p(130.0, 20.0));
    assert_eq!(shapes(&doc), [line(0.0, 0.0, 130.0, 0.0)]);

    click(&mut s, &mut doc, p(10.0, 0.0));
    let shown = s.outcome(Some(p(30.0, 5.0)), &doc).expect("見える");
    assert_eq!(shown.removed, [line(0.0, 0.0, 30.0, 0.0)]);
    feed(&mut s, &mut doc, "-20");
    assert_eq!(shapes(&doc), [line(20.0, 0.0, 130.0, 0.0)]);
    assert_eq!(s.active_command(), Some("LENGTHEN"));

    // 縮めすぎは断り、同じ端を持ったまま。
    click(&mut s, &mut doc, p(120.0, 0.0));
    feed(&mut s, &mut doc, "-500");
    assert_eq!(shapes(&doc), [line(20.0, 0.0, 130.0, 0.0)]);
    assert!(s.outcome(Some(p(200.0, 0.0)), &doc).is_some());
    feed(&mut s, &mut doc, "U");
    feed(&mut s, &mut doc, "U");
    assert_eq!(shapes(&doc), [line(0.0, 0.0, 130.0, 0.0)], "1 手ずつ戻る");
}

/// 足す長さ・全体の長さを決めて、指すたびに変える。値は次に始めたときも残っている。
#[test]
fn values_are_applied_at_each_click_and_remembered() {
    let quarter = Arc::new(p(0.0, 50.0), 10.0, 0.0, std::f64::consts::FRAC_PI_2);
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0), Geometry::Arc(quarter)]);
    feed(&mut s, &mut doc, "LEN");
    feed(&mut s, &mut doc, "D");
    feed(&mut s, &mut doc, "15");
    click(&mut s, &mut doc, p(90.0, 0.0));
    click(&mut s, &mut doc, p(10.0, 0.0));
    assert_eq!(shapes(&doc)[0], line(-15.0, 0.0, 115.0, 0.0));
    feed(&mut s, &mut doc, "T");
    feed(&mut s, &mut doc, "20");
    click(&mut s, &mut doc, quarter.end_point());
    let Geometry::Arc(arc) = &shapes(&doc)[1] else {
        panic!("円弧")
    };
    assert!(eq_len(arc.length(), 20.0) && arc.start_point().eq_tol(quarter.start_point()));
    s.handle_submission(Submission::Empty, &mut doc);
    assert_eq!(s.settings.lengthen_by.to_string(), "15");
    assert_eq!(s.settings.lengthen_total.to_string(), "20");
    feed(&mut s, &mut doc, "LEN");
    assert!(s.prompt().starts_with("動かす端"), "始めはカーソル");
    feed(&mut s, &mut doc, "D");
    assert!(s.prompt().contains("15 のまま"), "{}", s.prompt());
}

/// 端を測っている寸法は付いてくる。動かしている間も、付いてきた後の寸法が見える。
#[test]
fn a_dimension_on_the_end_follows() {
    let size = Dimension::new(
        DimShape::Linear {
            a: p(0.0, 0.0),
            b: p(100.0, 0.0),
            angle: None,
            line_at: p(50.0, 20.0),
        },
        cad_core::DimStyle::default(),
    );
    let size = Geometry::Dimension(Box::new(size));
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 100.0, 0.0), size]);
    feed(&mut s, &mut doc, "LEN");
    click(&mut s, &mut doc, p(80.0, 0.0));
    let shown = s.outcome(Some(p(130.0, 0.0)), &doc).expect("見える");
    click(&mut s, &mut doc, p(130.0, 0.0));
    assert_eq!(shapes(&doc)[1], shown.made[0]);
    let Geometry::Dimension(d) = &shapes(&doc)[1] else {
        panic!("寸法")
    };
    assert!(matches!(&d.shape, DimShape::Linear { b, .. } if b.eq_tol(p(130.0, 0.0))));
    doc.undo().expect("戻せる");
    assert_eq!(shapes(&doc)[0], line(0.0, 0.0, 100.0, 0.0));
}

/// 端の無い図形は、乗せたときとクリックしたときに理由を言う。
#[test]
fn shapes_without_an_end_say_why() {
    let circle = Geometry::Circle(Circle::new(p(0.0, 0.0), 10.0));
    let (mut s, mut doc) = drawing([circle.clone()]);
    let id = doc.entities().ids().next().expect("ある");
    feed(&mut s, &mut doc, "LEN");
    let at = p(10.0, 0.0);
    let target = ClickTarget::Entity { id, at };
    let why = s.entity_preview(&target, &doc, &mut Boundaries::default());
    let why = why.expect_err("端が無い");
    click(&mut s, &mut doc, at);
    assert!(s.cmdline.history().any(|l| l.text.contains(&why)));
    assert_eq!(shapes(&doc), [circle]);
}

/// 式で決まっている端は動かさない（編集を終えると式の値へ戻る）。もう片方の端は動かせる。
#[test]
fn an_end_driven_by_an_expression_is_refused() {
    let mut doc = Document::new();
    let part = Entity::new(line(0.0, 0.0, 10.0, 0.0), LayerId::ZERO);
    let define = DefineComponent::new("B", "BOX", Point2::ORIGIN, vec![part]);
    doc.apply(Box::new(define)).expect("作れる");
    let def = doc.definitions().by_name("BOX").expect("ある");
    let width = ParamDecl::number("幅", 10.0);
    doc.apply(Box::new(SetDefinitionParams::new("PA", def, vec![width])))
        .expect("宣言できる");
    let expr = cad_core::expr::parse("幅").expect("読める");
    let bound = Binding::new(0, Slot::LineBx, expr);
    doc.apply(Box::new(SetBinding::new("BIND", def, bound)))
        .expect("結べる");
    let place = Placement::at(Point2::ORIGIN);
    let insert = InsertInstance::new("I", def, place, LayerId::ZERO);
    doc.apply(Box::new(insert)).expect("置ける");
    let mut s = Session::new();
    feed(&mut s, &mut doc, "BE");
    click(&mut s, &mut doc, p(5.0, 0.0));
    assert!(s.editing().is_some(), "前提: 編集中");
    feed(&mut s, &mut doc, "LEN");
    click(&mut s, &mut doc, p(9.0, 0.0));
    feed(&mut s, &mut doc, "5");
    assert_eq!(shapes(&doc), [line(0.0, 0.0, 10.0, 0.0)]);
    let told = s.readout(Some(p(20.0, 0.0)), &doc).expect("理由");
    assert!(told.contains("式"), "{told}");
    feed(&mut s, &mut doc, "U");
    click(&mut s, &mut doc, p(1.0, 0.0));
    feed(&mut s, &mut doc, "5");
    assert_eq!(shapes(&doc), [line(-5.0, 0.0, 10.0, 0.0)]);
}
