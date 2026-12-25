//! ポリラインの円弧の区間（ふくらみ。Issue #120）を、画面の操作で確かめる。
//!
//! 弧の計算そのものは `cad-core` のテストが持つ。ここで固定するのは、画面の操作のどれもが
//! **弦ではなく弧**を相手にすること（弦のままの処理が 1 つ残っていても、ほかは正しく見える）。

use cad_core::command::{AddEntities, DefineComponent};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2, PolyVertex, Polyline, Vec2};
use cad_core::snap::{SnapKind, SnapModes};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::file_dialog::lines_of;
use super::redo_ids::run;
use super::{
    app, click, frame, hover, key_with, press, press_ribbon, settle, type_text, CadApp, LineKind,
    P1,
};
use crate::grips::Handle;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// (100, 200) → (200, 200) が下へふくらむ半円（底は (150, 150)、中心は (150, 200)）で、
/// そこから上へ (200, 260) まで直線のポリライン。
fn hook() -> Polyline {
    Polyline::with_bulges(
        vec![
            PolyVertex::new(p(100.0, 200.0), 1.0),
            PolyVertex::new(p(200.0, 200.0), 0.0),
            PolyVertex::new(p(200.0, 260.0), 0.0),
        ],
        false,
    )
}

/// 図形を足した状態。足した ID を順に返す。
fn app_with(geoms: Vec<Geometry>) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app();
    hover(&mut h, P1);
    let entities = geoms
        .into_iter()
        .map(|g| Entity::new(g, LayerId::ZERO))
        .collect();
    let app = h.state_mut();
    app.session
        .apply_external(Box::new(AddEntities::many("TEST", entities)), &mut app.doc);
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

/// モデル座標の点に乗せる。履歴で作図領域が縮むので、画面の位置は毎回求める。
fn hover_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
}

fn click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    click(h, pos);
}

