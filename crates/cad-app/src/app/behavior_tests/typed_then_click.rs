//! 文字を打って `Enter` を押さずにクリックしたときと、`Esc`（Issue #129、ADR-0086 の決定 6・ADR-0087）。
//! どのコマンドの段階でもそろうこと。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::Harness;

use crate::cmdline::LineKind;

use super::context_menu::drag;
use super::dim_command::{dims, labels, preview, shows};
use super::text_entry::{command, double_click};
use super::{app_with_dynamic, click, frame, hover, press, settle, type_text, CadApp, P1, P2};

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

pub(super) fn typed(h: &Harness<'_, CadApp>) -> String {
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

pub(super) fn error_texts(h: &Harness<'_, CadApp>) -> Vec<String> {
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
    let commands: [&[&str]; 12] = [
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
        &["MA"],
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

/// 点でも値でも答えられる段階（ZOOM の倍率・文字の折り返しの幅）でも、打った値で決まる。
#[test]
fn a_click_settles_a_value_that_could_also_be_pointed_at() {
    let mut h = drawing(true, &crossing());
    let before = h.state().viewport.scale();
    run(&mut h, "Z");
    type_text(&mut h, "2");
    click(&mut h, P2);
    assert!(eq_len(h.state().viewport.scale(), before * 2.0));
    assert!(!h.state().session.has_active_tool());
    assert_eq!(typed(&h), "");

    let mut h = drawing(true, &crossing());
    for text in ["T", "W"] {
        run(&mut h, text);
    }
    type_text(&mut h, "40");
    click(&mut h, P2);
    let wrap = h.state().session.tool_settings().text.wrap_width;
    assert_eq!((wrap, typed(&h).as_str()), (Some(40.0), ""));
}

/// 断りの赤い文は、打ち直し始めたら消える。履歴には残る。
#[test]
fn the_refusal_goes_away_when_typing_again() {
    let mut h = drawing(true, &[]);
    run(&mut h, "C");
    run(&mut h, "0,0");
    let shows_error = |h: &Harness<'_, CadApp>| {
        let shown = h.state().session.cmdline.attached_shown();
        shown.is_some_and(|a| a.error)
    };
    run(&mut h, "-5");
    assert!(shows_error(&h), "前提: 断られた");
    let said = error_texts(&h);
    h.step();
    assert!(shows_error(&h), "前提: 時間ではまだ消えない");
    frame(&mut h, [egui::Event::Text("3".to_owned())]);
    h.step();
    assert!(!shows_error(&h));
    assert_eq!(error_texts(&h), said, "履歴には残る");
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

/// 文字が `4-φ<>H7` の寸法を 1 つ置いて、選択を外した所。
fn with_dimension(dynamic: bool) -> Harness<'static, CadApp> {
    let mut h = drawing(dynamic, &[wall()]);
    run(&mut h, "D");
    run(&mut h, "T");
    command(&mut h, egui::Key::A);
    run(&mut h, GIVEN);
    click_at(&mut h, 150.0, 100.0);
    click_at(&mut h, 150.0, 60.0);
    while h.state().session.has_active_tool() {
        press(&mut h, egui::Key::Escape);
    }
    assert_eq!(labels(&h), [LABEL]);
    h
}

const GIVEN: &str = "4-φ<>H7";
const LABEL: &str = "4-φ100H7";

/// 始めから文字が入る段階を始める手順。`DIM` の `T` と、置いた寸法のダブルクリック。
const FILLED_STAGES: [fn(&mut Harness<'_, CadApp>); 2] = [
    |h| {
        run(h, "D");
        run(h, "T");
        command(h, egui::Key::A);
        run(h, GIVEN);
        run(h, "T");
    },
    |h| {
        let ends = dims(h)[0].line_ends();
        let at = Line::new(ends[0], ends[1]).point_at(0.25);
        let pos = h.state().viewport.model_to_screen(at);
        double_click(h, pos);
        assert_eq!(h.state().session.active_command(), Some("DIMTEXT"));
    },
];

/// 始めから入れてある文字は、打ったものではない。何も変えていなければ、`Esc` 1 回でその段階を終える。
/// 消してしまうと、続く `Enter` が「文字を消す」になる。
#[test]
fn escape_does_not_stop_at_text_that_was_given() {
    for (i, start) in FILLED_STAGES.iter().enumerate() {
        for dynamic in [true, false] {
            let mut h = with_dimension(dynamic);
            start(&mut h);
            assert_eq!(typed(&h), GIVEN, "{i} {dynamic}");
            assert!(!dynamic || shows(&h, "中断"), "{i}: Esc の案内");
            let prompt = h.state().session.prompt();
            press(&mut h, egui::Key::Escape);
            assert_ne!(h.state().session.prompt(), prompt, "{i} {dynamic}: 終わる");
            assert_eq!(typed(&h), "", "{i} {dynamic}");
            press(&mut h, egui::Key::Enter);
            assert_eq!(labels(&h), [LABEL], "{i} {dynamic}: 元のまま");
        }
    }
}

/// 足しても、消しても、`Esc` は始めの文字に戻す。そこからは、何も変えていないのと同じ。
#[test]
fn escape_brings_back_the_text_that_was_given() {
    for (i, start) in FILLED_STAGES.iter().enumerate() {
        for (dynamic, erases) in [(true, false), (false, true)] {
            let what = format!("{i} {dynamic} {erases}");
            let mut h = with_dimension(dynamic);
            start(&mut h);
            let prompt = h.state().session.prompt();
            if erases {
                command(&mut h, egui::Key::A);
                press(&mut h, egui::Key::Backspace);
                assert_eq!(typed(&h), "", "{what}");
            } else {
                type_text(&mut h, "x");
                assert_eq!(typed(&h), format!("{GIVEN}x"), "{what}");
            }
            assert!(!dynamic || shows(&h, "元の文字に戻す"), "{what}: 案内");
            press(&mut h, egui::Key::Escape);
            assert_eq!(typed(&h), GIVEN, "{what}");
            assert_eq!(h.state().session.prompt(), prompt, "{what}: 続いている");

            // 戻した後に打つと、また後ろに足される。
            type_text(&mut h, "y");
            assert_eq!(typed(&h), format!("{GIVEN}y"), "{what}");
            press(&mut h, egui::Key::Escape);
            press(&mut h, egui::Key::Escape);
            assert_ne!(h.state().session.prompt(), prompt, "{what}: 終わる");
            assert_eq!(
                (typed(&h).as_str(), labels(&h)),
                ("", vec![LABEL.to_owned()])
            );
        }

        let mut h = with_dimension(true);
        start(&mut h);
        type_text(&mut h, "x");
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Enter);
        assert_eq!(labels(&h), [LABEL], "{i}: Enter でも元のまま");
    }
}

/// 始めの文字は、その段階だけのもの。次のコマンドの `Esc` で出てこない。
#[test]
fn the_given_text_is_forgotten_with_its_stage() {
    let mut h = with_dimension(true);
    FILLED_STAGES[1](&mut h);
    type_text(&mut h, "x");
    press(&mut h, egui::Key::Enter);
    assert_eq!(labels(&h), [format!("{LABEL}x")]);
    run(&mut h, "L");
    type_text(&mut h, "5,");
    press(&mut h, egui::Key::Escape);
    assert_eq!(typed(&h), "");
}

/// 入力欄へ文字を入れる所を数え上げる。増えたら、始めから入れる文字（`offer_text`）か、断って戻す文字
/// （`put_back`）かを決め、始めから入れるなら `FILLED_STAGES` にも足す。
#[test]
fn every_stage_that_starts_with_text_is_checked() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).expect("読める") {
            let path = entry.expect("読める").path();
            let name = path.strip_prefix(&src).expect("src の下").to_string_lossy();
            let name = name.replace('\\', "/");
            if path.is_dir() {
                dirs.push(path);
            } else if name.ends_with(".rs") && !name.contains("_tests") {
                let text = std::fs::read_to_string(&path).expect("読める");
                for call in ["cmdline.offer_text(", "cmdline.put_back(", "fn first_text("] {
                    let count = text.matches(call).count();
                    found.extend(vec![(name.clone(), call); count]);
                }
            }
        }
    }
    found.sort_unstable();
    let expected = [
        // `Tool::first_text` を入れる所と、計算できない式を戻す所・画面下のボタンで決まらなかった値を戻す所。
        ("session.rs", "cmdline.offer_text("),
        ("session.rs", "cmdline.put_back("),
        ("session.rs", "cmdline.put_back("),
        // 置いた寸法のダブルクリック。
        ("session/typing.rs", "cmdline.offer_text("),
        // `DIM` の `T` と、何も入れない既定。
        ("tools/dimension.rs", "fn first_text("),
        ("tools/mod.rs", "fn first_text("),
    ];
    let expected = expected.map(|(name, call)| (name.to_owned(), call));
    assert_eq!(found, expected);
}

