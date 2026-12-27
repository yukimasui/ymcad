//! 右の 1 列に積むパネル: 幅と高さを変える・たたむ・閉じる（Issue #121、ADR-0059）。

use cad_core::command::AddLayer;
use cad_core::AciColor;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::redo_ids::{drawing, run};
use super::{app, click, frame, hover, press, settle, type_text, CadApp, LineKind};
use crate::side_column::{Part, SideLayout, DEFAULT_WIDTH};

fn canvas(h: &Harness<'_, CadApp>) -> egui::Rect {
    h.state().viewport.rect()
}

fn layout(h: &Harness<'_, CadApp>) -> SideLayout {
    h.state().current_settings().side
}

/// 見出しと中身の場所。
fn place(h: &Harness<'_, CadApp>, part: Part) -> (egui::Rect, egui::Rect) {
    h.state().side.drawn(part).expect("開いている")
}

fn body_height(h: &Harness<'_, CadApp>, part: Part) -> f32 {
    place(h, part).1.height()
}

/// レイヤ `layers` 枚の図面で、3 枚とも開く。
fn three_open(layers: usize) -> Harness<'static, CadApp> {
    let mut h = app();
    for i in 0..layers {
        let add = AddLayer::new(format!("L{i}"), AciColor::RED);
        h.state_mut().doc.apply(Box::new(add)).expect("レイヤ");
    }
    for name in ["LAYER", "COMPONENTS", "PROPERTIES"] {
        run(&mut h, name);
    }
    h
}

fn drag(h: &mut Harness<'_, CadApp>, from: egui::Pos2, by: egui::Vec2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    hover(h, from);
    frame(h, [button(from, true)]);
    for part in [0.3, 0.7, 1.0] {
        frame(h, [egui::Event::PointerMoved(from + by * part)]);
    }
    frame(h, [button(from + by, false)]);
    settle(h);
}

/// 1 クリックを 1 フレームに収める（テストの 1 フレームは 0.25 秒進む）。
fn double_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    hover(h, pos);
    for _ in 0..2 {
        frame(h, [button(true), button(false)]);
    }
    settle(h);
}

/// `part` の下の境目。
fn edge_below(h: &Harness<'_, CadApp>, part: Part) -> egui::Pos2 {
    place(h, part).1.center_bottom() + egui::vec2(0.0, 3.0)
}

