//! とても大きな値を打ったとき（Issue #129、ADR-0088）。
//!
//! 打った値が有限でも、足し引きや掛け算をした座標は f64 に収まらないことがある。そういう形は図面に入れない。
//! 決める前に理由を言い、決めても断って、打ち直せるように同じ段階に残る。

use super::*;
use cad_core::command::AddEntities;
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::geom::{Arc, Circle, Hatch, HatchFill, HatchLine, PolyVertex, Polyline, Vec2, Xline};
use cad_core::Text;
use std::collections::BTreeSet;

const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 種類ごとに 1 つずつ。先頭は横の線 (0,0)-(100,0)。
fn shapes() -> Vec<Geometry> {
    let bulged = [(150.0, 0.0, 0.5), (200.0, 0.0, 0.0), (200.0, 50.0, 0.0)];
    let bulged = bulged.map(|(x, y, bulge)| PolyVertex::new(p(x, y), bulge));
    let measured = DimShape::Linear {
        a: p(0.0, 0.0),
        b: p(100.0, 0.0),
        angle: None,
        line_at: p(0.0, -30.0),
    };
    let hatch = Hatch {
        loops: vec![Polyline::rectangle(p(220.0, 0.0), p(250.0, 30.0))],
        fill: HatchFill::Lines(vec![HatchLine::parallel(p(0.0, 0.0), 1.0, 5.0)]),
    };
    let level = Xline::new(p(20.0, 150.0), Vec2::new(1.0, 0.0));
    vec![
        Geometry::Line(Line::new(p(0.0, 0.0), p(100.0, 0.0))),
        Geometry::Circle(Circle::new(p(50.0, 50.0), 20.0)),
        Geometry::Arc(Arc::new(p(50.0, 120.0), 20.0, 0.0, 2.0)),
        Geometry::Polyline(Polyline::with_bulges(bulged.to_vec(), true)),
        Geometry::Text(Text::new(p(150.0, 100.0), 10.0, "文字")),
        Geometry::Dimension(Box::new(Dimension::new(measured, DimStyle::default()))),
        Geometry::Hatch(hatch),
        Geometry::Xline(level.expect("向きがある")),
    ]
}

/// `shapes` を描いて `words` を打った所。`#` は横の線の右の端の近くのクリック。
fn started(shapes: &[Geometry], words: &[&str]) -> (Session, Document) {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let entities = shapes.iter().cloned();
    let entities = entities.map(|geom| Entity::new(geom, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("LINE", entities.collect())))
        .expect("描ける");
    s.select_all(&doc);
    for word in words {
        if *word == "#" {
            let at = p(95.0, 0.0);
            s.set_cursor(Some(at));
            s.handle_click(at, false, PICK, &mut doc, &mut selection::ScanAll);
        } else {
            feed(&mut s, &mut doc, word);
        }
    }
    assert_eq!(last_error(&s), None, "{words:?}");
    (s, doc)
}

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn last_error(s: &Session) -> Option<String> {
    let errors = s.cmdline.history().filter(|l| l.kind == LineKind::Error);
    errors.last().map(|l| l.text.clone())
}

fn geoms(doc: &Document) -> Vec<Geometry> {
    let all = doc.entities().iter();
    all.map(|(_, e)| e.geom.clone()).collect()
}

fn assert_all_in_range(doc: &Document, what: &str) {
    for geom in geoms(doc) {
        assert!(geom.is_in_range(doc.definitions()), "{what}: {geom:?}");
    }
}

/// `10` の 308 乗を、桁を並べて打ったもの（長さや間隔の段階は、`1e308` を数として読まない）。
fn long_number() -> String {
    format!("1{}", "0".repeat(308))
}

