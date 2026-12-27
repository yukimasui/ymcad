//! グリッドの表示（F7）と、グリッドへの吸い付き（F9）。Issue #134、ADR-0072。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{
    app, app_with_width, click, frame, hover, key, lines, preedit, press, settle, type_text,
    CadApp, P1, P2,
};
use crate::render::grid_spacing;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn spacing(h: &Harness<'_, CadApp>) -> f64 {
    grid_spacing(&h.state().viewport)
}

/// 描いているグリッドの線の上に、ぴったりあるか。
fn on_grid(v: f64, step: f64) -> bool {
    (v / step).round() * step == v
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

fn click_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = screen(h, at);
    hover(h, pos);
    click(h, pos);
}

fn add_line(h: &mut Harness<'_, CadApp>, a: Point2, b: Point2) {
    let entity = Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO);
    let app = h.state_mut();
    let command = AddEntities::many("TEST", vec![entity]);
    app.session.apply_external(Box::new(command), &mut app.doc);
    settle(h);
}

/// `F9` を入れると、点は見えている目の上だけに入る。拡大すると目が細かくなる。切れば元のまま。
#[test]
fn points_land_on_the_visible_grid_and_get_finer_when_zoomed() {
    let mut h = app();
    hover(&mut h, P1);
    assert!(!h.state().grid.snaps, "初めは切");
    press(&mut h, egui::Key::F9);
    let coarse = spacing(&h);

    enter(&mut h, "L");
    let nudge = egui::vec2(3.0, -4.0);
    click(&mut h, P1 + nudge);
    click(&mut h, P2 + nudge);
    let [line] = lines(&h)[..] else {
        panic!("線は 1 本")
    };
    for v in [line.a.x, line.a.y, line.b.x, line.b.y] {
        assert!(on_grid(v, coarse), "{v} は {coarse} の目の上");
    }

    h.state_mut().viewport.zoom_about(P1, 10.0);
    settle(&mut h);
    let fine = spacing(&h);
    assert!(fine < coarse);
    click(&mut h, P1 + egui::vec2(16.0, 40.0));
    let end = lines(&h)[1].b;
    assert!(on_grid(end.x, fine) && on_grid(end.y, fine));
    assert!(
        !on_grid(end.x, coarse) || !on_grid(end.y, coarse),
        "{end:?}"
    );

    press(&mut h, egui::Key::F9);
    let at = P1 + egui::vec2(77.0, 51.0);
    click(&mut h, at);
    let want = h.state().viewport.screen_to_model(at);
    assert_eq!(lines(&h)[2].b, want, "切れば指した所");
}

/// 端点の近くでは、グリッドでなく端点に吸い付く。
#[test]
fn an_object_snap_wins_over_the_grid() {
    let mut h = app();
    hover(&mut h, P1);
    let end = p(103.3, 101.7);
    add_line(&mut h, end, p(200.0, 150.0));
    press(&mut h, egui::Key::F9);
    enter(&mut h, "L");
    let near = screen(&h, end) + egui::vec2(3.0, 2.0);
    hover(&mut h, near);
    click(&mut h, near);
    assert_eq!(h.state().session.last_point(), Some(end));
}

/// 直交のときは、目から外れた点からでも、水平のまま長さが間隔の倍数になる。長さを打てばその値。
#[test]
fn ortho_keeps_the_direction_and_rounds_the_length() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    press(&mut h, egui::Key::F8);
    let step = spacing(&h);
    enter(&mut h, "L");
    enter(&mut h, "33.3,44.4");
    let start = p(33.3, 44.4);
    click_model(&mut h, start + Vec2::new(step * 7.3, step * 1.2));
    let line = lines(&h)[0];
    assert_eq!(line.b.y, start.y);
    assert!(
        ((line.b.x - start.x) / step - 7.0).abs() < 0.001,
        "{line:?}"
    );

    let ahead = screen(&h, line.b + Vec2::new(step * 5.4, 0.0));
    hover(&mut h, ahead);
    enter(&mut h, "12.34");
    let typed = lines(&h)[1];
    assert!((typed.length() - 12.34).abs() < 0.001);
}

