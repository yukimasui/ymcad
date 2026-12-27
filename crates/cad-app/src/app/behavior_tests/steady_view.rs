//! 画面の上の図が、作図の外の都合で動かないこと。履歴の高さと、長い知らせの札（Issue #121、ADR-0059）。

use std::path::{Path, PathBuf};

use cad_core::geom::Point2;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::ctrl;
use super::open_file::open;
use super::redo_ids::run;
use super::{app, app_with_dynamic, click, frame, hover, lines, press, settle, CadApp, P1, P2};
use crate::cmdline::history::{DEFAULT_ROWS, NOTICE_GOES_ON};
use crate::test_util::TempDir;

/// 図面の上の決まった点の、画面での位置。
fn spots(h: &Harness<'_, CadApp>) -> [egui::Pos2; 3] {
    [(0.0, 0.0), (123.0, 45.0), (-300.0, 200.0)]
        .map(|(x, y)| h.state().viewport.model_to_screen(Point2::new(x, y)))
}

fn assert_still(h: &Harness<'_, CadApp>, before: [egui::Pos2; 3], after: &str) {
    for (was, now) in before.iter().zip(spots(h)) {
        assert!(
            was.distance(now) < 0.01,
            "{after}: 図が {was:?} から {now:?} へ動いた"
        );
    }
}

fn canvas(h: &Harness<'_, CadApp>) -> egui::Rect {
    h.state().viewport.rect()
}

/// P1 から P2 への線分を引く。
pub(super) fn draw(h: &mut Harness<'_, CadApp>) {
    run(h, "LINE");
    click(h, P1);
    click(h, P2);
    press(h, egui::Key::Escape);
    assert_eq!(lines(h).len(), 1, "前提");
}

/// パネルの開け閉め・履歴・リボンのタブ・動的入力の切り替え・ウィンドウの大きさのどれでも、図は動かない。
#[test]
fn nothing_around_the_canvas_moves_the_picture() {
    let mut h = app();
    draw(&mut h);
    let before = spots(&h);

    for name in ["LAYER", "COMPONENTS", "PROPERTIES"] {
        let was = canvas(&h);
        run(&mut h, name);
        assert_ne!(canvas(&h), was, "前提: {name} で作図領域が変わる");
        assert_still(&h, before, name);
        run(&mut h, name);
        assert_still(&h, before, "閉じた");
    }
    for _ in 0..12 {
        run(&mut h, "NANIKA");
        assert_still(&h, before, "履歴が増えた");
    }
    for tab in ["表示・ファイル", "ホーム"] {
        h.get_by_label(tab).click();
        settle(&mut h);
        assert_still(&h, before, tab);
    }
    // 動的入力がオフの間は、候補が画面下に出て作図領域が縮む。
    press(&mut h, egui::Key::F12);
    assert_still(&h, before, "F12");
    let was = canvas(&h);
    super::type_text(&mut h, "L");
    assert!(canvas(&h).height() < was.height(), "前提: 候補のぶん縮んだ");
    assert_still(&h, before, "候補が出た");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    assert_still(&h, before, "候補が閉じた");

    for size in [(800.0, 600.0), (1920.0, 1080.0), (1280.0, 800.0)] {
        h.set_size(egui::vec2(size.0, size.1));
        settle(&mut h);
        assert_still(&h, before, "ウィンドウの大きさ");
    }
}

/// 同じ所を何度クリックしても、同じ線が選ばれる。
#[test]
fn clicking_the_same_place_again_never_misses() {
    let mut h = app();
    draw(&mut h);
    let on_line = P1 + (P2 - P1) * 0.3;
    for nth in 0..8 {
        click(&mut h, on_line);
        assert_eq!(h.state().session.selection.len(), 1, "{nth} 回目");
        press(&mut h, egui::Key::Escape);
        run(&mut h, "NANIKA");
        press(&mut h, egui::Key::F8);
        if nth % 3 == 0 {
            run(&mut h, "LAYER");
        }
    }
}