fn close_to(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

/// 幅は左の境目で変わり、次の起動でも同じ。作図領域への操作にはならない。ダブルクリックで既定に戻る。
#[test]
fn dragging_the_left_edge_changes_the_width_and_is_remembered() {
    let mut h = three_open(2);
    assert!(close_to(1280.0 - canvas(&h).width(), DEFAULT_WIDTH));
    let edge = canvas(&h).right_center() + egui::vec2(3.0, 0.0);
    drag(&mut h, edge, egui::vec2(-100.0, 0.0));
    assert!(close_to(layout(&h).width, DEFAULT_WIDTH + 100.0));
    assert!(close_to(1280.0 - canvas(&h).width(), DEFAULT_WIDTH + 100.0));
    assert!(drawing(&h).is_empty() && h.state().rect_drag.is_none());

    let mut next = app();
    let settings = h.state().current_settings();
    next.state_mut().apply_settings(&settings);
    settle(&mut next);
    assert_eq!(canvas(&next).right(), canvas(&h).right());

    // 狭い画面では細く見せるだけで、押しても・動かして戻しても、覚えた幅は変えない。
    h.set_size(egui::vec2(700.0, 800.0));
    settle(&mut h);
    assert!(canvas(&h).width() >= 400.0, "{:?}", canvas(&h));
    let edge = canvas(&h).right_center() + egui::vec2(3.0, 0.0);
    drag(&mut h, edge, egui::Vec2::ZERO);
    assert!(close_to(layout(&h).width, DEFAULT_WIDTH + 100.0));
    h.set_size(super::SCREEN);
    settle(&mut h);
    let edge = canvas(&h).right_center() + egui::vec2(3.0, 0.0);
    double_click(&mut h, edge);
    assert!(close_to(layout(&h).width, DEFAULT_WIDTH));
}

/// 3 枚とも中身が多くても、どれにも見出しと 3 行ぶんが見える。低い画面でも。
#[test]
fn every_open_panel_shows_its_header_and_three_rows() {
    let mut h = three_open(60);
    for size in [super::SCREEN, egui::vec2(800.0, 600.0)] {
        h.set_size(size);
        settle(&mut h);
        for part in Part::ALL {
            let (header, body) = place(&h, part);
            assert!(header.height() >= 20.0, "{part:?}: {header:?}");
            assert!(body.height() >= 70.0, "{size:?} {part:?}: {body:?}");
            assert!(body.bottom() <= canvas(&h).bottom() + 0.5, "{part:?}");
        }
    }
}

/// 高さは境目で変わり、覚える。動かした境目のほかは動かない。ダブルクリックで中身に合わせた高さに戻る。
#[test]
fn dragging_a_boundary_moves_only_that_boundary() {
    let mut h = three_open(60);
    let start = Part::ALL.map(|p| body_height(&h, p));
    for (part, by, expected) in [
        (Part::Layers, -100.0, [-100.0, 100.0, 0.0]),
        (Part::Components, -50.0, [-100.0, 50.0, 50.0]),
    ] {
        let at = edge_below(&h, part);
        drag(&mut h, at, egui::vec2(0.0, by));
        let now = Part::ALL.map(|p| body_height(&h, p));
        for i in 0..3 {
            assert!(
                close_to(now[i], start[i] + expected[i]),
                "{part:?} を {by}: {start:?} → {now:?}"
            );
        }
    }
    let after = Part::ALL.map(|p| body_height(&h, p));

    let mut next = three_open(60);
    let settings = h.state().current_settings();
    next.state_mut().apply_settings(&settings);
    settle(&mut next);
    assert!(close_to(body_height(&next, Part::Components), after[1]));

    // 行き過ぎても、下のパネルは 3 行残る。
    let at = edge_below(&h, Part::Components);
    drag(&mut h, at, egui::vec2(0.0, 900.0));
    assert!(body_height(&h, Part::Properties) >= 70.0);
    let at = edge_below(&h, Part::Layers);
    double_click(&mut h, at);
    assert_eq!(layout(&h), SideLayout::default());
}

/// 図形を選び直しても、上のパネル（レイヤ・コンポーネント）は動かない。
#[test]
fn choosing_shapes_does_not_move_the_panels_above() {
    let mut h = three_open(2);
    super::steady_view::draw(&mut h);
    let tops = |h: &Harness<'_, CadApp>| Part::ALL.map(|p| place(h, p).0.top());
    let before = tops(&h);
    click(&mut h, super::P1 + (super::P2 - super::P1) * 0.3);
    assert_eq!(h.state().session.selection.len(), 1);
    assert_eq!(tops(&h), before);
    press(&mut h, egui::Key::Escape);
    assert_eq!(tops(&h), before);
}

/// 見出しを押すとたたみ、もう一度押すと開く。たたんだことも覚える。実行中のコマンドは続き、
/// キーもコマンドラインに残る。
#[test]
fn a_header_folds_and_unfolds_without_stopping_the_command() {
    let mut h = three_open(2);
    run(&mut h, "LINE");
    let header = place(&h, Part::Layers).0.center();
    click(&mut h, header);
    assert!(h.query_by_label("新規:").is_none(), "中身は出ない");
    assert!(layout(&h).layers.folded);
    assert!(h.state().layer_panel.is_open(), "閉じたのではない");
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    run(&mut h, "10,10");
    run(&mut h, "60,10");
    press(&mut h, egui::Key::Escape);
    assert_eq!(drawing(&h).len(), 1, "座標はコマンドラインに入った");

    click(&mut h, header);
    assert!(h.query_by_label("新規:").is_some());
    assert!(!layout(&h).layers.folded);
}

/// たたんだパネルを開くコマンドは、閉じずに中身を出す。× は列から消し、全部閉じると列ごと消える。
#[test]
fn the_command_opens_a_folded_panel_and_the_cross_closes_it() {
    let mut h = app();
    let whole = canvas(&h);
    run(&mut h, "LAYER");
    let header = place(&h, Part::Layers).0;
    click(&mut h, header.center());
    run(&mut h, "LAYER");
    assert!(h.query_by_label("新規:").is_some(), "中身が出た");
    run(&mut h, "LAYER");
    assert_eq!(canvas(&h), whole, "もう一度で閉じる");

    run(&mut h, "LAYER");
    h.get_by_label("レイヤを閉じる").click();
    settle(&mut h);
    assert!(!h.state().layer_panel.is_open());
    assert_eq!(canvas(&h), whole);
}

/// 打ちかけの値は、見出しを押してたたんでも、× で閉じても確定する。改名はやめて、そのことを言う。
#[test]
fn folding_or_closing_finishes_what_was_being_typed() {
    use super::properties::edit::{click_field, line_of};

    for close in [false, true] {
        let mut h = three_open(1);
        super::steady_view::draw(&mut h);
        let id = h.state().doc.entities().ids().next().expect("線");
        h.state_mut().session.selection.insert(id);
        settle(&mut h);
        click_field(&mut h, "長さ");
        type_text(&mut h, "123");
        let press_header = |h: &mut Harness<'_, CadApp>, part: Part| {
            let header = place(h, part).0;
            let cross = header.right_center() - egui::vec2(12.0, 0.0);
            let at = if close { cross } else { header.center() };
            // 押すのと離すのが同じフレームに届くこともある（描画が重いとき）。
            hover(h, at);
            frame(
                h,
                [true, false].map(|pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }),
            );
            settle(h);
        };
        press_header(&mut h, Part::Properties);
        let length = line_of(&h, id).length();
        assert!((length - 123.0).abs() < 0.01, "閉じる {close}: {length}");

        super::rename::double_click_layer_name(&mut h, "L0");
        type_text(&mut h, "WALL");
        press_header(&mut h, Part::Layers);
        assert_eq!(h.state().layer_panel.renaming(), None);
        let told = |h: &Harness<'_, CadApp>| {
            let mut lines = h.state().session.cmdline.history();
            lines.any(|l| l.kind == LineKind::Info && l.text.contains("レイヤ名の変更をやめました"))
        };
        assert!(told(&h), "閉じる {close}");
        // キーはコマンドラインに戻っている。
        run(&mut h, "LINE");
        assert_eq!(h.state().session.active_command(), Some("LINE"));
    }
}

