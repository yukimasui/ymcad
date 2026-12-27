//! スナップの種類の一覧・1 回だけのスナップ・2 点の中点（Issue #117、ADR-0055）。
//!
//! 近い点を選ぶ決まりと、点から点への乗り換えは `snap.rs` の単体テスト。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::snap::{SnapKind, SnapModes};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::context_menu::{choose, drag, right_click};
use super::hint::hint_actions;
use super::redo_ids::errors;
use super::{
    app, app_with_dynamic, assert_point, click, frame, hover, input_lines, press, settle,
    type_text, CadApp, P1,
};
use crate::snap::SnapStatus;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// (100,100)-(200,100) の線分・(300,150) を中心とする半径 40 の円・(100,150)-(200,190) の矩形。
fn drawing(dynamic: bool) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app_with_dynamic(dynamic);
    hover(&mut h, P1);
    let shapes = [
        Geometry::Line(Line::new(p(100.0, 100.0), p(200.0, 100.0))),
        Geometry::Circle(Circle::new(p(300.0, 150.0), 40.0)),
        Geometry::Polyline(Polyline::rectangle(p(100.0, 150.0), p(200.0, 190.0))),
    ];
    let entities = shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    let app = h.state_mut();
    app.session
        .apply_external(Box::new(AddEntities::many("TEST", entities)), &mut app.doc);
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

/// モデル座標の点の画面座標。視点が変わると動くので、使う直前に取る。
fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

fn hover_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = screen(h, at);
    hover(h, pos);
}

fn click_near(h: &mut Harness<'_, CadApp>, at: Point2) {
    hover_model(h, at);
    let pos = screen(h, at);
    click(h, pos);
}

fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn snapped(h: &Harness<'_, CadApp>) -> Option<SnapKind> {
    h.state().snapped.map(|s| s.kind)
}

/// 入力欄のそばに見えている知らせ。
fn note(h: &Harness<'_, CadApp>) -> Option<String> {
    h.state().session.cmdline.attached_shown()?.note.clone()
}

fn last_point(h: &Harness<'_, CadApp>) -> Point2 {
    h.state().session.last_point().expect("点が入ったはず")
}

/// `Shift` を押しながら右クリックする。
fn shift_right_click(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = screen(h, at);
    frame(h, [egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)]);
    right_click(h, pos);
    frame(h, [egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    settle(h);
}

// ---- 1 回だけのスナップ ---------------------------------------------------------

/// `END` を打つと、次の 1 点だけ端点に絞られ、入力欄のそばに出る。点が決まれば元に戻る。
#[test]
fn a_typed_kind_applies_to_the_next_point_only() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    // 中点のそば。何も打たなければ中点に吸い付く。
    hover_model(&mut h, p(151.0, 101.0));
    assert_eq!(snapped(&h), Some(SnapKind::Midpoint), "前提");
    assert_eq!(note(&h), None);

    // 全角・小文字でもよい。
    enter(&mut h, "ｅｎｄ");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 端点だけ"));
    assert_eq!(snapped(&h), Some(SnapKind::Endpoint), "中点はもう拾わない");
    click_near(&mut h, p(198.0, 101.0));
    assert_point(last_point(&h), p(200.0, 100.0), "端点に入る");
    assert_eq!(note(&h), None, "1 点で終わる");
    hover_model(&mut h, p(151.0, 101.0));
    assert_eq!(snapped(&h), Some(SnapKind::Midpoint), "元に戻る");
    assert!(input_lines(&h).contains(&"> ｅｎｄ".to_owned()));
}

/// 動的入力を切っているときは、画面下のプロンプトの横に出る。
#[test]
fn the_note_is_shown_below_without_dynamic_input() {
    let (mut h, _) = drawing(false);
    enter(&mut h, "L");
    enter(&mut h, "CEN");
    assert!(h.query_by_label("次の 1 点: 中心だけ").is_some());
    press(&mut h, egui::Key::Escape);
    assert!(h.query_by_label("次の 1 点: 中心だけ").is_none());
    assert!(h.state().session.has_active_tool(), "コマンドは続く");
}

