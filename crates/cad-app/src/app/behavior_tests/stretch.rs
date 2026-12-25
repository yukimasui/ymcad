//! STRETCH は、いまの選択に使った窓だけを見て、動かすものが無ければ理由を言う（Issue #139）。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui::PointerButton::Primary;
use egui_kittest::Harness;

use super::context_menu::drag;
use super::redo_ids::{click_model, errors, run};
use super::{app, frame, hover, lines, press, settle, CadApp, P1};

const NOTHING: &str = "STRETCH: 伸ばす頂点が、囲んだ窓の中にありません。\
                       右から左へ囲んで選び直してください";

/// (100,100)-(200,100) と (100,200)-(200,200) の横線。
fn two_lines() -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    for y in [100.0, 200.0] {
        let line = Line::new(Point2::new(100.0, y), Point2::new(200.0, y));
        let entity = Entity::new(Geometry::Line(line), LayerId::ZERO);
        let app = h.state_mut();
        app.session
            .apply_external(Box::new(AddEntities::one("TEST", entity)), &mut app.doc);
    }
    settle(&mut h);
    h
}

/// 2 点のモデル座標を対角に、左ドラッグで囲む。`from` が右なら交差窓。
fn window(h: &mut Harness<'_, CadApp>, from: Point2, to: Point2) {
    let vp = &h.state().viewport;
    let (a, b) = (vp.model_to_screen(from), vp.model_to_screen(to));
    drag(h, Primary, a, b);
}

/// 下の線の右端だけを囲む交差窓。
fn around_the_end(h: &mut Harness<'_, CadApp>) {
    window(h, Point2::new(220.0, 80.0), Point2::new(180.0, 120.0));
    assert_eq!(h.state().session.selection.len(), 1, "前提: 下の線だけ");
}

fn heights(h: &Harness<'_, CadApp>) -> Vec<(f64, f64)> {
    lines(h).iter().map(|l| (l.a.y, l.b.y)).collect()
}

fn assert_heights(h: &Harness<'_, CadApp>, expected: [(f64, f64); 2], what: &str) {
    let actual = heights(h);
    let same = actual.len() == 2
        && (actual.iter().zip(expected)).all(|(a, e)| eq_len(a.0, e.0) && eq_len(a.1, e.1));
    assert!(same, "{what}: {actual:?} != {expected:?}");
}

/// 交差窓で選び、選択を外してから、別の線をクリックで選んで伸ばす。前の窓は残っていないので、
/// クリックで選んだ線が丸ごと動く。選択の外し方によらない。
#[test]
fn a_window_does_not_outlive_its_selection() {
    type Deselect = fn(&mut Harness<'static, CadApp>);
    const WAYS: [(&str, Deselect); 4] = [
        ("何も無い所をクリック", |h| {
            click_model(h, Point2::new(150.0, 150.0));
        }),
        ("Shift + クリックで外す", |h| {
            let shift = |m| egui::Event::ModifiersChanged(m);
            frame(h, [shift(egui::Modifiers::SHIFT)]);
            let at = h
                .state()
                .viewport
                .model_to_screen(Point2::new(130.0, 100.0));
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: Primary,
                pressed,
                modifiers: egui::Modifiers::SHIFT,
            };
            frame(h, [egui::Event::PointerMoved(at), button(true)]);
            frame(h, [button(false)]);
            frame(h, [shift(egui::Modifiers::NONE)]);
            settle(h);
        }),
        ("消して、取り消す", |h| {
            press(h, egui::Key::Delete);
            run(h, "U");
        }),
        ("何も無い所を右から左へ囲む", |h| {
            click_model(h, Point2::new(150.0, 150.0));
            window(h, Point2::new(170.0, 160.0), Point2::new(130.0, 140.0));
        }),
    ];
    for (what, deselect) in WAYS {
        let mut h = two_lines();
        around_the_end(&mut h);
        deselect(&mut h);
        assert!(h.state().session.selection.is_empty(), "前提: {what}");

        click_model(&mut h, Point2::new(130.0, 200.0));
        assert_eq!(h.state().session.selection.len(), 1, "前提: 上の線");
        run(&mut h, "S");
        run(&mut h, "0,0");
        run(&mut h, "0,30");
        assert_eq!(errors(&h), Vec::<String>::new(), "{what}");
        assert_heights(&h, [(100.0, 100.0), (230.0, 230.0)], what);
    }
}

/// 窓が線の途中にだけ掛かっている。2 点を聞く前に、理由と次の手を言って終える。選択は残るので、
/// そのまま囲み足せば伸ばせる。
#[test]
fn a_window_without_a_vertex_says_why() {
    let mut h = two_lines();
    window(&mut h, Point2::new(160.0, 80.0), Point2::new(140.0, 120.0));
    assert_eq!(h.state().session.selection.len(), 1, "前提: 選べてはいる");
    run(&mut h, "S");
    assert_eq!(errors(&h), [NOTHING]);
    assert!(!h.state().session.has_active_tool(), "基点を聞かない");
    assert_eq!(h.state().session.selection.len(), 1, "選択は残る");

    around_the_end(&mut h);
    run(&mut h, "S");
    run(&mut h, "0,0");
    run(&mut h, "0,30");
    assert_heights(&h, [(100.0, 130.0), (200.0, 200.0)], "右端だけ動く");
}

/// クリックで選んだ後に、何も無い所を右から左へ囲んでも、丸ごと動くまま。
#[test]
fn an_empty_window_does_not_narrow_the_selection() {
    let mut h = two_lines();
    click_model(&mut h, Point2::new(130.0, 100.0));
    window(&mut h, Point2::new(170.0, 160.0), Point2::new(130.0, 140.0));
    assert_eq!(h.state().session.selection.len(), 1, "前提: 選択はそのまま");
    run(&mut h, "S");
    run(&mut h, "0,0");
    run(&mut h, "0,30");
    assert_heights(&h, [(130.0, 130.0), (200.0, 200.0)], "丸ごと");
}
