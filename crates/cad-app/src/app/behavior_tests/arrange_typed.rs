//! 並べる・合わせるコマンドで、数を打って `Enter` を押さずにクリックしたとき（Issue #129、ADR-0086 の決定 6・ADR-0088）。
//! どの段階でも、打った数で決まるか、断られて先へ進まないかのどちらかで、次の段階へは残らない。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui::PointerButton::Primary;
use egui_kittest::Harness;

use crate::cmdline::LineKind;

use super::context_menu::drag;
use super::dim_command::preview;
use super::redo_ids::{click_model, run};
use super::{app_with_dynamic, hover, press, settle, type_text, CadApp, P1};

/// 横の線 (0,0)-(10,0) を選び、`words` を順に打った所。
fn started(dynamic: bool, words: &[&str]) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    hover(&mut h, P1);
    for word in ["L", "0,0", "10,0", "", "SELECTALL"].iter().chain(words) {
        run(&mut h, word);
    }
    assert_eq!(errors(&h), Vec::<String>::new(), "{words:?}");
    h
}

fn click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
    click_model(h, at);
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn prompt(h: &Harness<'_, CadApp>) -> String {
    h.state().session.prompt()
}

fn typed<'a>(h: &'a Harness<'_, CadApp>) -> &'a str {
    h.state().session.cmdline.input()
}

fn errors(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    let errors = lines.filter(|l| l.kind == LineKind::Error);
    errors.map(|l| l.text.clone()).collect()
}

fn shapes(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(_, e)| e.geom.clone()).collect()
}

/// 図形の始点。
fn starts(h: &Harness<'_, CadApp>) -> Vec<Point2> {
    let start = |geom: Geometry| match geom {
        Geometry::Line(l) => l.a,
        other => panic!("線分ではない: {other:?}"),
    };
    shapes(h).into_iter().map(start).collect()
}

/// 向きはクリックした画素から決まるので、画面の丸めのぶん（1px の 100 分の 1 まで）は違ってよい。
fn assert_points(got: &[Point2], want: &[(f64, f64)], what: &str) {
    let is_near = |(g, w): (&Point2, &(f64, f64))| (*g - p(w.0, w.1)).len() < 0.01;
    let is_same = got.len() == want.len() && got.iter().zip(want).all(is_near);
    assert!(is_same, "{what}: {got:?}（{want:?} のはず）");
}

/// 点しか受け取らない段階では断って、数を残す。`Esc` で消せば、そのまま指せる。
#[test]
fn a_number_at_a_point_stage_is_refused_and_does_not_leak() {
    let stages: [&[&str]; 9] = [
        &["AR"],
        &["AR", "P"],
        &["CO"],
        &["AL"],
        &["AL", "0,0", "90,0"],
        &["AL", "0,0", "90,0", "10,0"],
        &["RO"],
        &["RO", "0,0", "R", "0,0"],
        &["SC", "0,0", "R", "0,0"],
    ];
    for dynamic in [true, false] {
        for words in stages {
            let what = format!("{words:?} {dynamic}");
            let mut h = started(dynamic, words);
            let asked = prompt(&h);
            let before = shapes(&h);
            type_text(&mut h, "5");
            click_at(&mut h, p(60.0, 80.0));
            assert_eq!(prompt(&h), asked, "{what}: 進まない");
            assert_eq!(typed(&h), "5", "{what}: 残す");
            let [why] = &errors(&h)[..] else {
                panic!("{what}: {:?}", errors(&h));
            };
            assert!(why.contains("Esc"), "{what}: {why}");

            press(&mut h, egui::Key::Escape);
            assert_eq!((typed(&h), prompt(&h)), ("", asked.clone()), "{what}");
            assert_eq!(shapes(&h), before, "{what}");
            click_at(&mut h, p(60.0, 80.0));
            assert_ne!(prompt(&h), asked, "{what}: 消せば指せる");
            assert_eq!(errors(&h).len(), 1, "{what}");
        }
    }
}