/// 絞った点の取れる図形が無い所のクリックは断り、絞り込みは続く。`Esc` は絞り込みだけを外し、コマンドは続く。
#[test]
fn a_click_without_the_wanted_point_is_refused_and_escape_drops_only_the_filter() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "END");
    click_near(&mut h, p(250.0, 60.0));
    assert_eq!(h.state().session.last_point(), None, "点は入らない");
    assert_eq!(errors(&h).len(), 1);
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 端点だけ"));

    press(&mut h, egui::Key::Escape);
    assert_eq!(note(&h), None);
    assert!(h.state().session.has_active_tool(), "LINE は続く");
    click_near(&mut h, p(150.0, 101.0));
    assert_point(last_point(&h), p(150.0, 100.0), "ふつうのスナップ");
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().session.has_active_tool(), "次の Esc で終わる");
}

/// 絞っていても、打った座標はそのまま入る。`NON` は、点のそばでも吸い付かない。
#[test]
fn typed_coordinates_win_over_the_filter_and_non_turns_snapping_off() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "CEN");
    enter(&mut h, "12,34");
    assert_point(last_point(&h), p(12.0, 34.0), "座標");
    assert_eq!(note(&h), None, "座標でも 1 点は決まった");

    enter(&mut h, "NON");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: スナップなし"));
    let near = p(199.0, 101.0);
    click_near(&mut h, near);
    assert!(last_point(&h).dist(near) < 0.5, "{:?}", last_point(&h));
    assert!(!last_point(&h).eq_tol(p(200.0, 100.0)));
}

/// 全体を切っていても、絞ればその 1 点だけ吸い付く。
#[test]
fn the_filter_works_while_osnap_is_off() {
    let (mut h, _) = drawing(true);
    press(&mut h, egui::Key::F3);
    enter(&mut h, "L");
    enter(&mut h, "QUA");
    click_near(&mut h, p(341.0, 151.0));
    assert_point(last_point(&h), p(340.0, 150.0), "円の右の点");
    hover_model(&mut h, p(199.0, 101.0));
    assert_eq!(snapped(&h), None, "全体は切れたまま");
}

/// 絞っている間は、図形のどこかを指せば、その図形の点が入る。大きな円の縁を指して中心を取る。
#[test]
fn pointing_at_a_shape_takes_its_far_point() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    // 円の右上の縁。中心からも四半円点からも離れている。
    let rim = p(300.0 + 40.0 * 0.8, 150.0 + 40.0 * 0.6);
    hover_model(&mut h, rim);
    assert_eq!(snapped(&h), None, "絞らなければ、何にも吸い付かない");
    enter(&mut h, "CEN");
    click_near(&mut h, rim);
    assert_point(last_point(&h), p(300.0, 150.0), "円の中心");
    enter(&mut h, "MID");
    click_near(&mut h, p(125.0, 189.0));
    assert_point(last_point(&h), p(150.0, 190.0), "矩形の上の辺の中点");
}

/// 最近点は、カーソルについて線の上を滑る。クリックした所の点が入る。
#[test]
fn the_nearest_point_follows_the_cursor_along_the_line() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "NEA");
    for x in [120.0, 122.0, 125.0, 129.0] {
        hover_model(&mut h, p(x, 101.0));
    }
    click_near(&mut h, p(130.0, 101.0));
    let got = last_point(&h);
    assert!(got.dist(p(130.0, 100.0)) < 0.5, "{got:?}");
}