fn polyline(h: &Harness<'_, CadApp>, id: EntityId) -> Polyline {
    match h.state().doc.entities().get(id).map(|e| &e.geom) {
        Some(Geometry::Polyline(p)) => p.clone(),
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

/// 弧の上に乗せると強調され、クリックで選べる。弦の上（何も描かれていない所）では何も起きない。
#[test]
fn an_arc_is_highlighted_and_picked_on_the_arc() {
    let (mut h, ids) = app_with(vec![Geometry::Polyline(hook())]);
    hover_at(&mut h, p(150.0, 200.0));
    assert!(h.state().hover.highlighted().is_empty(), "弦の上");
    click_at(&mut h, p(150.0, 200.0));
    assert!(h.state().session.selection.is_empty(), "弦の上");
    press(&mut h, egui::Key::Escape);

    hover_at(&mut h, p(150.0, 150.0));
    assert_eq!(h.state().hover.highlighted(), ids, "弧の底");
    click_at(&mut h, p(150.0, 150.0));
    assert_eq!(h.state().session.selection.to_vec(), ids);
}

/// 弧の中点のグリップを掴んで動かすと、両端はそのままで、置いた点を通る弧になる。Undo 1 回で戻る。
#[test]
fn dragging_the_grip_on_an_arc_changes_its_bulge() {
    let (mut h, ids) = app_with(vec![Geometry::Polyline(hook())]);
    // 選択は弧の途中で。中点にはグリップが出るので、選んだ後のクリックは掴む操作になる。
    click_at(&mut h, p(115.0, 164.3));
    assert_eq!(h.state().session.selection.to_vec(), ids, "前提: 選んだ");
    hover_at(&mut h, p(150.0, 150.0));
    let hovered = h.state().hover.hovered_grip().map(|g| g.label());
    assert_eq!(hovered.as_deref(), Some("ふくらみを変える"));

    click_at(&mut h, p(150.0, 150.0));
    assert_eq!(h.state().session.hot_grips()[0].handle, Handle::Bulge(0));
    // 弦の反対側へ引く → ふくらむ向きが変わる。
    hover_at(&mut h, p(165.0, 230.0));
    let to = h.state().cursor_model.expect("キャンバスの上");
    click_at(&mut h, p(165.0, 230.0));
    let moved = polyline(&h, ids[0]);
    assert!(moved.points().eq(hook().points()), "頂点は動かない");
    assert_eq!(
        moved.vertices[1..],
        hook().vertices[1..],
        "ほかの区間も同じ"
    );
    assert!(moved.vertices[0].bulge < 0.0, "反対側へふくらむ: {moved:?}");
    assert!(eq_len(moved.dist_to(to), 0.0), "置いた点を通る");
    assert_eq!(h.state().session.selection.to_vec(), ids, "選択は残る");

    type_text(&mut h, "U");
    press(&mut h, egui::Key::Enter);
    assert_eq!(polyline(&h, ids[0]), hook());
}

/// 点を指定しているとき、弧の中点・中心・弧の上の点に吸い付く。弦の中点には吸い付かない。
#[test]
fn the_cursor_snaps_to_the_points_of_an_arc() {
    let (mut h, _) = app_with(vec![Geometry::Polyline(hook())]);
    // 最近点は、はじめは切ってある（ADR-0055）。
    h.state_mut().snap.set_modes(SnapModes::all());
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    let mut snapped = |at: Point2| {
        // 前に吸い付いた点を引きずらないよう、いったん離れる。
        hover_at(&mut h, p(300.0, 100.0));
        hover_at(&mut h, at);
        h.state().snapped.map(|s| (s.kind, s.point))
    };
    let near = |got: Option<(SnapKind, Point2)>, kind, at: Point2| match got {
        Some((k, q)) => k == kind && q.eq_tol(at),
        None => false,
    };
    let got = snapped(p(151.0, 151.0));
    assert!(near(got, SnapKind::Midpoint, p(150.0, 150.0)), "{got:?}");
    let got = snapped(p(151.0, 201.0));
    assert!(near(got, SnapKind::Center, p(150.0, 200.0)), "{got:?}");
    // 弧の上で、ほかの点から離れた所（中心から左下 45 度の向き）。画面の位置は丸まるので、
    // 吸い付いた点が弧の上にあることを見る。
    let diagonal = 50.0 * 0.5_f64.sqrt();
    let on_arc = p(150.0 - diagonal, 200.0 - diagonal);
    let got = snapped(on_arc + Vec2::new(-1.0, -1.0));
    let Some((SnapKind::Nearest, at)) = got else {
        panic!("弧の上の点に吸い付くはず: {got:?}");
    };
    assert!(eq_len(at.dist(p(150.0, 200.0)), 50.0), "弧の上: {at:?}");
    assert!(at.dist(on_arc) < 0.5, "カーソルの近く: {at:?}");
}

/// TRIM: 弧をまたぐ線分に乗せると、消える部分が弧の上の交点から始まる。クリックの結果も同じ。
#[test]
fn trim_cuts_at_the_arc_and_not_at_the_chord() {
    // 弧の底を縦に横切る線分（弦 y = 200 とも交わる位置だが、弦には線が無い）。
    let (mut h, ids) = app_with(vec![
        Geometry::Polyline(hook()),
        Geometry::Line(Line::new(p(150.0, 120.0), p(150.0, 240.0))),
    ]);
    type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);
    hover_at(&mut h, p(150.0, 130.0));
    assert_eq!(h.state().hover.highlighted(), [ids[1]], "前提: 線分");
    let preview = h.state().hover.entity_preview().expect("消える部分が出る");
    let [Geometry::Line(removed)] = preview.removed.as_slice() else {
        panic!("線分 1 本のはず: {preview:?}");
    };
    let ends = [removed.a, removed.b];
    assert!(ends.iter().any(|e| e.eq_tol(p(150.0, 150.0))), "{ends:?}");
    assert!(ends.iter().any(|e| e.eq_tol(p(150.0, 120.0))), "{ends:?}");
    click_at(&mut h, p(150.0, 130.0));
    let left: Vec<Line> = h
        .state()
        .doc
        .entities()
        .iter()
        .filter_map(|(_, e)| match e.geom {
            Geometry::Line(l) => Some(l),
            _ => None,
        })
        .collect();
    let [left] = left.as_slice() else {
        panic!("1 本残るはず: {left:?}");
    };
    assert!(
        eq_len(left.length(), 90.0),
        "弧から上（150 から 240）が残る: {left:?}"
    );
}

/// 選んだポリラインのプロパティに、円弧の区間の数と半径、弧に沿った長さが出る。
#[test]
fn the_panel_shows_the_length_along_the_arc() {
    let (mut h, _) = app_with(vec![Geometry::Polyline(hook())]);
    frame(&mut h, key_with(egui::Key::Num1, egui::Modifiers::CTRL));
    settle(&mut h);
    click_at(&mut h, p(115.0, 164.3));
    assert!(h.query_by_label("円弧の区間").is_some());
    assert!(h.query_by_label("1（半径 50）").is_some(), "数と半径");
    // 半円 50π + 直線 60。
    let length = 50.0 * std::f64::consts::PI + 60.0;
    assert!(
        h.query_by_label(&format!("{length:.4}")).is_some(),
        "{length:.4} が出る"
    );
}

/// 途中の `Esc` は、ここまでに引いた区間を 1 本のポリラインとして残す（Issue #140）。`Ctrl+Z` 1 回で消える。
/// リボンや、コンポーネントのパネルの「配置」でほかのコマンドを始めたときも同じ。始点だけなら、残すものが無い。
#[test]
fn escape_midway_keeps_the_segments_drawn_so_far() {
    let started = |points: &[Point2]| {
        let mut h = app();
        hover(&mut h, P1);
        run(&mut h, "PL");
        for at in points {
            click_at(&mut h, *at);
        }
        h
    };
    let only = |h: &Harness<'_, CadApp>| {
        let ids: Vec<EntityId> = h.state().doc.entities().ids().collect();
        assert_eq!(ids.len(), 1, "1 本だけ");
        polyline(h, ids[0])
    };
    let told = |h: &Harness<'_, CadApp>| lines_of(h, LineKind::Info).pop().expect("案内");

    let mut h = started(&[p(100.0, 100.0), p(200.0, 100.0), p(200.0, 180.0)]);
    run(&mut h, "A");
    click_at(&mut h, p(120.0, 200.0));
    // 4 つ目の区間は、円弧の途中の点を指しただけ。
    run(&mut h, "S");
    click_at(&mut h, p(80.0, 160.0));
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().session.active_command(), None);
    assert_eq!(
        told(&h),
        "ここまでの 3 区間を残しました（Ctrl+Z で消せます）"
    );
    let kept = only(&h);
    assert!(!kept.closed && kept.vertices.len() == 4, "{kept:?}");
    assert!(kept.vertices[2].bulge != 0.0, "円弧のまま: {kept:?}");
    ctrl_z(&mut h);
    assert!(h.state().doc.entities().is_empty(), "1 回で消える");

    let place = |h: &mut Harness<'_, CadApp>| {
        let part = Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0)));
        let part = vec![Entity::new(part, LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, part);
        let app = h.state_mut();
        app.session.apply_external(Box::new(define), &mut app.doc);
        app.component_panel.toggle();
        settle(h);
        let button = h.get_by_role_and_label(Role::Button, "配置").rect();
        click(h, button.center());
    };
    type Begin<'a> = &'a dyn Fn(&mut Harness<'_, CadApp>);
    let others: [(&str, Begin<'_>); 2] =
        [("LINE", &|h| press_ribbon(h, "LINE")), ("INSERT", &place)];
    for (name, begin) in others {
        let mut h = started(&[p(100.0, 100.0), p(200.0, 100.0)]);
        begin(&mut h);
        assert_eq!(h.state().session.active_command(), Some(name));
        assert_eq!(only(&h).vertices.len(), 2, "{name}");
        assert_eq!(
            told(&h),
            "ここまでの 1 区間を残しました（Ctrl+Z で消せます）",
            "{name}"
        );
    }

    let mut h = started(&[p(100.0, 100.0)]);
    press(&mut h, egui::Key::Escape);
    assert!(h.state().doc.entities().is_empty());
    assert_eq!(told(&h), "*取り消し*");
}

/// 円弧を引いている間のラバーバンドは、弦ではなく弧の形で画面に出る。直交（F8）を効かせて
/// 真横へ引けば、ぴったり半円になる（長穴の描き方）。
#[test]
fn the_rubber_band_of_an_arc_is_drawn_round() {
    let mut h = app();
    hover(&mut h, P1);
    type_text(&mut h, "PL");
    press(&mut h, egui::Key::Enter);
    click_at(&mut h, p(100.0, 100.0));
    press(&mut h, egui::Key::F8);
    click_at(&mut h, p(200.0, 101.0));
    type_text(&mut h, "A");
    press(&mut h, egui::Key::Enter);
    hover_at(&mut h, p(203.0, 160.0));

    // 線（(100, 100) → (200, 100)）から (200, 160) へ、右へふくらむ半円。いちばん右は (230, 130)。
    let tip = h.state().viewport.model_to_screen(p(230.0, 130.0));
    let reaches_tip = h.output().shapes.iter().any(|s| match &s.shape {
        egui::Shape::Path(path) => path.points.iter().any(|q| q.distance(tip) < 1.0),
        _ => false,
    });
    assert!(reaches_tip, "弧の頂点 {tip:?} を通る線が無い");

    // 数値だけ打てば、弦がその長さの半円になる（直接距離入力）。弧に沿った長さと取り違えないよう、
    // 欄にも履歴にも「弦の長さ」と出る。
    assert!(h.query_by_label("弦の長さ").is_some());
    assert!(h.query_by_label("長さ").is_none());
    type_text(&mut h, "60");
    press(&mut h, egui::Key::Enter);
    let typed = lines_of(&h, LineKind::Input);
    assert_eq!(typed.last().map(String::as_str), Some("> 弦の長さ 60.0000"));
    press(&mut h, egui::Key::Enter);
    let id = h.state().doc.entities().ids().next().expect("描けた");
    let v = polyline(&h, id).vertices;
    assert!(
        (v[2].point - v[1].point).eq_tol(Vec2::new(0.0, 60.0)),
        "{v:?}"
    );
    assert!(eq_len(v[1].bulge, 1.0), "{v:?}");
}
