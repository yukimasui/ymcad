//! OFFSET の操作（Issue #122）。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance, SetLayerProperties};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Line, OffsetCorner, Point2, Polyline};
use cad_core::{Command, Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::redo_ids::{click_model, drawing, errors, run};
use super::{app, app_with_dynamic, frame, hover, key_with, press, settle, type_text, CadApp, P1};
use crate::test_util::average_time;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn put(h: &mut Harness<'_, CadApp>, cmd: Box<dyn Command>) {
    let app = h.state_mut();
    app.session.apply_external(cmd, &mut app.doc);
    settle(h);
}

fn add(h: &mut Harness<'_, CadApp>, geom: Geometry) {
    let e = Entity::new(geom, LayerId::ZERO);
    put(h, Box::new(AddEntities::one("TEST", e)));
}

fn room() -> Geometry {
    Geometry::Polyline(Polyline::rectangle(p(100.0, 100.0), p(500.0, 400.0)))
}

/// `geom` だけがある図面。カーソルは作図領域の上。
fn with(geom: Geometry, dynamic: bool) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    hover(&mut h, P1);
    add(&mut h, geom);
    h
}

fn hover_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
}

/// 図面にある図形の形（置いた順）。
fn shapes(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    drawing(h).into_iter().map(|(_, e)| e.geom).collect()
}

fn corners(g: &Geometry) -> Vec<(f64, f64)> {
    let Geometry::Polyline(p) = g else {
        panic!("ポリラインのはず: {g:?}");
    };
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let mut all: Vec<_> = p.points().map(|q| (round(q.x), round(q.y))).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    all
}

fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    vec![(x0, y0), (x0, y1), (x1, y0), (x1, y1)]
}

fn preview(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let app = h.state();
    app.session.preview(app.cursor_model, &app.doc)
}

fn readout(h: &Harness<'_, CadApp>) -> Option<String> {
    let app = h.state();
    let refusal = app.hover.refusal().map(str::to_owned);
    refusal.or_else(|| app.session.readout(app.cursor_model, &app.doc))
}

fn shows(h: &Harness<'_, CadApp>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// 受け入れ基準の 1〜2: 部屋の外形から壁の線。次からは 2 回クリックするだけ。
#[test]
fn a_wall_line_from_the_room_outline() {
    for dynamic in [true, false] {
        let mut h = with(room(), dynamic);
        run(&mut h, "O");
        click_model(&mut h, p(300.0, 100.0));
        hover_model(&mut h, p(300.0, 180.0));
        type_text(&mut h, "120");
        assert_eq!(corners(&preview(&h)[0]), square(220.0, 220.0, 380.0, 280.0));
        press(&mut h, egui::Key::Enter);
        let made = shapes(&h);
        assert_eq!(made.len(), 2, "動的入力 {dynamic}");
        assert_eq!(corners(&made[1]), square(220.0, 220.0, 380.0, 280.0));

        // 同じ距離で外側へ。クリックした所までの遠さは関係ない。
        assert!(shows(&h, "オフセットする図形をクリック"));
        click_model(&mut h, p(300.0, 100.0));
        hover_model(&mut h, p(300.0, 90.0));
        assert!(shows(&h, "置く側を指定（距離 120）"));
        click_model(&mut h, p(300.0, 90.0));
        let made = shapes(&h);
        assert_eq!(made.len(), 3);
        assert_eq!(corners(&made[2]), square(-20.0, -20.0, 620.0, 520.0));

        // 1 回で 1 本ずつ戻る。
        press(&mut h, egui::Key::Enter);
        assert!(!h.state().session.has_active_tool());
        run(&mut h, "U");
        assert_eq!(shapes(&h).len(), 2);
        run(&mut h, "U");
        assert_eq!(shapes(&h), vec![room()]);
        assert_eq!(errors(&h), Vec::<String>::new());
    }
}

/// 見えている仮の形と、クリックで入る形が同じ。最初の 1 回はカーソルを通り、その距離を覚える。
#[test]
fn the_first_offset_passes_the_cursor_and_is_remembered() {
    let mut h = with(room(), true);
    run(&mut h, "OF");
    click_model(&mut h, p(300.0, 100.0));
    assert!(shows(&h, "通過点か距離を指定"));
    hover_model(&mut h, p(300.0, 150.0));
    let seen = preview(&h);
    click_model(&mut h, p(300.0, 150.0));
    let made = shapes(&h);
    assert_eq!(made[1..], seen[..]);
    let distance = h.state().session.tool_settings().offset_distance;
    assert!((distance - 50.0).abs() < 1.0, "{distance}");
}

/// `T` は指した点を通り、覚えている距離を変えない。もう一度で戻る。
#[test]
fn through_a_point_leaves_the_distance_alone() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    run(&mut h, "30");
    run(&mut h, "T");
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "250,170");
    let Geometry::Line(made) = shapes(&h)[1] else {
        panic!("線のはず");
    };
    assert_eq!(made, Line::new(p(100.0, 170.0), p(500.0, 170.0)));
    run(&mut h, "T");
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "250,170");
    let Geometry::Line(made) = shapes(&h)[2] else {
        panic!("線のはず");
    };
    assert_eq!(made, Line::new(p(100.0, 130.0), p(500.0, 130.0)));
}

