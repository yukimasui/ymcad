//! 見たい所へ寄る・戻る（ZOOM・PAN・中ボタンのダブルクリック。Issue #119、ADR-0083）。

use cad_core::geom::{Aabb, Point2};
use egui::PointerButton::{Middle, Primary};
use egui_kittest::Harness;

use super::context_menu::drag;
use super::open_file::open;
use super::redo_ids::run;
use super::{app, click, frame, hover, lines, model, press, settle, CadApp, LineKind, P1, P2};
use crate::test_util::TempDir;

/// いま見えている範囲。
fn seen(h: &Harness<'_, CadApp>) -> Aabb {
    h.state().viewport.visible_model_rect()
}

fn same(a: Aabb, b: Aabb) -> bool {
    let px = a.width() / 1280.0;
    a.min.dist(b.min) < px && a.max.dist(b.max) < px
}

/// 囲んだ範囲が、はみ出さずに画面いっぱいに見えているか。
fn assert_fills(h: &Harness<'_, CadApp>, window: Aabb) {
    let vp = &h.state().viewport;
    let (a, b) = (
        vp.model_to_screen(window.min),
        vp.model_to_screen(window.max),
    );
    let shown = egui::Rect::from_two_pos(a, b);
    let canvas = vp.rect();
    assert!(
        canvas.expand(1.0).contains_rect(shown),
        "{shown:?} が {canvas:?} からはみ出す"
    );
    let off = shown.center().distance(canvas.center());
    assert!(off < 1.0, "{off}px ずれた");
    let filled = (shown.width() / canvas.width()).max(shown.height() / canvas.height());
    assert!(filled > 0.99, "画面の {filled} しか使っていない");
}

fn wheel(h: &mut Harness<'_, CadApp>, notches: f32) {
    frame(
        h,
        [egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, notches),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }],
    );
}

/// 中ボタンを 1 フレームの中で押して離す。
fn middle_click(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: Middle,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        h,
        [egui::Event::PointerMoved(pos), button(true), button(false)],
    );
}

fn said(h: &Harness<'_, CadApp>, text: &str) -> bool {
    let mut lines = h.state().session.cmdline.history();
    lines.any(|l| l.text.contains(text))
}

pub(super) fn draw_line(h: &mut Harness<'_, CadApp>, ends: [&str; 2]) {
    run(h, "LINE");
    run(h, ends[0]);
    run(h, ends[1]);
    press(h, egui::Key::Escape);
}

/// `Z` のあと 2 点をクリックすると、囲んだ範囲が画面いっぱいに出る。角の順番は問わない。
#[test]
fn two_clicks_after_z_fill_the_screen_with_the_window() {
    for (a, b) in [(P1, P2), (P2, P1)] {
        let mut h = app();
        let window = Aabb::from_points([model(&h, a), model(&h, b)]);
        run(&mut h, "Z");
        click(&mut h, a);
        click(&mut h, b);
        assert!(!h.state().session.has_active_tool(), "1 回で終わる");
        assert_fills(&h, window);
    }
}

/// 押したまま引いても窓になる。図形の点のそばでも吸い付かず、直交でもつぶれない。
#[test]
fn a_drag_after_z_is_the_window_too() {
    let mut h = app();
    run(&mut h, "LINE");
    click(&mut h, P1);
    click(&mut h, P2);
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::F8);
    // 線の端から 3px と 4px の所。吸い付く近さ。
    let (from, to) = (P1 + egui::vec2(3.0, 2.0), P2 - egui::vec2(4.0, 2.0));
    let window = Aabb::from_points([model(&h, from), model(&h, to)]);
    run(&mut h, "Z");
    drag(&mut h, Primary, from, to);
    settle(&mut h);
    assert!(!h.state().session.has_active_tool());
    assert_fills(&h, window);
}

/// 同じ所を 2 回押しただけでは寄らない。理由を言って、もう一方の角を待ち続ける。
#[test]
fn a_window_too_small_to_mean_it_is_refused() {
    let mut h = app();
    let before = seen(&h);
    run(&mut h, "Z");
    click(&mut h, P1);
    click(&mut h, P1 + egui::vec2(2.0, 1.0));
    assert!(said(&h, "窓が小さすぎます"));
    assert!(same(seen(&h), before));
    let window = Aabb::from_points([model(&h, P1), model(&h, P2)]);
    click(&mut h, P2);
    assert_fills(&h, window);
}

