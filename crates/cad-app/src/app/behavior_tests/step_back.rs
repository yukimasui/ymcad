//! コマンドの途中の「1 手戻る」（Issue #116、ADR-0052）を、実際のキー・クリック・ボタンで確かめる。
//!
//! 全コマンドに共通の約束（戻すたびに 1 手前と同じ状態になる）は `session/step_back_tests.rs`。
//! ここでは、画面側の状態（寸法入力の固定・スナップ・グリップ・ヒント）と、キーの押し続けを見る。

use cad_core::command::{AddEntities, AddLayer};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::snap::SnapKind;
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::basic_keys::{ctrl_z, hold, press_with, release, CTRL};
use super::grips::{grab_end, selected_line};
use super::hint::hint_actions;
use super::{
    app, app_with_dynamic, assert_point, click, cursor, frame, hover, key, key_with,
    line_with_first_point, lines, press, press_ribbon, settle, type_text, CadApp, LineKind, P1, P2,
};
use crate::cmdline::dimension::Field;

const P3: egui::Pos2 = egui::pos2(650.0, 500.0);
const P4: egui::Pos2 = egui::pos2(400.0, 420.0);

/// コマンドを打って始める。
fn start(h: &mut Harness<'_, CadApp>, name: &str) {
    type_text(h, name);
    press(h, egui::Key::Enter);
    assert!(h.state().session.has_active_tool(), "前提: {name} が始まる");
}

/// `pos` をクリックし、入った点（モデル座標）を返す。履歴が伸びて作図領域が縮むので、
/// 画面の位置からではなく確定の直前のカーソルから取る。
fn click_point(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) -> Point2 {
    hover(h, pos);
    let at = cursor(h);
    click(h, pos);
    at
}

fn command(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

fn last_point(h: &Harness<'_, CadApp>) -> Point2 {
    h.state().session.last_point().expect("直前の点")
}

fn count(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.entities().len()
}

fn log(h: &Harness<'_, CadApp>, text: &str) -> usize {
    h.state()
        .session
        .cmdline
        .history()
        .filter(|l| l.text == text)
        .count()
}

fn errors(h: &Harness<'_, CadApp>) -> usize {
    h.state()
        .session
        .cmdline
        .history()
        .filter(|l| l.kind == LineKind::Error)
        .count()
}

/// パネルからの変更と同じ入口で図面を変える。
fn external(h: &mut Harness<'_, CadApp>, cmd: Box<dyn cad_core::Command>) {
    let app = h.state_mut();
    app.session.apply_external(cmd, &mut app.doc);
    settle(h);
}

fn add_line(h: &mut Harness<'_, CadApp>, a: Point2, b: Point2) {
    external(
        h,
        Box::new(AddEntities::one(
            "LINE",
            Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO),
        )),
    );
}

// ---- LINE -------------------------------------------------------------------------

/// LINE で 3 点打って Ctrl+Z を押すと最後の線が消え、2 点目から続けられる（Issue #116 の受け入れ
/// 基準）。`U` と打っても同じ。続けて描いた後の Ctrl+Z は、残った線を 1 本ずつ戻す。
#[test]
fn ctrl_z_takes_back_the_last_segment_of_a_line() {
    for on in [false, true] {
        for typed in [false, true] {
            let what = format!("動的入力 {on}、打つ {typed}");
            let (mut h, first) = line_with_first_point(on);
            let second = click_point(&mut h, P2);
            click_point(&mut h, P3);
            assert_eq!(lines(&h).len(), 2, "前提: {what}");

            if typed {
                type_text(&mut h, "U");
                press(&mut h, egui::Key::Enter);
            } else {
                ctrl_z(&mut h);
            }
            assert_eq!(lines(&h).len(), 1, "{what}");
            assert_eq!(command(&h), Some("LINE"), "{what}");
            assert_point(last_point(&h), second, &what);
            assert_eq!(log(&h, "1 つ戻しました"), 1, "{what}");

            let third = click_point(&mut h, P4);
            press(&mut h, egui::Key::Enter);
            assert_eq!(command(&h), None);
            let drawn = lines(&h);
            assert_eq!(drawn.len(), 2, "{what}");
            assert_point(drawn[0].a, first, &what);
            assert_point(drawn[1].a, second, &what);
            assert_point(drawn[1].b, third, &what);

            ctrl_z(&mut h);
            assert_eq!(lines(&h).len(), 1, "{what}: 図面の取り消しも 1 本ずつ");
            ctrl_z(&mut h);
            assert_eq!(lines(&h).len(), 0, "{what}");
            assert!(!h.state().doc.history().can_undo(), "{what}: 余りが無い");
            assert_eq!(errors(&h), 0, "{what}");
        }
    }
}

