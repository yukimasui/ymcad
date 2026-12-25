//! 文字（Issue #10 段階 1、ADR-0074）の選択・移動・編集・分解。打つ画面は `text_entry.rs`。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Point2;
use cad_core::{Entity, EntityId, Geometry, LayerId, Text};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::drag;
use super::file_dialog::{ctrl, shows};
use super::redo_ids::{click_model, run};
use super::{app, frame, hover, press, settle, CadApp, P1};

/// 高さ 40 の「ロ」が、(100, 100) から右へ 2 文字。
fn drawing_with_text() -> (Harness<'static, CadApp>, EntityId) {
    let mut h = app();
    hover(&mut h, P1);
    let text = Text::new(Point2::new(100.0, 100.0), 40.0, "ロロ");
    let entity = Entity::new(Geometry::Text(text), LayerId::ZERO);
    let app = h.state_mut();
    let command = Box::new(AddEntities::one("TEST", entity));
    app.session.apply_external(command, &mut app.doc);
    settle(&mut h);
    let id = h.state().doc.entities().ids().last().expect("足した");
    (h, id)
}

fn text_of(h: &Harness<'_, CadApp>, id: EntityId) -> Text {
    match h.state().doc.entities().get(id).map(|e| &e.geom) {
        Some(Geometry::Text(text)) => text.clone(),
        other => panic!("文字のはず: {other:?}"),
    }
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

/// 「ロ」の真ん中（線からも枠の端からも遠い）と、1 本目の線の上。
fn blank_and_stroke(text: &Text) -> (Point2, Point2) {
    let stroke = text.strokes()[0].clone();
    let on = stroke[0].lerp(stroke[1], 0.5);
    let points = text.strokes();
    let half = points[..points.len() / 2].iter().flatten();
    let area = half.fold(cad_core::geom::Aabb::EMPTY, |a, p| a.union_point(*p));
    (area.center(), on)
}

/// 大きく見える字の余白を押しても、後ろのものを邪魔しない。線の上なら拾える。小さく見えれば、
/// 字のどこを押しても拾える。
#[test]
fn a_text_is_picked_by_its_strokes_or_anywhere_when_small() {
    let (mut h, id) = drawing_with_text();
    let (blank, on) = blank_and_stroke(&text_of(&h, id));
    let middle = screen(&h, blank);
    h.state_mut().viewport.zoom_about(middle, 4.0);
    h.run_steps(2);
    click_model(&mut h, blank);
    assert_eq!(selected(&h), [], "余白");
    click_model(&mut h, on);
    assert_eq!(selected(&h), [id], "線の上");
    press(&mut h, egui::Key::Escape);
    h.state_mut().viewport.zoom_about(middle, 1.0 / 20.0);
    h.run_steps(2);
    click_model(&mut h, blank);
    assert_eq!(selected(&h), [id], "小さく見える");
}

/// 左へ囲む交差選択は字の線に触れれば、右へ囲む窓選択は枠ごと囲めば選ぶ。
#[test]
fn a_text_is_selected_by_a_window() {
    let (mut h, id) = drawing_with_text();
    let (blank, on) = blank_and_stroke(&text_of(&h, id));
    let area = text_of(&h, id).bbox().expanded(5.0);
    for (from, to, expected, what) in [
        (area.min, area.max, vec![id], "全部を窓で"),
        (area.min, on, vec![], "一部だけを窓で"),
        (on, area.min, vec![id], "一部だけを交差で"),
        (
            Point2::new(blank.x + 2.0, blank.y + 2.0),
            Point2::new(blank.x - 2.0, blank.y - 2.0),
            vec![],
            "余白の中だけを交差で",
        ),
    ] {
        press(&mut h, egui::Key::Escape);
        let (from, to) = (screen(&h, from), screen(&h, to));
        drag(&mut h, egui::PointerButton::Primary, from, to);
        assert_eq!(selected(&h), expected, "{what}");
    }
}

/// 選ぶと、つまみは置いた点に 1 つだけ出る。つまんで動かすと、向きも大きさもそのままで動く。
#[test]
fn the_grip_moves_the_text() {
    let (mut h, id) = drawing_with_text();
    let before = text_of(&h, id);
    let (_, on) = blank_and_stroke(&before);
    click_model(&mut h, on);
    let app = h.state();
    let pick = app.viewport.px_to_model_len(crate::app::PICK_RADIUS_PX);
    assert_eq!(app.session.grips(&app.doc, pick).len(), 1);
    click_model(&mut h, before.position);
    assert!(h.state().session.is_gripping());
    run(&mut h, "@30,-10");
    let mut expected = before.clone();
    expected.position = Point2::new(130.0, 90.0);
    assert_eq!(text_of(&h, id), expected);
    ctrl(&mut h, egui::Key::Z);
    assert_eq!(text_of(&h, id), before);
}

/// パネルに種類・中身・場所・高さ・角度が出て、MIRROR と SCALE の後も読める向きのまま追従する。
#[test]
fn the_panel_shows_the_text_and_editing_commands_apply() {
    let (mut h, id) = drawing_with_text();
    let (_, on) = blank_and_stroke(&text_of(&h, id));
    run(&mut h, "PROPERTIES");
    h.run_steps(4);
    click_model(&mut h, on);
    h.run_steps(2);
    for label in ["文字", "中身", "高さ", "角度"] {
        assert!(shows(&h, label), "{label}");
    }
    assert!(h.query_all_by_value("ロロ").next().is_some());
    for text in ["SCALE", "0,0", "0.5"] {
        run(&mut h, text);
    }
    let small = text_of(&h, id);
    assert!(eq_len(small.height, 20.0) && eq_len(small.position.x, 50.0));
    press(&mut h, egui::Key::Escape);
    h.state_mut().session.selection.insert(id);
    settle(&mut h);
    // 縦の軸で鏡像にして、元を消す。
    for text in ["MIRROR", "0,0", "0,10", "Y"] {
        run(&mut h, text);
    }
    let ids: Vec<_> = h.state().doc.entities().ids().collect();
    assert_eq!(ids.len(), 1);
    let mirrored = text_of(&h, ids[0]);
    assert!(mirrored.is_upright());
    let want = small.bbox();
    let got = mirrored.bbox();
    assert!(got.max.x < 0.0 && eq_len(got.center().y, want.center().y));
}

/// EXPLODE で字の線がポリラインに分かれる。取り消せる。
#[test]
fn explode_turns_a_text_into_polylines() {
    let (mut h, id) = drawing_with_text();
    let strokes = text_of(&h, id).strokes().len();
    let (_, on) = blank_and_stroke(&text_of(&h, id));
    click_model(&mut h, on);
    run(&mut h, "EXPLODE");
    let entities = h.state().doc.entities();
    assert_eq!(entities.len(), strokes);
    assert!(entities
        .iter()
        .all(|(_, e)| matches!(e.geom, Geometry::Polyline(_))));
    ctrl(&mut h, egui::Key::Z);
    assert!(matches!(text_of(&h, id).content.as_str(), "ロロ"));
    frame(&mut h, []);
}
