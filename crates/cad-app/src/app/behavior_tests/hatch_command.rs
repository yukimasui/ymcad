//! 塗る（HATCH。Issue #127 段階 2、ADR-0062）。

use std::f64::consts::FRAC_PI_4;

use cad_core::command::{AddEntities, ReplaceGeometries, SetLayerProperties};
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Circle, Hatch, HatchFill, Line, Point2, Polyline};
use cad_core::{Entity, Geometry, LayerId};
use egui::{Event, Key};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::{ctrl, shows};
use super::redo_ids::{click_model, errors, run};
use super::{app, click, frame, hover, preedit, press, settle, type_text, CadApp, P1};
use crate::hatch_patterns::HatchPattern;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn add(h: &mut Harness<'_, CadApp>, geoms: Vec<Geometry>) {
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let command = Box::new(AddEntities::many("TEST", entities.collect()));
    let app = h.state_mut();
    app.session.apply_external(command, &mut app.doc);
    settle(h);
}

/// `corners` を順に結ぶ線。`closes` なら、最後と最初も結ぶ。
pub(super) fn walls(corners: &[(f64, f64)], closes: bool) -> Vec<Geometry> {
    let ends = corners.iter().zip(corners.iter().cycle().skip(1));
    let count = corners.len() - usize::from(!closes);
    let line = |(a, b): (&(f64, f64), &(f64, f64))| Line::new(p(a.0, a.1), p(b.0, b.1));
    ends.take(count).map(|e| Geometry::Line(line(e))).collect()
}

pub(super) const ROOM: [(f64, f64); 4] =
    [(100.0, 50.0), (300.0, 50.0), (300.0, 250.0), (100.0, 250.0)];

/// 線 4 本の部屋（200 × 200）と、その中の円（半径 40、中心 (200, 150)）。
fn room() -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let mut geoms = walls(&ROOM, true);
    geoms.push(Geometry::Circle(Circle::new(p(200.0, 150.0), 40.0)));
    add(&mut h, geoms);
    h
}

fn hover_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
    settle(h);
}

fn hatches(h: &Harness<'_, CadApp>) -> Vec<Hatch> {
    let entities = h.state().doc.entities().iter();
    let hatch = |g: &Geometry| match g {
        Geometry::Hatch(h) => Some(h.clone()),
        _ => None,
    };
    entities.filter_map(|(_, e)| hatch(&e.geom)).collect()
}

/// 図面に入れる前に見せている塗り。
fn shown(h: &Harness<'_, CadApp>) -> Option<Hatch> {
    let app = h.state();
    let shapes = app.session.preview(app.cursor_model, &app.doc);
    match &shapes[..] {
        [] => None,
        [Geometry::Hatch(h)] => Some(h.clone()),
        other => panic!("塗り 1 つのはず: {other:?}"),
    }
}

fn pick(h: &mut Harness<'_, CadApp>, pattern: HatchPattern) {
    let label = format!("模様 {}", pattern.name());
    let at = h.get_by_label(&label).rect().center();
    click(h, at);
    settle(h);
}

fn area(h: &Hatch) -> f64 {
    h.area().expect("計算できる")
}

/// 始めた瞬間に、カーソルの所が、選んである模様のまま塗られて見える。クリック 1 回で、見えていたとおりに
/// 塗られ、中の島は抜ける。取り消しも 1 回。
#[test]
fn one_click_fills_what_was_shown_and_one_undo_removes_it() {
    let mut h = room();
    hover_model(&mut h, p(130.0, 80.0));
    run(&mut h, "H");
    settle(&mut h);
    let ghost = shown(&h).expect("始めたらすぐ見える");
    assert_eq!(hatches(&h), [], "まだ図面には無い");
    assert_eq!(HatchPattern::of(&ghost), Some(HatchPattern::Slant));
    let hole = std::f64::consts::PI * 40.0 * 40.0;
    assert!(eq_len(area(&ghost), 200.0 * 200.0 - hole));

    click_model(&mut h, p(130.0, 80.0));
    assert_eq!(hatches(&h), [ghost]);
    settle(&mut h);
    assert_eq!(shown(&h), None, "塗った所には、もう仮の塗りを重ねない");
    press(&mut h, Key::Enter);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(errors(&h), Vec::<String>::new());
    ctrl(&mut h, Key::Z);
    assert_eq!(hatches(&h), []);
    assert_eq!(h.state().doc.entities().len(), 5);
}

/// 続けて何か所でも。`U` で 1 つ戻って、続けられる。同じ所をもう一度押しても重ならない。
#[test]
fn it_goes_on_and_steps_back_one_fill_at_a_time() {
    let mut h = room();
    run(&mut h, "HATCH");
    click_model(&mut h, p(130.0, 80.0));
    click_model(&mut h, p(200.0, 150.0));
    let both = hatches(&h);
    assert_eq!(both.len(), 2, "外側と、島の中");
    assert!(both[0].pattern() == both[1].pattern());
    click_model(&mut h, p(205.0, 150.0));
    assert_eq!(hatches(&h).len(), 2, "同じ所に同じ模様は重ねない");
    assert_eq!(errors(&h).len(), 1);
    run(&mut h, "U");
    assert_eq!(hatches(&h), both[..1]);
    assert!(h.state().session.has_active_tool());
    press(&mut h, Key::Escape);
    assert_eq!(hatches(&h), both[..1], "塗ったものは残る");
}

/// 開いた所は塗らず、理由を言って、開いている所に印を付ける。次に塗れたら印は消える。
#[test]
fn an_open_place_is_refused_and_the_gap_is_marked() {
    let mut h = app();
    hover(&mut h, P1);
    let mut open = ROOM.to_vec();
    open.push((100.0, 53.0));
    add(&mut h, walls(&open, false));
    add(
        &mut h,
        vec![Geometry::Circle(Circle::new(p(400.0, 150.0), 40.0))],
    );
    run(&mut h, "H");
    click_model(&mut h, p(200.0, 150.0));
    assert_eq!(hatches(&h), []);
    let told = errors(&h);
    let is_told = |t: &String| t.contains("開いています（幅 3）");
    assert!(told.iter().any(is_told), "{told:?}");
    let gap = h.state().session.region_gap().expect("印が出る");
    assert!(eq_len(gap.width(), 3.0), "{gap:?}");
    assert!(h.state().session.has_active_tool(), "続けられる");
    click_model(&mut h, p(400.0, 150.0));
    assert_eq!(hatches(&h).len(), 1);
    assert_eq!(h.state().session.region_gap(), None);
}