/// 押し続けると 1 手ずつ戻り、コマンドが終わったところで止まる。始める前の図形は、離して
/// 押し直すまで消えない（気づかないうちに前の仕事まで取り消さない）。
#[test]
fn holding_ctrl_z_stops_where_the_command_started() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        add_line(&mut h, Point2::new(0.0, 0.0), Point2::new(50.0, 0.0));
        start(&mut h, "L");
        for pos in [P1, P2, P3, P4] {
            click_point(&mut h, pos);
        }
        assert_eq!(count(&h), 4, "前提");

        hold(&mut h, egui::Key::Z, CTRL, 2);
        assert_eq!(count(&h), 2, "2 手ぶん（動的入力 {on}）");
        assert_eq!(command(&h), Some("LINE"));
        hold(&mut h, egui::Key::Z, CTRL, 10);
        assert_eq!(command(&h), None, "コマンドは終わる");
        assert_eq!(count(&h), 1, "始める前の線は残る（動的入力 {on}）");
        release(&mut h, egui::Key::Z);

        ctrl_z(&mut h);
        assert_eq!(count(&h), 0, "押し直すと図面の取り消し（動的入力 {on}）");
    }
}

/// 同じフレームに Ctrl+Z と Enter が来たら、戻してから終える（Enter を取りこぼさない）。
#[test]
fn ctrl_z_and_enter_in_the_same_frame_both_work() {
    let (mut h, _) = line_with_first_point(true);
    click_point(&mut h, P2);
    click_point(&mut h, P3);
    let mut events = Vec::from(key_with(egui::Key::Z, CTRL));
    events.extend(key(egui::Key::Enter));
    frame(&mut h, events);
    settle(&mut h);
    assert_eq!(lines(&h).len(), 1);
    assert_eq!(command(&h), None, "Enter で終わる");
}

/// 固定した長さ（錠前）は、戻した手の次の点のものなので外れる。基点は 1 手前の点になる。
#[test]
fn a_locked_length_is_released_when_going_back() {
    let (mut h, base) = line_with_first_point(true);
    click_point(&mut h, P2);
    hover(&mut h, P3);
    type_text(&mut h, "100");
    press(&mut h, egui::Key::Tab);
    assert_eq!(
        h.state().session.cmdline.dimension_field(),
        Field::Angle,
        "前提: 長さを固定して角度の欄にいる"
    );
    ctrl_z(&mut h);
    assert_eq!(h.state().session.dimension_base(), Some(base));
    assert_eq!(
        h.state().session.cmdline.dimension_field(),
        Field::Length,
        "最初の欄へ戻る"
    );
    let free = cursor(&h);
    assert!(
        !eq_len(free.dist(base), 100.0),
        "長さ 100 に固定されていない: {free:?}"
    );
}

// ---- 点を溜めるコマンド ---------------------------------------------------------------

/// POLYLINE と ARC は、確定するまで図面に入らない点を 1 つずつ戻す。
#[test]
fn polyline_and_arc_take_back_one_point_at_a_time() {
    for (name, points) in [("PL", vec![P1, P2, P3]), ("A", vec![P1, P2])] {
        let mut h = app();
        hover(&mut h, P1);
        start(&mut h, name);
        let entered: Vec<Point2> = points.iter().map(|p| click_point(&mut h, *p)).collect();
        assert_eq!(count(&h), 0, "前提: {name} はまだ図面に入れない");
        for at in entered.iter().rev().skip(1) {
            ctrl_z(&mut h);
            assert_point(last_point(&h), *at, name);
        }
        ctrl_z(&mut h);
        assert_eq!(h.state().session.last_point(), None, "{name}: 始点待ち");
        assert!(h.state().session.has_active_tool());
        ctrl_z(&mut h);
        assert_eq!(command(&h), None, "{name}: 終わる");
        assert!(!h.state().doc.history().can_undo(), "図面は変わっていない");
    }
}