/// 間隔（ARRAY・COPY の `A`）と ALIGN の行き先は、打った距離とクリックした向きで決まる。`COPY` の行き先と同じ。
#[test]
fn a_typed_distance_goes_the_way_that_was_clicked() {
    let up_right = p(60.0, 80.0);
    for dynamic in [true, false] {
        for (words, rest, want) in [
            (&["CO", "0,0"][..], &[][..], &[(0.0, 0.0), (30.0, 40.0)][..]),
            (
                &["CO", "0,0", "A"],
                &["3"],
                &[(0.0, 0.0), (30.0, 40.0), (60.0, 80.0)],
            ),
            (
                &["AR", "0,0"],
                &["2", "2"],
                &[(0.0, 0.0), (30.0, 0.0), (0.0, 40.0), (30.0, 40.0)],
            ),
            (&["AL", "0,0"], &[""], &[(30.0, 40.0)]),
        ] {
            let what = format!("{words:?} {dynamic}");
            let mut h = started(dynamic, words);
            type_text(&mut h, "50");
            click_at(&mut h, up_right);
            assert_eq!(typed(&h), "", "{what}: 残らない");
            for word in rest {
                run(&mut h, word);
            }
            assert_eq!(errors(&h), Vec::<String>::new(), "{what}");
            assert_points(&starts(&h), want, &what);
        }
    }
}

/// 個数・角度・長さを聞く段階では、打った値に決まる。クリックした所は使わない。
#[test]
fn a_typed_value_is_settled_by_the_click() {
    let far = p(60.0, 80.0);
    for dynamic in [true, false] {
        // 個数。見えていた形のとおりにできる。
        for words in [
            &["CO", "0,0", "A", "20,0"][..],
            &["AR", "0,0", "20,0"],
            &["AR", "P", "0,0"],
        ] {
            let mut h = started(dynamic, words);
            type_text(&mut h, "4");
            let pos = h.state().viewport.model_to_screen(far);
            hover(&mut h, pos);
            let shown = preview(&h);
            click_at(&mut h, far);
            assert_eq!(typed(&h), "", "{words:?}");
            assert_eq!(shapes(&h).len(), 4, "{words:?}");
            assert_eq!(shapes(&h)[1..], shown, "{words:?}");
        }
        // 今の向き・長さと、新しい向き・長さ。30° を 120° に、5 を 10 に。
        for (command, now, new, end) in [
            ("RO", "30", "120", p(0.0, 10.0)),
            ("SC", "5", "10", p(20.0, 0.0)),
        ] {
            let mut h = started(dynamic, &[command, "0,0", "R"]);
            for (value, next) in [(now, "新しい"), (new, "")] {
                type_text(&mut h, value);
                click_at(&mut h, far);
                assert_eq!(typed(&h), "", "{command} {value}");
                assert!(prompt(&h).starts_with(next), "{command}: {}", prompt(&h));
            }
            assert!(!h.state().session.has_active_tool(), "{command}");
            let [Geometry::Line(l)] = &shapes(&h)[..] else {
                panic!("1 本: {:?}", shapes(&h));
            };
            assert!(l.b.eq_tol(end), "{command}: {l:?}");
        }
    }
}

/// MATCHPROP で囲むときも、クリックと同じ言葉で断る。空白だけなら断らない。
#[test]
fn enclosing_targets_waits_for_the_typed_text() {
    for dynamic in [true, false] {
        let mut h = app_with_dynamic(dynamic);
        hover(&mut h, P1);
        let doc = &mut h.state_mut().doc;
        doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .expect("レイヤ");
        let wall = doc.layers().by_name("壁").expect("ある");
        for (y, layer) in [(50.0, wall), (80.0, LayerId::ZERO)] {
            let line = Geometry::Line(Line::new(p(100.0, y), p(200.0, y)));
            let line = Entity::new(line, layer);
            doc.apply(Box::new(AddEntities::one("LINE", line)))
                .expect("線");
        }
        settle(&mut h);
        run(&mut h, "MA");
        click_at(&mut h, p(150.0, 50.0));
        let revision = h.state().doc.revision();
        let screen = |h: &Harness<'_, CadApp>, x, y| h.state().viewport.model_to_screen(p(x, y));
        let (from, to) = (screen(&h, 180.0, 100.0), screen(&h, 120.0, 65.0));

        for text in ["5", "X"] {
            type_text(&mut h, text);
            drag(&mut h, Primary, from, to);
            assert_eq!(h.state().doc.revision(), revision, "{text}");
            assert_eq!(typed(&h), text, "残す");
            let by_window = errors(&h).last().cloned();
            click_at(&mut h, p(150.0, 80.0));
            assert_eq!(errors(&h).last().cloned(), by_window, "クリックと同じ");
            assert!(by_window.is_some_and(|why| why.contains("Esc")));
            press(&mut h, egui::Key::Escape);
            assert_eq!(typed(&h), "");
        }
        let count = errors(&h).len();
        type_text(&mut h, " ");
        drag(&mut h, Primary, from, to);
        assert_ne!(h.state().doc.revision(), revision, "空白は打ちかけでない");
        assert_eq!(errors(&h).len(), count);
    }
}