/// `M` は、置いた線がカーソルを追い越しても、同じ側へ等間隔に続く。1 手ずつ戻れる。
#[test]
fn repeating_keeps_going_to_the_same_side() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    run(&mut h, "30");
    run(&mut h, "M");
    click_model(&mut h, p(300.0, 100.0));
    click_model(&mut h, p(300.0, 115.0));
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Enter);
    let heights = |h: &Harness<'_, CadApp>| -> Vec<f64> {
        let all = shapes(h).into_iter();
        all.map(|g| match g {
            Geometry::Line(l) => l.a.y,
            other => panic!("{other:?}"),
        })
        .collect()
    };
    assert_eq!(heights(&h), [100.0, 130.0, 160.0, 190.0]);
    super::frame(&mut h, key_with(egui::Key::Z, egui::Modifiers::CTRL));
    settle(&mut h);
    assert_eq!(heights(&h), [100.0, 130.0, 160.0]);
    press(&mut h, egui::Key::Enter);
    assert_eq!(heights(&h), [100.0, 130.0, 160.0, 190.0]);

    // やめると、次の図形を選ぶ段階に戻る。
    run(&mut h, "M");
    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(heights(&h).len(), 4);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 角のつなぎ方は次の回も同じ。
#[test]
fn the_corner_style_is_remembered() {
    let mut h = with(room(), true);
    run(&mut h, "O");
    run(&mut h, "10");
    run(&mut h, "G");
    press(&mut h, egui::Key::Escape);
    run(&mut h, "O");
    assert!(shows(&h, "角(G)=丸める"));
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "300,50");
    let Geometry::Polyline(made) = &shapes(&h)[1] else {
        panic!("ポリラインのはず");
    };
    assert!(made.has_bulge() && made.closed && made.vertex_count() == 8);
    let corner = h.state().session.tool_settings().offset_corner;
    assert_eq!(corner, OffsetCorner::Round);
}

/// 選んでから始めたら、その図形を元にする。使えないものは理由を言って外す。
#[test]
fn the_selection_is_used_as_the_source() {
    let mut h = with(room(), true);
    add(&mut h, Geometry::Circle(Circle::new(p(300.0, 250.0), 60.0)));
    run(&mut h, "O");
    run(&mut h, "20");
    press(&mut h, egui::Key::Escape);
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    assert!(shows(&h, "置く側を指定"));
    // 部屋の内側で、円の外側。
    run(&mut h, "300,150");
    let made = shapes(&h);
    assert_eq!(corners(&made[2]), square(120.0, 120.0, 480.0, 380.0));
    assert_eq!(
        made[3],
        Geometry::Circle(Circle::new(p(300.0, 250.0), 80.0))
    );
    // まとめて 1 回で戻る。
    press(&mut h, egui::Key::Enter);
    run(&mut h, "U");
    assert_eq!(shapes(&h).len(), 2);
}