/// 点を狙っている間にパネルが開いても、入る点はカーソルの下のまま。
#[test]
fn a_panel_opening_mid_command_does_not_shift_the_point() {
    let mut h = app();
    run(&mut h, "LINE");
    click(&mut h, P1);
    hover(&mut h, P2);
    let aimed = h.state().viewport.screen_to_model(P2);
    ctrl(&mut h, egui::Key::Num1);
    click(&mut h, P2);
    press(&mut h, egui::Key::Escape);
    let drawn = lines(&h)[0];
    let off = h.state().viewport.model_len_to_px(drawn.b.dist(aimed));
    assert!(off < 0.01, "{off}px ずれた");
}

/// 履歴は起動したときから既定の行数で、行が増えても・動的入力を切り替えても高さが変わらず、
/// 行の途中で切れない。
#[test]
fn the_history_keeps_its_height_in_whole_rows() {
    let mut h = app();
    let start = canvas(&h);
    for _ in 0..20 {
        let (rect, pitch) = h.state().session.cmdline.history_drawn();
        let rows = rect.height() / pitch;
        assert!((rows - f32::from(DEFAULT_ROWS)).abs() < 0.001, "{rows} 行");
        assert_eq!(canvas(&h), start);
        run(&mut h, "NANIKA");
    }
    // いちばん下の行は、下端にそろって全部見えている。
    let (rect, pitch) = h.state().session.cmdline.history_drawn();
    let bottom = h
        .get_all_by_label_contains("NANIKA")
        .map(|n| n.rect())
        .max_by(|a, b| a.bottom().total_cmp(&b.bottom()))
        .expect("最後の行");
    assert!(
        (bottom.bottom() - rect.bottom()).abs() < 0.6,
        "{bottom:?} / {rect:?}"
    );
    assert!((bottom.height() - pitch).abs() < 0.6, "{bottom:?}");
    press(&mut h, egui::Key::F12);
    assert_eq!(canvas(&h), start, "動的入力がオフでも同じ高さ");
}

/// 上に続きがあるときだけ、その行数が出る。高さは変わらない。
#[test]
fn the_history_tells_how_many_rows_are_above() {
    let mut h = app();
    let start = canvas(&h);
    assert!(h.query_by_label_contains("↑ あと").is_none());
    for i in 0..9 {
        h.state_mut().session.cmdline.info(format!("{i} 行目"));
    }
    settle(&mut h);
    // 起動の案内と合わせて 10 行。
    let mark = h.get_by_label("↑ あと 7 行  F2").rect();
    let (rect, pitch) = h.state().session.cmdline.history_drawn();
    assert!(rect.contains_rect(mark), "{mark:?} / {rect:?}");
    assert!(mark.height() <= pitch);
    assert_eq!(canvas(&h), start);
}

/// 履歴の上の境目を、`dy` だけドラッグする。
fn drag_edge(h: &mut Harness<'_, CadApp>, dy: f32) {
    let (rect, _) = h.state().session.cmdline.history_drawn();
    let from = rect.center_top() - egui::vec2(0.0, 2.0);
    let to = from + egui::vec2(0.0, dy);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    hover(h, from);
    frame(h, [button(from, true)]);
    for part in [0.3, 0.7, 1.0] {
        frame(h, [egui::Event::PointerMoved(from + (to - from) * part)]);
    }
    frame(h, [button(to, false)]);
    settle(h);
}

