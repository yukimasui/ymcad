//! リボンのボタンのメニュー（Issue #159、ADR-0091）。

use egui_kittest::kittest::Queryable as _;

use super::redo_ids::run;
use super::*;
use crate::ribbon::layout::{MenuItem, MENUS, TABS};
use crate::ribbon::menu_label;
use crate::session::step_back_tests::state;

/// ホームが全部見えるアプリ。
fn wide() -> Harness<'static, CadApp> {
    let mut h = app();
    h.set_size(egui::vec2(1280.0, SCREEN.y));
    settle(&mut h);
    h
}

fn is_open(h: &Harness<'_, CadApp>) -> bool {
    egui::Popup::is_any_open(&h.ctx)
}

/// `name` のボタンのメニューを ▾ で開く。
fn open_menu(h: &mut Harness<'_, CadApp>, name: &str) {
    let at = h
        .get_by_role_and_label(egui::accesskit::Role::Button, &menu_label(name))
        .rect();
    click(h, at.center());
    settle(h);
    assert!(is_open(h), "{name}");
}

fn pick(h: &mut Harness<'_, CadApp>, label: &str) {
    let at = h.get_by_label_contains(label).rect().center();
    click(h, at);
    settle(h);
}

fn right_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    hover(h, pos);
    for pressed in [true, false] {
        frame(
            h,
            [egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    settle(h);
}

fn button_center(h: &Harness<'_, CadApp>, name: &str) -> egui::Pos2 {
    let button = ribbon_buttons(h).into_iter().find(|b| b.name == name);
    button.expect(name).rect.center()
}

/// 状態と、履歴に残った入力。
fn after(h: &Harness<'_, CadApp>) -> (Vec<String>, Vec<String>) {
    let app = h.state();
    (state(&app.session, &app.doc), input_lines(h))
}

/// **メニューのどの行も、同じ字を打つのと同じになる。** 1280 px では、横に送らずにどれも開ける。
#[test]
fn every_menu_item_is_the_same_as_typing_it() {
    for menu in MENUS {
        for item in menu.items {
            let (label, typed) = match *item {
                MenuItem::Command { name, label } => (label, vec![name]),
                MenuItem::Way {
                    command,
                    label,
                    key,
                } => (label, vec![command, key]),
            };
            // 続ける円弧のために、線を 1 本引いておく。
            let start = || {
                let mut h = wide();
                run(&mut h, "LINE");
                click(&mut h, P1);
                click(&mut h, P2);
                press(&mut h, egui::Key::Enter);
                // 図形を選ぶ段階が先にあると、字はその後で打つ（`a_way_waits_for_the_selection`）。
                if matches!(
                    item,
                    MenuItem::Way {
                        command: "ARRAY",
                        ..
                    }
                ) {
                    run(&mut h, "SELECTALL");
                }
                h
            };
            let mut by_menu = start();
            open_menu(&mut by_menu, menu.button);
            pick(&mut by_menu, label);
            assert!(!is_open(&by_menu), "{label}: 選んだら閉じる");

            let mut by_keys = start();
            for text in typed {
                type_text(&mut by_keys, text);
                press(&mut by_keys, egui::Key::Enter);
            }
            settle(&mut by_keys);
            assert_eq!(after(&by_menu), after(&by_keys), "{} {label}", menu.button);
            assert!(by_menu.state().session.has_active_tool(), "{label}: 始まる");
        }
    }
}

/// ▾ はボタンの中にあり、ボタンのまん中を押せば、今までどおりそのコマンドが始まる。
#[test]
fn the_button_itself_still_starts_its_command() {
    let mut h = wide();
    let menus = h.state().ribbon.probe().menus.clone();
    assert_eq!(menus.len(), MENUS.len());
    for (name, arrow) in menus {
        let button = ribbon_buttons(&h).into_iter().find(|b| b.name == name);
        let button = button.expect(name).rect;
        assert!(button.contains_rect(arrow), "{name}");
        assert!(!arrow.contains(button.center()), "{name}");
        press_ribbon(&mut h, name);
        assert!(!is_open(&h), "{name}");
        assert_eq!(input_lines(&h).last(), Some(&format!("> {name}")));
        press(&mut h, egui::Key::Escape);
    }
}

/// ボタンの右クリックでも開く。`Esc` は閉じるだけで、描きかけのコマンドは続く。
#[test]
fn a_right_click_opens_the_menu_and_escape_only_closes_it() {
    let mut h = wide();
    run(&mut h, "LINE");
    click(&mut h, P1);
    let at = button_center(&h, "CIRCLE");
    right_click(&mut h, at);
    assert!(is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    press(&mut h, egui::Key::Escape);
    settle(&mut h);
    assert!(!is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    // メニューの無いボタンでは、何も起きない。
    let at = button_center(&h, "XLINE");
    right_click(&mut h, at);
    assert!(!is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

/// 変換中は、選んでも何も始まらず、変換も続く。
#[test]
fn nothing_starts_while_composing() {
    let mut h = wide();
    run(&mut h, "LINE");
    click(&mut h, P1);
    frame(&mut h, [preedit("あ")]);
    settle(&mut h);
    let before = after(&h);
    open_menu(&mut h, "CIRCLE");
    pick(&mut h, "3 点");
    assert_eq!(after(&h), before);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

/// 幅 800 px でも、送れば全部のメニューが開ける。
#[test]
fn every_menu_can_be_opened_on_a_narrow_screen() {
    let mut h = app();
    h.set_size(egui::vec2(800.0, 600.0));
    settle(&mut h);
    let mut opened = std::collections::BTreeSet::new();
    for _ in 0..4 {
        let probe = h.state().ribbon.probe().clone();
        let hints = probe.hints.map(|r| r.expect("送れる"));
        for (name, arrow) in probe.menus {
            let is_free = hints[0].right() <= arrow.left() && arrow.right() <= hints[1].left();
            if is_free {
                open_menu(&mut h, name);
                opened.insert(name);
                press(&mut h, egui::Key::Escape);
                settle(&mut h);
            }
        }
        click(&mut h, hints[1].center());
        settle(&mut h);
    }
    assert_eq!(opened.len(), MENUS.len(), "{opened:?}");
}

/// メニューの中のコマンドを実行している間、別のタブでは、そのボタンのタブに印が付く。
#[test]
fn a_command_from_a_menu_marks_its_tab() {
    let mut h = wide();
    run(&mut h, "POLYGON");
    press_tab(&mut h, TABS[1].title);
    assert_eq!(marked_tabs(&h), [TABS[0].title]);
}

/// 100,150 → 150,200 → 200,150 と、時計回りに描いた円弧。
fn clockwise_arc() -> Harness<'static, CadApp> {
    let mut h = wide();
    for text in ["ARC", "100,150", "150,200", "200,150"] {
        run(&mut h, text);
    }
    h
}

fn at(h: &Harness<'_, CadApp>, x: f64, y: f64) -> egui::Pos2 {
    h.state().viewport.model_to_screen(Point2::new(x, y))
}

fn last_arc(h: &Harness<'_, CadApp>) -> cad_core::geom::Arc {
    let shapes = h.state().doc.entities().iter();
    let arcs = shapes.filter_map(|(_, e)| match &e.geom {
        cad_core::Geometry::Arc(a) => Some(*a),
        _ => None,
    });
    arcs.last().expect("円弧")
}

/// ▾ と画面下のボタンの、両方の続け方。
const CONTINUES: [fn(&mut Harness<'_, CadApp>); 2] = [
    |h| {
        open_menu(h, "ARC");
        pick(h, "直前の線から続ける");
    },
    |h| {
        run(h, "ARC");
        let button =
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Enter で直前の線から続ける");
        let at = button.rect().center();
        click(h, at);
    },
];

/// **時計回りに描いた円弧も、ボタンで続けると、描き終わった端から続く。**
#[test]
fn a_clockwise_arc_continues_from_where_it_ended() {
    let mut over = 0;
    for start in CONTINUES {
        let mut h = clockwise_arc();
        start(&mut h);
        // メニューが閉じた所は図面の上でも、指した所ではない。わずかに震えても同じ。
        let rest = h.ctx.input(|i| i.pointer.latest_pos()).expect("ある");
        over += usize::from(h.state().cursor_model.is_some());
        for by in [0.0, 3.0] {
            hover(&mut h, rest + egui::vec2(-by, 0.0));
            let from = h.state().session.last_point().expect("続ける段階");
            assert!(from.dist(Point2::new(200.0, 150.0)) < 0.01, "{from:?}");
        }
        let mut typed = clockwise_arc();
        start(&mut typed);
        run(&mut typed, "@40,0");
        let ends = [last_arc(&typed).start_point(), last_arc(&typed).end_point()];
        for x in [200.0, 240.0] {
            let end = Point2::new(x, 150.0);
            assert!(ends.iter().any(|e| e.dist(end) < 0.01), "{ends:?}");
        }
        let to = at(&h, 260.0, 150.0);
        click(&mut h, to);
        let arc = last_arc(&h);
        let center = Point2::new(230.0, 150.0);
        assert!(arc.center.dist(center) < 1.0, "{arc:?}");
        assert!((arc.radius - 30.0).abs() < 1.0, "{arc:?}");
    }
    assert_eq!(over, 1, "前提: メニューは図面に重なる");
}

/// ボタンで始めた後は、カーソルに近い端へ替わる。値を打っている間と、図面の上の `Enter` では替わらない。
#[test]
fn the_end_to_continue_from_follows_the_cursor() {
    let from = |h: &Harness<'_, CadApp>| h.state().session.last_point().expect("続ける段階").x;
    for start in CONTINUES {
        let mut h = clockwise_arc();
        start(&mut h);
        let (left, right) = (at(&h, 60.0, 150.0), at(&h, 260.0, 150.0));
        hover(&mut h, left);
        assert!((from(&h) - 100.0).abs() < 0.01);
        hover(&mut h, right);
        assert!((from(&h) - 200.0).abs() < 0.01);
        type_text(&mut h, "50");
        hover(&mut h, left);
        assert!((from(&h) - 200.0).abs() < 0.01, "打った値を捨てない");
        assert_eq!(h.state().session.cmdline.input(), "50");
    }
    let mut h = clockwise_arc();
    let (left, right) = (at(&h, 60.0, 150.0), at(&h, 260.0, 150.0));
    run(&mut h, "ARC");
    hover(&mut h, left);
    press(&mut h, egui::Key::Enter);
    hover(&mut h, right);
    assert!((from(&h) - 100.0).abs() < 0.01, "選んだ端のまま");
}

/// ボタンの説明にメニューの中身が出て、▾ へ移ると、▾ の説明に替わる。
#[test]
fn the_tooltip_tells_what_is_in_the_menu() {
    let mut h = wide();
    let shown = |h: &Harness<'_, CadApp>, text: &str| h.query_all_by_label_contains(text).count();
    let center = button_center(&h, "TRIM");
    hover(&mut h, center);
    h.run_steps(60);
    assert_eq!(shown(&h, "打つ: TR"), 1);
    assert_eq!(shown(&h, "右クリック: 2 点の間を消す（BREAK）"), 1);
    let menus = &h.state().ribbon.probe().menus;
    let arrow = menus.iter().find(|(name, _)| *name == "TRIM");
    let arrow = arrow.expect("▾").1.center();
    hover(&mut h, arrow);
    h.run_steps(60);
    assert_eq!(shown(&h, "打つ: TR"), 0, "ボタンの説明は消える");
    assert_eq!(shown(&h, "ボタンの右クリックでも開く"), 1);
}

/// 「円形に並べる」は、図形を選んでいなければ、選び終えてから円形になる。ふつうの ARRAY は縦横のまま。
#[test]
fn a_way_waits_for_the_selection() {
    let mut h = clockwise_arc();
    for _ in 0..2 {
        open_menu(&mut h, "COPY");
        pick(&mut h, "円形に並べる");
        assert_eq!(h.state().session.active_command(), Some("ARRAY"));
        assert!(!h.state().session.prompt().contains("中心"), "選ぶ段階");
        run(&mut h, "ALL");
        press(&mut h, egui::Key::Enter);
        settle(&mut h);
        let prompt = h.state().session.prompt();
        assert!(prompt.contains("中心"), "{prompt}");
        for text in ["0,0", "2"] {
            run(&mut h, text);
        }
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);
        assert_eq!(h.state().session.active_command(), None);
    }
    run(&mut h, "ARRAY");
    run(&mut h, "ALL");
    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.prompt().contains("中心"), "縦横から");
    press(&mut h, egui::Key::Escape);
    // 途中でやめた始め方は、ふつうに始めたときには残らない。
    open_menu(&mut h, "CIRCLE");
    pick(&mut h, "3 点");
    press(&mut h, egui::Key::Escape);
    run(&mut h, "CIRCLE");
    assert!(h.state().session.prompt().contains("中心"));
}

/// 続けた円弧を取り消すと、前の円弧の描き終わった端から続く。
#[test]
fn an_undone_arc_does_not_decide_where_to_continue() {
    for start in CONTINUES {
        let mut h = clockwise_arc();
        start(&mut h);
        run(&mut h, "260,150");
        run(&mut h, "U");
        assert_eq!(h.state().doc.entities().len(), 1);
        start(&mut h);
        let from = h.state().session.last_point().expect("続ける段階");
        assert!(from.dist(Point2::new(200.0, 150.0)) < 0.01, "{from:?}");
    }
}