/// カーソルが作図領域の外にあって断られた距離は、打ったまま残る。戻って `Enter` を押せば、その距離で置ける。
#[test]
fn a_distance_refused_outside_the_canvas_is_kept() {
    for dynamic in [true, false] {
        for typed in ["15", "10+5"] {
            let mut h = with(room(), dynamic);
            add(&mut h, Geometry::Circle(Circle::new(p(300.0, 250.0), 60.0)));
            run(&mut h, "O");
            run(&mut h, "30");
            press(&mut h, egui::Key::Escape);
            run(&mut h, "SELECTALL");
            run(&mut h, "O");
            let outside = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 30.0);
            hover(&mut h, outside);
            type_text(&mut h, typed);
            press(&mut h, egui::Key::Enter);
            assert_eq!(errors(&h).len(), 1, "動的入力 {dynamic}");
            assert_eq!(h.state().session.cmdline.input(), typed, "{dynamic}");
            assert_eq!(shapes(&h).len(), 2);

            hover_model(&mut h, p(300.0, 150.0));
            press(&mut h, egui::Key::Enter);
            let made = shapes(&h);
            assert_eq!(corners(&made[2]), square(115.0, 115.0, 485.0, 385.0));
            assert_eq!(h.state().session.cmdline.input(), "");
        }
    }
    // 長さの向きが決まらないときも残す。カーソルに関係なく断られた数字は残さない（次に打つ字とつながる）。
    for (words, kept) in [(["L", "0,0", "50"], "50"), (["DIST", "10,10", "50"], "")] {
        let mut h = with(room(), true);
        let outside = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 30.0);
        hover(&mut h, outside);
        for word in words {
            run(&mut h, word);
        }
        assert_eq!(errors(&h).len(), 1, "{words:?}");
        assert_eq!(h.state().session.cmdline.input(), kept, "{words:?}");
    }
    // 打ち間違えたコマンド名は残さない。
    let mut h = with(room(), true);
    let outside = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 30.0);
    hover(&mut h, outside);
    run(&mut h, "QQQ");
    assert_eq!(h.state().session.cmdline.input(), "");
}

/// 対象にできないものは、乗せたときに理由が出て、クリックしても断る。
#[test]
fn a_component_says_why_it_cannot_be_offset() {
    let mut h = app();
    hover(&mut h, P1);
    let line = Geometry::Line(Line::new(p(0.0, 0.0), p(200.0, 0.0)));
    let contents = vec![Entity::new(line, LayerId::ZERO)];
    put(
        &mut h,
        Box::new(DefineComponent::new(
            "TEST",
            "MARU",
            Point2::ORIGIN,
            contents,
        )),
    );
    let def = h.state().doc.definitions().by_name("MARU").expect("定義");
    let at = Placement::at(p(200.0, 200.0));
    put(
        &mut h,
        Box::new(InsertInstance::new("TEST", def, at, LayerId::ZERO)),
    );
    run(&mut h, "O");
    hover_model(&mut h, p(300.0, 200.0));
    let why = readout(&h).expect("理由が出る");
    assert!(why.contains("コンポーネント"), "{why}");
    click_model(&mut h, p(300.0, 200.0));
    assert_eq!(errors(&h), vec![why]);
    hover_model(&mut h, p(300.0, 300.0));
    assert_eq!(readout(&h), None);

    // 選んでから始めても同じ。ほかに使えるものがあれば、それだけを使う。
    press(&mut h, egui::Key::Escape);
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    assert_eq!(errors(&h).len(), 2);
    assert!(shows(&h, "オフセットする図形をクリック"));
    press(&mut h, egui::Key::Escape);
    add(&mut h, room());
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    assert!(shows(&h, "選んだ図形のうち 1 個は使いません"));
    assert!(shows(&h, "通過点か距離を指定"));
}

/// 形が残らない側では、仮の形の代わりに理由が出て、置けない。距離も覚えない。
#[test]
fn a_shape_that_vanishes_is_refused_with_a_reason() {
    let mut h = with(room(), true);
    run(&mut h, "O");
    click_model(&mut h, p(300.0, 100.0));
    hover_model(&mut h, p(300.0, 200.0));
    type_text(&mut h, "150");
    assert!(preview(&h).is_empty());
    let why = readout(&h).expect("理由が出る");
    press(&mut h, egui::Key::Enter);
    assert_eq!(errors(&h), vec![why]);
    assert_eq!(shapes(&h).len(), 1);
    assert!(h.state().session.tool_settings().offset_distance <= 0.0);
    // 元の図形を選んだまま、打ち直せる。
    run(&mut h, "-5");
    assert_eq!(errors(&h).len(), 2);
    hover_model(&mut h, p(300.0, 200.0));
    run(&mut h, "100");
    assert_eq!(shapes(&h).len(), 2);
}