/// 上のパネルを開けても閉じても、入力中の欄はそのまま打ち続けられる。
#[test]
fn a_field_keeps_the_keyboard_when_a_panel_above_opens() {
    let mut h = app();
    run(&mut h, "PROPERTIES");
    super::steady_view::draw(&mut h);
    let id = h.state().doc.entities().ids().next().expect("線");
    h.state_mut().session.selection.insert(id);
    settle(&mut h);
    super::properties::edit::click_field(&mut h, "長さ");
    type_text(&mut h, "12");
    h.state_mut().layer_panel.toggle();
    settle(&mut h);
    type_text(&mut h, "3");
    press(&mut h, egui::Key::Enter);
    let length = super::properties::edit::line_of(&h, id).length();
    assert!((length - 123.0).abs() < 0.01, "{length}");
}

/// 何も選んでいなければ、作図中に「変更できません」とは言わない。選んでいれば言う。
#[test]
fn the_busy_note_appears_only_when_something_is_chosen() {
    let mut h = app();
    run(&mut h, "PROPERTIES");
    super::steady_view::draw(&mut h);
    run(&mut h, "LINE");
    assert!(h.query_by_label_contains("変更できません").is_none());
    press(&mut h, egui::Key::Escape);
    let id = h.state().doc.entities().ids().next().expect("線");
    h.state_mut().session.selection.insert(id);
    run(&mut h, "MOVE");
    assert!(h.query_by_label_contains("変更できません").is_some());
}

/// 線を 1 本選び、長さの欄に 123 と打ったところ。
fn typing_a_length(h: &mut Harness<'_, CadApp>) -> cad_core::EntityId {
    super::steady_view::draw(h);
    let id = h.state().doc.entities().ids().next().expect("線");
    h.state_mut().session.selection.insert(id);
    settle(h);
    super::properties::edit::click_field(h, "長さ");
    type_text(h, "123");
    id
}

fn length_is_123(h: &Harness<'_, CadApp>, id: cad_core::EntityId) -> bool {
    (super::properties::edit::line_of(h, id).length() - 123.0).abs() < 0.01
}

/// リボンの PROPERTIES で閉じても、打ちかけの値は確定する。
#[test]
fn closing_from_the_ribbon_finishes_what_was_being_typed() {
    let mut h = three_open(1);
    let id = typing_a_length(&mut h);
    super::press_ribbon(&mut h, "PROPERTIES");
    assert!(!h.state().properties_panel.is_open());
    assert!(length_is_123(&h, id));
}