/// オプションとその値を挟んでも、絞り込みは残る。値を打つ段階では、印もメニューも出ない。
#[test]
fn the_filter_waits_while_a_value_is_typed() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "REC");
    enter(&mut h, "END");
    enter(&mut h, "F");
    hover_model(&mut h, p(199.0, 101.0));
    assert_eq!((snapped(&h), note(&h)), (None, None), "半径を打つ段階");
    enter(&mut h, "M2P");
    assert!(
        h.state().session.prompt().contains("半径"),
        "中点にならない"
    );
    shift_right_click(&mut h, p(250.0, 60.0));
    assert!(!h.state().context_menu.is_open(), "Enter と同じ");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 端点だけ"), "続きから");
    enter(&mut h, "F");
    enter(&mut h, "3");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 端点だけ"));
    click_near(&mut h, p(198.0, 101.0));
    assert_point(last_point(&h), p(200.0, 100.0), "端点");
    assert_eq!(note(&h), None);
}

/// 名前を打つ段階では、印もメニューも出ない。
#[test]
fn nothing_snaps_while_a_component_is_named() {
    let (mut h, _) = drawing(true);
    click_near(&mut h, p(130.0, 100.0));
    enter(&mut h, "COMPONENT");
    enter(&mut h, "0,0");
    hover_model(&mut h, p(199.0, 101.0));
    assert_eq!(snapped(&h), None);
    enter(&mut h, "END");
    assert!(h.state().doc.definitions().by_name("END").is_some());
}

/// 接点と垂線は、直前の点が無いと決まらない。1 点目では断り、2 点目では効く。
#[test]
fn tangent_and_perpendicular_need_a_previous_point() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    for word in ["TAN", "PER"] {
        enter(&mut h, word);
        assert_eq!(note(&h), None, "{word}");
    }
    assert_eq!(errors(&h).len(), 2);
    enter(&mut h, "300,50");
    enter(&mut h, "TAN");
    // (300,50) から見た接点は、中心から (±sqrt(1 - 0.4^2), -0.4) * 40。
    let touch = p(300.0 + 40.0 * 0.84_f64.sqrt(), 150.0 - 16.0);
    click_near(&mut h, touch + cad_core::geom::Vec2::new(1.0, -1.0));
    assert_point(last_point(&h), touch, "接点");
}

/// 直前に追加された円。
fn newest_circle(h: &Harness<'_, CadApp>) -> Circle {
    let last = h.state().doc.entities().iter().last();
    match &last.expect("図形がある").1.geom {
        Geometry::Circle(c) => *c,
        other => panic!("{other:?}"),
    }
}

/// `c` が、(300,150) を中心とする半径 40 の円に外から接する。
fn assert_touches_the_circle(c: &Circle, what: &str) {
    let apart = c.center.dist(p(300.0, 150.0));
    let gap = apart - c.radius - 40.0;
    assert!(gap.abs() < 0.001, "{what}: すき間 {gap}");
}

/// 円の半径を接点で決めると、できた円が相手に接する。絞っても、絞らなくても、`2P` でも。
#[test]
fn a_circle_drawn_to_a_tangent_point_touches_the_other_circle() {
    // (300,150) から (180,60) へ向かう線が、円の縁を横切る所。
    let foot = p(268.0, 126.0);
    for (words, filtered) in [
        (&["C", "180,60"][..], false),
        (&["C", "180,60"], true),
        (&["C", "2P", "180,60"], false),
        (&["C", "2P", "180,60"], true),
    ] {
        let (mut h, _) = drawing(true);
        for word in words {
            enter(&mut h, word);
        }
        let mut at = foot + cad_core::geom::Vec2::new(1.0, 1.0);
        if filtered {
            enter(&mut h, "TAN");
            // 縁を指せば届く。
            at = p(300.0 - 40.0 * 0.96, 150.0 - 40.0 * 0.28);
        }
        hover_model(&mut h, at);
        assert_eq!(snapped(&h), Some(SnapKind::Tangent), "{words:?}");
        click_near(&mut h, at);
        assert_touches_the_circle(&newest_circle(&h), &format!("{words:?}・{filtered}"));
    }
}