/// 垂線の足に吸い付いているときに 1 手戻ると、新しい直前の点から下ろした足に変わる
/// （カーソルを動かさなくても、前の点からの足を掴んだままにしない）。
#[test]
fn the_perpendicular_snap_follows_the_restored_base_point() {
    let mut h = app();
    hover(&mut h, P1);
    // 横の線分へ、x が画面で 12px 離れた 2 点から垂線を下ろす。カーソルは 2 つの足の間。
    // 2 つ目の足から 4px なので、掴んだまま放さなければ（16px まで離さない）そちらに留まる。
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(200.0, 100.0));
    let px = |n| h.state().viewport.px_to_model_len(n);
    let (first, second, at) = (125.0, 125.0 + px(12.0), 125.0 + px(8.0));
    start(&mut h, "PL");
    for x in [first, second] {
        type_text(&mut h, &format!("{x},180"));
        press(&mut h, egui::Key::Enter);
    }
    let foot = |x: f64| Point2::new(x, 100.0);
    let pos = h.state().viewport.model_to_screen(foot(at));
    hover(&mut h, pos);
    let held = |h: &Harness<'_, CadApp>| h.state().snap.held().expect("掴んでいる");
    assert_eq!(held(&h).kind, SnapKind::Perpendicular, "前提");
    assert_point(held(&h).point, foot(second), "前提: 直前の点からの足");

    ctrl_z(&mut h);
    assert_eq!(held(&h).kind, SnapKind::Perpendicular);
    assert_point(held(&h).point, foot(first), "戻った点からの足");
}

// ---- 選択・図面を変えるコマンド --------------------------------------------------------

/// MOVE: 基点 → 選択待ち（選択は残る）→ 選択を 1 回ぶんずつ → コマンドの終わり、と戻る。
#[test]
fn move_goes_back_through_its_selection() {
    let mut h = app();
    hover(&mut h, P1);
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(200.0, 100.0));
    add_line(&mut h, Point2::new(100.0, 140.0), Point2::new(200.0, 140.0));
    start(&mut h, "M");
    for y in [100.0, 140.0] {
        let pos = h.state().viewport.model_to_screen(Point2::new(130.0, y));
        click(&mut h, pos);
    }
    assert_eq!(h.state().session.selection.len(), 2, "前提");
    press(&mut h, egui::Key::Enter);
    click_point(&mut h, P1);
    assert!(h.state().session.last_point().is_some(), "前提: 目的点待ち");

    let selected = |h: &Harness<'_, CadApp>| h.state().session.selection.len();
    ctrl_z(&mut h);
    assert!(h.state().session.wants_point(), "基点待ち");
    assert_eq!(h.state().session.last_point(), None);
    ctrl_z(&mut h);
    assert!(!h.state().session.wants_point(), "選択待ち");
    assert_eq!(selected(&h), 2, "選択は残る");
    ctrl_z(&mut h);
    assert_eq!(selected(&h), 1);
    ctrl_z(&mut h);
    assert_eq!(selected(&h), 0);
    assert_eq!(command(&h), Some("MOVE"));
    ctrl_z(&mut h);
    assert_eq!(command(&h), None);
    assert_eq!(count(&h), 2, "図面には触らない");
}

/// TRIM: 切った線が戻り、もう一度同じ所を切れる（スナップやホバーの索引が古いままでない）。
#[test]
fn trim_can_cut_again_after_going_back() {
    let mut h = app();
    hover(&mut h, P1);
    add_line(&mut h, Point2::new(100.0, 140.0), Point2::new(200.0, 140.0));
    add_line(&mut h, Point2::new(150.0, 100.0), Point2::new(150.0, 180.0));
    let before = lines(&h);
    start(&mut h, "TR");
    let cut = |h: &mut Harness<'_, CadApp>| {
        let pos = h
            .state()
            .viewport
            .model_to_screen(Point2::new(180.0, 140.0));
        click(h, pos);
    };
    cut(&mut h);
    let after = lines(&h);
    assert_ne!(after, before, "前提: 切れた");
    ctrl_z(&mut h);
    assert_eq!(lines(&h), before);
    assert_eq!(command(&h), Some("TRIM"));
    cut(&mut h);
    assert_eq!(lines(&h), after, "同じ所をまた切れる");
}

