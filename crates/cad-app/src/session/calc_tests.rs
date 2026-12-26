//! 数値を打つ所での計算（Issue #135、ADR-0073）を、コマンドごとに確かめる。

use cad_core::Geometry;

use super::step_back_tests::{act, scripts, stage};
use super::*;
use crate::cmdline::{prompt, LineKind};

fn run(texts: &[&str]) -> (Session, Document) {
    let (mut s, mut doc) = (Session::new(), Document::new());
    run_in(&mut s, &mut doc, texts);
    (s, doc)
}

fn run_in(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for text in texts {
        s.handle_submission(Submission::Text((*text).to_owned()), doc);
    }
}

fn has_line(s: &Session, text: &str) -> bool {
    s.cmdline.history().any(|l| l.text == text)
}

/// 半径の問いに式で答えられる。計算できなければ、コマンドは同じ問いのまま待つ。
#[test]
fn a_question_takes_an_expression() {
    let (mut s, mut doc) = run(&["CIRCLE", "0,0", "1/0"]);
    let asked = s.prompt();
    assert!(has_line(&s, "0 で割れません"));
    assert_eq!(s.cmdline.input(), "1/0");
    run_in(&mut s, &mut doc, &["sqrt(2)*50"]);
    assert!(asked.contains("半径"), "{asked}");
    assert!(has_line(&s, "sqrt(2)*50 = 70.7107"));
    let Some((_, circle)) = doc.entities().iter().next() else {
        panic!("円が無い");
    };
    let expected = 2.0_f64.sqrt() * 50.0;
    assert!(
        matches!(&circle.geom, Geometry::Circle(c) if c.radius.to_bits() == expected.to_bits())
    );
}

/// どのコマンドのどの段階でも、案内に出ているオプションは式に化けない。
#[test]
fn no_option_is_read_as_an_expression() {
    for (name, script) in scripts() {
        let (mut s, mut doc) = stage();
        run_in(&mut s, &mut doc, &[name]);
        for a in script {
            for option in prompt::parse(&s.prompt()).options {
                assert_eq!(s.sum_of(&option.key), None, "{name}: {}", option.key);
            }
            act(&mut s, &mut doc, a);
        }
    }
}

/// 名前を打つ段階では計算しない。座標に見える式も名前にできる。
#[test]
fn names_are_not_calculated() {
    for name in ["1/2", "3*2,5", "(1+2"] {
        let (mut s, mut doc) = run(&["LINE", "0,0", "10,0"]);
        s.cancel();
        s.select_all(&doc);
        run_in(&mut s, &mut doc, &["GROUP"]);
        assert_eq!(s.sum_of(name), None, "打っている間の答えも出さない: {name}");
        run_in(&mut s, &mut doc, &[name]);
        assert!(doc.groups().by_name(name).is_some(), "{name}");
    }
}

/// 寸法の尺度の `1/50` は割り算ではなく 1:50。ほかの計算はできる。
#[test]
fn a_dimension_scale_keeps_its_own_notation() {
    for (typed, scale) in [
        ("1/50", 50.0),
        ("1:50", 50.0),
        ("50", 50.0),
        ("25*4", 100.0),
    ] {
        let (_, doc) = run(&["DIM", "S", typed]);
        let style = doc.settings().dim_style.expect(typed);
        assert_eq!(style.scale.to_bits(), f64::to_bits(scale), "{typed}");
    }
}

/// TEXT の位置を聞く段階の `100/200` は、これから置く文字。
#[test]
fn text_typed_ahead_is_not_calculated() {
    let (s, _) = run(&["TEXT", "100/200"]);
    assert!(s.prompt().starts_with("打った文字の位置"), "{}", s.prompt());
    let (s, _) = run(&["TEXT", "H", "10/4"]);
    assert!(s.prompt().contains("2.5"), "{}", s.prompt());
}

/// `INSERT` の回転と倍率にも式を使える。
#[test]
fn insert_takes_expressions() {
    let (mut s, mut doc) = run(&["LINE", "0,0", "10,0"]);
    s.cancel();
    s.select_all(&doc);
    run_in(&mut s, &mut doc, &["COMPONENT", "0,0", "部品"]);
    run_in(
        &mut s,
        &mut doc,
        &["INSERT", "部品", "100/4,0", "360/8", "3/2"],
    );
    let placed = doc.entities().iter().filter_map(|(_, e)| match &e.geom {
        Geometry::Instance(i) => Some(i.placement),
        _ => None,
    });
    let placed = placed.last().expect("置いた部品");
    assert_eq!(placed.scale.to_bits(), 1.5_f64.to_bits());
    assert_eq!(placed.rotation.to_bits(), 45.0_f64.to_radians().to_bits());
    assert_eq!(placed.origin, Point2::new(25.0, 0.0));
}