/// 直径の段階では、円が指した点を通らないので、接点は出さない。絞ろうとすると、使える所を言って断る。
#[test]
fn a_diameter_has_no_tangent_point() {
    const REFUSED: &str =
        "この段階では、接点を使えません（指した点で相手に触れるとは限らないため）";
    let foot = p(268.0, 126.0);
    let (mut h, _) = drawing(true);
    enter(&mut h, "C");
    enter(&mut h, "180,60");
    enter(&mut h, "TAN");
    enter(&mut h, "D");
    // 半径の段階で絞ったまま、直径へ移った。
    click_near(&mut h, foot);
    assert_eq!(errors(&h), [REFUSED]);
    press(&mut h, egui::Key::Escape);
    hover_model(&mut h, foot);
    assert_ne!(snapped(&h), Some(SnapKind::Tangent));
    enter(&mut h, "TAN");
    assert_eq!(note(&h), None);
    assert_eq!(errors(&h), [REFUSED, REFUSED]);
    enter(&mut h, "U");
    enter(&mut h, "TAN");
    click_near(&mut h, foot);
    assert_touches_the_circle(&newest_circle(&h), "半径へ戻った");
}

/// 円の直径のほかにも、できる図形が指した点で相手に触れない段階がある。断りは、どの段階の言い方としても合う。
#[test]
fn every_stage_without_a_tangent_point_is_refused_in_words_that_fit() {
    let stages: [&[&str]; 4] = [
        &["C", "180,60", "D"],
        &["C", "3P", "180,60"],
        &["POLYGON", "5", "180,60"],
        &["POLYGON", "5", "E", "180,60"],
    ];
    for words in stages {
        let (mut h, _) = drawing(true);
        for word in words {
            enter(&mut h, word);
        }
        enter(&mut h, "TAN");
        assert_eq!(note(&h), None, "{words:?}");
        let told = errors(&h);
        assert_eq!(told.len(), 1, "{words:?} {told:?}");
        assert!(
            told[0].starts_with("この段階では、接点を使えません"),
            "{words:?} {told:?}"
        );
    }
}

/// 円の半径をグリップで変えるときも、中心から測って接する所に吸い付く。
#[test]
fn a_radius_grip_reaches_the_tangent_point() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "C");
    enter(&mut h, "220,60");
    enter(&mut h, "15");
    click_near(&mut h, p(232.0, 69.0));
    click_near(&mut h, p(235.0, 60.0));
    assert!(h.state().session.is_gripping(), "前提: 掴んだ");
    enter(&mut h, "TAN");
    let center = p(300.0, 150.0);
    click_near(&mut h, center.lerp(p(220.0, 60.0), 0.34));
    assert!(!h.state().session.is_gripping(), "置いた");
    assert_touches_the_circle(&newest_circle(&h), "グリップ");
}

/// 線の上から引き始めても、始点へ吸い戻されない。短い線が引ける。
#[test]
fn a_short_line_can_start_on_another_line() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "130,100");
    let end = p(138.0, 101.0);
    hover_model(&mut h, p(133.0, 101.0));
    hover_model(&mut h, end);
    assert_eq!(snapped(&h), None);
    click_near(&mut h, end);
    assert!(last_point(&h).dist(end) < 0.5, "{:?}", last_point(&h));
    assert_eq!(super::lines(&h).len(), 2);
}

/// 絞った点が無いときの断りは、図形を指していたかどうかで分ける。
#[test]
fn the_refusal_tells_why_there_is_no_point() {
    let on_line = p(130.0, 101.0);
    for (word, at, why) in [
        (
            "END",
            p(250.0, 60.0),
            "ここには端点の取れる図形がありません",
        ),
        ("INT", on_line, "近くに交点がありません"),
        // (250,60) からの足は、線の右の延長の上。
        ("PER", on_line, "この線には垂線の足がありません"),
        ("CEN", on_line, "この図形には中心がありません"),
        ("TAN", on_line, "この図形には接点がありません"),
    ] {
        let (mut h, _) = drawing(true);
        enter(&mut h, "L");
        enter(&mut h, "250,60");
        enter(&mut h, word);
        click_near(&mut h, at);
        let want = format!("{why}（Esc で絞り込みをやめる）");
        assert_eq!(errors(&h), [want], "{word}");
        assert_point(last_point(&h), p(250.0, 60.0), "点は入らない");
    }
}

