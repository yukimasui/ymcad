//! コマンドの途中で見る範囲を変える `'Z`（Issue #155、ADR-0083 の決定 5）。

use cad_core::geom::{Aabb, Point2};
use egui_kittest::Harness;

use super::measure::last_line;
use super::redo_ids::{errors, run};
use super::view_moves::draw_line;
use super::{app, click, hover, lines, model, press, type_text, CadApp, P1, P2};

fn seen(h: &Harness<'_, CadApp>) -> Aabb {
    h.state().viewport.visible_model_rect()
}

fn active(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

fn close(a: Aabb, b: Aabb) -> bool {
    let px = a.width() / 1280.0;
    a.min.dist(b.min) < px && a.max.dist(b.max) < px
}

/// 窓・全体・前の表示・倍率のどれでも、LINE は 1 点目を覚えたまま続く。空の Enter で繰り返すのも LINE。
#[test]
fn a_line_goes_on_after_zooming_midway() {
    for word in ["'Z", "'zoom", "＇Ｚ", "’z"] {
        let mut h = app();
        run(&mut h, "L");
        run(&mut h, "10,20");
        let first = seen(&h);
        let window = Aabb::from_points([model(&h, P1), model(&h, P2)]);
        run(&mut h, word);
        assert_eq!(active(&h), Some("ZOOM"), "{word}");
        click(&mut h, P1);
        click(&mut h, P2);
        assert_eq!(active(&h), Some("LINE"));
        assert!(seen(&h).width() < first.width() && seen(&h).contains_aabb(&window));
        assert_eq!(
            h.state().session.last_point(),
            Some(Point2::new(10.0, 20.0))
        );
        for option in ["P", "A", "2"] {
            run(&mut h, word);
            run(&mut h, option);
            assert_eq!(active(&h), Some("LINE"), "{option}");
        }
        run(&mut h, "@100,0");
        let drawn = lines(&h)[0];
        assert_eq!((drawn.a.x, drawn.b.x), (10.0, 110.0));
        press(&mut h, egui::Key::Escape);
        assert_eq!(errors(&h), Vec::<String>::new());
        press(&mut h, egui::Key::Enter);
        assert_eq!(active(&h), Some("LINE"));
    }
}

/// 前の表示へ戻るのも途中でできる。
#[test]
fn the_previous_view_comes_back_midway() {
    let mut h = app();
    let first = seen(&h);
    run(&mut h, "L");
    click(&mut h, P1);
    run(&mut h, "'Z");
    run(&mut h, "4");
    assert!(!close(seen(&h), first));
    run(&mut h, "'Z");
    run(&mut h, "P");
    assert!(close(seen(&h), first));
    assert_eq!(active(&h), Some("LINE"));
}

/// `Esc`・空の Enter・取り消しは、ZOOM だけをやめる。もう一度の `Esc` で LINE が終わる。
#[test]
fn leaving_the_zoom_keeps_the_command() {
    let mut h = app();
    for leave in ["Esc", "", "U"] {
        run(&mut h, "L");
        run(&mut h, "10,20");
        run(&mut h, "'Z");
        match leave {
            "Esc" => press(&mut h, egui::Key::Escape),
            text => run(&mut h, text),
        }
        assert_eq!(active(&h), Some("LINE"), "{leave}");
        assert!(last_line(&h).contains("続き"), "{}", last_line(&h));
        assert!(h.state().session.last_point().is_some());
        // 取り消しは、LINE の手に効く。
        run(&mut h, "U");
        assert_eq!(h.state().session.last_point(), None);
        press(&mut h, egui::Key::Escape);
        assert_eq!(active(&h), None);
    }
}

/// 図形を選んでいる途中・固定した長さ・2 点の中点の途中・グリップのどれも、そのまま残る。
#[test]
fn the_stage_it_left_is_the_stage_it_returns_to() {
    let mut h = app();
    draw_line(&mut h, ["100,100", "200,100"]);
    let zoom = |h: &mut Harness<'_, CadApp>| {
        let prompt = h.state().session.prompt();
        run(h, "'Z");
        run(h, ".9");
        assert_eq!(h.state().session.prompt(), prompt);
    };

    run(&mut h, "MOVE");
    run(&mut h, "ALL");
    zoom(&mut h);
    assert_eq!(h.state().session.selection.len(), 1);
    press(&mut h, egui::Key::Enter);
    for text in ["0,0", "50,0"] {
        zoom(&mut h);
        run(&mut h, text);
    }
    assert_eq!(lines(&h)[0].a.x, 150.0);
    press(&mut h, egui::Key::Escape);

    run(&mut h, "L");
    run(&mut h, "0,0");
    hover(&mut h, P2);
    type_text(&mut h, "250");
    press(&mut h, egui::Key::Tab);
    let locks = h.state().session.cmdline.dimension_locks();
    assert!(locks.is_some_and(|l| l.length.is_some()), "前提: 固定した");
    zoom(&mut h);
    hover(&mut h, P2);
    assert_eq!(h.state().session.cmdline.dimension_locks(), locks);
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    for text in ["L", "M2P", "0,0"] {
        run(&mut h, text);
    }
    zoom(&mut h);
    run(&mut h, "100,40");
    assert_eq!(
        h.state().session.last_point(),
        Some(Point2::new(50.0, 20.0))
    );
}