/// 境目のドラッグで行数が変わり、設定に残る。図は動かない。戻せば元の高さになる。
#[test]
fn dragging_the_edge_changes_the_rows_and_is_remembered() {
    let mut h = app();
    draw(&mut h);
    let before = spots(&h);
    let start = canvas(&h);
    let (_, pitch) = h.state().session.cmdline.history_drawn();

    drag_edge(&mut h, -4.0 * pitch);
    let settings = h.state().current_settings();
    assert_eq!(settings.history_rows, DEFAULT_ROWS + 4);
    let lost = start.height() - canvas(&h).height();
    assert!((lost - 4.0 * pitch).abs() < 0.1, "{lost}px 縮んだ");
    assert_still(&h, before, "履歴を広げた");
    assert_eq!(lines(&h).len(), 1, "作図領域への操作にならない");

    let mut next = app();
    next.state_mut().apply_settings(&settings);
    settle(&mut next);
    assert_eq!(canvas(&next), canvas(&h), "次の起動でも同じ高さ");

    drag_edge(&mut h, 4.0 * pitch);
    assert_eq!(canvas(&h), start);
    drag_edge(&mut h, -2000.0);
    assert!(canvas(&h).height() > 100.0, "作図領域は残る");
    drag_edge(&mut h, 2000.0);
    assert_eq!(h.state().current_settings().history_rows, 1, "1 行は残る");
}

/// 低いウィンドウでは履歴を少なく見せるだけで、覚えている行数は変えない。
#[test]
fn a_small_window_does_not_forget_the_rows() {
    let mut h = app();
    h.state_mut().session.cmdline.set_history_rows(20);
    settle(&mut h);
    let wide = canvas(&h);
    h.set_size(egui::vec2(640.0, 480.0));
    settle(&mut h);
    assert!(canvas(&h).height() > 100.0, "{:?}", canvas(&h));
    // 境目を押しただけでも変えない。
    drag_edge(&mut h, 0.0);
    drag_edge(&mut h, 2.0);
    assert_eq!(h.state().current_settings().history_rows, 20);
    h.set_size(super::SCREEN);
    settle(&mut h);
    assert_eq!(canvas(&h), wide);
}

/// 開くと何行もの注意が出る DXF。
fn noisy_dxf(dir: &TempDir) -> PathBuf {
    let path = dir.join("noisy.dxf");
    let mut text = String::from("0\nSECTION\n2\nENTITIES\n");
    text.push_str("0\nLINE\n8\n0\n10\n0\n20\n0\n11\n100\n21\n50\n");
    for kind in ["HATCH", "IMAGE", "WIPEOUT", "VIEWPORT", "ACAD_PROXY_ENTITY"] {
        text.push_str(&format!("0\n{kind}\n8\n0\n"));
    }
    text.push_str("0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n-5\n");
    text.push_str("0\nLINE\n8\n0\n60\n1\n10\n0\n20\n0\n11\n9\n21\n9\n");
    text.push_str("0\nENDSEC\n0\nEOF\n");
    std::fs::write(&path, text).expect("書ける");
    path
}

fn notice(h: &Harness<'_, CadApp>) -> Option<egui::Rect> {
    h.state().session.cmdline.notice_rect()
}

fn open_noisy(path: &Path) -> Harness<'static, CadApp> {
    let mut h = app();
    open(&mut h, path);
    h.run_steps(4);
    h
}