/// 選択のクリックと、図形も指せる DIM で図形を指すときは、グリッドに引かれない。
#[test]
fn picking_shapes_ignores_the_grid() {
    let mut h = app();
    hover(&mut h, P1);
    let step = spacing(&h);
    // 目と目のちょうど間を通る線。
    let y = step * 10.5;
    add_line(&mut h, p(step * 5.0, y), p(step * 25.0, y));
    press(&mut h, egui::Key::F9);
    let on_line = p(step * 11.3, y);
    click_model(&mut h, on_line);
    assert_eq!(h.state().session.selection.len(), 1);
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "DIM");
    click_model(&mut h, on_line);
    let base = h.state().session.last_point();
    assert_eq!(base, None, "点ではなく、線を指した");
    assert!(h.state().session.has_active_tool());
}

/// グリップで動かすときも吸い付く。
#[test]
fn a_dragged_grip_lands_on_the_grid() {
    let mut h = app();
    hover(&mut h, P1);
    let end = p(103.3, 101.7);
    add_line(&mut h, p(50.0, 50.0), end);
    press(&mut h, egui::Key::F9);
    click_model(&mut h, p(76.65, 75.85) + Vec2::new(5.33, 5.17));
    click_model(&mut h, end);
    assert!(h.state().session.is_gripping(), "前提");
    click_model(&mut h, p(161.3, 121.9));
    let step = spacing(&h);
    let moved = lines(&h)[0].b;
    assert_ne!(moved, end);
    assert!(
        on_grid(moved.x, step) && on_grid(moved.y, step),
        "{moved:?}"
    );
}

fn circle_radii(h: &Harness<'_, CadApp>) -> Vec<f64> {
    let entities = h.state().doc.entities().iter();
    let radius = |(_, e): (_, &Entity)| match &e.geom {
        Geometry::Circle(c) => Some(c.radius),
        _ => None,
    };
    entities.filter_map(radius).collect()
}

fn assert_steps(length: f64, step: f64, count: f64) {
    let want = step * count;
    assert!((length - want).abs() < 0.0001, "{length} は {want}");
}

/// 円の半径と直径は、中心から斜めを指しても間隔の倍数になる。中心の近くを押したら理由を言う。
/// 半径のグリップも同じ。
#[test]
fn a_radius_is_a_multiple_of_the_spacing() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    let step = spacing(&h);
    let center = p(step * 10.0, step * 10.0);
    let slanted = |length: f64| center + Vec2::new(0.6, 0.8) * (step * length);
    enter(&mut h, "C");
    click_model(&mut h, center);
    click_model(&mut h, slanted(0.3));
    let told = |h: &Harness<'_, CadApp>| {
        let mut lines = h.state().session.cmdline.history();
        lines.any(|l| l.text.contains("グリッドの同じ目"))
    };
    assert!(told(&h) && circle_radii(&h).is_empty());
    let at = screen(&h, slanted(7.3));
    hover(&mut h, at);
    let app = h.state();
    let shown = app.session.readout(app.cursor_model, &app.doc);
    let want = format!("半径 {}", crate::properties::fmt_compact(step * 7.0));
    assert_eq!(shown, Some(want), "決まる半径が見える");
    click(&mut h, at);
    assert_steps(circle_radii(&h)[0], step, 7.0);

    enter(&mut h, "C");
    click_model(&mut h, center);
    enter(&mut h, "D");
    click_model(&mut h, slanted(9.2));
    assert_steps(circle_radii(&h)[1] * 2.0, step, 9.0);

    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    click_model(&mut h, center + Vec2::new(step * 7.0, 0.0));
    assert!(h.state().session.is_gripping(), "前提");
    click_model(&mut h, slanted(12.4));
    assert_steps(circle_radii(&h)[0], step, 12.0);
}