/// 開いた所の印は、終えても、ほかのコマンドを始めても残る。直したら（図面が変わったら）消えて、塗れる。
#[test]
fn the_gap_stays_marked_until_it_is_mended() {
    let mut h = app();
    hover(&mut h, P1);
    let mut open = ROOM.to_vec();
    open.push((100.0, 53.0));
    add(&mut h, walls(&open, false));
    run(&mut h, "H");
    click_model(&mut h, p(200.0, 150.0));
    press(&mut h, Key::Enter);
    assert!(!h.state().session.has_active_tool());
    let is_marked = |h: &Harness<'_, CadApp>| !h.state().session.gaps().is_empty();
    assert!(is_marked(&h));
    run(&mut h, "L");
    run(&mut h, "100,53");
    assert!(is_marked(&h), "線を引き始めても、場所が分かる");
    run(&mut h, "100,50");
    assert!(!is_marked(&h));
    press(&mut h, Key::Escape);
    run(&mut h, "H");
    click_model(&mut h, p(200.0, 150.0));
    assert_eq!(hatches(&h).len(), 1);
}

/// 選んでから始めれば、選んだ円がすぐ塗られる。`U` で戻る。中に入った図形は穴になる。
#[test]
fn chosen_shapes_are_filled_at_once() {
    let mut h = app();
    hover(&mut h, P1);
    let ring = Polyline::rectangle(p(100.0, 50.0), p(300.0, 250.0));
    let circle = |x, r| Geometry::Circle(Circle::new(p(x, 150.0), r));
    add(
        &mut h,
        vec![
            Geometry::Polyline(ring),
            circle(200.0, 40.0),
            circle(400.0, 30.0),
        ],
    );
    click_model(&mut h, p(430.0, 150.0));
    run(&mut h, "H");
    let one = hatches(&h);
    assert_eq!(one.len(), 1);
    assert!(eq_len(area(&one[0]), std::f64::consts::PI * 900.0));
    run(&mut h, "U");
    assert_eq!(hatches(&h), []);
    press(&mut h, Key::Escape);

    ctrl(&mut h, Key::A);
    run(&mut h, "H");
    let areas: Vec<_> = hatches(&h).iter().map(area).collect();
    let hole = std::f64::consts::PI * 1600.0;
    assert_eq!(areas.len(), 2, "離れたものは別の塗り");
    assert!(eq_len(areas[0], 200.0 * 200.0 - hole));
}

/// 選んだ中に閉じた図形が無ければ、そう言って、囲まれた所を指す段階から始まる。
#[test]
fn an_open_selection_falls_back_to_pointing() {
    let mut h = room();
    click_model(&mut h, p(100.0, 70.0));
    run(&mut h, "H");
    assert_eq!(hatches(&h), []);
    assert!(shows(&h, "閉じたものはありません") || h.state().session.has_active_tool());
    click_model(&mut h, p(130.0, 80.0));
    assert_eq!(hatches(&h).len(), 1);
}

/// `S` で、囲まれた所ではなく図形を指す。乗せると、その図形だけが塗られて見える。ロックしてあっても塗れる。
#[test]
fn a_shape_can_be_pointed_at_instead() {
    let mut h = room();
    let app = h.state_mut();
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    app.session.apply_external(Box::new(lock), &mut app.doc);
    run(&mut h, "H");
    run(&mut h, "S");
    hover_model(&mut h, p(240.0, 150.0));
    let ghost = shown(&h).expect("見える");
    assert!(eq_len(area(&ghost), std::f64::consts::PI * 1600.0));
    click_model(&mut h, p(100.0, 70.0));
    assert_eq!(hatches(&h), [], "線は閉じていない");
    assert_eq!(errors(&h).len(), 1);
    click_model(&mut h, p(240.0, 150.0));
    assert_eq!(hatches(&h), [ghost]);
}

/// 欄に打つ。`label` の右の数値の欄を押すと全部が選ばれるので、打った値に置き換わる。
fn set_value(h: &mut Harness<'_, CadApp>, label: &str, value: &str) {
    let at = h.get_by_label(label).rect();
    click(h, egui::pos2(at.right() + 25.0, at.center().y));
    frame(h, [Event::Text(value.to_owned())]);
}

/// 模様を絵で選び、角度と間隔を変えてから塗る。欄を使っている間も、最後に指していた所の仮の塗りが、
/// 変えたとおりに変わる。次に始めても覚えている。
#[test]
fn the_pattern_is_chosen_from_pictures() {
    let mut h = room();
    hover_model(&mut h, p(130.0, 80.0));
    run(&mut h, "H");
    settle(&mut h);
    pick(&mut h, HatchPattern::Bricks);
    set_value(&mut h, "角度", "30");
    press(&mut h, Key::Enter);
    set_value(&mut h, "間隔", "12.5");
    assert!(
        h.state().session.has_active_tool(),
        "欄の Enter では終わらない"
    );
    press(&mut h, Key::Enter);
    settle(&mut h);
    let app = h.state_mut();
    assert_eq!(app.cursor_model, None, "前提: カーソルは欄の上");
    let drawn = app.session.preview(Some(p(130.0, 80.0)), &app.doc);
    assert_eq!(drawn.len(), 1, "欄を使っている間も見えている");

    click_model(&mut h, p(130.0, 80.0));
    let made = hatches(&h);
    assert_eq!(made.len(), 1);
    assert_eq!([Geometry::Hatch(made[0].clone())], drawn[..]);
    assert_eq!(HatchPattern::of(&made[0]), Some(HatchPattern::Bricks));
    let (angle, spacing) = made[0].pattern().expect("模様がある");
    assert!(eq_angle(angle, 30.0_f64.to_radians()) && eq_len(spacing, 12.5));
    press(&mut h, Key::Escape);
    assert!(!shows(&h, "模様 れんが"), "終われば欄も消える");

    hover_model(&mut h, p(200.0, 150.0));
    run(&mut h, "H");
    settle(&mut h);
    let next = shown(&h).expect("見える");
    assert_eq!(next.fill, made[0].fill, "覚えている");
    pick(&mut h, HatchPattern::Solid);
    assert!(!shows(&h, "間隔"), "塗りつぶしに角度と間隔は無い");
    click_model(&mut h, p(200.0, 150.0));
    assert_eq!(hatches(&h)[1].fill, HatchFill::Solid);
}