/// 打ちかけのままレイヤパネルを押しても、値が確定してから、押したことが効く。
#[test]
fn pressing_the_layer_panel_finishes_what_was_being_typed() {
    let mut h = three_open(1);
    let id = typing_a_length(&mut h);
    let layers = h.state().doc.layers();
    let last = layers.by_name("L0").expect("レイヤ");
    let body = place(&h, Part::Layers).1;
    let checks = h.query_all_by_role(egui::accesskit::Role::CheckBox);
    let checks = checks.map(|n| n.rect().center());
    let check = checks
        .filter(|at| body.contains(*at))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("表示の欄");
    click(&mut h, check);
    assert!(length_is_123(&h, id));
    assert!(!h.state().doc.layers().get(last).expect("L0").visible);
}

/// 打ちかけのままコンポーネントの「配置」を押しても、値が確定してから INSERT が始まる。
#[test]
fn placing_a_component_finishes_what_was_being_typed() {
    use cad_core::command::DefineComponent;
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, Geometry, LayerId};

    let mut h = three_open(1);
    let line = Line::new(Point2::ORIGIN, Point2::new(20.0, 0.0));
    let leaf = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let define = DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, vec![leaf]);
    h.state_mut().doc.apply(Box::new(define)).expect("定義");
    let id = typing_a_length(&mut h);
    let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "配置");
    let at = button.rect().center();
    click(&mut h, at);
    assert!(length_is_123(&h, id));
    assert_eq!(h.state().session.prompt(), "挿入位置を指定:");
}

/// 式を打ちかけたままたたんでも、計算した値で確定する。
#[test]
fn folding_finishes_a_typed_expression() {
    let mut h = three_open(1);
    let id = typing_a_length(&mut h);
    type_text(&mut h, "*4-369");
    let header = place(&h, Part::Properties).0.center();
    click(&mut h, header);
    assert!(length_is_123(&h, id));
}

/// 読めない値を打ったままレイヤパネルを押す・たたむと、値が入らなかった理由を履歴に 1 行残す。
/// 計算できない式（Issue #135）も同じ。
#[test]
fn an_unreadable_value_leaves_its_reason_in_the_history() {
    let typed = [
        ("abc", "数値として"),
        ("/0", "0 で割れません"),
        ("*(1+2", "式が途中です"),
    ];
    for (fold, (text, why)) in [false, true]
        .into_iter()
        .flat_map(|fold| typed.map(|t| (fold, t)))
    {
        let mut h = three_open(1);
        let id = typing_a_length(&mut h);
        let before = super::properties::edit::line_of(&h, id).length();
        type_text(&mut h, text);
        let at = if fold {
            place(&h, Part::Properties).0.center()
        } else {
            let body = place(&h, Part::Layers).1;
            let checks = h.query_all_by_role(egui::accesskit::Role::CheckBox);
            let mut checks = checks.map(|n| n.rect().center());
            checks.find(|at| body.contains(*at)).expect("表示の欄")
        };
        click(&mut h, at);
        let lines = h.state().session.cmdline.history();
        let start = format!("打った値は入りませんでした: {why}");
        let told = lines.filter(|l| l.text.starts_with(&start));
        assert_eq!(told.count(), 1, "たたむ {fold} {text}");
        let after = super::properties::edit::line_of(&h, id).length();
        assert!(close_to_length(before, after));
    }
}

/// 文字の中身とパラメータの値も、入らなかった理由が履歴に残る。ほかのパネルを押すと、欄の下の理由は読む前に消える。
#[test]
fn an_empty_content_leaves_its_reason_in_the_history() {
    let mut h = three_open(1);
    for text in ["TEXT", "0,0", "居間", ""] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    let field = h.get_by_role(egui::accesskit::Role::MultilineTextInput);
    let at = field.rect().center();
    click(&mut h, at);
    press_all(&mut h);
    press(&mut h, egui::Key::Backspace);
    press_a_layer_box(&mut h);
    assert_eq!(told(&h, "文字の中身がありません"), 1);
}