/// 端点に吸い付いたら、半径は端点までの長さのまま。切っているときは指した所まで。
#[test]
fn a_radius_to_an_end_point_is_left_alone() {
    let mut h = app();
    hover(&mut h, P1);
    let end = p(203.3, 151.7);
    add_line(&mut h, end, p(300.0, 151.7));
    press(&mut h, egui::Key::F9);
    enter(&mut h, "C");
    enter(&mut h, "100,100");
    click_model(&mut h, end);
    let want = p(100.0, 100.0).dist(end);
    assert_steps(circle_radii(&h)[0], want, 1.0);

    press(&mut h, egui::Key::F9);
    enter(&mut h, "C");
    enter(&mut h, "100,100");
    let at = screen(&h, p(181.3, 221.9));
    hover(&mut h, at);
    click(&mut h, at);
    let want = p(100.0, 100.0).dist(h.state().viewport.screen_to_model(at));
    assert_steps(circle_radii(&h)[1], want, 1.0);
}

/// 傾いた矩形の高さも、辺からの長さが間隔の倍数になる。
#[test]
fn the_rise_of_a_tilted_rectangle_is_a_multiple_of_the_spacing() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    let step = spacing(&h);
    let (a, along) = (p(step * 5.0, step * 5.0), Vec2::new(0.8, 0.6));
    for text in ["REC", "R", &format!("{},{}", a.x, a.y)] {
        enter(&mut h, text);
    }
    let b = a + along * (step * 10.0);
    enter(&mut h, &format!("{},{}", b.x, b.y));
    click_model(
        &mut h,
        a + along * (step * 3.3) + Vec2::new(-0.6, 0.8) * (step * 6.2),
    );
    let made = h
        .state()
        .doc
        .entities()
        .iter()
        .next()
        .map(|(_, e)| e.geom.clone());
    let Some(Geometry::Polyline(poly)) = made else {
        panic!("矩形ができる")
    };
    let height = poly.vertices[1].point.dist(poly.vertices[2].point);
    assert_steps(height, step, 6.0);
}

/// ステータスバーから切り替えられ、間隔が出る。狭い窓でも押せる。F7 は表示だけを切る。
#[test]
fn the_status_bar_shows_the_spacing_and_switches() {
    for width in [1280.0, 800.0, 640.0] {
        let mut h = app_with_width(width);
        let off = h.get_by_label("snap").rect();
        assert!(off.max.x <= width, "幅 {width}: {off:?}");
        click(&mut h, off.center());
        assert!(h.state().grid.snaps);
        let label = format!("SNAP {}", spacing(&h));
        assert!(h.query_by_label(&label).is_some(), "幅 {width}: {label}");
        let has_counts = h.query_by_label("選択 0").is_some();
        assert_eq!(has_counts, width >= 800.0, "幅 {width}: 選択の数が残る");

        press(&mut h, egui::Key::F7);
        // 狭い窓では `GRID` を省き、レイヤと選択を残す（F7 は効く）。
        assert_eq!(h.query_by_label("grid").is_some(), width > 1000.0);
        let grid = h.state().grid;
        assert!(!grid.is_shown && grid.snaps, "表示を切っても吸い付く");
    }
}

/// 日本語の変換中の F7・F9 は、日本語入力のもの（全角カナ・全角英数への変換）。
#[test]
fn the_grid_keys_belong_to_the_ime_while_composing() {
    let mut h = app();
    hover(&mut h, P1);
    let before = h.state().grid;
    frame(&mut h, [preedit("せん")]);
    for k in [egui::Key::F7, egui::Key::F9] {
        frame(&mut h, key(k));
    }
    assert_eq!(h.state().grid, before);
}

/// 直交で、カーソルが基準点から間隔の半分以内でも、長さを打てばその向きに引ける。
#[test]
fn a_typed_length_keeps_its_direction_near_the_base() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    press(&mut h, egui::Key::F8);
    let step = spacing(&h);
    enter(&mut h, "L");
    enter(&mut h, "0,0");
    let near = screen(&h, p(step * 0.4, step * 0.1));
    hover(&mut h, near);
    enter(&mut h, "50");
    assert_eq!(lines(&h), [Line::new(p(0.0, 0.0), p(50.0, 0.0))]);
}

