//! とても大きな値を打っても画面が止まらないことと、カーソルのそばの字が仮の形を避けること（Issue #129、
//! ADR-0088）。値の断り方は `session/huge_tests.rs`。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Arc, Circle, Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId, Text};
use egui_kittest::Harness;

use crate::tools::draw::TOO_LARGE;

use super::redo_ids::{click_model, run};
use super::{app, hover, press, settle, type_text, CadApp, P1};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn drawing(geoms: Vec<Geometry>, words: &[&str]) -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("LINE", entities.collect());
    let state = h.state_mut();
    state.session.apply_external(Box::new(add), &mut state.doc);
    settle(&mut h);
    run(&mut h, "SELECTALL");
    for word in words {
        run(&mut h, word);
    }
    h
}

/// 打って、乗せて、`Enter`。終えてから全部選び、全体を見る。
fn survives(h: &mut Harness<'_, CadApp>, value: &str) {
    type_text(h, value);
    let at = h.state().viewport.model_to_screen(p(60.0, 60.0));
    hover(h, at);
    settle(h);
    press(h, egui::Key::Enter);
    settle(h);
    press(h, egui::Key::Escape);
    press(h, egui::Key::Escape);
    for word in ["SELECTALL", "Z", "E"] {
        run(h, word);
    }
    hover(h, P1);
    settle(h);
}

/// 基点の真上の円弧と線分。枠の端が非数になり、字を上げる処理が終わらなかった。
#[test]
fn a_label_over_a_huge_shape_does_not_hang() {
    for value in ["1e306", "1e307", "1e308"] {
        let arc = Geometry::Arc(Arc::new(p(50.0, 120.0), 20.0, 0.0, 2.0));
        let line = Geometry::Line(Line::new(p(0.0, 0.0), p(100.0, 0.0)));
        let mut h = drawing(vec![arc, line], &["SC", "50,140"]);
        survives(&mut h, value);
    }
}

/// 円は非数の点を比べて、線分は決めた後のグリップで、止まっていた。決めなければ図面は変わらず、理由が出る。
#[test]
fn a_huge_scale_is_refused_without_a_crash() {
    let circle = Geometry::Circle(Circle::new(p(50.0, 50.0), 20.0));
    let line = Geometry::Line(Line::new(p(0.0, 0.0), p(100.0, 0.0)));
    let rectangle = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(30.0, 30.0)));
    let text = Geometry::Text(Text::new(p(50.0, 0.0), 20.0, "文字"));
    for geom in [circle, line, rectangle, text] {
        let mut h = drawing(vec![geom.clone()], &["SC", "0,0"]);
        type_text(&mut h, "1e308");
        hover(&mut h, P1);
        let state = h.state();
        let shown = state.session.try_preview(state.cursor_model, &state.doc);
        assert_eq!(shown, Err(TOO_LARGE.to_owned()));
        press(&mut h, egui::Key::Escape);
        survives(&mut h, "1e308");
        let entities = h.state().doc.entities().iter();
        let left: Vec<Geometry> = entities.map(|(_, e)| e.geom.clone()).collect();
        assert_eq!(left, [geom]);
    }
}

/// 掴んだ後の仮の形（伸ばした線）も、カーソルのそばの字が避ける。
#[test]
fn a_label_avoids_what_a_held_shape_becomes() {
    let line = Geometry::Line(Line::new(p(0.0, 200.0), p(100.0, 200.0)));
    let mut h = drawing(vec![line], &[]);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "LEN");
    click_model(&mut h, p(95.0, 200.0));
    type_text(&mut h, "300");
    // 伸ばした線の少し下。いつもの所（右上）に置くと、線に重なる。
    let on_line = h.state().viewport.model_to_screen(p(200.0, 200.0));
    hover(&mut h, on_line + egui::vec2(-20.0, 20.0));
    settle(&mut h);
    let state = h.state();
    let shown = state
        .session
        .readout(state.cursor_model, &state.doc)
        .expect("値が出る");
    let shapes = &h.output().shapes;
    let label = shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == shown => Some(t.visual_bounding_rect()),
        _ => None,
    });
    let label = label.expect("字が描かれている");
    assert!(label.bottom() < on_line.y, "{label:?} {on_line:?}");
}

/// 中身のほうが大きい配置は置けるが、描画とグリップは止まらない。分解は断って、**打ち直す値が無いので終える**。
/// 選んでから打っても、打ってから選んでも。
#[test]
fn exploding_what_does_not_fit_is_refused_and_ends() {
    for selects_first in [true, false] {
        let mut h = app();
        hover(&mut h, P1);
        let state = h.state_mut();
        let line = |b| Entity::new(Geometry::Line(Line::new(p(0.0, 0.0), b)), LayerId::ZERO);
        let parts = vec![line(p(100.0, 0.0)), line(p(0.0, 1e300))];
        let define = DefineComponent::new("COMPONENT", "BIG", Point2::ORIGIN, parts);
        state
            .session
            .apply_external(Box::new(define), &mut state.doc);
        let def = state.doc.definitions().by_name("BIG").expect("ある");
        let place = Placement {
            scale: 1e50,
            ..Placement::at(Point2::ORIGIN)
        };
        let insert = InsertInstance::new("INSERT", def, place, LayerId::ZERO);
        state
            .session
            .apply_external(Box::new(insert), &mut state.doc);
        settle(&mut h);
        assert_eq!(h.state().doc.entities().len(), 1, "前提: 置ける");
        let words: &[&str] = if selects_first {
            &["SELECTALL", "X"]
        } else {
            &["X", "SELECTALL"]
        };
        for word in words {
            run(&mut h, word);
        }
        if !selects_first {
            press(&mut h, egui::Key::Enter);
        }
        let state = h.state();
        let errors = super::typed_then_click::error_texts(&h);
        assert_eq!(errors.last().map(String::as_str), Some(TOO_LARGE));
        assert_eq!(state.session.active_command(), None, "{selects_first}");
        assert_eq!(state.doc.entities().len(), 1);
        survives(&mut h, "L");
    }
}
