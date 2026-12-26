//! 数字を打って `Enter` を押さずにクリックしたとき（BREAK / LENGTHEN / JOIN。Issue #129、ADR-0087）。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use crate::cmdline::LineKind;

use super::{app_with_dynamic, click, hover, press, settle, type_text, CadApp, P1};

fn line(a: (f64, f64), b: (f64, f64)) -> Geometry {
    Geometry::Line(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1)))
}

/// `dynamic` は、カーソル横の入力欄を使うか。
fn drawing(dynamic: bool, geoms: &[Geometry]) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    hover(&mut h, P1);
    let entities = geoms.iter().map(|g| Entity::new(g.clone(), LayerId::ZERO));
    let app = h.state_mut();
    let add = AddEntities::many("LINE", entities.collect());
    app.session.apply_external(Box::new(add), &mut app.doc);
    settle(&mut h);
    h
}

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn click_at(h: &mut Harness<'_, CadApp>, x: f64, y: f64) {
    let pos = h.state().viewport.model_to_screen(Point2::new(x, y));
    hover(h, pos);
    click(h, pos);
}

fn shapes(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(_, e)| e.geom.clone()).collect()
}

fn typed(h: &Harness<'_, CadApp>) -> String {
    h.state().session.cmdline.input().to_owned()
}

fn errors(h: &Harness<'_, CadApp>) -> usize {
    let lines = h.state().session.cmdline.history();
    lines.filter(|l| l.kind == LineKind::Error).count()
}

fn wall() -> Geometry {
    line((100.0, 100.0), (200.0, 100.0))
}

/// 距離・足す長さを打ってクリックすると、クリックした所でなく、打った値で決まる。欄は空になり、次へ残らない。
#[test]
fn the_typed_length_decides_not_the_clicked_point() {
    for dynamic in [true, false] {
        let mut h = drawing(dynamic, &[wall()]);
        run(&mut h, "BR");
        click_at(&mut h, 120.0, 100.0);
        type_text(&mut h, "30");
        click_at(&mut h, 180.0, 130.0);
        let [Geometry::Line(a), Geometry::Line(b)] = &shapes(&h)[..] else {
            panic!("2 本: {:?}", shapes(&h));
        };
        assert!(eq_len(b.a.x - a.b.x, 30.0), "{a:?} {b:?}");
        assert_eq!(typed(&h), "");

        let mut h = drawing(dynamic, &[wall()]);
        run(&mut h, "LEN");
        click_at(&mut h, 190.0, 100.0);
        type_text(&mut h, "30");
        click_at(&mut h, 150.0, 130.0);
        assert_eq!(shapes(&h), [line((100.0, 100.0), (230.0, 100.0))]);
        assert_eq!(typed(&h), "");
    }
}

/// 値を聞いている段階でも、打ってクリックすれば決まる。そのクリックで図形までは変えない。
#[test]
fn a_click_settles_the_value_being_asked() {
    for dynamic in [true, false] {
        for (key, longer) in [("D", 130.0), ("T", 30.0)] {
            let mut h = drawing(dynamic, &[wall()]);
            run(&mut h, "LEN");
            run(&mut h, key);
            type_text(&mut h, "30");
            click_at(&mut h, 190.0, 100.0);
            assert_eq!(shapes(&h), [wall()], "値を決めただけ");
            assert_eq!((typed(&h).as_str(), errors(&h)), ("", 0));
            click_at(&mut h, 190.0, 100.0);
            assert_eq!(
                shapes(&h),
                [line((100.0, 100.0), (100.0 + longer, 100.0))],
                "{key}"
            );
        }

        let mut h = drawing(dynamic, &[wall(), line((220.0, 100.0), (300.0, 100.0))]);
        run(&mut h, "J");
        run(&mut h, "ALL");
        press(&mut h, egui::Key::Enter);
        type_text(&mut h, "25");
        click_at(&mut h, 190.0, 100.0);
        assert_eq!((typed(&h).as_str(), errors(&h)), ("", 0));
        assert_eq!(shapes(&h).len(), 2, "見せてから");
        press(&mut h, egui::Key::Enter);
        assert_eq!(shapes(&h), [line((100.0, 100.0), (300.0, 100.0))]);
    }
}

/// 図形を指す段階では、数字は使わない。残したまま進むと次の段階の値になるので、断って理由を言う。
#[test]
fn a_number_typed_too_early_does_not_leak_into_the_next_stage() {
    for dynamic in [true, false] {
        for command in ["BR", "LEN"] {
            let mut h = drawing(dynamic, &[wall()]);
            run(&mut h, command);
            let asked = h.state().session.prompt();
            type_text(&mut h, "30");
            click_at(&mut h, 190.0, 100.0);
            assert_eq!(h.state().session.prompt(), asked, "進まない");
            assert_eq!(errors(&h), 1);
            assert_eq!(typed(&h), "30", "打ったものは消さない");
        }
    }
}