/// 何も実行していないときに打つと、いつ使う言葉かを言う。
#[test]
fn a_word_typed_with_no_command_says_when_to_use_it() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "mid");
    enter(&mut h, "ｅｎｄ");
    assert!(!h.state().session.has_active_tool());
    assert_eq!(
        errors(&h),
        [
            "MID（中点）は、点を聞かれている間に使います",
            "END（端点）は、点を聞かれている間に使います。コマンドなら ENDCOMP",
        ]
    );
}

/// `Shift`+右クリックのメニューからも同じことができる。ただの右クリックは、今までどおり `Enter`。
#[test]
fn shift_right_click_offers_the_same_choices() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    let empty = p(250.0, 60.0);
    shift_right_click(&mut h, empty);
    assert!(h.state().context_menu.is_open());
    let tangent = h.get_by_label("接点 TAN");
    assert!(
        tangent.accesskit_node().is_disabled(),
        "直前の点が無いので薄い"
    );
    choose(&mut h, "四半円点 QUA");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 四半円点だけ"));
    assert!(input_lines(&h).contains(&"> QUA".to_owned()));
    click_near(&mut h, p(301.0, 191.0));
    assert_point(last_point(&h), p(300.0, 190.0), "円の上の点");

    right_click(&mut h, P1);
    assert!(!h.state().context_menu.is_open());
    assert!(!h.state().session.has_active_tool(), "Enter で終わった");
    // 点を聞かれていなければ、`Shift` を押していてもふだんのメニュー。
    shift_right_click(&mut h, empty);
    assert!(h.query_by_label("全体表示").is_some());
}

/// 接点が決まらない段階（円の直径）では、メニューの「接点」を薄くする。半径の段階では選べる。
#[test]
fn the_menu_dims_the_tangent_while_a_diameter_is_asked() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "C");
    enter(&mut h, "180,60");
    let tangent_is_dimmed = |h: &mut Harness<'_, CadApp>| {
        shift_right_click(h, p(250.0, 60.0));
        let tangent = h.get_by_label("接点 TAN").accesskit_node().is_disabled();
        let foot = h.get_by_label("垂線 PER").accesskit_node().is_disabled();
        assert!(!foot, "垂線はどちらでも選べる");
        press(h, egui::Key::Escape);
        tangent
    };
    assert!(!tangent_is_dimmed(&mut h), "半径");
    enter(&mut h, "D");
    assert!(tangent_is_dimmed(&mut h), "直径");
}

/// ヒントの最後の行に出ている、最近点の案内。
fn nearest_hint(h: &Harness<'_, CadApp>) -> Option<String> {
    let tip = hint_actions(h)?.tip?;
    Some(format!("{} {}", tip.key, tip.text))
}