/// 固定したレイヤの図形は拾わない（TRIM と同じ）。選んだ後に固定されたら中断する。
#[test]
fn shapes_on_a_locked_layer_are_left_alone() {
    let lock = |h: &mut Harness<'_, CadApp>, on| {
        put(
            h,
            Box::new(SetLayerProperties::new(LayerId::ZERO).locked(on)),
        );
    };
    let mut h = with(room(), true);
    run(&mut h, "O");
    lock(&mut h, true);
    click_model(&mut h, p(300.0, 100.0));
    assert_eq!(errors(&h), ["図形の上をクリックしてください"]);
    lock(&mut h, false);
    click_model(&mut h, p(300.0, 100.0));
    lock(&mut h, true);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(shapes(&h).len(), 1);
}

/// コンポーネントの編集中に置いたものは、その中身になる。
#[test]
fn an_offset_made_while_editing_belongs_to_the_component() {
    let mut h = app();
    hover(&mut h, P1);
    let contents = vec![Entity::new(room(), LayerId::ZERO)];
    put(
        &mut h,
        Box::new(DefineComponent::new(
            "TEST",
            "MARU",
            Point2::ORIGIN,
            contents,
        )),
    );
    let def = h.state().doc.definitions().by_name("MARU").expect("定義");
    let at = Placement::at(Point2::ORIGIN);
    put(
        &mut h,
        Box::new(InsertInstance::new("TEST", def, at, LayerId::ZERO)),
    );
    run(&mut h, "BE");
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "O");
    run(&mut h, "20");
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "300,200");
    press(&mut h, egui::Key::Enter);
    run(&mut h, "ENDCOMP");
    let doc = &h.state().doc;
    assert_eq!(doc.entities().len(), 1);
    let contents = &doc.definitions().get(def).expect("定義").entities;
    assert_eq!(contents.len(), 2, "{:?}", errors(&h));
}

/// 固定した距離（`Tab`）は、クリックでも使われる。
#[test]
fn a_locked_distance_is_used_by_the_click() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    click_model(&mut h, p(300.0, 100.0));
    hover_model(&mut h, p(300.0, 150.0));
    type_text(&mut h, "35");
    press(&mut h, egui::Key::Tab);
    click_model(&mut h, p(300.0, 150.0));
    let expected = Line::new(p(100.0, 135.0), p(500.0, 135.0));
    assert_eq!(shapes(&h)[1], Geometry::Line(expected));
}

/// カーソルだけが動いている間は計算し直さないので、1000 区間でも仮の形が引っかからない。
#[test]
fn a_thousand_segments_do_not_slow_the_preview() {
    let wave = (0..=1000).map(|i| {
        let x = f64::from(i);
        p(x, 100.0 + 20.0 * (0.1 * x).sin())
    });
    let mut h = with(
        Geometry::Polyline(Polyline::new(wave.collect(), false)),
        true,
    );
    run(&mut h, "O");
    run(&mut h, "10");
    press(&mut h, egui::Key::Escape);
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    let app = h.state();
    let _ = app.session.preview(Some(p(300.0, 300.0)), &app.doc);
    let runs = app.session.offset_runs();
    let mut x = 0.0;
    let time = average_time(50, || {
        x += 1.0;
        let made = app.session.preview(Some(p(300.0 + x, 300.0)), &app.doc);
        assert_eq!(made.len(), 1);
    });
    assert_eq!(app.session.offset_runs(), runs, "計算し直さない");
    let _ = app.session.preview(Some(p(300.0, -300.0)), &app.doc);
    assert_eq!(app.session.offset_runs(), runs + 1, "側が変われば計算する");
    let limit = if cfg!(debug_assertions) { 80.0 } else { 8.0 };
    assert!(time.as_secs_f64() * 1000.0 < limit, "{time:?}");
}

/// 元の線から画面で `px` だけ離れた所を指す（視点が変わると動くので、使う直前に求める）。
fn click_beside(h: &mut Harness<'_, CadApp>, at: Point2, px: f32) {
    let pos = h.state().viewport.model_to_screen(at) - egui::vec2(0.0, px);
    hover(h, pos);
    assert!(h.state().snapped.is_none(), "{px}px: 印を出さない");
    let pos = h.state().viewport.model_to_screen(at) - egui::vec2(0.0, px);
    super::click(h, pos);
}