/// COPY: 写しを 1 つずつ戻し、続けて写せる。先に選んであれば、基点待ちの次は選択待ちではなく終わり。
#[test]
fn copy_takes_back_one_copy_at_a_time() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(130.0, 100.0));
    press_with(&mut h, egui::Key::A, CTRL);
    start(&mut h, "CO");
    let base = click_point(&mut h, P1);
    click_point(&mut h, P2);
    click_point(&mut h, P3);
    assert_eq!(count(&h), 3, "前提: 2 つ写した");
    ctrl_z(&mut h);
    assert_eq!(count(&h), 2, "最後の写しだけ消える");
    assert_point(last_point(&h), base, "基点はそのまま");
    // 固定した長さも外れる（基点が変わらないので、戻したときに外さないと残る）。
    type_text(&mut h, "100");
    press(&mut h, egui::Key::Tab);
    assert_eq!(
        h.state().session.cmdline.dimension_field(),
        Field::Angle,
        "前提: 長さを固定した"
    );
    ctrl_z(&mut h);
    assert_eq!(count(&h), 1);
    for pos in [P2, P4] {
        let at = click_point(&mut h, pos);
        assert!(!eq_len(at.dist(base), 100.0), "長さ 100 のまま: {at:?}");
        let moved = lines(&h).last().expect("写し").a - Point2::new(100.0, 100.0);
        assert_point(base + moved, at, "指した所へ写る");
    }
    assert_eq!(count(&h), 3, "続けて写せる");

    for left in [2, 1] {
        ctrl_z(&mut h);
        assert_eq!(count(&h), left);
    }
    ctrl_z(&mut h);
    assert_eq!(h.state().session.last_point(), None, "基点待ち");
    assert_eq!(command(&h), Some("COPY"));
    ctrl_z(&mut h);
    assert_eq!(command(&h), None);
    assert_eq!(h.state().session.selection.len(), 1, "選択は残る");
    assert_eq!(count(&h), 1);
}

/// CIRCLE: 打ったオプションも 1 手。戻った段階の意味（半径）で続けられる。
#[test]
fn circle_takes_back_an_option_and_the_center() {
    let mut h = app();
    hover(&mut h, P1);
    start(&mut h, "C");
    click_point(&mut h, P1);
    let prompt = |h: &Harness<'_, CadApp>| h.state().session.prompt();
    let radius = prompt(&h);
    type_text(&mut h, "D");
    press(&mut h, egui::Key::Enter);
    assert_ne!(prompt(&h), radius, "前提: 直径待ち");
    ctrl_z(&mut h);
    assert_eq!(prompt(&h), radius);
    ctrl_z(&mut h);
    assert_eq!(h.state().session.last_point(), None, "中心待ち");

    let center = click_point(&mut h, P4);
    type_text(&mut h, "30");
    press(&mut h, egui::Key::Enter);
    let drawn: Vec<Geometry> = h
        .state()
        .doc
        .entities()
        .iter()
        .map(|(_, e)| e.geom.clone())
        .collect();
    assert_eq!(
        drawn,
        vec![Geometry::Circle(Circle::new(center, 30.0))],
        "30 は直径ではなく半径"
    );
}

/// FILLET: 丸めた角が戻り、2 本目を指し直せる。
#[test]
fn fillet_can_pick_the_second_line_again() {
    let mut h = app();
    hover(&mut h, P1);
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(200.0, 100.0));
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(100.0, 180.0));
    let before = lines(&h);
    start(&mut h, "F");
    for text in ["R", "10"] {
        type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    let pick = |h: &mut Harness<'_, CadApp>, x: f64, y: f64| {
        let pos = h.state().viewport.model_to_screen(Point2::new(x, y));
        click(h, pos);
    };
    pick(&mut h, 180.0, 100.0);
    pick(&mut h, 100.0, 160.0);
    assert_eq!(count(&h), 3, "前提: 円弧が入った");
    ctrl_z(&mut h);
    assert_eq!(lines(&h), before, "角が戻る");
    assert_eq!(count(&h), 2);
    assert_eq!(command(&h), Some("FILLET"));
    pick(&mut h, 100.0, 160.0);
    assert_eq!(count(&h), 3, "2 本目だけで丸められる");
}