/// 欄の `Esc` は、打つ前の値に戻すだけ。変換中の `Enter`・`Esc` は、欄も塗るのも終わらせない。
#[test]
fn keys_in_the_fields_do_not_end_the_command() {
    let mut h = room();
    run(&mut h, "H");
    settle(&mut h);
    let before = *h.state_mut().session.hatch_settings_mut();
    set_value(&mut h, "角度", "80");
    press(&mut h, Key::Escape);
    settle(&mut h);
    assert_eq!(*h.state_mut().session.hatch_settings_mut(), before);
    assert!(h.state().session.has_active_tool());

    set_value(&mut h, "角度", "");
    let field = h.ctx.memory(|m| m.focused());
    assert!(field.is_some());
    for key in [Key::Enter, Key::Escape] {
        frame(&mut h, [preedit("６０")]);
        press(&mut h, key);
        assert_eq!(h.ctx.memory(|m| m.focused()), field, "{key:?}: まだ欄の中");
    }
    frame(
        &mut h,
        [Event::Ime(egui::ImeEvent::Commit("６０".to_owned()))],
    );
    press(&mut h, Key::Enter);
    settle(&mut h);
    let angle = h.state_mut().session.hatch_settings_mut().angle_now();
    assert!(eq_angle(angle, 60.0_f64.to_radians()), "{angle}");
    assert!(h.state().session.has_active_tool());
}

/// 選んだ塗りの模様を、パネルの絵で差し替える。輪はそのままで、`Ctrl+Z` 1 回で戻る。
#[test]
fn the_panel_swaps_the_pattern() {
    let mut h = room();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    click_model(&mut h, p(200.0, 150.0));
    press(&mut h, Key::Escape);
    let before = hatches(&h);
    click_model(&mut h, p(130.0, 80.0));
    run(&mut h, "PR");
    settle(&mut h);
    assert!(shows(&h, "斜線"));
    pick(&mut h, HatchPattern::Gravel);
    let after = hatches(&h);
    assert_eq!(HatchPattern::of(&after[0]), Some(HatchPattern::Gravel));
    assert_eq!(after[0].loops, before[0].loops);
    assert_eq!(after[1], before[1]);
    assert!(shows(&h, "砂利"));
    ctrl(&mut h, Key::Z);
    assert_eq!(hatches(&h), before);

    // いくつ選んでいても、まとめて。
    press(&mut h, Key::Escape);
    click_model(&mut h, p(130.0, 80.0));
    click_model(&mut h, p(200.0, 170.0));
    assert_eq!(h.state().session.selection.to_vec().len(), 2);
    pick(&mut h, HatchPattern::Solid);
    assert!(hatches(&h).iter().all(|h| h.fill == HatchFill::Solid));
    ctrl(&mut h, Key::Z);
    assert_eq!(hatches(&h), before);
}

/// 塗りは今のレイヤに入る。隠したレイヤの線は壁にならず、ロックしたレイヤの線は壁になる。
#[test]
fn the_fill_goes_to_the_current_layer_and_hidden_walls_do_not_count() {
    let mut h = room();
    let current = {
        let app = h.state_mut();
        let red = cad_core::layer::AciColor::RED;
        let layer = Box::new(cad_core::command::AddLayer::new("塗り", red));
        app.session.apply_external(layer, &mut app.doc);
        let id = app.doc.layers().by_name("塗り").expect("足した");
        app.session.set_current_layer(id, &mut app.doc);
        let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
        app.session.apply_external(Box::new(lock), &mut app.doc);
        id
    };
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let entities = h.state().doc.entities();
    let on_layer = entities.iter().filter(|(_, e)| e.layer == current);
    let on_layer: Vec<_> = on_layer.map(|(_, e)| &e.geom).collect();
    assert!(matches!(on_layer[..], [Geometry::Hatch(_)]), "{on_layer:?}");

    let app = h.state_mut();
    let hide = SetLayerProperties::new(LayerId::ZERO).visible(false);
    app.session.apply_external(Box::new(hide), &mut app.doc);
    click_model(&mut h, p(200.0, 150.0));
    assert_eq!(hatches(&h).len(), 1, "見えない線では囲まれない");
}

/// コンポーネントの編集中に塗ったものは、中身になる。
#[test]
fn a_fill_drawn_while_editing_joins_the_component() {
    let mut h = room();
    ctrl(&mut h, Key::A);
    for text in ["B", "100,50", "部屋"] {
        run(&mut h, text);
    }
    run(&mut h, "BE");
    click_model(&mut h, p(100.0, 70.0));
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    press(&mut h, Key::Escape);
    assert_eq!(hatches(&h).len(), 1);
    run(&mut h, "ENDCOMP");
    let doc = &h.state().doc;
    let def = doc.definitions().by_name("部屋").expect("ある");
    let def = doc.definitions().get(def).expect("ある");
    assert_eq!(def.entities.len(), 6);
    assert_eq!(hatches(&h), []);

    // 配置の線も壁になる。
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    assert_eq!(hatches(&h).len(), 1);
}

/// 線が 1 万本ある図面でも、動かしている間に固まらない。
#[test]
fn moving_over_ten_thousand_lines_does_not_stall() {
    let mut h = app();
    hover(&mut h, P1);
    let mut geoms = Vec::new();
    for i in 0..5000 {
        let at = f64::from(i) * 0.1;
        geoms.push(Geometry::Line(Line::new(p(at, 0.0), p(at, 500.0))));
        geoms.push(Geometry::Line(Line::new(p(0.0, at), p(500.0, at))));
    }
    add(&mut h, geoms);
    run(&mut h, "H");
    let mut x = 100.03;
    let time = crate::test_util::average_time(20, || {
        x += 1.1;
        hover_model(&mut h, p(x, 100.04));
    });
    assert!(shown(&h).is_some(), "前提: 囲まれた所が見えている");
    assert!(time.as_millis() < 400, "{time:?}");
}

/// 見本を押しても、下の図面には何も起きない。打ちかけの文字があっても、欄は使える。
#[test]
fn the_bar_does_not_let_clicks_through() {
    let mut h = room();
    run(&mut h, "H");
    settle(&mut h);
    type_text(&mut h, "S");
    for pattern in HatchPattern::ALL {
        pick(&mut h, pattern);
        assert_eq!(h.state_mut().session.hatch_settings_mut().pattern, pattern);
    }
    assert_eq!(hatches(&h), []);
    assert_eq!(errors(&h), Vec::<String>::new());
    let angle = HatchPattern::Slant.first_angle();
    assert!(eq_angle(angle, FRAC_PI_4));
}

