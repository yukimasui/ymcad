//! 作ったものを後のコマンドが指している状態で、取り消してからやり直す（Issue #92、ADR-0051）。
//!
//! やり直しで ID が変わると、後のコマンドのやり直しが失敗してその 1 手が失われたり、図形が
//! 存在しないレイヤに付いて描かれなくなったりする。コマンドごとの網羅は `cad-core` にあり、
//! ここでは実際の打鍵とクリックで、画面から見て元に戻ることを確かめる。

use cad_core::command::{DefineComponent, InsertInstance, SetBinding, SetDefinitionParams};
use cad_core::component::{Binding, DefinitionId, ParamDecl, Placement, Slot};
use cad_core::expr::parse;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{
    app, app_with_dynamic, click, focus_layer_name_field, hover, model, press, settle, type_text,
    CadApp, P1, P2,
};
use crate::cmdline::LineKind;

/// コマンドを打って Enter で実行する。
pub(super) fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// 図面にある図形（ID つき）。
pub(super) fn drawing(h: &Harness<'_, CadApp>) -> Vec<(EntityId, Entity)> {
    h.state()
        .doc
        .entities()
        .iter()
        .map(|(id, e)| (id, e.clone()))
        .collect()
}

pub(super) fn errors(h: &Harness<'_, CadApp>) -> Vec<String> {
    h.state()
        .session
        .cmdline
        .history()
        .filter(|l| l.kind == LineKind::Error)
        .map(|l| l.text.clone())
        .collect()
}

fn undo(h: &mut Harness<'_, CadApp>, steps: usize) {
    for _ in 0..steps {
        run(h, "U");
    }
}

/// `steps` 回やり直す。どれもエラーにならないこと。
fn redo(h: &mut Harness<'_, CadApp>, steps: usize) {
    for i in 1..=steps {
        run(h, "REDO");
        assert_eq!(errors(h), Vec::<String>::new(), "{i} 回目のやり直し");
    }
}

/// モデル座標の点をクリックする。履歴が伸びると作図領域が縮むので、画面座標は直前に取る。
pub(super) fn click_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    click(h, pos);
}

/// `at` をクリックして、図形を 1 つだけ選ぶ。
pub(super) fn select_at(h: &mut Harness<'_, CadApp>, at: Point2) -> EntityId {
    click_model(h, at);
    match h.state().session.selection.to_vec()[..] {
        [id] => id,
        ref other => panic!("1 つ選べるはず: {other:?}"),
    }
}

/// `P1` から `P2` へ線を描き、その中点を返す。
fn draw_line(h: &mut Harness<'_, CadApp>) -> Point2 {
    hover(h, P1);
    run(h, "L");
    let (a, b) = (model(h, P1), model(h, P2));
    click_model(h, a);
    click_model(h, b);
    press(h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool(), "前提: LINE を終えた");
    assert_eq!(drawing(h).len(), 1, "前提: 線が 1 本");
    Line::new(a, b).midpoint()
}

/// 選んである図形を MOVE で動かす。
fn move_selection(h: &mut Harness<'_, CadApp>) {
    let before = drawing(h);
    run(h, "M");
    click(h, egui::pos2(300.0, 200.0));
    click(h, egui::pos2(360.0, 230.0));
    assert!(!h.state().session.has_active_tool(), "前提: MOVE を終えた");
    assert_ne!(drawing(h), before, "前提: 動いた");
}

/// (A) 線を描いて動かし、2 手取り消して 2 手やり直すと、動かした後の線に戻る。
#[test]
fn redo_moves_the_redrawn_line_again() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        let middle = draw_line(&mut h);
        select_at(&mut h, middle);
        move_selection(&mut h);
        let moved = drawing(&h);

        undo(&mut h, 2);
        assert!(drawing(&h).is_empty(), "前提: 2 手とも取り消した");
        redo(&mut h, 2);

        assert_eq!(drawing(&h), moved, "動的入力 {on}");
    }
}

/// (B) レイヤを足して現在レイヤにし、円を描く（2 手。切り替えは数えない）。全部取り消してやり直すと、円はそのレイヤに戻り、
/// クリックで選べる（存在しないレイヤに付いた図形は、描かれず選べもしない）。
#[test]
fn redo_puts_the_circle_back_on_the_recreated_layer() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        focus_layer_name_field(&mut h);
        type_text(&mut h, "壁");
        let add = h
            .get_by_role_and_label(egui::accesskit::Role::Button, "追加")
            .rect()
            .center();
        click(&mut h, add);
        // 現在レイヤの丸ボタンは 1 行に 1 つ。足したレイヤはいちばん下の行。
        let current = h
            .query_all_by_role(egui::accesskit::Role::RadioButton)
            .map(|n| n.rect().center())
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .expect("レイヤの行があるはず");
        click(&mut h, current);
        let wall = h.state().doc.layers().by_name("壁").expect("前提: 足した");
        assert_eq!(h.state().doc.layers().current(), wall, "前提: 現在レイヤ");

        hover(&mut h, P1);
        run(&mut h, "C");
        let (center, on_circle) = (model(&h, P1), model(&h, P2));
        click_model(&mut h, center);
        click_model(&mut h, on_circle);
        let drawn = drawing(&h);
        assert_eq!(drawn.len(), 1, "前提: 円が 1 つ");
        assert_eq!(drawn[0].1.layer, wall, "前提: 足したレイヤに描いた");

        undo(&mut h, 2);
        assert!(
            h.state().doc.layers().by_name("壁").is_none(),
            "前提: 2 手とも取り消した"
        );
        redo(&mut h, 2);

        assert_eq!(drawing(&h), drawn, "動的入力 {on}");
        assert_eq!(
            h.state().doc.layers().current(),
            wall,
            "現在レイヤも戻る（動的入力 {on}）"
        );
        assert_eq!(select_at(&mut h, on_circle), drawn[0].0, "動的入力 {on}");
    }
}