/// 線を指しているのに何にも吸い付いていない間だけ、線の上の点の取り方をヒントに出す。
#[test]
fn pointing_beside_a_line_tells_how_to_land_on_it() {
    let (mut h, _) = drawing(true);
    let (beside, away) = (p(125.0, 102.0), p(250.0, 60.0));
    hover_model(&mut h, beside);
    assert_eq!(nearest_hint(&h), None, "何も実行していない");

    enter(&mut h, "L");
    hover_model(&mut h, beside);
    assert_eq!(snapped(&h), None, "前提");
    assert_eq!(
        nearest_hint(&h).as_deref(),
        Some("NEA と打つと、この線の上の最近点に吸い付く")
    );
    hover_model(&mut h, away);
    assert_eq!(nearest_hint(&h), None, "何も指していない");
    hover_model(&mut h, p(101.0, 101.0));
    assert_eq!(snapped(&h), Some(SnapKind::Endpoint), "前提");
    assert_eq!(nearest_hint(&h), None, "端点に吸い付いている");

    // そのとおりに打てば、線の上に入る。
    hover_model(&mut h, beside);
    enter(&mut h, "NEA");
    assert_eq!(nearest_hint(&h), None, "もう絞っている");
    assert_eq!(note(&h).as_deref(), Some("次の 1 点: 最近点だけ"));
    click_near(&mut h, beside);
    let on_line = p(last_point(&h).x, 100.0);
    assert_point(last_point(&h), on_line, "線の上の点");

    // スナップを切っている人には勧めない。
    press(&mut h, egui::Key::F3);
    hover_model(&mut h, beside);
    assert_eq!(nearest_hint(&h), None, "全体がオフ");
}

/// 名前や式を打つ段階では、同じ言葉も名前の一部。
#[test]
fn the_words_are_ordinary_text_while_naming() {
    let (mut h, ids) = drawing(true);
    click_near(&mut h, p(130.0, 100.0));
    assert_eq!(h.state().session.selection.to_vec(), ids[..1], "前提");
    enter(&mut h, "GROUP");
    enter(&mut h, "END");
    let names: Vec<_> = h
        .state()
        .doc
        .groups()
        .iter()
        .map(|(_, g)| &g.name)
        .collect();
    assert_eq!(names, ["END"]);
}

// ---- 2 点の中点 -----------------------------------------------------------------

/// `M2P` で 2 点を指すと、その真ん中が次の点になる。指す 2 点にもスナップと絞り込みが効く。
#[test]
fn the_middle_of_two_points_becomes_the_next_point() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "m2p");
    click_near(&mut h, p(199.0, 101.0));
    assert!(h.state().session.prompt().contains("2 つ目"));
    enter(&mut h, "CEN");
    click_near(&mut h, p(302.0, 151.0));
    assert_point(last_point(&h), p(250.0, 125.0), "端点と中心の真ん中");
    assert!(!h.state().session.prompt().contains("中点"), "LINE に戻る");

    // 2 点目も同じようにできる。座標と、1 つ目の点からの相対座標でもよい。
    enter(&mut h, "MTP");
    enter(&mut h, "0,0");
    enter(&mut h, "@20,40");
    assert_point(last_point(&h), p(10.0, 20.0), "座標どうしの真ん中");
    assert_eq!(super::lines(&h).len(), 2, "線が 1 本引けた");
}

/// 仮の線は、カーソルではなく真ん中まで伸びる。
#[test]
fn the_rubber_band_ends_at_the_middle() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "0,0");
    enter(&mut h, "M2P");
    enter(&mut h, "100,20");
    hover_model(&mut h, p(300.0, 151.0));
    let app = h.state();
    let preview = app.session.preview(app.cursor_model, &app.doc);
    let Some(Geometry::Line(band)) = preview.first() else {
        panic!("仮の線: {preview:?}");
    };
    assert_point(band.a, p(0.0, 0.0), "始点");
    assert_point(band.b, p(200.0, 85.0), "カーソルは円の中心にある");
}

/// 途中の `Enter`・右クリックはコマンドを終わらせない。長さやオプションは受けない。`Ctrl+Z` は 1 つずつ戻り、
/// `Esc` は中点だけをやめる。
#[test]
fn the_middle_can_be_backed_out_without_ending_the_command() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "0,0");
    enter(&mut h, "M2P");
    let asks = |h: &Harness<'_, CadApp>, what: &str| {
        let prompt = h.state().session.prompt();
        assert!(prompt.contains(what), "{prompt}");
    };
    press(&mut h, egui::Key::Enter);
    right_click(&mut h, P1);
    enter(&mut h, "50");
    enter(&mut h, "C");
    asks(&h, "1 つ目");
    assert_point(last_point(&h), p(0.0, 0.0), "点は入っていない");
    enter(&mut h, "10,10");
    asks(&h, "2 つ目");
    ctrl_z(&mut h);
    asks(&h, "1 つ目");
    enter(&mut h, "10,10");
    enter(&mut h, "U");
    asks(&h, "1 つ目");
    press(&mut h, egui::Key::Escape);
    asks(&h, "次の点");
    assert_point(last_point(&h), p(0.0, 0.0), "LINE の 1 点目は残る");
    enter(&mut h, "M2P");
    ctrl_z(&mut h);
    asks(&h, "次の点");
    assert_point(last_point(&h), p(0.0, 0.0), "LINE は戻っていない");
}