/// `Z` → `P` で前の表示へ戻る。続けて何回か戻れて、尽きたらそう言う。
#[test]
fn z_p_goes_back_one_view_at_a_time() {
    let mut h = app();
    let first = seen(&h);
    run(&mut h, "Z");
    click(&mut h, P1);
    click(&mut h, P2);
    let second = seen(&h);
    // 目盛り 6 つぶんを続けて回しても 1 つ。
    hover(&mut h, P1);
    for _ in 0..6 {
        wheel(&mut h, 1.0);
    }
    settle(&mut h);
    let third = seen(&h);
    assert!(third.width() < second.width(), "前提: 寄った");
    drag(&mut h, Middle, P1, P1 + egui::vec2(80.0, 40.0));
    settle(&mut h);
    assert!(!same(seen(&h), third), "前提: 動いた");

    for (back_to, name) in [
        (third, "パンの前"),
        (second, "ホイールの前"),
        (first, "窓の前"),
    ] {
        run(&mut h, "Z");
        run(&mut h, "P");
        assert!(
            same(seen(&h), back_to),
            "{name}: {:?} {back_to:?}",
            seen(&h)
        );
    }
    run(&mut h, "Z");
    run(&mut h, "P");
    assert!(same(seen(&h), first));
    assert!(said(&h, "これより前の表示はありません"));
    let errors = h.state().session.cmdline.history();
    assert_eq!(errors.filter(|l| l.kind == LineKind::Error).count(), 0);
}

/// 中ボタンのダブルクリックで全体が見える。コマンドの途中でも使えて、続きをそのまま指せる。
/// 前の表示にも戻れる。
#[test]
fn a_middle_double_click_shows_everything_even_mid_command() {
    let mut h = app();
    draw_line(&mut h, ["-3000,0", "5000,1000"]);
    run(&mut h, "LINE");
    click(&mut h, P1);
    let before = seen(&h);
    middle_click(&mut h, P2);
    assert!(same(seen(&h), before), "1 回では変わらない");
    middle_click(&mut h, P2);
    settle(&mut h);
    assert!(seen(&h).contains_aabb(&h.state().doc.bbox()));
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    click(&mut h, P2);
    assert_eq!(lines(&h).len(), 2);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "Z");
    run(&mut h, "P");
    assert!(same(seen(&h), before));
}

/// 短いパンを続けて 2 回しても、全体表示にはならない。
#[test]
fn two_quick_pans_are_not_a_double_click() {
    let mut h = app();
    draw_line(&mut h, ["-3000,0", "5000,1000"]);
    let width = seen(&h).width();
    let step = egui::vec2(20.0, 0.0);
    drag(&mut h, Middle, P1, P1 + step);
    drag(&mut h, Middle, P1, P1 + step);
    settle(&mut h);
    assert!((seen(&h).width() - width).abs() < width / 1000.0);
}

/// 選んだ図形に寄る。何も選んでいなければ、寄る図形をクリックで聞く。選択はそのまま残る。
#[test]
fn z_o_shows_the_chosen_shapes() {
    let mut h = app();
    draw_line(&mut h, ["100,100", "140,120"]);
    draw_line(&mut h, ["300,200", "310,250"]);
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    let bounds = |h: &Harness<'_, CadApp>, i: usize| {
        let doc = &h.state().doc;
        let entity = doc.entities().get(ids[i]).expect("引いた線");
        entity.geom.bbox(doc.definitions())
    };
    h.state_mut().session.selection.insert(ids[0]);
    run(&mut h, "Z");
    run(&mut h, "O");
    let first = bounds(&h, 0);
    assert!(seen(&h).contains_aabb(&first) && seen(&h).width() < first.width() * 2.0);
    assert_eq!(h.state().session.selection.to_vec(), vec![ids[0]]);

    press(&mut h, egui::Key::Escape);
    run(&mut h, "Z");
    run(&mut h, "A");
    run(&mut h, "Z");
    run(&mut h, "O");
    assert_eq!(
        h.state().session.active_command(),
        Some("ZOOM"),
        "図形を聞く"
    );
    let on_line = h
        .state()
        .viewport
        .model_to_screen(Point2::new(305.0, 225.0));
    click(&mut h, on_line);
    let second = bounds(&h, 1);
    assert!(seen(&h).contains_aabb(&second) && seen(&h).height() < second.height() * 2.0);
}

