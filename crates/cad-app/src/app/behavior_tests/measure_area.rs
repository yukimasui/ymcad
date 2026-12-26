//! 面積を測る（AREA。Issue #126 の段階 2）。

use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::{Circle, Hatch, HatchFill, Line, Point2, Polyline};
use cad_core::{Document, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::redo_ids::{errors, run};
use super::{app, click, frame, hover, press, settle, CadApp, LineKind};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn wall(x1: f64, y1: f64, x2: f64, y2: f64) -> Geometry {
    Geometry::Line(Line::new(p(x1, y1), p(x2, y2)))
}

fn add(doc: &mut Document, geoms: Vec<Geometry>) {
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect::<Vec<_>>());
    doc.apply(Box::new(add)).expect("追加できるはず");
}

/// 線で仕切った 2 部屋。左は 100×100 で、中に半径 10 の柱。右は 200×100。
fn two_rooms() -> Harness<'static, CadApp> {
    with([
        wall(100.0, 100.0, 400.0, 100.0),
        wall(400.0, 100.0, 400.0, 200.0),
        wall(400.0, 200.0, 100.0, 200.0),
        wall(100.0, 200.0, 100.0, 100.0),
        wall(200.0, 100.0, 200.0, 200.0),
        Geometry::Circle(Circle::new(p(150.0, 150.0), 10.0)),
    ])
}

fn with(geoms: impl IntoIterator<Item = Geometry>) -> Harness<'static, CadApp> {
    let mut h = app();
    add(&mut h.state_mut().doc, geoms.into_iter().collect());
    run(&mut h, "Z");
    run(&mut h, "0,0");
    run(&mut h, "500,300");
    h
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

fn click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    click(h, at);
}

fn shift_click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    let shift = |on| {
        egui::Event::ModifiersChanged(if on {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        })
    };
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::SHIFT,
    };
    frame(
        h,
        [shift(true), egui::Event::PointerMoved(at), button(true)],
    );
    frame(h, [button(false)]);
    frame(h, [shift(false)]);
    settle(h);
}

fn hover_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    hover(h, at);
}

fn readout(h: &Harness<'_, CadApp>) -> Option<String> {
    let app = h.state();
    app.session.readout(app.cursor_model, &app.doc)
}

fn tints(h: &Harness<'_, CadApp>) -> usize {
    let app = h.state();
    app.session.tints(app.cursor_model, &app.doc).len()
}

fn answers(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    lines
        .filter(|l| l.kind == LineKind::Answer)
        .map(|l| l.text.clone())
        .collect()
}

const LEFT: &str = "囲まれた所 面積 9685.8407 周の長さ 462.8319";
const RIGHT: &str = "囲まれた所 面積 20000 周の長さ 600";

/// 部屋の中へ動かすと、塗られて面積が見え、クリックで履歴に残る。続けてクリックすると合計。測った所は
/// 塗ったままで、終えると消える。
#[test]
fn clicking_rooms_adds_them_up() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    hover_at(&mut h, p(50.0, 50.0));
    assert_eq!((readout(&h), tints(&h)), (None, 0), "囲まれていない所");
    hover_at(&mut h, p(120.0, 120.0));
    assert_eq!(readout(&h).as_deref(), Some(LEFT));
    assert_eq!(tints(&h), 1);
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h), [LEFT]);

    hover_at(&mut h, p(300.0, 150.0));
    assert_eq!(tints(&h), 2);
    let total = format!("{RIGHT} 合計 29685.8407");
    assert_eq!(readout(&h).as_deref(), Some(total.as_str()));
    click_at(&mut h, p(300.0, 150.0));
    assert_eq!(answers(&h), [LEFT, &total]);

    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(tints(&h), 0);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// `Shift` を押しながらか、`S` の後のクリックは引く。同じ所は 2 度足さず、`U` で 1 つ戻る。
#[test]
fn rooms_can_be_taken_off_and_steps_undone() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    // まだ何も測っていなければ、`Shift` を押していても足す。
    shift_click_at(&mut h, p(300.0, 150.0));
    assert_eq!(answers(&h), [RIGHT]);
    click_at(&mut h, p(310.0, 150.0));
    assert_eq!(
        errors(&h),
        ["もう測った所です（引くなら S か Shift+クリック）"]
    );
    shift_click_at(&mut h, p(120.0, 120.0));
    let removed = format!("引く {LEFT} 合計 10314.1593");
    assert_eq!(answers(&h), [RIGHT, &removed]);

    run(&mut h, "U");
    run(&mut h, "S");
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h), [RIGHT, &removed, &removed]);
    run(&mut h, "A");
    click_at(&mut h, p(120.0, 120.0));
    let last = answers(&h).pop().expect("答え");
    assert!(last.ends_with("合計 20000"), "{last}");
}