/// ほかの `'` つきのコマンドは理由を言って断り、コマンドは続く。`Z` だけなら `'Z` を知らせる。
#[test]
fn other_commands_with_a_quote_are_refused_with_the_reason() {
    for start in ["LINE", "ERASE"] {
        let mut h = app();
        draw_line(&mut h, ["100,100", "200,100"]);
        run(&mut h, start);
        for (word, says) in [
            ("'LAYER", "途中で使えるのは 'Z"),
            ("'L", "途中で使えるのは 'Z"),
            ("Z", "途中で寄るには 'Z"),
        ] {
            run(&mut h, word);
            let said = errors(&h).pop().unwrap_or_default();
            assert!(said.contains(says), "{start} {word}: {said}");
            assert_eq!(active(&h), Some(start));
        }
    }
    // 何もしていなければ、`Z` と同じ。
    let mut h = app();
    run(&mut h, "'Z");
    assert_eq!(active(&h), Some("ZOOM"));
}

/// 名前や文字を打つ段階では、`'Z` も文字のうち。
#[test]
fn a_quote_is_a_letter_where_text_is_typed() {
    let mut h = app();
    draw_line(&mut h, ["100,100", "200,100"]);
    for text in ["COMPONENT", "ALL", "", "0,0", "'Z"] {
        run(&mut h, text);
    }
    assert!(h.state().doc.definitions().by_name("'Z").is_some());
}

/// 途中で寄っている間に、ボタンでほかのコマンドを始めたら、脇へ置いたコマンドごと終わる。
#[test]
fn starting_another_command_ends_both() {
    let mut h = app();
    for text in ["PL", "0,0", "100,0", "100,50", "'Z"] {
        run(&mut h, text);
    }
    let app = h.state_mut();
    assert!(
        app.session.has_drawn_to_keep(&app.doc),
        "描いた分を忘れない"
    );
    app.session.start_command_from_ui("CIRCLE", &mut app.doc);
    h.run_steps(3);
    assert_eq!(active(&h), Some("CIRCLE"));
    assert_eq!(h.state().doc.entities().len(), 1, "描いた分は残る");
    press(&mut h, egui::Key::Escape);
    assert_eq!(active(&h), None);
}

/// 描きかけの形は、窓を引いている間も見える。打った倍率で形は変わらない。
#[test]
fn the_unfinished_shape_stays_visible() {
    let mut h = app();
    for text in ["PL", "0,0", "100,0", "100,50"] {
        run(&mut h, text);
    }
    hover(&mut h, P2);
    let shown = |h: &Harness<'_, CadApp>, at| {
        let state = h.state();
        state.session.preview(Some(model(h, at)), &state.doc)
    };
    let before = shown(&h, P2);
    assert!(!before.is_empty(), "前提");
    run(&mut h, "'Z");
    hover(&mut h, P1);
    assert_eq!(shown(&h, P1), before);
    type_text(&mut h, "3");
    assert_eq!(shown(&h, P1), before);
}
