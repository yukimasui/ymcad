//! 線が多すぎて、囲まれた所を調べられない図面での HATCH と AREA（ADR-0093 決定 10）。

use cad_core::command::{AddEntities, AddLayer, SetLayerProperties};
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::file_dialog::lines_of;
use super::redo_ids::{click_model, run};
use super::{app, hover, press, settle, CadApp, P1};
use crate::cmdline::LineKind;

const TOO_MANY: &str = "線が多すぎて、囲まれた所を調べられません（150 万本まで）";

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// レイヤ 0 の部屋（4 本）・中の円（2 本）と、別のレイヤの線 10 本。調べられるのは 8 本まで。
fn crowded() -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let state = h.state_mut();
    let layer = AddLayer::new("下図", AciColor(8));
    state.doc.apply(Box::new(layer)).expect("レイヤ");
    let under = state.doc.layers().by_name("下図").expect("ある");
    let room = Geometry::Polyline(Polyline::rectangle(p(100.0, 50.0), p(300.0, 250.0)));
    let circle = Geometry::Circle(Circle::new(p(200.0, 150.0), 40.0));
    let mut all = vec![
        Entity::new(room, LayerId::ZERO),
        Entity::new(circle, LayerId::ZERO),
    ];
    all.extend((0..10).map(|n| {
        let y = 300.0 + f64::from(n);
        Entity::new(Geometry::Line(Line::new(p(100.0, y), p(300.0, y))), under)
    }));
    let add = AddEntities::many("TEST", all);
    state.doc.apply(Box::new(add)).expect("追加できる");
    state.session.limit_region_lines(8);
    h.run();
    h
}

fn errors(h: &Harness<'_, CadApp>) -> Vec<String> {
    lines_of(h, LineKind::Error)
}

fn hatches(h: &Harness<'_, CadApp>) -> usize {
    let all = h.state().doc.entities().iter();
    all.filter(|(_, e)| matches!(e.geom, Geometry::Hatch(_)))
        .count()
}

/// カーソルを動かすだけでは何も言わず、クリックで断る。言われたとおり、図形を選ぶか、要らないレイヤを
/// 隠せば塗れる。
#[test]
fn hatch_says_what_to_do_and_it_works() {
    let mut h = crowded();
    run(&mut h, "HATCH");
    for x in [120.0, 130.0, 140.0] {
        let at = h.state().viewport.model_to_screen(p(x, 80.0));
        hover(&mut h, at);
    }
    assert_eq!(errors(&h), Vec::<String>::new());
    click_model(&mut h, p(130.0, 80.0));
    let told = errors(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(TOO_MANY), "{told:?}");
    assert!(
        told[0].contains("LAYISO") && told[0].contains("S で"),
        "{told:?}"
    );
    assert_eq!(hatches(&h), 0);
    assert!(h.state().session.has_active_tool(), "続けられる");

    run(&mut h, "S");
    click_model(&mut h, p(240.0, 150.0));
    assert_eq!(hatches(&h), 1, "円を選んで塗る");
    press(&mut h, egui::Key::Enter);

    click_model(&mut h, p(100.0, 150.0));
    run(&mut h, "LAYISO");
    // 選んだままだと、HATCH は選んだ図形をすぐ塗る。
    press(&mut h, egui::Key::Escape);
    run(&mut h, "HATCH");
    click_model(&mut h, p(130.0, 80.0));
    assert_eq!(hatches(&h), 2, "{:?}", errors(&h));
    assert_eq!(errors(&h).len(), 1);
}

/// 測るときも、同じに断る。閉じた図形の線の上と、点を順に指すのは、線が多くても測れる。
#[test]
fn area_says_what_to_do_and_it_works() {
    let mut h = crowded();
    run(&mut h, "AREA");
    click_model(&mut h, p(130.0, 80.0));
    let told = errors(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains(TOO_MANY) && told[0].contains("P で"),
        "{told:?}"
    );

    let areas = |h: &Harness<'_, CadApp>| {
        let all = lines_of(h, LineKind::Answer).into_iter();
        all.filter(|l| l.contains("面積")).count()
    };
    let before = areas(&h);
    click_model(&mut h, p(100.0, 150.0));
    assert!(areas(&h) > before, "閉じた図形の線の上");
    let before = areas(&h);
    run(&mut h, "P");
    for at in [p(110.0, 60.0), p(150.0, 60.0), p(150.0, 100.0)] {
        click_model(&mut h, at);
    }
    press(&mut h, egui::Key::Enter);
    assert!(areas(&h) > before, "点を順に");
    assert_eq!(errors(&h).len(), 1);
}

/// 線が増えて調べられなくなったら、前に見つけた離れた端の印も知らせも、残さない。減らせば、また出る。
#[test]
fn the_ends_found_before_the_drawing_got_too_big_are_forgotten() {
    for name in ["HATCH", "AREA"] {
        let mut h = crowded();
        // 部屋の 4 本・円の 2 本と、右の壁にわずかに届かない 1 本。下図の 10 本は隠す。
        let doc = &mut h.state_mut().doc;
        let miss = Geometry::Line(Line::new(p(100.0, 230.0), p(299.0, 230.0)));
        let add = AddEntities::many("TEST", vec![Entity::new(miss, LayerId::ZERO)]);
        doc.apply(Box::new(add)).expect("追加できる");
        let under = doc.layers().by_name("下図").expect("ある");
        let turn = |h: &mut Harness<'_, CadApp>, is_shown: bool| {
            let change = SetLayerProperties::new(under).visible(is_shown);
            let doc = &mut h.state_mut().doc;
            doc.apply(Box::new(change)).expect("変えられる");
            h.run();
        };
        turn(&mut h, false);
        run(&mut h, name);
        let marks = |h: &Harness<'_, CadApp>| h.state().session.gaps().len();
        let caution = |h: &Harness<'_, CadApp>| {
            let app = h.state();
            let shown = app.session.readout(app.cursor_model, &app.doc);
            shown.is_some_and(|text| text.contains("離れています"))
        };
        let at = h.state().viewport.model_to_screen(p(130.0, 80.0));
        hover(&mut h, at);
        settle(&mut h);
        assert_eq!((marks(&h), caution(&h)), (1, true), "{name}: 前提");
        click_model(&mut h, p(130.0, 80.0));
        assert_eq!(marks(&h), 1, "{name}: 前提");
        turn(&mut h, true);
        settle(&mut h);
        assert_eq!((marks(&h), caution(&h)), (0, false), "{name}");
        click_model(&mut h, p(130.0, 80.0));
        assert!(errors(&h).last().is_some_and(|e| e.contains(TOO_MANY)));
        assert_eq!((marks(&h), caution(&h)), (0, false), "{name}");
        turn(&mut h, false);
        click_model(&mut h, p(130.0, 80.0));
        assert_eq!(marks(&h), 1, "{name}: 減らした後");
    }
}