/// 囲まれた所を指す段階（HATCH・AREA）でも、打ちかけの文字があれば、乗せただけで断る理由が出る。塗っても見せない。
#[test]
fn pointing_at_a_region_waits_for_the_typed_text() {
    let room = [
        line((60.0, 60.0), (200.0, 60.0)),
        line((200.0, 60.0), (200.0, 160.0)),
        line((200.0, 160.0), (60.0, 160.0)),
        line((60.0, 160.0), (60.0, 60.0)),
    ];
    // HATCH は仮の塗り、AREA は薄い塗りで見せる。
    let shown = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        app.session.tints(app.cursor_model, &app.doc).len() + preview(h).len()
    };
    for (command, region) in [("H", "塗る所"), ("AREA", "測る所")] {
        for text in ["5", "X"] {
            let mut h = drawing(true, &room);
            run(&mut h, command);
            type_text(&mut h, text);
            let inside = screen(&h, 130.0, 110.0);
            hover(&mut h, inside);
            settle(&mut h);
            let why = h.state().hover.refusal().map(str::to_owned);
            let why = why.unwrap_or_else(|| panic!("{command} {text}: 理由が出る"));
            assert!(why.contains("Esc"), "{why}");
            if text == "5" {
                assert!(why.contains(&format!("{region}の中をクリック")), "{why}");
            }
            assert_eq!(shown(&h), 0, "{command} {text}");
            click(&mut h, inside);
            assert_eq!(error_texts(&h), [why], "{command}: 乗せたときと同じ");
            assert_eq!(typed(&h), text);

            press(&mut h, egui::Key::Escape);
            hover(&mut h, inside);
            settle(&mut h);
            assert_eq!(h.state().hover.refusal(), None, "{command}");
            assert_eq!(shown(&h), 1, "{command} {text}: 消せば見える");
        }
    }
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

/// 始めから入れてある文字は、文字の取り消し（`Ctrl+Z`）でも消えない。打ち足した分だけが戻る。
/// 消えると、続く `Enter` が「文字を消す」になる。
#[test]
fn undoing_what_was_typed_stops_at_the_given_text() {
    for (i, start) in FILLED_STAGES.iter().enumerate() {
        for dynamic in [true, false] {
            let what = format!("{i} {dynamic}");
            let mut h = with_dimension(dynamic);
            start(&mut h);
            command(&mut h, egui::Key::Z);
            assert_eq!(typed(&h), GIVEN, "{what}: 入った直後");
            type_text(&mut h, "x");
            assert_eq!(typed(&h), format!("{GIVEN}x"), "{what}");
            for _ in 0..3 {
                command(&mut h, egui::Key::Z);
            }
            assert_eq!(typed(&h), GIVEN, "{what}: 打ち足した分だけ戻る");
        }
    }
}