// ---- 点を聞くほかの場面 -----------------------------------------------------------

/// グリップを掴んで動かすときも、絞り込みと 2 点の中点が効く。
#[test]
fn a_grip_moves_to_the_wanted_point() {
    let end_of = |h: &Harness<'_, CadApp>, id| match &h.state().doc.entities().get(id).unwrap().geom
    {
        Geometry::Line(l) => l.b,
        other => panic!("{other:?}"),
    };
    for (words, clicks, want) in [
        (
            ["GCE"].as_slice(),
            [p(151.0, 171.0)].as_slice(),
            p(150.0, 170.0),
        ),
        (
            &["M2P"],
            &[p(301.0, 151.0), p(151.0, 171.0)],
            p(225.0, 160.0),
        ),
    ] {
        let (mut h, ids) = drawing(true);
        click_near(&mut h, p(130.0, 100.0));
        click_near(&mut h, p(200.0, 100.0));
        assert!(h.state().session.is_gripping(), "前提: 掴んだ");
        for word in words {
            enter(&mut h, word);
        }
        for at in clicks {
            click_near(&mut h, *at);
        }
        assert!(!h.state().session.is_gripping(), "置いた");
        assert_point(end_of(&h, ids[0]), want, "動かした先");
    }
}

/// STRETCH の基点と行き先でも効く。
#[test]
fn stretch_uses_the_wanted_points() {
    let (mut h, _) = drawing(true);
    let (from, to) = (screen(&h, p(215.0, 85.0)), screen(&h, p(185.0, 115.0)));
    drag(&mut h, egui::PointerButton::Primary, from, to);
    enter(&mut h, "S");
    enter(&mut h, "END");
    click_near(&mut h, p(198.0, 101.0));
    assert_point(last_point(&h), p(200.0, 100.0), "基点");
    enter(&mut h, "CEN");
    click_near(&mut h, p(302.0, 151.0));
    let line = super::lines(&h)[0];
    assert_point(line.a, p(100.0, 100.0), "囲んでいない端");
    assert_point(line.b, p(300.0, 150.0), "円の中心へ伸びる");
}

/// 点を受け取らない段階（MIRROR の はい / いいえ）では、絞り込みは始まらない。
#[test]
fn the_words_do_nothing_where_no_point_is_asked() {
    let (mut h, _) = drawing(true);
    click_near(&mut h, p(130.0, 100.0));
    enter(&mut h, "MIRROR");
    enter(&mut h, "0,0");
    enter(&mut h, "END");
    enter(&mut h, "0,10");
    assert_eq!(note(&h), None);
    enter(&mut h, "END");
    assert_eq!(note(&h), None);
    assert_eq!(errors(&h).len(), 1, "MIRROR が断る");
}

// ---- 種類の一覧 -----------------------------------------------------------------

fn modes(h: &Harness<'_, CadApp>) -> SnapModes {
    h.state().current_settings().osnap_modes
}

fn click_label(h: &mut Harness<'_, CadApp>, label: &str) {
    let at = h.get_by_label(label).rect().center();
    click(h, at);
}

fn list_is_open(h: &Harness<'_, CadApp>) -> bool {
    h.query_by_label("全部オン").is_some()
}