/// 履歴に収まらない知らせは、作図領域に重ねた札で全部見せる。作図領域の大きさは変えない。
#[test]
fn a_long_notice_is_shown_whole_over_the_canvas() {
    let dir = TempDir::new("notice");
    let path = noisy_dxf(&dir);
    let start = canvas(&app());
    let mut h = open_noisy(&path);
    let card = notice(&h).expect("札が出る");
    assert!(canvas(&h).contains_rect(card), "{card:?}");
    assert_eq!(canvas(&h), start);
    let warning = h
        .get_all_by_label_contains("注意: ")
        .map(|n| n.rect())
        .find(|r| card.contains_rect(*r));
    assert!(warning.is_some(), "注意の頭から見える");
    let greeting = h
        .get_all_by_label_contains("ymcad — コマンド名")
        .filter(|n| card.contains_rect(n.rect()));
    assert_eq!(greeting.count(), 0, "起動の案内は混ぜない");

    // 読みながら見る所を変えても閉じない。何か打てば閉じる。
    hover(&mut h, P1);
    frame(
        &mut h,
        [egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    settle(&mut h);
    let button = |pressed| egui::Event::PointerButton {
        pos: P1,
        button: egui::PointerButton::Middle,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut h, [button(true)]);
    let to = P1 + egui::vec2(40.0, 20.0);
    frame(&mut h, [egui::Event::PointerMoved(to)]);
    frame(&mut h, [button(false)]);
    frame(&mut h, super::key(egui::Key::ShiftLeft));
    settle(&mut h);
    assert!(notice(&h).is_some());
    run(&mut h, "LINE");
    assert_eq!(notice(&h), None);
}

/// 札にも入り切らないほど長ければ、頭から見せて、続きがあると言う。前の札を下まで読んでいても同じ。
#[test]
fn a_notice_too_long_for_the_card_starts_from_the_top() {
    let mut h = app();
    draw(&mut h);
    for round in 0..2 {
        press(&mut h, egui::Key::Escape);
        for i in 0..80 {
            h.state_mut()
                .session
                .cmdline
                .warn(format!("{round} 回目の {i} 行目"));
        }
        h.run_steps(4);
        let card = notice(&h).expect("札が出る");
        let shown = |h: &Harness<'_, CadApp>, i: usize| {
            let label = format!("{round} 回目の {i} 行目");
            let mut found = h.query_all_by_label(&label).map(|n| n.rect());
            found.any(|r| card.contains_rect(r))
        };
        let goes_on = |h: &Harness<'_, CadApp>| {
            let mut notes = h.query_all_by_label_contains(NOTICE_GOES_ON);
            notes.next().is_some()
        };
        assert!(shown(&h, 0), "{round}: 頭が見える");
        assert!(goes_on(&h) && !shown(&h, 79), "{round}");
        hover(&mut h, card.center());
        for _ in 0..20 {
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -20.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut h, [wheel]);
        }
        h.run_steps(20);
        assert!(shown(&h, 79) && !goes_on(&h), "{round}: 下まで読める");
    }
}

/// 札の上のクリックは、札を閉じるだけ。札の外のクリックは、閉じながらそのまま効く。
#[test]
fn clicking_the_notice_only_closes_it() {
    let dir = TempDir::new("notice_click");
    let path = noisy_dxf(&dir);

    let mut h = open_noisy(&path);
    let card = notice(&h).expect("札が出る");
    // 札の下に線があっても選ばない。
    let line = lines(&h)[0];
    let on = h.state().viewport.model_to_screen(line.a);
    let away = card.center() - on;
    h.state_mut().viewport.pan_px(away);
    settle(&mut h);
    click(&mut h, card.center());
    assert_eq!(notice(&h), None);
    assert!(h.state().session.selection.is_empty());
    click(&mut h, card.center());
    assert_eq!(h.state().session.selection.len(), 1, "2 回目は図面に届く");

    let mut h = open_noisy(&path);
    let line = lines(&h)[0];
    let on = h.state().viewport.model_to_screen(line.b);
    assert!(!notice(&h).expect("札が出る").contains(on), "前提");
    click(&mut h, on);
    assert_eq!(notice(&h), None);
    assert_eq!(h.state().session.selection.len(), 1);
}

/// 履歴に収まる知らせでは出ない。履歴を広げていれば、長い知らせでも出ない。履歴を 1 行にしていても、
/// 既定の行数に収まる知らせでは出ない。
#[test]
fn a_notice_that_fits_the_history_needs_no_card() {
    let mut h = app();
    for _ in 0..6 {
        run(&mut h, "NANIKA");
        assert_eq!(notice(&h), None, "1 行ずつなら、続いても出ない");
    }
    let dir = TempDir::new("notice_fits");
    let path = noisy_dxf(&dir);
    let mut h = app();
    h.state_mut().session.cmdline.set_history_rows(15);
    open(&mut h, &path);
    assert_eq!(notice(&h), None);

    let mut h = app();
    h.state_mut().session.cmdline.set_history_rows(1);
    press(&mut h, egui::Key::Escape);
    h.state_mut().session.cmdline.info("1 行目\n  2 行目");
    settle(&mut h);
    assert_eq!(notice(&h), None);
}