/// 距離が決まっていれば、線の中点のすぐそば（スナップの届く所）を指しても、その側に置ける。
#[test]
fn a_known_distance_can_be_placed_right_beside_the_line() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    for px in [3.0, 6.0, 12.0] {
        for side in [1.0, -1.0] {
            let mut h = with(Geometry::Line(line), true);
            run(&mut h, "O");
            run(&mut h, "35");
            click_model(&mut h, p(200.0, 100.0));
            click_beside(&mut h, p(300.0, 100.0), side * px);
            assert_eq!(errors(&h), Vec::<String>::new(), "{px}px {side}");
            let y = 100.0 + f64::from(side) * 35.0;
            let expected = Line::new(p(100.0, y), p(500.0, y));
            assert_eq!(shapes(&h)[1], Geometry::Line(expected), "{px}px {side}");
        }
    }
}

/// 画面で幅 20px ほどの囲みの内側にも置ける（辺の中点のそばを指しても）。
#[test]
fn a_known_distance_can_be_placed_inside_a_narrow_outline() {
    let mut h = with(Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))), true);
    let height = 20.0 / h.state().viewport.scale();
    let slot = Polyline::rectangle(p(100.0, 100.0), p(100.0 + 2.0 * height, 100.0 + height));
    add(&mut h, Geometry::Polyline(slot));
    run(&mut h, "O");
    run(&mut h, &format!("{}", 0.2 * height));
    click_model(&mut h, p(100.0 + 0.4 * height, 100.0));
    // 下の辺の中点から 6px。
    let inside = p(100.0 + height, 100.0 + 0.3 * height);
    hover_model(&mut h, inside);
    assert_eq!(preview(&h).len(), 1);
    click_model(&mut h, inside);
    let made = shapes(&h).pop().expect("置けた");
    let inset = |v: f64| 100.0 + v * height;
    let (a, b) = (made.bbox(h.state().doc.definitions()).min, made);
    assert!(
        (a.x - inset(0.2)).abs() < 0.01 && (a.y - inset(0.2)).abs() < 0.01,
        "{b:?}"
    );
}

/// スナップは、カーソルを通る距離のとき（最初の 1 回と `T`）だけ効く。距離を打っている間も効かない。
#[test]
fn snapping_works_only_while_the_shape_passes_the_cursor() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    add(
        &mut h,
        Geometry::Line(Line::new(p(100.0, 160.0), p(200.0, 160.0))),
    );
    let near = p(201.0, 161.0);
    let snaps = |h: &mut Harness<'_, CadApp>| {
        hover_model(h, near);
        h.state().snapped.is_some()
    };
    run(&mut h, "O");
    click_model(&mut h, p(350.0, 100.0));
    assert!(snaps(&mut h), "最初の 1 回");
    type_text(&mut h, "30");
    assert!(!snaps(&mut h), "距離を打っている");
    press(&mut h, egui::Key::Enter);

    click_model(&mut h, p(350.0, 100.0));
    assert!(!snaps(&mut h), "覚えた距離を使う");
    run(&mut h, "T");
    assert!(snaps(&mut h), "通過点");
    click_model(&mut h, near);
    let expected = Line::new(p(100.0, 160.0), p(500.0, 160.0));
    assert_eq!(
        shapes(&h).last(),
        Some(&Geometry::Line(expected)),
        "端点を通る"
    );
}

/// 距離が決まっているのに点の決め方を選ぼうとしたら、理由を言って断る。コマンドは続く。
#[test]
fn choosing_a_snap_with_a_known_distance_is_refused_with_a_reason() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    run(&mut h, "35");
    click_model(&mut h, p(300.0, 100.0));
    for word in ["END", "m2p"] {
        run(&mut h, word);
        let last = errors(&h).pop().expect("断る");
        assert!(last.contains("スナップは使いません"), "{word}: {last}");
    }
    let before = errors(&h).len();
    let pos = h.state().viewport.model_to_screen(p(300.0, 200.0));
    frame(
        &mut h,
        [egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)],
    );
    right_click(&mut h, pos);
    frame(
        &mut h,
        [egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    settle(&mut h);
    assert_eq!(errors(&h).len(), before + 1, "Shift+右クリック");
    assert_eq!(h.state().session.active_command(), Some("OFFSET"));
    click_model(&mut h, p(300.0, 200.0));
    assert_eq!(shapes(&h).len(), 2, "続きを置ける");
}

/// 図面に置けない大きさの距離は、打った時点で断り、覚えない。
#[test]
fn a_distance_too_large_for_a_drawing_is_not_remembered() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    run(&mut h, "35");
    let too_far = |h: &mut Harness<'_, CadApp>| {
        run(h, "1e200");
        let last = errors(h).pop().expect("断る");
        assert!(last.contains("大きすぎて"), "{last}");
        let remembered = h.state().session.tool_settings().offset_distance;
        assert!((remembered - 35.0).abs() < 0.001, "{remembered}");
    };
    too_far(&mut h);
    click_model(&mut h, p(300.0, 100.0));
    hover_model(&mut h, p(300.0, 200.0));
    too_far(&mut h);
    assert_eq!(shapes(&h).len(), 1);
}

