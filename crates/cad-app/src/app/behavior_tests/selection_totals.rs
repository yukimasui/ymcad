//! 選んだ図形の長さと面積の合計（ステータスバー。Issue #126）。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Hatch, HatchFill, Line, Point2, Polyline, Xline};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::redo_ids::run;
use super::{app_with_width, click, hover, settle, CadApp, LineKind, P1};
use crate::properties;

fn rect(w: f64, h: f64) -> Polyline {
    Polyline::rectangle(Point2::ORIGIN, Point2::new(w, h))
}

/// `geoms` を足して、全部を選ぶ。
fn select(h: &mut Harness<'_, CadApp>, geoms: Vec<Geometry>) {
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    h.state_mut().doc.apply(Box::new(add)).expect("足せる");
    run(h, "SELECTALL");
    settle(h);
}

/// ステータスバーの、`head` で始まる項目。
fn item(h: &Harness<'_, CadApp>, head: &str) -> Option<String> {
    let found = h.query_all_by_label_contains(head).next()?;
    let node = found.accesskit_node();
    node.label().or_else(|| node.value())
}

fn totals(h: &Harness<'_, CadApp>) -> [Option<String>; 2] {
    ["長さ", "面積"].map(|head| item(h, head))
}

/// 1 つなら値、足したものなら「計」。閉じていない線と作図線に面積は無く、塗りの周は長さに入れない。
#[test]
fn the_status_bar_adds_up_what_is_selected() {
    let mut h = app_with_width(1920.0);
    hover(&mut h, P1);
    let line = Line::new(Point2::ORIGIN, Point2::new(30.0, 40.0));
    let axis = Xline::horizontal(Point2::ORIGIN);
    select(&mut h, vec![Geometry::Line(line), Geometry::Xline(axis)]);
    assert_eq!(totals(&h), [Some("長さ 50".to_owned()), None]);

    let open = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(|(x, y)| Point2::new(x, y));
    let open = Geometry::Polyline(Polyline::new(open.to_vec(), false));
    select(&mut h, vec![open]);
    assert_eq!(totals(&h), [Some("長さ計 70".to_owned()), None]);

    let hatch = Hatch::new(vec![rect(10.0, 10.0)], HatchFill::Solid).expect("塗れる");
    select(
        &mut h,
        vec![Geometry::Polyline(rect(20.0, 10.0)), Geometry::Hatch(hatch)],
    );
    let expected = ["長さ計 130", "面積計 300"].map(|t| Some(t.to_owned()));
    assert_eq!(totals(&h), expected);

    // 大きな面積は ㎡ で出し、図面の単位の値は乗せたときに出す。
    select(&mut h, vec![Geometry::Polyline(rect(5000.0, 2100.0))]);
    let expected = ["長さ計 14330", "面積計 10.50 ㎡"].map(|t| Some(t.to_owned()));
    assert_eq!(totals(&h), expected);
    let at = h.get_by_label("面積計 10.50 ㎡").rect().center();
    hover(&mut h, at);
    h.run_steps(4);
    let tip = item(&h, "3 個の面積").expect("乗せると説明が出る");
    assert!(tip.contains("10500300（10.50 ㎡）"), "{tip}");

    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert_eq!(totals(&h), [None, None], "選んでいなければ出ない");
}

/// 図形の形が変われば、選び直さなくても変わる。
#[test]
fn undo_changes_the_totals() {
    let mut h = app_with_width(1920.0);
    hover(&mut h, P1);
    let circle = Circle::new(Point2::new(100.0, 100.0), 10.0);
    select(&mut h, vec![Geometry::Circle(circle)]);
    assert_eq!(item(&h, "面積").as_deref(), Some("面積 314.1593"));
    for text in ["SC", "0,0", "2"] {
        run(&mut h, text);
    }
    run(&mut h, "SELECTALL");
    assert_eq!(item(&h, "面積").as_deref(), Some("面積 1256.6371"));
    run(&mut h, "UNDO");
    settle(&mut h);
    assert_eq!(h.state().session.selection.len(), 1, "前提");
    assert_eq!(item(&h, "面積").as_deref(), Some("面積 314.1593"));
}

/// 幅が足りなければ、合計から後ろを省く。レイヤと選択の数は残り、途中で切れない。
#[test]
fn totals_give_way_in_a_narrow_window() {
    for (width, shown) in [(1280.0, true), (800.0, false), (640.0, false)] {
        let mut h = app_with_width(width);
        hover(&mut h, P1);
        select(&mut h, vec![Geometry::Polyline(rect(5000.0, 2100.0)); 2]);
        assert_eq!(item(&h, "長さ計").is_some(), shown, "{width}");
        if width >= 800.0 {
            assert!(item(&h, "選択 2").is_some(), "{width}");
        }
        for head in ["長さ計", "面積計", "要素", "画面の幅"] {
            for node in h.query_all_by_label_contains(head) {
                assert!(node.rect().max.x <= width, "{width}: {head}");
            }
        }
    }
}

/// 自分と交わる形の面積は、ポリラインでも塗りでも、プロパティ・合計・LIST・AREA で同じ。囲んだ所を足し、
/// 回る向きが逆の所を打ち消さない。
#[test]
fn a_bow_tie_has_one_area_everywhere() {
    let corners = [
        (100.0, 100.0),
        (140.0, 140.0),
        (140.0, 100.0),
        (100.0, 140.0),
    ];
    let bow = Polyline::new(corners.map(|(x, y)| Point2::new(x, y)).to_vec(), true);
    let hatch = Hatch::new(vec![bow.clone()], HatchFill::Solid).expect("塗れる");
    for geom in [Geometry::Polyline(bow), Geometry::Hatch(hatch)] {
        let mut h = app_with_width(1920.0);
        hover(&mut h, P1);
        select(&mut h, vec![geom.clone()]);
        assert_eq!(item(&h, "面積"), Some("面積 800".to_owned()));

        let items = properties::items(&geom, h.state().doc.definitions());
        let area = items.iter().find(|i| i.label == "面積").expect("ある");
        assert_eq!(area.value, "800.0000");

        run(&mut h, "LIST");
        assert!(
            last_answer(&h).ends_with("面積 800") || last_answer(&h).contains("面積 800  "),
            "{geom:?}"
        );

        h.key_press(egui::Key::Escape);
        settle(&mut h);
        run(&mut h, "AREA");
        let edge = Point2::new(110.0, 110.0);
        let edge = h.state().viewport.model_to_screen(edge);
        click(&mut h, edge);
        settle(&mut h);
        let answer = last_answer(&h);
        assert!(answer.contains("面積 800 "), "{answer}");
    }
}

fn last_answer(h: &Harness<'_, CadApp>) -> String {
    let lines = h.state().session.cmdline.history();
    let last = lines.filter(|l| l.kind == LineKind::Answer).last();
    last.expect("答えがある").text.clone()
}