/// 吸い付いて水平に見えているときに長さを打つと、ぴったり水平に入る。手のずれのぶん傾かない。
#[test]
fn a_typed_length_follows_the_line_on_the_screen() {
    for dynamic in [true, false] {
        let mut h = app();
        hover(&mut h, P1);
        if h.state().session.cmdline.is_dynamic() != dynamic {
            press(&mut h, egui::Key::F12);
        }
        press(&mut h, egui::Key::F9);
        let step = spacing(&h);
        enter(&mut h, "L");
        click_model(&mut h, p(step * 3.0, step * 3.0));
        let shaky = screen(&h, p(step * 9.2, step * 3.3));
        hover(&mut h, shaky);
        enter(&mut h, "50");
        let line = lines(&h)[0];
        assert_eq!(line.b.y, line.a.y, "動的入力 {dynamic}: {line:?}");
        assert!((line.length() - 50.0).abs() < 0.001, "{line:?}");
    }
}

/// 長さを固定している間は、向きがカーソルにそのまま付いてくる。
#[test]
fn a_locked_length_is_not_pulled_by_the_grid() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    let step = spacing(&h);
    enter(&mut h, "L");
    enter(&mut h, "0,0");
    let to = p(step * 6.4, step * 3.3);
    let pos = screen(&h, to);
    hover(&mut h, pos);
    type_text(&mut h, "50");
    press(&mut h, egui::Key::Tab);
    click(&mut h, pos);
    let line = lines(&h)[0];
    assert!((line.length() - 50.0).abs() < 0.001);
    let raw = h.state().viewport.screen_to_model(pos);
    let (got, want) = (line.b.y / line.b.x, raw.y / raw.x);
    assert!((got - want).abs() < 0.001, "{got} {want}");
}

/// `DIM` で、図形から離れた所を指して、吸い付いた先が線の上だったら、点を指したことになる。
#[test]
fn a_grid_point_on_a_line_is_still_a_point() {
    let mut h = app();
    hover(&mut h, P1);
    let step = spacing(&h);
    add_line(
        &mut h,
        p(step * 5.0, step * 10.0),
        p(step * 25.0, step * 10.0),
    );
    press(&mut h, egui::Key::F9);
    // OSNAP の近接点などに引かれないように。
    press(&mut h, egui::Key::F3);
    enter(&mut h, "DIM");
    let radius = h
        .state()
        .viewport
        .px_to_model_len(super::super::PICK_RADIUS_PX);
    assert!(radius < step * 0.45, "前提: {radius} {step}");
    click_model(&mut h, p(step * 11.0, step * 10.0 + step * 0.46));
    assert_eq!(
        h.state().session.last_point(),
        Some(p(step * 11.0, step * 10.0))
    );
}

/// 同じ目を 2 回押したら、理由を言う。コマンドは続く。
#[test]
fn clicking_the_same_crossing_says_why() {
    let mut h = app();
    hover(&mut h, P1);
    press(&mut h, egui::Key::F9);
    let step = spacing(&h);
    enter(&mut h, "L");
    click_model(&mut h, p(step * 3.0, step * 3.0));
    click_model(&mut h, p(step * 3.2, step * 2.9));
    let told = h
        .state()
        .session
        .cmdline
        .history()
        .any(|l| l.text.contains("グリッドの同じ目"));
    assert!(told);
    assert!(lines(&h).is_empty());
    click_model(&mut h, p(step * 5.0, step * 3.0));
    assert_eq!(lines(&h).len(), 1);
}

/// 押し続けても、切り替わるのは 1 回だけ。
#[test]
fn holding_the_key_switches_once() {
    let mut h = app();
    hover(&mut h, P1);
    let [down, _] = key(egui::Key::F9);
    for _ in 0..4 {
        frame(&mut h, [down.clone()]);
    }
    assert!(h.state().grid.snaps);
}