/// 計算に時間のかかりすぎる組み合わせは、求める前に理由を出して断る。小さい距離なら置ける。
#[test]
fn a_shape_too_heavy_to_offset_is_refused_before_computing() {
    let zigzag = (0..=3000).map(|i| p(f64::from(i), 100.0 + f64::from(i % 2)));
    let mut h = with(
        Geometry::Polyline(Polyline::new(zigzag.collect(), false)),
        true,
    );
    run(&mut h, "O");
    run(&mut h, "2000");
    click_model(&mut h, p(300.0, 100.0));
    let runs = h.state().session.offset_runs();
    hover_model(&mut h, p(300.0, 200.0));
    assert!(readout(&h).is_some_and(|t| t.contains("時間がかかりすぎます")));
    click_model(&mut h, p(300.0, 200.0));
    assert!(errors(&h)
        .pop()
        .is_some_and(|t| t.contains("時間がかかりすぎます")));
    assert_eq!(h.state().session.offset_runs(), runs, "計算しない");
    hover_model(&mut h, p(300.0, 200.0));
    run(&mut h, "0.5");
    assert_eq!(shapes(&h).len(), 2, "小さい距離なら置ける");
}

/// 側だけを決める段階のヒントは「置く側」。点を通すときは「点」。
#[test]
fn the_hint_says_what_the_click_decides() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    run(&mut h, "O");
    run(&mut h, "35");
    click_model(&mut h, p(300.0, 100.0));
    let side = |h: &Harness<'_, CadApp>| h.state().session.hint_stage().expect("実行中").takes_side;
    assert!(side(&h) && shows(&h, "置く側"));
    run(&mut h, "T");
    assert!(!side(&h));
}

/// OFFSET で距離を覚えても、TEXT の自動で決めた高さは次の文字に引き継がれる。
#[test]
fn an_offset_between_texts_keeps_the_automatic_height() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    let mut h = with(Geometry::Line(line), true);
    let heights = |h: &Harness<'_, CadApp>| -> Vec<f64> {
        let of = |g: Geometry| match g {
            Geometry::Text(t) => Some(t.height),
            _ => None,
        };
        shapes(h).into_iter().filter_map(of).collect()
    };
    let write = |h: &mut Harness<'_, CadApp>, at: Point2| {
        run(h, "TEXT");
        click_model(h, at);
        type_text(h, "abc");
        press(h, egui::Key::Enter);
        press(h, egui::Key::Enter);
        press(h, egui::Key::Escape);
    };
    write(&mut h, p(150.0, 200.0));
    run(&mut h, "O");
    click_model(&mut h, p(300.0, 100.0));
    hover_model(&mut h, p(300.0, 150.0));
    run(&mut h, "30");
    assert_eq!(shapes(&h).len(), 3, "前提: 置けた");
    press(&mut h, egui::Key::Escape);
    // 表示の倍率が変わっても、前の文字と同じ高さになる。
    h.state_mut().viewport.zoom_about(P1, 5.0);
    settle(&mut h);
    let at = h.state().viewport.screen_to_model(P1);
    write(&mut h, at);
    let made = heights(&h);
    assert_eq!(made.len(), 2, "{made:?}");
    assert!((made[0] - made[1]).abs() < 0.001, "{made:?}");
}