/// `2X`・`2`・`.5X` は、画面の真ん中を動かさずに、今の何倍かにする。0 や負の数は断る。
#[test]
fn a_factor_scales_about_the_middle() {
    let mut h = app();
    for (typed, factor) in [
        ("2X", 2.0),
        ("2x", 2.0),
        ("2", 2.0),
        (".5X", 0.5),
        ("0.25", 0.25),
    ] {
        let before = seen(&h);
        run(&mut h, "Z");
        run(&mut h, typed);
        let after = seen(&h);
        let ratio = before.width() / after.width() / factor;
        assert!((ratio - 1.0).abs() < 0.001, "{typed}: {ratio}");
        assert!(
            before.center().dist(after.center()) < after.width() / 1280.0,
            "{typed}"
        );
    }
    let before = seen(&h);
    for typed in ["0", "-2X", "0X"] {
        run(&mut h, "Z");
        run(&mut h, typed);
        assert!(h.state().session.has_active_tool(), "{typed}: 断って待つ");
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);
    }
    assert!(same(seen(&h), before));
}

/// `P`（PAN）の 2 点で動かす。つかんだ点が、指した所へ来る。倍率は変わらない。
#[test]
fn pan_moves_the_grabbed_point_to_the_second_point() {
    let mut h = app();
    let grabbed = model(&h, P1);
    let scale = h.state().viewport.scale();
    run(&mut h, "P");
    click(&mut h, P1);
    click(&mut h, P2);
    let at = h.state().viewport.model_to_screen(grabbed);
    assert!(at.distance(P2) < 0.5, "{at:?}");
    assert!((h.state().viewport.scale() / scale - 1.0).abs() < 0.001);
    assert!(!h.state().session.has_active_tool());
}

/// 直交モード（F8）でも、つかんだ点は指した所へ斜めに動く。
#[test]
fn pan_goes_diagonally_even_with_ortho_on() {
    let mut h = app();
    press(&mut h, egui::Key::F8);
    let ortho = crate::drafting::Mode::Ortho;
    assert!(h.state().drafting.is_on(ortho), "前提: 直交オン");
    let grabbed = model(&h, P1);
    run(&mut h, "P");
    click(&mut h, P1);
    let to = P1 + egui::vec2(300.0, 150.0);
    click(&mut h, to);
    let at = h.state().viewport.model_to_screen(grabbed);
    assert!(at.distance(to) < 0.5, "{at:?}");
}

/// 図面を開く前に見ていた所へも戻れる。
#[test]
fn opening_a_drawing_is_one_view_too() {
    let dir = TempDir::new("view_open");
    let path = dir.join("far.ymc");
    let mut far = app();
    draw_line(&mut far, ["100000,100000", "100500,100300"]);
    cad_core::native::write::write_to_file(&far.state().doc, &path).expect("書ける");

    let mut h = app();
    let before = seen(&h);
    open(&mut h, &path);
    assert!(!same(seen(&h), before), "前提: 開いた図面に合わせた");
    run(&mut h, "Z");
    run(&mut h, "P");
    assert!(same(seen(&h), before));
}

/// ホイール 1 目盛りの倍率。奥へ回すと寄る。トラックパッドの細かいスクロールは、動かした量のとおり。
#[test]
fn one_notch_and_the_same_distance_on_a_trackpad_zoom_alike() {
    let mut h = app();
    hover(&mut h, P1);
    let scale = |h: &Harness<'_, CadApp>| h.state().viewport.scale();
    let before = scale(&h);
    wheel(&mut h, 1.0);
    settle(&mut h);
    settle(&mut h);
    let notch = scale(&h) / before;
    assert!((notch - 1.1).abs() < 0.001, "{notch}");

    let before = scale(&h);
    for _ in 0..20 {
        frame(
            &mut h,
            [egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -2.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    settle(&mut h);
    settle(&mut h);
    let back = scale(&h) / before;
    assert!((back * notch - 1.0).abs() < 0.01, "同じ 40pt ぶん: {back}");
}
