//! STRETCH は、いまの選択に使った窓だけを見て、動かすものが無ければ理由を言う（Issue #139）。

use cad_core::command::{AddEntities, CreateGroup};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui::PointerButton::Primary;
use egui_kittest::Harness;

use super::context_menu::drag;
use super::redo_ids::{click_model, errors, run};
use super::{app, frame, hover, lines, model, press, settle, CadApp, P1, P2};
use crate::render::PREVIEW_COLOR;

const NOTHING: &str = "STRETCH: 囲んだ窓の中に、伸ばす端（頂点）が入っていません。\
                       伸ばしたい端を右から左へ囲み足して、もう一度 S を打ってください";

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

/// `S` の基点を 0,0 にして、目的点を 0,30 で決める。決める前に見えていた形と、同じ形になる。
fn stretch_up(h: &mut Harness<'_, CadApp>) {
    run(h, "S");
    run(h, "0,0");
    hover(h, P2);
    let shown = h.output().shapes.iter().filter_map(|s| match s.shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == PREVIEW_COLOR => {
            Some((model(h, points[0]), model(h, points[1])))
        }
        _ => None,
    });
    let shown: Vec<_> = shown.collect();
    let cursor = model(h, P2);
    let before = lines(h);
    run(h, "0,30");
    // 仮の形で動いていた端と、実際に動いた端が同じ。
    for ((line, now), (a, b)) in before.iter().zip(lines(h)).zip(shown) {
        let px = h.state().viewport.px_to_model_len(1.0);
        for (was, now, shown) in [(line.a, now.a, a), (line.b, now.b, b)] {
            let moved = !eq_len(was.y, now.y);
            let expected = if moved {
                was + (cursor - Point2::ORIGIN)
            } else {
                was
            };
            assert!(shown.dist(expected) < px, "{shown:?} != {expected:?}");
        }
    }
}

/// 端を囲んだ後に、クリックか、左から右の窓で足した図形は、丸ごと動く。囲んだ線は、囲んだ端だけ。
/// 続けてもう一度伸ばしても、動くものは変わらない。
#[test]
fn shapes_picked_one_by_one_move_whole() {
    type Add = fn(&mut Harness<'static, CadApp>);
    const WAYS: [(&str, Add); 3] = [
        ("クリック", |h| {
            click_model(h, Point2::new(130.0, 200.0));
        }),
        ("左から右の窓", |h| {
            window(h, Point2::new(80.0, 180.0), Point2::new(220.0, 220.0));
        }),
        ("全選択", |h| run(h, "SELECTALL")),
    ];
    for (what, add) in WAYS {
        let mut h = two_lines();
        around_the_end(&mut h);
        add(&mut h);
        assert_eq!(h.state().session.selection.len(), 2, "前提: {what}");
        stretch_up(&mut h);
        assert_eq!(errors(&h), Vec::<String>::new(), "{what}");
        assert_heights(&h, [(100.0, 130.0), (230.0, 230.0)], what);

        run(&mut h, "U");
        assert_heights(&h, [(100.0, 100.0), (200.0, 200.0)], "1 回で戻る");
    }
}

/// 交差窓で選んだ線を `Shift` で外し、クリックで選び直したら、個別に選んだものになる。
#[test]
fn a_shape_picked_again_moves_whole() {
    let mut h = two_lines();
    window(&mut h, Point2::new(220.0, 80.0), Point2::new(180.0, 220.0));
    assert_eq!(h.state().session.selection.len(), 2, "前提: 両方");
    let on_the_upper = Point2::new(130.0, 200.0);
    frame(
        &mut h,
        [egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)],
    );
    click_model(&mut h, on_the_upper);
    frame(
        &mut h,
        [egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    assert_eq!(h.state().session.selection.len(), 1, "前提: 外した");
    click_model(&mut h, on_the_upper);
    stretch_up(&mut h);
    assert_heights(&h, [(100.0, 130.0), (230.0, 230.0)], "上は丸ごと");
}

/// 交差窓に掛かった図形の、グループの相方は、個別に選んだものではない。窓の外なので動かない。
#[test]
fn a_partner_of_a_crossed_shape_stays() {
    let mut h = two_lines();
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    let app = h.state_mut();
    let group = CreateGroup::new("GROUP", "組", ids);
    app.session.apply_external(Box::new(group), &mut app.doc);
    window(&mut h, Point2::new(220.0, 80.0), Point2::new(180.0, 120.0));
    assert_eq!(h.state().session.selection.len(), 2, "前提: 相方も選ばれる");
    stretch_up(&mut h);
    assert_heights(&h, [(100.0, 130.0), (200.0, 200.0)], "囲んだ端だけ");
}

/// 伸ばした線が窓の外へ出ても、もう一度の STRETCH で丸ごと動いたりしない。動かせる端が無いと言う。
#[test]
fn a_stretched_line_is_not_taken_for_one_picked_alone() {
    let mut h = two_lines();
    around_the_end(&mut h);
    run(&mut h, "S");
    for typed in ["0,0", "0,90"] {
        run(&mut h, typed);
    }
    assert_heights(&h, [(100.0, 190.0), (200.0, 200.0)], "前提");
    run(&mut h, "S");
    assert_eq!(errors(&h), [NOTHING]);
    assert_heights(&h, [(100.0, 190.0), (200.0, 200.0)], "そのまま");
}