/// `first` をクリックして塗った後、同じ所のどこを指しても（`again`）、仮の塗りは出ず、重ねて塗れない。
fn assert_filled_once(h: &mut Harness<'_, CadApp>, first: Point2, again: &[Point2]) {
    click_model(h, first);
    let made = hatches(h);
    assert_eq!(made.len(), 1);
    for (i, at) in again.iter().enumerate() {
        hover_model(h, *at);
        assert_eq!(shown(h), None, "{at:?}: もう塗ってある");
        click_model(h, *at);
        assert_eq!(hatches(h), made, "{at:?}: 重ねない");
        assert_eq!(errors(h).len(), i + 1);
    }
}

/// 輪の始まりは、最初に入った点で決まる。どこから入って塗っても、同じ所と分かる。
#[test]
fn a_room_filled_from_one_corner_is_not_filled_again_from_another() {
    let mut h = app();
    hover(&mut h, P1);
    add(&mut h, walls(&ROOM, true));
    hover_model(&mut h, p(101.0, 60.0));
    run(&mut h, "H");
    let again = [p(200.0, 230.0), p(299.0, 240.0), p(150.0, 51.0)];
    assert_filled_once(&mut h, p(200.0, 230.0), &again);
}

/// 島の並ぶ順も、入った点で決まる。
#[test]
fn islands_in_another_order_are_still_the_same_place() {
    let mut h = room();
    let circle = |x, y| Geometry::Circle(Circle::new(p(x, y), 15.0));
    add(&mut h, vec![circle(130.0, 80.0), circle(270.0, 220.0)]);
    hover_model(&mut h, p(105.0, 60.0));
    run(&mut h, "H");
    let again = [p(290.0, 100.0), p(200.0, 240.0), p(105.0, 150.0)];
    assert_filled_once(&mut h, p(105.0, 60.0), &again);
}

/// 図形を指して塗った所を、囲まれた所として指しても同じ。逆も。
#[test]
fn a_shape_filled_by_pointing_at_it_is_not_filled_again_from_inside() {
    for is_shape_first in [true, false] {
        let mut h = app();
        hover(&mut h, P1);
        let circle = Geometry::Circle(Circle::new(p(200.0, 150.0), 40.0));
        // 円に触れる線があると、囲まれた所の輪は、そこで区間が切れる。
        let line = Geometry::Line(Line::new(p(200.0, 190.0), p(200.0, 260.0)));
        add(&mut h, vec![circle, line]);
        run(&mut h, "H");
        let (edge, inside) = (p(240.0, 150.0), p(190.0, 140.0));
        if is_shape_first {
            run(&mut h, "S");
            click_model(&mut h, edge);
            run(&mut h, "S");
            hover_model(&mut h, inside);
        } else {
            click_model(&mut h, inside);
            run(&mut h, "S");
            hover_model(&mut h, edge);
        }
        assert_eq!(hatches(&h).len(), 1);
        assert_eq!(shown(&h), None);
        click_model(&mut h, if is_shape_first { inside } else { edge });
        assert_eq!(hatches(&h).len(), 1, "{is_shape_first}");
    }
}