/// 名前や式を打つ段階でも Ctrl+Z は効く（`U` は打った文字として扱われる）。
/// 打ちかけの文字があるときは、その文字の取り消し。
#[test]
fn ctrl_z_works_in_the_middle_of_typing_names() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        add_line(&mut h, Point2::new(0.0, 0.0), Point2::new(100.0, 0.0));
        press_with(&mut h, egui::Key::A, CTRL);
        for text in ["B", "0,0", "BOX", "INSERT", "BOX", "50,50"] {
            type_text(&mut h, text);
            press(&mut h, egui::Key::Enter);
        }
        assert_eq!(command(&h), Some("INSERT"), "前提: 角度待ち");
        type_text(&mut h, "4");
        ctrl_z(&mut h);
        assert_eq!(h.state().session.cmdline.input(), "", "まず打ちかけの文字");
        let prompt = |h: &Harness<'_, CadApp>| h.state().session.prompt();
        let angle = prompt(&h);

        ctrl_z(&mut h);
        assert_ne!(prompt(&h), angle, "挿入点待ちへ");
        ctrl_z(&mut h);
        let start = crate::tools::create("INSERT").expect("ある").prompt();
        assert_eq!(prompt(&h), start, "名前待ちへ");
        assert_eq!(command(&h), Some("INSERT"));
        ctrl_z(&mut h);
        assert_eq!(command(&h), None, "動的入力 {on}");
        assert_eq!(count(&h), 1, "配置していないので図面は同じ");
    }
}

// ---- 途中で図面が変わったとき -----------------------------------------------------------

/// コマンドの途中でパネルから図面を変えたら、その前の手へは戻らず、理由と次にすることを案内する。
/// パネルの変更を代わりに取り消すこともない。
#[test]
fn a_panel_change_in_the_middle_blocks_going_back() {
    for on in [false, true] {
        let (mut h, _) = line_with_first_point(on);
        let second = click_point(&mut h, P2);
        external(&mut h, Box::new(AddLayer::new("L1", AciColor::WHITE)));

        hold(&mut h, egui::Key::Z, CTRL, 5);
        release(&mut h, egui::Key::Z);
        assert_eq!(lines(&h).len(), 1, "線は残る（動的入力 {on}）");
        assert!(
            h.state().doc.layers().by_name("L1").is_some(),
            "パネルの変更も残る"
        );
        assert_eq!(command(&h), Some("LINE"));
        assert_point(last_point(&h), second, "続きから描ける");
        let notices = h
            .state()
            .session
            .cmdline
            .history()
            .filter(|l| l.text.starts_with("途中で図面が変わったので"))
            .count();
        assert_eq!(notices, 1, "押し続けても案内は 1 行");
        assert_eq!(errors(&h), 0);

        // 変更の後に描いた線は戻せる。
        click_point(&mut h, P3);
        assert_eq!(lines(&h).len(), 2);
        ctrl_z(&mut h);
        assert_eq!(lines(&h).len(), 1, "動的入力 {on}");
        assert_point(last_point(&h), second, "動的入力");
    }
}

// ---- コンポーネントの編集 ---------------------------------------------------------------