/// 線の上なら、その図形。中の島は抜かない。塗りは縁を指したときだけで、中では囲まれた所。線の無い所に
/// ある塗りは、中でも測れる。
#[test]
fn a_figure_is_measured_by_its_line() {
    let square = |x: f64| Polyline::rectangle(p(x, 100.0), p(x + 100.0, 200.0));
    let fill = |x: f64| {
        let hatch = Hatch::new(vec![square(x)], HatchFill::Solid).expect("塗れる");
        Geometry::Hatch(hatch)
    };
    let mut h = with([
        Geometry::Polyline(square(100.0)),
        Geometry::Circle(Circle::new(p(150.0, 150.0), 10.0)),
        fill(300.0),
    ]);
    run(&mut h, "AA");
    let cases = [
        (p(100.0, 130.0), "閉じた図形 面積 10000 周の長さ 400"),
        (p(160.0, 150.0), "閉じた図形 面積 314.1593 周の長さ 62.8319"),
        (p(150.0, 150.0), "囲まれた所 面積 314.1593 周の長さ 62.8319"),
        (p(120.0, 120.0), LEFT),
        (p(300.0, 150.0), "塗り 面積 10000 周の長さ 400"),
        (p(350.0, 150.0), "塗り 面積 10000 周の長さ 400"),
    ];
    for (at, expected) in cases {
        hover_at(&mut h, at);
        assert_eq!(readout(&h).as_deref(), Some(expected), "{at:?}");
        assert_eq!(tints(&h), 1);
        click_at(&mut h, at);
        assert_eq!(answers(&h).last().map(String::as_str), Some(expected));
        run(&mut h, "U");
    }
    // ロックしたレイヤの図形も測れる。
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    let app = h.state_mut();
    app.doc.apply(Box::new(lock)).expect("ロックできる");
    settle(&mut h);
    click_at(&mut h, p(100.0, 130.0));
    assert_eq!(answers(&h).last().map(String::as_str), Some(cases[0].1));
}

/// 囲まれていない所は理由を言って、すき間に印を付ける。印は、次に測れたときか、終えたときに消える。
#[test]
fn an_open_room_shows_where_it_leaks() {
    let mut h = with([
        wall(100.0, 100.0, 195.0, 100.0),
        wall(200.0, 100.0, 200.0, 200.0),
        wall(200.0, 200.0, 100.0, 200.0),
        wall(100.0, 200.0, 100.0, 100.0),
        Geometry::Circle(Circle::new(p(300.0, 150.0), 20.0)),
    ]);
    let is_marked = |h: &Harness<'_, CadApp>| h.state().session.region_gap().is_some();
    run(&mut h, "AA");
    click_at(&mut h, p(150.0, 150.0));
    assert_eq!(
        errors(&h),
        ["囲まれていません。線の間が開いています（幅 5）"]
    );
    assert!(is_marked(&h));
    click_at(&mut h, p(300.0, 150.0));
    assert!(!is_marked(&h));
    click_at(&mut h, p(150.0, 150.0));
    assert!(is_marked(&h));
    press(&mut h, egui::Key::Escape);
    assert!(!is_marked(&h));
}

/// 囲まれていない所は、点を順に指して測る。角にスナップが効き、測ったらまたクリックで足せる。
#[test]
fn an_open_place_is_measured_point_by_point() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    click_at(&mut h, p(300.0, 150.0));
    run(&mut h, "P");
    for corner in [p(100.0, 100.0), p(400.0, 100.0)] {
        let near = screen(&h, corner) + egui::vec2(3.0, 3.0);
        click(&mut h, near);
    }
    press(&mut h, egui::Key::Enter);
    assert!(errors(&h)[0].starts_with("囲む点を 3 つ以上"));
    for text in ["400,50", "300,50", "U", "100,50"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Enter);
    let polygon = "点で囲んだ所 面積 15000 周の長さ 700 合計 35000";
    assert_eq!(answers(&h), [RIGHT, polygon]);
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h).len(), 3, "囲まれた所を指す段階に戻っている");
    right_click(&mut h, egui::pos2(500.0, 400.0));
    assert!(!h.state().session.has_active_tool());
}

/// 大きい面積には ㎡ を添える。
#[test]
fn a_large_area_is_also_told_in_square_meters() {
    let mut h = with([Geometry::Polyline(Polyline::rectangle(
        p(0.0, 0.0),
        p(3640.0, 2730.0),
    ))]);
    run(&mut h, "AA");
    run(&mut h, "1000,1000");
    assert_eq!(
        answers(&h),
        ["囲まれた所 面積 9937200（9.94 ㎡） 周の長さ 12740"]
    );
}

/// 測っても図面は変わらない。「変更あり」にならず、取り消しも、やり直しもそのまま。
#[test]
fn measuring_an_area_leaves_the_drawing_alone() {
    let mut h = two_rooms();
    add(&mut h.state_mut().doc, vec![wall(0.0, 0.0, 9.0, 0.0)]);
    run(&mut h, "U");
    h.state_mut().doc.mark_saved(None);
    let before = h.state().doc.revision();
    for end in [egui::Key::Enter, egui::Key::Escape] {
        run(&mut h, "AREA");
        click_at(&mut h, p(300.0, 150.0));
        shift_click_at(&mut h, p(120.0, 120.0));
        press(&mut h, end);
    }
    assert_eq!(answers(&h).len(), 4);
    assert_eq!(h.state().doc.revision(), before);
    assert!(!h.state().doc.is_dirty());
    run(&mut h, "REDO");
    assert_eq!(h.state().doc.entities().len(), 7, "やり直しが残っている");
}