/// カーソルを通る形では、元の線から 5px 以内のクリックを断る。図形を選ぶダブルクリックで、重なって見える
/// 複写ができない。仮の形も出さず、距離も覚えない。
#[test]
fn a_click_too_close_to_the_source_is_refused() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    for through in [false, true] {
        for px in [0.0, 2.0, 4.0] {
            let mut h = with(Geometry::Line(line), true);
            run(&mut h, "O");
            if through {
                run(&mut h, "35");
                run(&mut h, "T");
            }
            let remembered = h.state().session.tool_settings().offset_distance;
            // 中点・端点へ吸い付かない所。断りの行が増えると作図領域がずれるので、そのたびに測る。
            let above = |h: &Harness<'_, CadApp>, px: f32| {
                h.state().viewport.model_to_screen(p(200.0, 100.0)) - egui::vec2(0.0, px)
            };
            let pos = above(&h, px);
            super::click(&mut h, pos);
            let pos = above(&h, px);
            super::click(&mut h, pos);
            let pos = above(&h, px);
            hover(&mut h, pos);
            let what = format!("T {through} {px}px");
            assert_eq!(shapes(&h).len(), 1, "{what}");
            assert_eq!(preview(&h), [], "{what}");
            assert!(shows(&h, "置く側へカーソルを動かして"), "{what}");
            let now = h.state().session.tool_settings().offset_distance;
            assert!((now - remembered).abs() < 0.001, "{what}: {now}");

            let pos = above(&h, 7.0);
            hover(&mut h, pos);
            assert_eq!(preview(&h).len(), 1, "{what}: 離せば見える");
            super::click(&mut h, pos);
            assert_eq!(shapes(&h).len(), 2, "{what}: 離せば置ける");
        }
    }
}

/// 近くても、打った座標と距離は受け付ける。
#[test]
fn a_typed_point_close_to_the_source_is_accepted() {
    let line = Line::new(p(100.0, 100.0), p(500.0, 100.0));
    for text in ["200,100.5", "0.5"] {
        let mut h = with(Geometry::Line(line), true);
        run(&mut h, "O");
        click_model(&mut h, p(200.0, 100.0));
        hover_model(&mut h, p(200.0, 150.0));
        run(&mut h, text);
        let expected = Line::new(p(100.0, 100.5), p(500.0, 100.5));
        assert_eq!(shapes(&h)[1..], [Geometry::Line(expected)], "{text}");
    }
}

/// いくつも選んで一部の形が残らないときは、置けるものだけを置いて、残りを数で言い、選んだままにする。
#[test]
fn shapes_that_vanish_are_left_selected() {
    let circle = |x: f64, r: f64| Geometry::Circle(Circle::new(p(x, 200.0), r));
    let mut h = with(circle(200.0, 60.0), true);
    // 真ん中が同じなので、カーソルはどの円の内側にもある。
    for r in [10.0, 20.0] {
        add(&mut h, circle(200.0, r));
    }
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    hover_model(&mut h, p(203.0, 200.0));
    type_text(&mut h, "30");
    assert_eq!(preview(&h).len(), 1, "置けるものは見える");
    let app = h.state();
    let said = app.session.readout(app.cursor_model, &app.doc);
    assert!(
        said.is_some_and(|s| s.contains("3 個のうち 2 個は")),
        "決める前にも言う"
    );
    press(&mut h, egui::Key::Enter);
    let told = |h: &Harness<'_, CadApp>, word: &str| {
        let mut lines = h.state().session.cmdline.history();
        lines.any(|l| l.text.contains(word))
    };
    assert!(told(&h, "3 個のうち 2 個は"));
    assert_eq!(shapes(&h)[3..], [circle(200.0, 30.0)]);
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    assert_eq!(h.state().session.selection.to_vec(), ids[1..3]);
    // 残りは選んだままなので、終えてから距離を変えてやり直せる。
    press(&mut h, egui::Key::Enter);
    run(&mut h, "O");
    hover_model(&mut h, p(203.0, 200.0));
    run(&mut h, "4");
    assert_eq!(shapes(&h)[4..], [circle(200.0, 6.0), circle(200.0, 16.0)]);
    press(&mut h, egui::Key::Enter);
    run(&mut h, "U");
    run(&mut h, "U");
    assert_eq!(shapes(&h).len(), 3, "1 回ずつ戻る");
}

/// 1 つも形が残らなければ、何も置かずに断る。
#[test]
fn nothing_is_placed_when_every_shape_vanishes() {
    let circle = |r: f64| Geometry::Circle(Circle::new(p(200.0, 200.0), r));
    let mut h = with(circle(10.0), true);
    add(&mut h, circle(20.0));
    run(&mut h, "SELECTALL");
    run(&mut h, "O");
    hover_model(&mut h, p(203.0, 200.0));
    run(&mut h, "30");
    let last = errors(&h).pop().expect("断る");
    assert!(last.contains("2 個とも"), "{last}");
    assert_eq!(shapes(&h).len(), 2);
    assert_eq!(h.state().session.selection.len(), 2);
}