/// パラメータ `幅`（900）を持つ配置を 1 つ選んだところ。返すのは `幅` の欄。
fn with_a_parameter() -> (Harness<'static, CadApp>, egui::Pos2) {
    let mut h = three_open(1);
    run(&mut h, "L");
    run(&mut h, "0,0");
    run(&mut h, "100,0");
    press(&mut h, egui::Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    for text in ["COMPONENT", "0,0", "部品", "PARAM", "部品", "幅", "900"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    let mut fields = h.query_all_by_role(egui::accesskit::Role::SpinButton);
    let field = fields.find(|n| n.value().is_some_and(|v| v.starts_with("900")));
    let at = field.expect("幅の欄").rect().center();
    drop(fields);
    (h, at)
}

#[test]
fn a_parameter_that_did_not_go_in_leaves_its_reason_in_the_history() {
    let (mut h, at) = with_a_parameter();
    click(&mut h, at);
    type_text(&mut h, "100/0");
    press_a_layer_box(&mut h);
    assert_eq!(told(&h, "0 で割れません"), 1);
}

/// 打ったままレイヤをロックしても、値が入ってからロックされる。
#[test]
fn locking_the_layer_waits_for_the_typed_parameter() {
    let (mut h, at) = with_a_parameter();
    click(&mut h, at);
    type_text(&mut h, "1200");
    let locks = h.query_all_by_label("🔓").map(|n| n.rect().center());
    let first = locks.min_by(|a, b| a.y.total_cmp(&b.y));
    click(&mut h, first.expect("ロックの欄"));
    let is_locked = |h: &Harness<'_, CadApp>| {
        let layer = h.state().doc.layers().get(cad_core::LayerId::ZERO);
        layer.is_some_and(|l| l.locked)
    };
    assert!(is_locked(&h), "前提");
    // 1 回目の取り消しで戻るのは、後から押したロック。
    h.state_mut().doc.undo().expect("戻せる");
    assert!(!is_locked(&h));
    let mut entities = h.state().doc.entities().iter();
    let width = entities.find_map(|(_, e)| match &e.geom {
        cad_core::Geometry::Instance(placed) => placed.overrides.get("幅").cloned(),
        _ => None,
    });
    assert_eq!(width, Some(cad_core::expr::Value::Number(1200.0)));
}

fn press_all(h: &mut Harness<'_, CadApp>) {
    let all = egui::Modifiers::CTRL.plus(egui::Modifiers::COMMAND);
    h.key_press_modifiers(all, egui::Key::A);
    settle(h);
}

/// レイヤパネルの、表示の欄を押す。
fn press_a_layer_box(h: &mut Harness<'_, CadApp>) {
    let body = place(h, Part::Layers).1;
    let checks = h.query_all_by_role(egui::accesskit::Role::CheckBox);
    let mut checks = checks.map(|n| n.rect().center());
    let at = checks.find(|at| body.contains(*at)).expect("表示の欄");
    drop(checks);
    click(h, at);
}

fn told(h: &Harness<'_, CadApp>, why: &str) -> usize {
    let start = format!("打った値は入りませんでした: {why}");
    let lines = h.state().session.cmdline.history();
    lines.filter(|l| l.text.starts_with(&start)).count()
}

fn close_to_length(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

/// たたんだ見出しは、押した所に残る。同じ所をもう一度押すと開く。余りは列の下に空く。
#[test]
fn a_folded_header_stays_under_the_pointer() {
    for layers in [1, 40] {
        for part in Part::ALL {
            let mut h = three_open(layers);
            let before = place(&h, part).0;
            click(&mut h, before.center());
            assert!(h.state().side.is_folded(part));
            assert_eq!(place(&h, part).0, before, "{layers} 枚 {part:?}");
            click(&mut h, before.center());
            assert!(!h.state().side.is_folded(part));
            assert_eq!(place(&h, part).0, before, "{layers} 枚 {part:?}");
        }
    }
    // 中身が少なければ、ポインタが離れても下の端まで飛ばない。
    let mut h = three_open(1);
    let before = place(&h, Part::Properties).0;
    click(&mut h, before.center());
    hover(&mut h, egui::pos2(200.0, 300.0));
    settle(&mut h);
    assert_eq!(place(&h, Part::Properties).0, before);
}

/// 図面を入れ替えたら、前の図面の中身に合わせた高さは残さない。
#[test]
fn a_new_drawing_measures_the_panels_again() {
    let mut h = three_open(60);
    let tall = body_height(&h, Part::Layers);
    super::file_dialog::ctrl(&mut h, egui::Key::N);
    settle(&mut h);
    if h.state().doc.layers().len() > 1 {
        // 未保存の確認が出た。
        h.get_by_label_contains("保存しない").click();
        settle(&mut h);
    }
    assert_eq!(h.state().doc.layers().len(), 1, "前提: 新しい図面");
    assert!(body_height(&h, Part::Layers) < tall - 50.0);
}