/// 値を打つ段階。はみ出す値を打つと、乗せたときに理由が出て、`Enter` でも断られ、同じ段階に残る。
#[test]
fn a_value_that_does_not_fit_is_refused_and_can_be_retyped() {
    let stages: &[(&[&str], &str, &str)] = &[
        (&["SC", "0,0"], "1e308", "2"),
        (&["SC", "0,0", "C"], "1e308", "2"),
        (&["SC", "0,0", "R", "10"], "1e308", "20"),
        (&["CO", "0,0", "A", "1e308,0"], "3", "2"),
        (&["AR", "0,0", "1e308,0"], "3", "2"),
        (&["AR", "0,0", "1e308,1e308", "2"], "3", "2"),
    ];
    for shape in shapes() {
        for (words, value, good) in stages {
            let what = format!("{words:?} {shape:?}");
            let (mut s, mut doc) = started(std::slice::from_ref(&shape), words);
            let (before, prompt) = (geoms(&doc), s.prompt());
            let revision = doc.revision();
            let at = p(60.0, 60.0);
            s.set_cursor(Some(at));
            s.cmdline.set_input_for_test(value);
            let shown = s.try_preview(Some(s.rubber_band(at)), &doc);
            assert_eq!(shown, Err(TOO_LARGE.to_owned()), "{what}");
            let _ = s.cmdline.take_input();
            feed(&mut s, &mut doc, value);
            assert_eq!(last_error(&s).as_deref(), Some(TOO_LARGE), "{what}");
            assert_eq!(s.prompt(), prompt, "{what}: 同じ段階");
            assert_eq!((doc.revision(), geoms(&doc)), (revision, before), "{what}");

            feed(&mut s, &mut doc, good);
            assert_ne!(doc.revision(), revision, "{what}: 打ち直せる");
            assert_all_in_range(&doc, &what);
        }
    }
}

/// 点を打つ段階も同じ。次のことを聞く前に断る。
#[test]
fn a_point_too_far_away_is_refused() {
    for shape in shapes() {
        for (words, point) in [
            (&["M", "-1.7e308,0"][..], p(1.7e308, 0.0)),
            (&["CO", "-1.7e308,0"], p(1.7e308, 0.0)),
            (&["MI", "1e308,0"], p(1e308, 1e308)),
            // 数えた列が置けない。
            (&["AR", "0,0", "1e308,1e308"], p(f64::NAN, 0.0)),
        ] {
            let what = format!("{words:?} {shape:?}");
            let (mut s, mut doc) = started(std::slice::from_ref(&shape), words);
            let (prompt, revision) = (s.prompt(), doc.revision());
            let text = if point.x.is_nan() {
                "3".to_owned()
            } else {
                assert!(s.try_preview(Some(point), &doc).is_err(), "{what}");
                format!("{},{}", point.x, point.y)
            };
            feed(&mut s, &mut doc, &text);
            assert_eq!(last_error(&s).as_deref(), Some(TOO_LARGE), "{what}");
            assert_eq!((s.prompt(), doc.revision()), (prompt, revision), "{what}");
        }
    }
}