/// 画面下に候補が出たり閉じたりする間に ZOOM E を頼んでも、図は真ん中にある。
#[test]
fn zoom_extents_ends_centered_in_both_input_modes() {
    for on in [true, false] {
        let mut h = app_with_dynamic(on);
        draw(&mut h);
        h.state_mut().viewport.pan_px(egui::vec2(200.0, 90.0));
        run(&mut h, "Z");
        run(&mut h, "E");
        let view = &h.state().viewport;
        let middle = view.model_to_screen(h.state().doc.bbox().center());
        let off = middle.distance(view.rect().center());
        assert!(off < 1.0, "動的入力 {on}: {off}px ずれた");
    }
}

/// 起動した直後に大きさが変わっても（後から効く最大化など）、既定の図面範囲が真ん中に見える。
#[test]
fn the_first_view_is_centered_when_the_window_grows_late() {
    let mut h = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(1)
        .build_eframe(|_cc| CadApp::new(None));
    let limits = crate::app::default_drawing_limits();
    h.step();
    h.set_size(egui::vec2(1920.0, 1080.0));
    settle(&mut h);
    let view = &h.state().viewport;
    let off = view
        .model_to_screen(limits.center())
        .distance(view.rect().center());
    assert!(off < 1.0, "{off}px ずれた");
}

/// `F2` で履歴を全部見る。もう一度 `F2` か `Esc` で戻り、図も、決めた行数も、実行中のコマンドも変わらない。
#[test]
fn f2_shows_the_whole_history_over_the_canvas() {
    let mut h = app();
    draw(&mut h);
    for i in 0..60 {
        h.state_mut().session.cmdline.info(format!("{i} 行目"));
    }
    run(&mut h, "LINE");
    let (before, area) = (spots(&h), canvas(&h));
    let rows = h.state().session.cmdline.history_rows();
    let prompt = h.state().session.prompt();
    let full = |h: &Harness<'_, CadApp>| h.state().session.cmdline.full_history_rect();
    for close in [egui::Key::F2, egui::Key::Escape] {
        press(&mut h, egui::Key::F2);
        let rect = full(&h).expect("全部見える");
        assert!(area.contains_rect(rect), "{rect:?}");
        assert!(h.state().session.cmdline.notice_rect().is_none());
        assert!(h.query_all_by_label("> LINE").count() >= 1);

        // 上のクリックもホイールも、図面には届かない。
        let scale = h.state().viewport.scale();
        click(&mut h, rect.center());
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 3.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut h, [wheel]);
        settle(&mut h);
        assert!(h.state().viewport.scale() == scale, "拡大されない");
        assert_eq!(h.state().session.prompt(), prompt, "点は置かれない");

        press(&mut h, close);
        assert_eq!(full(&h), None, "{close:?} で閉じる");
        assert_eq!(h.state().session.active_command(), Some("LINE"));
        assert_still(&h, before, "閉じた");
        assert_eq!(canvas(&h), area);
        assert_eq!(h.state().session.cmdline.history_rows(), rows);
    }
    press(&mut h, egui::Key::Escape);
    assert_eq!(
        h.state().session.active_command(),
        None,
        "閉じていれば、いつもの Esc"
    );
}

/// `F2` を開いたままコマンドを始めたら、履歴は閉じて、クリックがそのまま図面に届く。
#[test]
fn starting_a_command_closes_the_whole_history() {
    let mut h = app();
    for i in 0..60 {
        h.state_mut().session.cmdline.info(format!("{i} 行目"));
    }
    press(&mut h, egui::Key::F2);
    let full = |h: &Harness<'_, CadApp>| h.state().session.cmdline.full_history_rect();
    assert!(full(&h).expect("前提").contains(P1));
    draw(&mut h);
    assert_eq!(full(&h), None);
}