/// 編集中の Ctrl+Z と Delete は、中の図形に効く。押し続けても編集の始まりで止まり、
/// 押し直すまで、編集の前の図面までは戻さない。
#[test]
fn keys_work_inside_a_component_edit() {
    let mut h = app();
    hover(&mut h, P1);
    add_line(&mut h, Point2::new(100.0, 100.0), Point2::new(200.0, 100.0));
    add_line(&mut h, Point2::new(100.0, 140.0), Point2::new(200.0, 140.0));
    press_with(&mut h, egui::Key::A, CTRL);
    for text in ["B", "100,100", "BOX"] {
        type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    assert_eq!(count(&h), 1, "前提: インスタンス 1 つ");
    let click_at = |h: &mut Harness<'_, CadApp>, x: f64, y: f64| {
        let pos = h.state().viewport.model_to_screen(Point2::new(x, y));
        click(h, pos);
    };
    let editing = |h: &Harness<'_, CadApp>| h.state().session.editing().is_some();
    start(&mut h, "BE");
    click_at(&mut h, 130.0, 140.0);
    assert!(editing(&h), "前提");
    assert_eq!(count(&h), 2, "前提: 中身が図面に出る");

    for text in ["L", "100,170", "200,170"] {
        type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    press(&mut h, egui::Key::Enter);
    click_at(&mut h, 130.0, 170.0);
    press(&mut h, egui::Key::Delete);
    assert_eq!(count(&h), 2, "描いた線を Delete で消した");
    ctrl_z(&mut h);
    assert_eq!(count(&h), 3, "Ctrl+Z で戻る");
    assert!(editing(&h), "編集は続く");

    hold(&mut h, egui::Key::Z, CTRL, 10);
    release(&mut h, egui::Key::Z);
    assert!(!editing(&h), "編集に入る前まで戻る");
    assert_eq!(count(&h), 1, "インスタンスのところで止まる");
    press_with(&mut h, egui::Key::Y, CTRL);
    assert!(editing(&h), "やり直すと編集に戻る");
    assert_eq!(count(&h), 2);
}

// ---- グリップ・ボタン・ヒント -----------------------------------------------------------

/// グリップを掴んでいる間の Ctrl+Z はグリップの取り消し。押し続けても図面は戻さない。
#[test]
fn ctrl_z_while_gripping_only_releases_the_grip() {
    let (mut h, id) = selected_line();
    grab_end(&mut h);
    hold(&mut h, egui::Key::Z, CTRL, 6);
    release(&mut h, egui::Key::Z);
    assert!(!h.state().session.is_gripping(), "放した");
    assert_eq!(h.state().session.selection.to_vec(), vec![id], "選択は残る");
    assert_eq!(count(&h), 1, "図形は消えない");
    ctrl_z(&mut h);
    assert_eq!(count(&h), 0, "押し直すと図面の取り消し");
}

/// クイックアクセスの UNDO も途中では 1 手戻る。REDO は使えないことを案内するだけ。
#[test]
fn the_undo_button_takes_back_one_step() {
    let (mut h, _) = line_with_first_point(true);
    let second = click_point(&mut h, P2);
    click_point(&mut h, P3);
    press_ribbon(&mut h, "UNDO");
    assert_eq!(lines(&h).len(), 1);
    assert_eq!(command(&h), Some("LINE"), "中断しない");
    assert_point(last_point(&h), second, "ボタンでも同じ");

    press_ribbon(&mut h, "REDO");
    press_with(&mut h, egui::Key::Y, CTRL);
    assert_eq!(lines(&h).len(), 1, "やり直さない");
    assert_eq!(command(&h), Some("LINE"));
    assert_eq!(log(&h, "コマンドの途中ではやり直せません"), 1);
    // 終えればやり直せる。
    press(&mut h, egui::Key::Enter);
    press_with(&mut h, egui::Key::Y, CTRL);
    assert_eq!(lines(&h).len(), 2);
}

/// ヒントには、戻れるときだけ `Ctrl+Z` が出る。打ちかけの文字があると消える（入力欄の取り消しになる）。
#[test]
fn the_hint_shows_ctrl_z_only_when_it_would_step_back() {
    let label = |h: &Harness<'_, CadApp>| {
        hint_actions(h)
            .expect("ヒントが出ている")
            .items
            .iter()
            .find(|i| i.key.contains("Ctrl+Z"))
            .map(|i| (i.key.clone(), i.text.clone()))
    };
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    start(&mut h, "L");
    hover(&mut h, P1);
    assert_eq!(label(&h), None, "始めた直後は戻る手が無い");
    click(&mut h, P1);
    hover(&mut h, P2);
    assert_eq!(
        label(&h),
        Some(("U・Ctrl+Z".to_owned(), "元に戻す".to_owned()))
    );
    type_text(&mut h, "5");
    assert_eq!(label(&h), None, "打ちかけがあるとき");
    ctrl_z(&mut h);
    assert!(label(&h).is_some(), "消したらまた出る");
    press(&mut h, egui::Key::Escape);

    start(&mut h, "C");
    click(&mut h, P1);
    hover(&mut h, P2);
    assert_eq!(
        label(&h),
        Some(("Ctrl+Z".to_owned(), "1 つ戻す".to_owned())),
        "プロンプトに `U` を書いていないコマンド"
    );
}