/// 数や点を打てるコマンドのどれに、どんなに大きな値を打っても、図面に収まらない図形は残らない。
///
/// コマンドが増えたら、`WITH_VALUES` に打ち方を足すか、`WITHOUT_VALUES` に入れる。
#[test]
fn no_command_leaves_a_shape_that_does_not_fit() {
    const WITH_VALUES: &[(&str, &[&[&str]])] = &[
        ("LINE", &[&["0,0"], &["-1.7e308,0"]]),
        ("CIRCLE", &[&["0,0"], &["1e308,0"], &["3P", "0,0", "1,1"]]),
        ("ARC", &[&["0,0", "10,10"], &["C", "1e308,0"]]),
        ("RECTANGLE", &[&["0,0"], &["-1.7e308,0"], &["F"]]),
        ("POLYLINE", &[&["0,0"], &["0,0", "10,0", "A"]]),
        ("POLYGON", &[&["0,0"], &["1e308,0"]]),
        ("XLINE", &[&[], &["O"], &["A"], &["1e308,0"]]),
        ("TEXT", &[&["H"], &["W"]]),
        ("DIM", &[&["S"]]),
        ("DIMLINEAR", &[&["0,0", "1e308,0"], &["S"]]),
        ("DIMALIGNED", &[&["0,0", "1e308,0"]]),
        ("DIMANGULAR", &[&["S"]]),
        ("DIMRADIUS", &[&["S"]]),
        ("DIMDIAMETER", &[&["S"]]),
        ("MOVE", &[&["0,0"], &["-1.7e308,0"]]),
        ("COPY", &[&["0,0"], &["0,0", "A"], &["0,0", "A", "1e308,0"]]),
        ("STRETCH", &[&["0,0"], &["-1.7e308,0"]]),
        ("ROTATE", &[&["0,0"], &["1e308,1e308"], &["0,0", "R"]]),
        ("SCALE", &[&["0,0"], &["1e308,0"], &["0,0", "R", "10"]]),
        ("MIRROR", &[&["0,0"], &["1e308,0"]]),
        ("FILLET", &[&["R"]]),
        ("CHAMFER", &[&["D"]]),
        ("OFFSET", &[&[]]),
        (
            "ARRAY",
            &[&["0,0"], &["0,0", "1e308,1e308"], &["P", "1e308,1e308"]],
        ),
        (
            "ALIGN",
            &[
                &["0,0"],
                &["-1.7e308,0"],
                &["0,0", "0,0", "0,10"],
                &["0,0", "0,0", "0,10", "S"],
            ],
        ),
        ("JOIN", &[&[]]),
        ("BREAK", &[&["#"]]),
        ("LENGTHEN", &[&["#"], &["D"], &["T"]]),
        ("COPYBASE", &[&[]]),
        ("PASTECLIP", &[&[]]),
    ];
    // 図形や名前を選ぶだけか、図面の図形を変えない。
    const WITHOUT_VALUES: &[&str] = &[
        "TEXTEDIT",
        "HATCH",
        "ERASE",
        "TRIM",
        "EXTEND",
        "MATCHPROP",
        "GROUP",
        "UNGROUP",
        "EXPLODE",
        "COMPONENT",
        "INSERT",
        "REDEFINE",
        "EDITCOMP",
        "PARAM",
        "BIND",
        "PSET",
        "DIST",
        "AREA",
        "ID",
        "LIST",
        "ZOOM",
        "PAN",
        "LAYOFF",
        "LAYISO",
        "LAYMCUR",
        "LAYLCK",
        "LAYULK",
        "SELECTSIMILAR",
    ];
    let known: BTreeSet<&str> = WITH_VALUES
        .iter()
        .map(|(name, _)| *name)
        .chain(WITHOUT_VALUES.iter().copied())
        .collect();
    let tools = tools::COMMANDS
        .iter()
        .filter(|c| matches!(c.kind, tools::CommandKind::Tool(_)));
    let missing: Vec<&str> = tools
        .map(|c| c.name)
        .filter(|name| !known.contains(name))
        .collect();
    assert!(missing.is_empty(), "打ち方を足す: {missing:?}");

    let long = long_number();
    for (name, stages) in WITH_VALUES {
        for stage in *stages {
            for value in [
                "1e160",
                "1e307",
                "1e308",
                "-1.7e308",
                &long,
                "1e160,1e160",
                "1e308,1e308",
                "1.7e308,-1.7e308",
            ] {
                let what = format!("{name} {stage:?} {value:.20}");
                let words: Vec<&str> = [*name].into_iter().chain(stage.iter().copied()).collect();
                let (mut s, mut doc) = started(&shapes(), &words);
                let at = p(60.0, 60.0);
                s.set_cursor(Some(at));
                s.cmdline.set_input_for_test(value);
                // 見せている間に止まらない。
                let _ = s.try_preview(Some(s.rubber_band(at)), &doc);
                let _ = s.try_outcome(Some(at), &doc);
                let _ = (s.readout(Some(at), &doc), s.guides(Some(at), &doc));
                let _ = s.cmdline.take_input();
                feed(&mut s, &mut doc, value);
                assert_all_in_range(&doc, &what);
                // 決めた値で、続きの段階も。
                for _ in 0..2 {
                    let _ = s.try_preview(Some(at), &doc);
                    s.handle_click(p(95.0, 0.0), false, PICK, &mut doc, &mut selection::ScanAll);
                    s.handle_submission(Submission::Empty, &mut doc);
                    assert_all_in_range(&doc, &what);
                }
            }
        }
    }
}