const LIST_BUTTON: &str = "スナップの種類を選ぶ";

/// `OSNAP` の右クリックで一覧が出て、閉じずに続けて切り替えられる。覚える設定にも入る。
#[test]
fn the_kinds_can_be_switched_from_the_status_bar() {
    let (mut h, _) = drawing(true);
    let label = h.get_by_label("OSNAP").rect().center();
    right_click(&mut h, label);
    assert!(list_is_open(&h));
    assert!(h.state().snap.is_enabled(), "全体の ON / OFF は変わらない");

    click_label(&mut h, "中点");
    click_label(&mut h, "最近点");
    assert!(list_is_open(&h), "押しても閉じない");
    let mut want = SnapModes::all();
    want.set(SnapKind::Midpoint, false);
    assert_eq!(modes(&h), want);
    click_label(&mut h, "全部オン");
    assert_eq!(modes(&h), SnapModes::all());
    click_label(&mut h, "既定に戻す");
    assert_eq!(modes(&h), SnapModes::default());

    // 切った種類には吸い付かない。
    click_label(&mut h, "中点");
    press(&mut h, egui::Key::Escape);
    assert!(!list_is_open(&h));
    enter(&mut h, "L");
    hover_model(&mut h, p(151.0, 101.0));
    assert_eq!(snapped(&h), None);
}

/// ▼ は開け閉め。開いている間の `Esc` と外のクリックは、一覧を閉じるだけで、コマンドを変えない。
#[test]
fn closing_the_list_leaves_the_command_alone() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    enter(&mut h, "0,0");
    click_label(&mut h, LIST_BUTTON);
    assert!(list_is_open(&h));
    click_label(&mut h, LIST_BUTTON);
    assert!(!list_is_open(&h));

    click_label(&mut h, LIST_BUTTON);
    press(&mut h, egui::Key::Escape);
    assert!(!list_is_open(&h));
    assert!(h.state().session.has_active_tool(), "LINE は続く");

    click_label(&mut h, LIST_BUTTON);
    click(&mut h, P1);
    assert!(!list_is_open(&h));
    assert_point(last_point(&h), p(0.0, 0.0), "点は置かれない");
    // キーボードはコマンドラインのまま。
    enter(&mut h, "10,0");
    assert_point(last_point(&h), p(10.0, 0.0), "続けて打てる");
}

/// 種類を全部オフにしたら、吸い付かないことが一覧とヒントで分かる。絞っている間は、F3 も種類の設定も
/// 関係ないので、ヒントに出さない。
#[test]
fn turning_every_kind_off_is_visible() {
    let (mut h, _) = drawing(true);
    enter(&mut h, "L");
    let hint = |h: &Harness<'_, CadApp>| h.state().hint_assists().osnap;
    assert_eq!(hint(&h), Some(SnapStatus::On));
    click_label(&mut h, LIST_BUTTON);
    for kind in SnapModes::default().enabled() {
        assert!(h.query_by_label("全部オフなので、吸い付きません").is_none());
        click_label(&mut h, kind.label());
    }
    assert!(h.query_by_label("全部オフなので、吸い付きません").is_some());
    assert_eq!(hint(&h), Some(SnapStatus::NoKinds));
    press(&mut h, egui::Key::Escape);

    enter(&mut h, "END");
    assert_eq!(hint(&h), None);
    press(&mut h, egui::Key::F3);
    assert_eq!(hint(&h), None);
    press(&mut h, egui::Key::Escape);
    assert_eq!(hint(&h), Some(SnapStatus::Off));
}

/// 種類の設定は、起動し直しても残る。
#[test]
fn the_chosen_kinds_are_restored() {
    let mut h = app();
    let mut settings = h.state().current_settings();
    settings.osnap_modes = SnapModes::only(SnapKind::Center);
    h.state_mut().apply_settings(&settings);
    assert_eq!(h.state().snap.modes(), SnapModes::only(SnapKind::Center));
}