// ---- カーソル横の赤い文 ----------------------------------------------------------

/// カーソル横に赤い文が出ているか。
fn refused(h: &Harness<'_, CadApp>) -> bool {
    let shown = h.state().session.cmdline.attached_shown();
    shown.is_some_and(|s| s.error)
}

/// 途中で `Enter` を押し続けても、同じ行が履歴を埋めない（Issue #140）。カーソル横には、押すたびに
/// 出し直す。
#[test]
fn holding_enter_midway_leaves_one_line() {
    let mut h = app();
    hover(&mut h, P1);
    start(&mut h, "C");
    click(&mut h, P1);
    for _ in 0..10 {
        press(&mut h, egui::Key::Enter);
    }
    assert_eq!(errors(&h), 1);
    h.run_steps(14);
    assert!(!refused(&h), "前提: 時間がたつと消える");
    press(&mut h, egui::Key::Enter);
    assert!(refused(&h), "また出る");
    assert_eq!(errors(&h), 1);

    // 間に別の行が挟まれば、改めて 1 行。
    h.state_mut().session.cmdline.info("別の行");
    press(&mut h, egui::Key::Enter);
    assert_eq!(errors(&h), 2);
}

/// カーソル横の赤い文は、段階が変わったら時間を待たずに消える（Issue #140）。1 手戻ったとき・次の図形を
/// 受け取って進んだとき・ほかのコマンドを始めたとき。履歴には残る。
#[test]
fn a_refusal_leaves_the_cursor_once_the_stage_changes() {
    let click_model = |h: &mut Harness<'_, CadApp>, x: f64, y: f64| {
        let pos = h.state().viewport.model_to_screen(Point2::new(x, y));
        click(h, pos);
    };
    let mut h = app();
    hover(&mut h, P1);
    let (a, b) = (
        Line::new(Point2::new(100.0, 100.0), Point2::new(300.0, 100.0)),
        Line::new(Point2::new(320.0, 120.0), Point2::new(320.0, 300.0)),
    );
    let lines = [a, b].map(|l| Entity::new(Geometry::Line(l), LayerId::ZERO));
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(AddEntities::many("TEST", lines.to_vec())),
        &mut app.doc,
    );

    start(&mut h, "F");
    click_model(&mut h, 200.0, 100.0);
    click_model(&mut h, 420.0, 200.0);
    assert!(refused(&h), "前提: 線分の無い所は断られる");
    ctrl_z(&mut h);
    assert!(!refused(&h), "1 手戻った");
    assert_eq!(errors(&h), 1, "履歴には残る");

    click_model(&mut h, 200.0, 100.0);
    click_model(&mut h, 420.0, 200.0);
    assert!(refused(&h), "前提: 断られた");
    click_model(&mut h, 320.0, 200.0);
    assert!(!refused(&h), "丸めて、次の 1 本目へ進んだ");
    assert_eq!(errors(&h), 2);

    click_model(&mut h, 420.0, 200.0);
    assert!(refused(&h), "前提: 断られた");
    press_ribbon(&mut h, "LINE");
    assert!(!refused(&h), "ほかのコマンドを始めた");
    press(&mut h, egui::Key::Escape);

    start(&mut h, "E");
    press(&mut h, egui::Key::Enter);
    assert!(refused(&h), "前提: 選ばずに確定した");
    click_model(&mut h, 320.0, 200.0);
    assert!(!refused(&h), "図形を選んだ");
    press(&mut h, egui::Key::Escape);

    let unknown = |h: &mut Harness<'_, CadApp>| {
        type_text(h, "QQQ");
        press(h, egui::Key::Enter);
        assert!(refused(h), "前提: 不明なコマンド");
    };
    unknown(&mut h);
    press_ribbon(&mut h, "LINE");
    assert!(!refused(&h), "待機中から始めた");
    press(&mut h, egui::Key::Escape);
    click_model(&mut h, 320.0, 160.0);
    unknown(&mut h);
    click_model(&mut h, 320.0, 110.0);
    assert!(h.state().session.is_gripping(), "前提: 端点を掴んだ");
    assert!(!refused(&h), "グリップを掴んだ");
}