/// `ZOOM` の倍率にも式を使える。`2X` は今までどおりオプション。
#[test]
fn zoom_takes_an_expression_and_keeps_its_x_option() {
    let zoomed = |typed: &str| run(&["ZOOM", typed]).0.take_view_actions();
    assert_eq!(zoomed("2*2"), [ViewAction::ZoomBy(4.0)]);
    assert_eq!(zoomed("1/2"), [ViewAction::ZoomBy(0.5)]);
    assert_eq!(zoomed("2X"), [ViewAction::ZoomBy(2.0)]);
    for typed in ["4/2X", "４／２ｘ", "(1+1)X", "sqrt(4)x"] {
        assert_eq!(zoomed(typed), [ViewAction::ZoomBy(2.0)], "{typed}");
    }
    for typed in ["4/0X", "4/X", "0.5XP", "-4/2X"] {
        let (mut s, _) = run(&["ZOOM", typed]);
        assert_eq!(s.take_view_actions(), [], "{typed}");
        assert!(s.has_active_tool(), "{typed}: 断って待つ");
    }
}

/// 寸法に添える文字は、式に見えても文字のまま。
#[test]
fn dimension_text_is_not_calculated() {
    let (mut s, mut doc) = run(&["DIM", "T"]);
    assert_eq!(s.sum_of("2*50"), None);
    run_in(&mut s, &mut doc, &["2*50", "S", "20*5"]);
    assert!(!has_line(&s, "2*50 = 100"));
    assert!(has_line(&s, "20*5 = 100"));
}

/// 貼り付ける位置にも、座標の式を使える。
#[test]
fn paste_takes_a_calculated_point() {
    let (mut s, mut doc) = run(&["LINE", "0,0", "10,0"]);
    s.cancel();
    s.select_all(&doc);
    run_in(&mut s, &mut doc, &["COPYBASE", "0,0"]);
    let text = s.take_copied().expect("コピーした");
    s.paste(&text, clipboard::Place::Cursor, &mut doc);
    run_in(&mut s, &mut doc, &["1/0,5"]);
    assert_eq!(doc.entities().len(), 1, "計算できなければ貼らない");
    run_in(&mut s, &mut doc, &["100/4,5*2"]);
    let pasted = doc.entities().iter().last().expect("貼った線").1;
    assert!(matches!(&pasted.geom, Geometry::Line(l) if l.a == Point2::new(25.0, 10.0)));
}

/// 履歴の答えの行は、演算子を直した式で見せる。
#[test]
fn the_history_shows_the_operators_that_were_calculated() {
    let (s, _) = run(&["CIRCLE", "0,0", "１００・４"]);
    assert!(has_line(&s, "100/4 = 25"));
}

/// 半径・直径・距離・高さ・倍率に負の値を打つと、断って同じ問いのまま待つ。図面には何も入らない。
#[test]
fn a_negative_size_is_refused_everywhere() {
    let square = ["RECTANGLE", "0,0", "10,10"];
    let questions: &[&[&str]] = &[
        &["CIRCLE", "0,0"],
        &["CIRCLE", "0,0", "D"],
        &["FILLET", "R"],
        &["CHAMFER", "D"],
        &["RECTANGLE", "F"],
        &["OFFSET"],
        &["XLINE", "O"],
        &["TEXT", "H"],
        &["TEXT", "W"],
        &["DIM", "S"],
        &["ZOOM"],
        &["SCALE", "ALL", "", "0,0"],
        &["COMPONENT", "0,0", "部品", "INSERT", "部品", "0,0", "0"],
    ];
    for question in questions {
        for typed in ["-5", "5-10"] {
            let (mut s, mut doc) = run(&square);
            if question[0] == "COMPONENT" {
                s.select_all(&doc);
            }
            run_in(&mut s, &mut doc, question);
            let (asked, revision) = (s.prompt(), doc.revision());
            let errors = |s: &Session| {
                let lines = s.cmdline.history();
                lines.filter(|l| l.kind == LineKind::Error).count()
            };
            let before = errors(&s);
            run_in(&mut s, &mut doc, &[typed]);
            assert_eq!(s.prompt(), asked, "{question:?} {typed}");
            assert_eq!(errors(&s), before + 1, "{question:?} {typed}");
            assert_eq!(doc.revision(), revision, "{question:?} {typed}");
        }
    }
    let (mut s, mut doc) = run(&["CIRCLE", "0,0", "5-10"]);
    assert!(has_line(&s, "半径は 0 より大きい値を指定してください"));
    run_in(&mut s, &mut doc, &["10-5"]);
    assert!(matches!(&doc.entities().iter().last().expect("円").1.geom,
        Geometry::Circle(c) if c.radius == 5.0));
}
