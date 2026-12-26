//! 文字を打って `Enter` を押さずにクリックしたときと、`Esc`（Issue #129、ADR-0086 の決定 6・ADR-0087）。
//! どのコマンドの段階でもそろうこと。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use crate::cmdline::LineKind;

use super::context_menu::drag;
use super::{app_with_dynamic, click, hover, press, settle, type_text, CadApp, P1, P2};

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

fn error_texts(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    let errors = lines.filter(|l| l.kind == LineKind::Error);
    errors.map(|l| l.text.clone()).collect()
}

fn screen(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport.model_to_screen(Point2::new(x, y))
}

/// 横線と、それに交わる縦線。
fn crossing() -> [Geometry; 2] {
    [
        line((0.0, 0.0), (200.0, 0.0)),
        line((100.0, -80.0), (100.0, 80.0)),
    ]
}

/// 図形を指す段階では、打ちかけの文字があると、指しても先へ進まない。文字が次の段階の値になるのを防ぐ。
/// 乗せただけでも、同じ理由が出る。`Esc` で消せば、そのまま指せる。
#[test]
fn pointing_at_a_shape_waits_for_the_typed_text() {
    let commands: [&[&str]; 11] = [
        &["TR"],
        &["EX"],
        &["F"],
        &["CHA"],
        &["O"],
        &["C", "TTR"],
        &["C", "TTT"],
        &["BR"],
        &["LEN"],
        &["DAN"],
        &["DRA"],
    ];
    for dynamic in [true, false] {
        for command in commands {
            for text in ["5", "X"] {
                let what = format!("{command:?} {text} {dynamic}");
                let mut h = drawing(dynamic, &crossing());
                for word in command {
                    run(&mut h, word);
                }
                let prompt = h.state().session.prompt();
                let before = h.state().doc.revision();
                type_text(&mut h, text);
                let on_line = screen(&h, 40.0, 0.0);
                hover(&mut h, on_line);
                let why = h.state().hover.refusal().map(str::to_owned);
                click(&mut h, on_line);
                assert_eq!(
                    error_texts(&h).last().cloned(),
                    why,
                    "{what}: 乗せたときと同じ"
                );
                assert!(why.is_some_and(|w| w.contains("Esc")), "{what}");
                assert_eq!(h.state().session.prompt(), prompt, "{what}: 進まない");
                assert_eq!(h.state().doc.revision(), before, "{what}: 変わらない");
                assert_eq!(typed(&h), text, "{what}: 残す");

                press(&mut h, egui::Key::Escape);
                assert_eq!(typed(&h), "", "{what}");
                assert_eq!(h.state().session.prompt(), prompt, "{what}: 続いている");
            }
        }
    }
}

/// なぞって指すとき（TRIM）も。
#[test]
fn tracing_waits_for_the_typed_text() {
    let mut h = drawing(true, &crossing());
    run(&mut h, "TR");
    let before = h.state().doc.revision();
    type_text(&mut h, "5");
    let (from, to) = (screen(&h, 40.0, 30.0), screen(&h, 40.0, -30.0));
    drag(&mut h, egui::PointerButton::Primary, from, to);
    assert_eq!(h.state().doc.revision(), before);
    assert_eq!((errors(&h), typed(&h).as_str()), (1, "5"));
    press(&mut h, egui::Key::Escape);
    drag(&mut h, egui::PointerButton::Primary, from, to);
    assert_ne!(h.state().doc.revision(), before, "消せば効く");
}

/// 値だけを聞く段階では、打ってクリックすると、`Enter` と同じくその値に決まる。
#[test]
fn a_click_answers_a_prompt_that_only_asks_for_a_value() {
    for commands in [
        &["F", "R"][..],
        &["CHA", "D"],
        &["CHA", "D", "3"],
        &["REC", "F"],
        &["XL", "A"],
        &["XL", "O"],
    ] {
        let mut settled = Vec::new();
        for by_click in [false, true] {
            let mut h = drawing(true, &crossing());
            for text in commands {
                run(&mut h, text);
            }
            type_text(&mut h, "10/4");
            if by_click {
                click(&mut h, P2);
            } else {
                press(&mut h, egui::Key::Enter);
            }
            assert_eq!(error_texts(&h), Vec::<String>::new(), "{commands:?}");
            assert_eq!(typed(&h), "", "{commands:?}: 残らない");
            let session = &h.state().session;
            settled.push((session.prompt(), format!("{:?}", session.tool_settings())));
        }
        assert_eq!(settled[0], settled[1], "{commands:?}");
    }
}

/// `Esc` は、どの段階でも、まず文字だけを消す。2 回目で、いつものとおりやめる（1 つ前へ戻る）。
#[test]
fn escape_clears_the_text_first_at_every_stage() {
    for commands in [
        &["XL", "A"][..],
        &["XL", "O"],
        &["REC", "F"],
        &["F", "R"],
        &["F"],
        &["C", "TTR"],
        // 選択待ちと、名前を打つ段階。
        &["M"],
        &["I"],
    ] {
        let mut h = drawing(true, &crossing());
        for text in commands {
            run(&mut h, text);
        }
        let prompt = h.state().session.prompt();
        type_text(&mut h, "5");
        press(&mut h, egui::Key::Escape);
        assert_eq!(typed(&h), "", "{commands:?}");
        assert_eq!(h.state().session.prompt(), prompt, "{commands:?}");
        press(&mut h, egui::Key::Escape);
        assert_ne!(h.state().session.prompt(), prompt, "{commands:?}");
    }
}

/// 寸法の文字のひな形は、打ったものではない。`Esc` 1 回で、前の段階へ戻る。
#[test]
fn escape_does_not_stop_at_text_that_was_given() {
    let mut h = drawing(true, &crossing());
    run(&mut h, "D");
    let prompt = h.state().session.prompt();
    run(&mut h, "T");
    assert!(!typed(&h).is_empty(), "前提: ひな形が入っている");
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().session.prompt(), prompt);
}

/// 空白だけなら、打ちかけとは見なさない。全角でも。
#[test]
fn blanks_are_not_typed_text() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    run(&mut h, "L");
    type_text(&mut h, "\u{3000}");
    click(&mut h, P1);
    assert_eq!(error_texts(&h), Vec::<String>::new());
    assert!(h.state().session.last_point().is_some(), "1 点目が決まる");
    assert_eq!(typed(&h), "");
    type_text(&mut h, "\u{3000}");
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().session.has_active_tool(), "1 回でやめる");
    assert_eq!(typed(&h), "");
}