/// 線を描き、COMPONENT（基点は `P1`、名前は既定）でインスタンスに置き換える。線の中点を返す。
fn draw_component(h: &mut Harness<'_, CadApp>) -> Point2 {
    let middle = draw_line(h);
    select_at(h, middle);
    run(h, "COMPONENT");
    click(h, P1);
    press(h, egui::Key::Enter);
    let made = drawing(h);
    assert!(
        matches!(made[..], [(_, ref e)] if matches!(e.geom, Geometry::Instance(_))),
        "前提: インスタンス 1 つに置き換わった: {made:?}"
    );
    middle
}

/// (C) 線を描いてコンポーネントにし、2 手取り消して 2 手やり直すと、またインスタンスに置き換わる。
#[test]
fn redo_replaces_the_redrawn_line_with_the_component_again() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        draw_component(&mut h);
        let made = drawing(&h);

        undo(&mut h, 2);
        assert!(drawing(&h).is_empty(), "前提: 2 手とも取り消した");
        assert!(h.state().doc.definitions().is_empty(), "前提");
        redo(&mut h, 2);

        assert_eq!(drawing(&h), made, "動的入力 {on}");
        assert_eq!(h.state().doc.definitions().len(), 1, "動的入力 {on}");
    }
}

/// COMPONENT が置いたインスタンスを動かした後でも、3 手とも戻る。
#[test]
fn redo_moves_the_instance_made_by_component_again() {
    let mut h = app();
    let middle = draw_component(&mut h);
    select_at(&mut h, middle);
    move_selection(&mut h);
    let moved = drawing(&h);

    undo(&mut h, 3);
    assert!(drawing(&h).is_empty(), "前提: 3 手とも取り消した");
    redo(&mut h, 3);

    assert_eq!(drawing(&h), moved);
}

// ---- インプレース編集 --------------------------------------------------------
//
// 編集中の図形は、入ったときに置かれた図形の ID と「それより後に作られた」ことで見分けている
// （`editing.rs`）。やり直しで ID が変わると、どちらの見分け方も外れる。

/// (100, 100)-(130, 100) の線 1 本の定義（終点 X に式 `幅`）と、それを置いた図面。
/// インスタンスの上の点も返す。
pub(super) fn with_bound_component(h: &mut Harness<'_, CadApp>) -> (DefinitionId, Point2) {
    let doc = &mut h.state_mut().doc;
    let line = Line::new(Point2::ORIGIN, Point2::new(30.0, 0.0));
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "窓",
        Point2::ORIGIN,
        vec![Entity::new(Geometry::Line(line), LayerId::ZERO)],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("窓").expect("窓");
    doc.apply(Box::new(SetDefinitionParams::new(
        "PARAM",
        def,
        vec![ParamDecl::number("幅", 30.0)],
    )))
    .expect("宣言");
    doc.apply(Box::new(SetBinding::new(
        "BIND",
        def,
        Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
    )))
    .expect("束縛");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::at(Point2::new(100.0, 100.0)),
        LayerId::ZERO,
    )))
    .expect("配置");
    settle(h);
    (def, Point2::new(115.0, 100.0))
}

/// EDITCOMP で `at` のインスタンスの編集に入る。
pub(super) fn enter_edit(h: &mut Harness<'_, CadApp>, at: Point2) {
    run(h, "EDITCOMP");
    click_model(h, at);
    assert!(h.state().session.editing().is_some(), "前提: 編集中");
}

/// 編集に入った 1 手を取り消してやり直しても、ENDCOMP で式の束縛が落ちない。
#[test]
fn redo_of_entering_an_edit_keeps_the_bindings() {
    let mut h = app();
    hover(&mut h, P1);
    let (def, on_instance) = with_bound_component(&mut h);
    let definition = |h: &Harness<'_, CadApp>| {
        let d = h.state().doc.definitions().get(def);
        d.expect("定義は残っているはず").clone()
    };
    let before = definition(&h);
    assert_eq!(before.bindings.len(), 1, "前提");
    enter_edit(&mut h, on_instance);

    undo(&mut h, 1);
    redo(&mut h, 1);
    run(&mut h, "ENDCOMP");

    assert!(h.state().session.editing().is_none(), "編集を終えた");
    assert_eq!(definition(&h).bindings, before.bindings);
}

/// 編集に入る前に描いた線は、取り消してやり直しても編集の外のまま。ENDCOMP で定義に取り込まれない。
#[test]
fn a_line_redrawn_by_redo_stays_outside_the_edit() {
    let mut h = app();
    hover(&mut h, P1);
    let (def, on_instance) = with_bound_component(&mut h);
    run(&mut h, "L");
    click(&mut h, P1);
    click(&mut h, P2);
    press(&mut h, egui::Key::Enter);
    let line = drawing(&h).pop().expect("描いた線");
    enter_edit(&mut h, on_instance);

    undo(&mut h, 2);
    redo(&mut h, 2);
    run(&mut h, "ENDCOMP");

    assert!(drawing(&h).contains(&line), "線は図面に残る");
    let d = h.state().doc.definitions().get(def).expect("定義");
    assert_eq!(d.entities.len(), 1, "定義の中身は元の 1 本だけ");
}