/// 対角線で分けた 2 つの三角形は、範囲も面積も周の長さも同じだが、別の所。
#[test]
fn another_place_of_the_same_size_can_be_filled() {
    let mut h = app();
    hover(&mut h, P1);
    let mut geoms = walls(&ROOM, true);
    geoms.push(Geometry::Line(Line::new(p(100.0, 50.0), p(300.0, 250.0))));
    add(&mut h, geoms);
    run(&mut h, "H");
    click_model(&mut h, p(250.0, 100.0));
    click_model(&mut h, p(150.0, 200.0));
    assert_eq!(hatches(&h).len(), 2);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 離れた円を何千個も選んで始めても、固まらない。
#[test]
fn filling_thousands_of_chosen_circles_does_not_stall() {
    let mut h = app();
    hover(&mut h, P1);
    let circle = |i: i32| {
        let at = p(f64::from(i % 60) * 10.0, f64::from(i / 60) * 10.0);
        Geometry::Circle(Circle::new(at, 4.0))
    };
    add(&mut h, (0..3000).map(circle).collect());
    ctrl(&mut h, Key::A);
    type_text(&mut h, "H");
    let time = crate::test_util::average_time(1, || press(&mut h, Key::Enter));
    assert_eq!(hatches(&h).len(), 3000);
    assert!(time.as_millis() < 3000, "{time:?}");
}

/// 隠してある塗りは数えない。見えないのに「塗ってあります」と断ると、理由が分からない。
#[test]
fn a_hidden_fill_does_not_block_a_new_one() {
    let mut h = room();
    let app = h.state_mut();
    let red = cad_core::layer::AciColor::RED;
    let layer = Box::new(cad_core::command::AddLayer::new("塗り", red));
    app.session.apply_external(layer, &mut app.doc);
    let id = app.doc.layers().by_name("塗り").expect("足した");
    app.session.set_current_layer(id, &mut app.doc);
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    press(&mut h, Key::Escape);
    let app = h.state_mut();
    app.session.set_current_layer(LayerId::ZERO, &mut app.doc);
    let hide = SetLayerProperties::new(id).visible(false);
    app.session.apply_external(Box::new(hide), &mut app.doc);
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    assert_eq!(hatches(&h).len(), 2);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 塗ってある所を別の模様でクリックすると、重ねずに差し替える。レイヤと色はそのまま、`U` も `Ctrl+Z` も 1 手。
/// 見せている間は、元の塗りを描かない。
#[test]
fn another_pattern_on_a_filled_place_replaces_it() {
    let mut h = app();
    hover(&mut h, P1);
    add(&mut h, walls(&ROOM, true));
    hover_model(&mut h, p(101.0, 60.0));
    run(&mut h, "H");
    click_model(&mut h, p(101.0, 60.0));
    let old = h.state().doc.entities().iter().last().expect("塗り").0;
    let app = h.state_mut();
    let red = cad_core::layer::AciColor::RED;
    let layer = Box::new(cad_core::command::AddLayer::new("別", red));
    app.session.apply_external(layer, &mut app.doc);
    let other = app.doc.layers().by_name("別").expect("足した");
    app.session.set_current_layer(other, &mut app.doc);

    pick(&mut h, HatchPattern::Wood);
    // 前とは違う隅から指す。
    hover_model(&mut h, p(200.0, 230.0));
    let ghost = shown(&h).expect("差し替わった後が見える");
    assert_eq!(HatchPattern::of(&ghost), Some(HatchPattern::Wood));
    let app = h.state();
    assert_eq!(app.session.replaced(&app.doc), Some(old), "元の塗りは隠す");
    let before = hatches(&h);
    click_model(&mut h, p(200.0, 230.0));
    let after = hatches(&h);
    assert_eq!(after.len(), 1, "重ねない");
    assert_eq!(after[0].fill, ghost.fill);
    assert_eq!(after[0].loops, before[0].loops);
    let kept = h.state().doc.entities().get(old).expect("同じ図形のまま");
    assert_eq!(kept.layer, LayerId::ZERO);
    assert!(h
        .state()
        .session
        .cmdline
        .history()
        .any(|l| l.text.contains("差し替えました")));
    settle(&mut h);
    assert_eq!(shown(&h), None);
    let app = h.state();
    assert_eq!(app.session.replaced(&app.doc), None);

    run(&mut h, "U");
    assert_eq!(hatches(&h), before, "U で 1 手");
    assert!(h.state().session.has_active_tool());
    click_model(&mut h, p(200.0, 230.0));
    assert_eq!(hatches(&h), after);
    press(&mut h, Key::Escape);
    ctrl(&mut h, Key::Z);
    assert_eq!(hatches(&h), before, "Ctrl+Z で 1 手");
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 選んだ図形をまとめて塗るときも、塗ってある所は差し替え、ほかは足す。あわせて 1 手。
#[test]
fn chosen_shapes_replace_the_fills_they_already_have() {
    let mut h = app();
    hover(&mut h, P1);
    let circle = |x| Geometry::Circle(Circle::new(p(x, 150.0), 40.0));
    add(&mut h, vec![circle(150.0), circle(300.0)]);
    run(&mut h, "H");
    click_model(&mut h, p(150.0, 150.0));
    pick(&mut h, HatchPattern::Solid);
    press(&mut h, Key::Escape);
    let before = hatches(&h);
    click_model(&mut h, p(190.0, 150.0));
    click_model(&mut h, p(340.0, 150.0));
    assert_eq!(h.state().session.selection.to_vec().len(), 2, "前提");
    run(&mut h, "H");
    let after = hatches(&h);
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|h| h.fill == HatchFill::Solid));
    run(&mut h, "U");
    assert_eq!(hatches(&h), before);
}

/// ロックしたレイヤの塗りは差し替えず、残して重ねる。同じ模様なら、重ねても見分けがつかないので断る。
#[test]
fn a_locked_fill_is_not_replaced() {
    let mut h = room();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let before = hatches(&h);
    let app = h.state_mut();
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    app.session.apply_external(Box::new(lock), &mut app.doc);
    click_model(&mut h, p(135.0, 200.0));
    assert_eq!(hatches(&h), before);
    assert!(told(&h, "同じ模様で塗ってあります"));
    add_layer(&mut h, "上");
    pick(&mut h, HatchPattern::Grid);
    hover_model(&mut h, p(135.0, 200.0));
    let app = h.state();
    assert_eq!(app.session.replaced(&app.doc), None);
    click_model(&mut h, p(135.0, 200.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 2);
    assert_eq!(now[0], before[0]);
    assert!(told(&h, "ロックしたレイヤの塗りに重ねました"));
}

/// レイヤ `name` を足して、現在レイヤにする。
fn add_layer(h: &mut Harness<'_, CadApp>, name: &str) -> LayerId {
    let red = cad_core::layer::AciColor::RED;
    let add = cad_core::command::AddLayer::new(name, red);
    let app = h.state_mut();
    app.session.apply_external(Box::new(add), &mut app.doc);
    let id = app.doc.layers().by_name(name).expect("足した");
    app.session.set_current_layer(id, &mut app.doc);
    settle(h);
    id
}

fn square(a: (f64, f64), b: (f64, f64)) -> Polyline {
    Polyline::rectangle(p(a.0, a.1), p(b.0, b.1))
}

fn solid(ring: Polyline) -> Geometry {
    Geometry::Hatch(Hatch::new(vec![ring], HatchFill::Solid).expect("塗れる"))
}

/// 壁の外側（200 角）と内側（188 角）の輪は、9 割近く重なる。レイヤを分ければ、どちらも塗れる。同じレイヤなら、
/// 描き直した形とみなして差し替える。
#[test]
fn both_sides_of_a_wall_can_be_filled_on_their_own_layers() {
    for is_apart in [true, false] {
        let mut h = app();
        hover(&mut h, P1);
        let (outer, inner) = (
            square((100.0, 50.0), (300.0, 250.0)),
            square((106.0, 56.0), (294.0, 244.0)),
        );
        let walls = [outer.clone(), inner.clone()].map(Geometry::Polyline);
        add(&mut h, walls.to_vec());
        run(&mut h, "H");
        pick(&mut h, HatchPattern::Solid);
        run(&mut h, "S");
        click_model(&mut h, p(100.0, 150.0));
        if is_apart {
            add_layer(&mut h, "内");
        }
        click_model(&mut h, p(106.0, 150.0));
        let sizes: Vec<_> = hatches(&h).iter().map(area).collect();
        let (outer, inner) = (outer.area().abs(), inner.area().abs());
        if is_apart {
            assert_eq!(sizes.len(), 2, "{sizes:?}");
            assert!(eq_len(sizes[0], outer) && eq_len(sizes[1], inner));
            assert!(told(&h, "別のレイヤの塗りに重ねました"));
        } else {
            assert_eq!(sizes.len(), 1, "{sizes:?}");
            assert!(eq_len(sizes[0], inner));
        }
    }
}

/// 選んでまとめて塗ると、足した・差し替えた・重ねた・塗ってあった数を、1 つの文で全部言う。
#[test]
fn filling_several_at_once_tells_every_count() {
    let mut h = app();
    hover(&mut h, P1);
    let spots = [100.0, 160.0, 220.0, 280.0].map(|x| square((x, 50.0), (x + 40.0, 90.0)));
    // 2 つ目には別のレイヤの、3 つ目と 4 つ目には現在レイヤの塗り。
    add(&mut h, vec![solid(square((160.0, 50.0), (199.0, 90.0)))]);
    add_layer(&mut h, "上");
    let app = h.state_mut();
    let layer = app.doc.layers().current();
    let old = [square((220.0, 50.0), (259.0, 90.0)), spots[3].clone()];
    let old = old.map(|ring| Entity::new(solid(ring), layer));
    let old = AddEntities::many("TEST", old.to_vec());
    app.session.apply_external(Box::new(old), &mut app.doc);
    let shapes = spots.map(Geometry::Polyline).to_vec();
    add(&mut h, shapes);
    let settings = h.state_mut().session.hatch_settings_mut();
    settings.pick(HatchPattern::Solid);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    run(&mut h, "H");
    let want =
        "1 個を塗り、1 個を差し替え、1 個を前の塗りに重ねました。1 個は同じ模様で塗ってあります";
    assert!(
        told(&h, want),
        "{:?}",
        h.state().session.cmdline.history().last()
    );
    assert_eq!(hatches(&h).len(), 5);
}

/// ずれて重なる 2 つの図形が、同じ前の塗りに当たるとき、1 つ目が差し替え、2 つ目は新しく塗る。
#[test]
fn one_old_fill_is_not_used_for_two_places() {
    let mut h = app();
    hover(&mut h, P1);
    let shapes = [
        square((100.0, 50.0), (300.0, 250.0)),
        square((105.0, 45.0), (305.0, 245.0)),
    ];
    add(&mut h, vec![solid(square((102.0, 48.0), (302.0, 248.0)))]);
    add(&mut h, shapes.map(Geometry::Polyline).to_vec());
    let settings = h.state_mut().session.hatch_settings_mut();
    settings.pick(HatchPattern::Solid);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    run(&mut h, "H");
    assert_eq!(hatches(&h).len(), 2);
    assert!(told(&h, "1 個を塗り、1 個を差し替えました"));
}

/// 狭い画面でも、見本と欄は 1 行に収まる。2 行になると、図面が大きく隠れる。
#[test]
fn the_bar_stays_on_one_line_in_a_narrow_window() {
    let mut h = room();
    run(&mut h, "H");
    let mut widths = Vec::new();
    for width in [1280.0, 800.0, 640.0] {
        h.set_size(egui::vec2(width, 600.0));
        settle(&mut h);
        settle(&mut h);
        let sample = h.get_by_label("模様 砂利").rect();
        let label = h.get_by_label("間隔").rect();
        assert!(sample.y_range().contains(label.center().y), "{width}");
        assert!(label.right() < width, "{width}");
        widths.push(sample.width());
    }
    assert!(widths[0] > widths[1] && widths[1] > widths[2], "{widths:?}");
}

/// コンポーネントの編集中は、外にある塗りを差し替えず、中身として新しく塗る。
#[test]
fn a_fill_outside_the_edited_component_is_left_alone() {
    let mut h = room();
    ctrl(&mut h, Key::A);
    for text in ["B", "100,50", "部屋"] {
        run(&mut h, text);
    }
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let outside = hatches(&h);
    assert_eq!(outside.len(), 1, "前提");
    pick(&mut h, HatchPattern::Grid);
    press(&mut h, Key::Escape);
    run(&mut h, "BE");
    click_model(&mut h, p(100.0, 70.0));
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let both = hatches(&h);
    assert_eq!(both.len(), 2);
    assert!(both.contains(&outside[0]), "外の塗りはそのまま");
}

fn told(h: &Harness<'_, CadApp>, text: &str) -> bool {
    let mut lines = h.state().session.cmdline.history();
    lines.any(|l| l.text.contains(text))
}

/// 塗ってから柱を動かした部屋を塗り直すと、前の塗りがいまの形に変わり、古い抜けのまま下に残らない。
/// 知らせて、取り消しは 1 回。見せている間は、前の塗りを隠す。
#[test]
fn a_room_whose_pillar_moved_is_filled_in_place_of_the_old_fill() {
    for pattern in [HatchPattern::Slant, HatchPattern::Grid] {
        let mut h = app();
        hover(&mut h, P1);
        add(&mut h, walls(&ROOM, true));
        let pillar = |x, y| Geometry::Circle(Circle::new(p(x, y), 15.0));
        add(&mut h, vec![pillar(150.0, 100.0)]);
        let id = h.state().doc.entities().ids().last().expect("柱");
        run(&mut h, "H");
        click_model(&mut h, p(200.0, 150.0));
        let fill = h.state().doc.entities().ids().last().expect("塗り");
        press(&mut h, Key::Escape);
        let old = hatches(&h);
        let moved = ReplaceGeometries::one("TEST", id, pillar(250.0, 200.0));
        let app = h.state_mut();
        app.session.apply_external(Box::new(moved), &mut app.doc);
        run(&mut h, "H");
        pick(&mut h, pattern);
        hover_model(&mut h, p(200.0, 150.0));
        assert!(shown(&h).is_some_and(|g| !g.is_inside(p(250.0, 200.0))));
        let app = h.state();
        assert_eq!(app.session.replaced(&app.doc), Some(fill));
        click_model(&mut h, p(200.0, 150.0));
        let now = hatches(&h);
        assert_eq!(now.len(), 1, "{pattern:?}");
        assert!(now[0].is_inside(p(150.0, 100.0)) && !now[0].is_inside(p(250.0, 200.0)));
        assert_eq!(HatchPattern::of(&now[0]), Some(pattern));
        assert!(told(&h, "いまの形に合わせて差し替えました"));
        assert_eq!(errors(&h), Vec::<String>::new());
        press(&mut h, Key::Escape);
        ctrl(&mut h, Key::Z);
        assert_eq!(hatches(&h), old, "1 回で戻る");
    }
}

/// 壁にくぼみができた部屋も同じ。範囲は前と同じで、前の輪の角はどれも新しい輪の上にある。
#[test]
fn a_room_with_a_new_notch_is_filled_in_place_of_the_old_fill() {
    let mut h = app();
    hover(&mut h, P1);
    add(&mut h, walls(&ROOM, true));
    run(&mut h, "H");
    click_model(&mut h, p(200.0, 150.0));
    let notch = [(120.0, 50.0), (120.0, 70.0), (140.0, 70.0), (140.0, 50.0)];
    add(&mut h, walls(&notch, false));
    click_model(&mut h, p(200.0, 150.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 1);
    assert!(eq_len(area(&now[0]), 40_000.0 - 400.0));
}

/// 大きな部屋の壁をわずかに動かしても、「塗ってあります」と断らず、いまの形に合わせる。
#[test]
fn a_wall_moved_by_a_hair_is_noticed_in_a_large_room() {
    let mut h = app();
    hover(&mut h, P1);
    let room = |right| {
        walls(
            &[(0., 0.), (right, 0.), (right, 50_000.), (0., 50_000.)],
            true,
        )
    };
    add(&mut h, room(100_000.0));
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    run(&mut h, "Z");
    run(&mut h, "E");
    run(&mut h, "H");
    click_model(&mut h, p(50_000.0, 20_000.0));
    assert_eq!(hatches(&h).len(), 1);
    let moved = ids.into_iter().zip(room(100_001.0)).collect();
    let app = h.state_mut();
    let moved = Box::new(ReplaceGeometries::new("TEST", moved));
    app.session.apply_external(moved, &mut app.doc);
    for x in [50_000.0, 60_000.0] {
        click_model(&mut h, p(x, 20_000.0));
        let now = hatches(&h);
        assert_eq!(now.len(), 1);
        assert!(eq_len(area(&now[0]), 100_001.0 * 50_000.0));
    }
    assert_eq!(errors(&h).len(), 1, "2 回目は、もう同じ所");
}

/// 壁を外して倍の広さになった部屋と、半分に仕切った部屋は、別の所。前の塗りに手を付けない。
#[test]
fn a_room_twice_as_large_is_another_place() {
    let mut h = room();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let old = hatches(&h);
    add(&mut h, walls(&[(160.0, 50.0), (160.0, 250.0)], false));
    click_model(&mut h, p(130.0, 80.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 2);
    assert_eq!(now[0], old[0]);
}

/// 辺を共有して並ぶ柱 2 本を選んで抜いた塗りと、中をクリックした塗り（2 本をまとめて抜く）は、同じ所。
#[test]
fn pillars_side_by_side_leave_the_same_place() {
    let mut h = app();
    hover(&mut h, P1);
    let ring = |a, b| Geometry::Polyline(Polyline::rectangle(a, b));
    add(
        &mut h,
        vec![
            ring(p(100.0, 50.0), p(300.0, 250.0)),
            ring(p(150.0, 100.0), p(170.0, 120.0)),
            // 高さが違うので、共有する辺は途中まで。
            ring(p(170.0, 100.0), p(190.0, 140.0)),
        ],
    );
    ctrl(&mut h, Key::A);
    run(&mut h, "H");
    let old = hatches(&h);
    assert!(eq_len(area(&old[0]), 40_000.0 - 400.0 - 800.0));
    click_model(&mut h, p(250.0, 200.0));
    assert_eq!(hatches(&h), old);
    assert_eq!(errors(&h).len(), 1, "同じ模様で塗ってある");
    pick(&mut h, HatchPattern::Grid);
    click_model(&mut h, p(250.0, 200.0));
    assert_eq!(hatches(&h).len(), old.len(), "差し替え");
}

/// 拡大してから、塗ってある部屋を同じ模様で押しても、間隔は変わらない。間隔を自分で決めたら差し替える。
#[test]
fn zooming_in_does_not_change_the_spacing_of_a_filled_room() {
    let mut h = room();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    press(&mut h, Key::Escape);
    let old = hatches(&h);
    let app = h.state_mut();
    let at = app.viewport.model_to_screen(p(130.0, 80.0));
    app.viewport.zoom_about(at, 20.0);
    app.session.hatch_settings_mut().spacing = None;
    settle(&mut h);
    run(&mut h, "H");
    hover_model(&mut h, p(132.0, 80.0));
    assert_eq!(shown(&h), None);
    click_model(&mut h, p(132.0, 80.0));
    assert_eq!(hatches(&h), old);
    assert_eq!(errors(&h).len(), 1);
    h.state_mut().session.hatch_settings_mut().set_spacing(2.0);
    click_model(&mut h, p(132.0, 80.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 1);
    assert!(now[0].pattern().is_some_and(|(_, s)| eq_len(s, 2.0)));
}

/// 地の色と模様は、レイヤを分けて塗れば重なる。片方だけの差し替えもできる。同じレイヤなら、重ねずに差し替える。
#[test]
fn a_ground_colour_goes_with_a_pattern_on_another_layer() {
    let mut h = room();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let lines = hatches(&h);
    let app = h.state_mut();
    let red = cad_core::layer::AciColor::RED;
    let layer = Box::new(cad_core::command::AddLayer::new("地", red));
    app.session.apply_external(layer, &mut app.doc);
    let ground = app.doc.layers().by_name("地").expect("足した");
    app.session.set_current_layer(ground, &mut app.doc);
    pick(&mut h, HatchPattern::Solid);
    hover_model(&mut h, p(130.0, 90.0));
    let app = h.state();
    assert_eq!(app.session.replaced(&app.doc), None, "模様は見えたまま");
    click_model(&mut h, p(130.0, 90.0));
    let both = hatches(&h);
    assert_eq!(both.len(), 2);
    assert_eq!(both[0], lines[0]);
    assert!(told(&h, "重ねました"));
    click_model(&mut h, p(130.0, 90.0));
    assert_eq!(hatches(&h), both, "2 度は重ねない");

    pick(&mut h, HatchPattern::Grid);
    click_model(&mut h, p(130.0, 90.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 2, "模様どうしの差し替え");
    assert_eq!(HatchPattern::of(&now[0]), Some(HatchPattern::Grid));
    assert_eq!(now[1].fill, HatchFill::Solid);

    // 同じレイヤでは差し替えて、重ね方を知らせる。
    click_model(&mut h, p(200.0, 150.0));
    pick(&mut h, HatchPattern::Solid);
    click_model(&mut h, p(200.0, 150.0));
    let now = hatches(&h);
    assert_eq!(now.len(), 3);
    assert_eq!(now[2].fill, HatchFill::Solid);
    assert!(told(&h, "別のレイヤで塗ってください"));
}

/// 二重に描かれた矩形を選んで始めても、塗りは 1 つ。
#[test]
fn a_shape_drawn_twice_is_filled_once() {
    let mut h = app();
    hover(&mut h, P1);
    let ring = Polyline::rectangle(p(100.0, 50.0), p(300.0, 250.0));
    let mut turned = ring.clone();
    turned.vertices.rotate_left(1);
    turned.vertices.reverse();
    add(
        &mut h,
        vec![Geometry::Polyline(ring), Geometry::Polyline(turned)],
    );
    ctrl(&mut h, Key::A);
    run(&mut h, "H");
    let made = hatches(&h);
    assert_eq!(made.len(), 1);
    assert!(eq_len(area(&made[0]), 40_000.0));
}

/// `room` の壁の右側を `right` に動かした部屋を、塗ってから塗り直す。
fn refilled(right: f64, change: impl Fn(&mut Harness<'_, CadApp>)) -> Harness<'static, CadApp> {
    let mut h = app();
    hover(&mut h, P1);
    let room = |right| {
        let corners = [(100.0, 50.0), (right, 50.0), (right, 250.0), (100.0, 250.0)];
        walls(&corners, true)
    };
    add(&mut h, room(300.0));
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    run(&mut h, "H");
    click_model(&mut h, p(130.0, 80.0));
    let moved = ids.into_iter().zip(room(right)).collect();
    let app = h.state_mut();
    let moved = Box::new(ReplaceGeometries::new("TEST", moved));
    app.session.apply_external(moved, &mut app.doc);
    settle(&mut h);
    change(&mut h);
    click_model(&mut h, p(130.0, 80.0));
    h
}

/// 壁を大きく動かして塗り直すと、前の塗りは差し替わらずに残るので、数を言う。小さく動かしたときは差し替わり、
/// レイヤか種類を分けて重ねたときは、わざとなので言わない。
#[test]
fn a_fill_left_under_a_new_one_is_told() {
    let left = "前の塗りが 1 つ、下に残っています";
    for right in [200.0, 480.0] {
        let mut h = refilled(right, |_| {});
        assert_eq!(hatches(&h).len(), 2, "{right}");
        assert!(told(&h, left), "{right}");
        // 案内のとおりに直せる。
        run(&mut h, "U");
        press(&mut h, Key::Escape);
        ctrl(&mut h, Key::A);
        assert_eq!(hatches(&h).len(), 1, "{right}");
    }
    let h = refilled(320.0, |_| {});
    assert_eq!(hatches(&h).len(), 1);
    assert!(!told(&h, "下に残って"));
    let h = refilled(480.0, |h| {
        add_layer(h, "上");
    });
    assert_eq!(hatches(&h).len(), 2);
    assert!(!told(&h, "下に残って"), "レイヤを分けた");
    let h = refilled(480.0, |h| pick(h, HatchPattern::Solid));
    assert_eq!(hatches(&h).len(), 2);
    assert!(!told(&h, "下に残って"), "種類が違う");
}

/// 隣の部屋の塗りが縁に掛かっているだけなら、言わない。壁を外してまとめた部屋では、残った数を全部言う。
#[test]
fn only_fills_mostly_covered_are_counted() {
    let mut h = app();
    hover(&mut h, P1);
    add(&mut h, walls(&ROOM, true));
    let beside = solid(square((295.0, 50.0), (400.0, 250.0)));
    let inside = [(110.0, 60.0), (150.0, 60.0)];
    let inside = inside.map(|(x, y)| solid(square((x, y), (x + 30.0, y + 100.0))));
    h.state_mut()
        .session
        .hatch_settings_mut()
        .pick(HatchPattern::Solid);
    add(&mut h, vec![beside]);
    run(&mut h, "H");
    click_model(&mut h, p(280.0, 80.0));
    assert_eq!(hatches(&h).len(), 2);
    assert!(!told(&h, "下に残って"));
    run(&mut h, "U");
    add(&mut h, inside.to_vec());
    click_model(&mut h, p(280.0, 80.0));
    assert!(told(&h, "前の塗りが 2 つ、下に残っています"));
}

/// 塗った柱が何千本もある部屋を塗っても、止まって見えない。柱の塗りは穴の中なので数えない。
#[test]
fn filling_around_a_thousand_filled_columns_does_not_stall() {
    let mut h = app();
    hover(&mut h, P1);
    let mut shapes = vec![Geometry::Polyline(square((0.0, 0.0), (500.0, 300.0)))];
    for i in 0..1000 {
        let (x, y) = (
            f64::from(i % 40) * 12.0 + 10.0,
            f64::from(i / 40) * 11.0 + 10.0,
        );
        let column = square((x, y), (x + 5.0, y + 5.0));
        shapes.extend([solid(column.clone()), Geometry::Polyline(column)]);
    }
    add(&mut h, shapes);
    h.state_mut()
        .session
        .hatch_settings_mut()
        .pick(HatchPattern::Solid);
    run(&mut h, "H");
    let start = std::time::Instant::now();
    click_model(&mut h, p(495.0, 150.0));
    let took = start.elapsed();
    assert_eq!(hatches(&h).len(), 1001);
    assert!(!told(&h, "下に残って"));
    assert!(took.as_secs() < 20, "{took:?}");
}

/// 間仕切りがわずかに届かない所は、2 部屋まとめて塗られる。塗る前から印を付けて知らせ、塗るのは止めない。終えても、
/// 直すまで印が残る。
#[test]
fn a_partition_that_just_misses_is_told_and_marked() {
    let mut h = app();
    hover(&mut h, P1);
    add(&mut h, walls(&ROOM, true));
    add(&mut h, walls(&[(200.0, 50.0), (200.0, 249.0)], false));
    let marks = |h: &Harness<'_, CadApp>| h.state().session.gaps().len();
    let text = "中の線の端が離れています（すき間 1）";
    run(&mut h, "H");
    hover_model(&mut h, p(150.0, 100.0));
    let app = h.state();
    let shown = app.session.readout(app.cursor_model, &app.doc);
    assert_eq!(shown.as_deref(), Some(text));
    assert_eq!(marks(&h), 1, "塗る前から");
    assert!(!told(&h, text));
    click_model(&mut h, p(150.0, 100.0));
    assert!(eq_len(area(&hatches(&h)[0]), 40_000.0));
    assert!(told(&h, text));
    assert_eq!(errors(&h), Vec::<String>::new());
    // 塗った所を離れても、終えても残る。
    hover_model(&mut h, p(400.0, 100.0));
    assert_eq!(marks(&h), 1);
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(marks(&h), 1);
    add(&mut h, walls(&[(200.0, 249.0), (200.0, 250.0)], false));
    assert_eq!(marks(&h), 0, "直した");
    run(&mut h, "H");
    click_model(&mut h, p(150.0, 100.0));
    assert!(eq_len(area(hatches(&h).last().expect("塗り")), 20_000.0));
}
