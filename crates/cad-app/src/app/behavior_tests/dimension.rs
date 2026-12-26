//! 寸法（Issue #9 段階 1、ADR-0068）の選択・つまみ・パネル・分解。作る操作は段階 2。

use cad_core::command::AddEntities;
use cad_core::dimension::{ArrowShape, TextPlace};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Point2;
use cad_core::{DimShape, DimStyle, Dimension, Entity, EntityId, Geometry, LayerId};
use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::drag;
use super::file_dialog::{ctrl, shows};
use super::redo_ids::{click_model, run};
use super::text_entry::click_label;
use super::{app, click, frame, hover, key_with, press, settle, CadApp, P1};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 幅 200 の線の、上に 50 離れた寸法。文字の高さは 25。
fn width(x: f64) -> Dimension {
    let shape = DimShape::Linear {
        a: p(x, 0.0),
        b: p(x + 200.0, 0.0),
        angle: None,
        line_at: p(x, 50.0),
    };
    let style = DimStyle {
        scale: 10.0,
        ..DimStyle::default()
    };
    Dimension::new(shape, style)
}

fn drawing(dims: Vec<Dimension>) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app();
    hover(&mut h, P1);
    let entities = dims.into_iter().map(|d| Geometry::Dimension(Box::new(d)));
    let entities = entities.map(|g| Entity::new(g, LayerId::ZERO)).collect();
    let app = h.state_mut();
    let command = Box::new(AddEntities::many("TEST", entities));
    app.session.apply_external(command, &mut app.doc);
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

fn dims(h: &Harness<'_, CadApp>) -> Vec<Dimension> {
    let entities = h.state().doc.entities().iter();
    let dims = entities.filter_map(|(_, e)| match &e.geom {
        Geometry::Dimension(d) => Some((**d).clone()),
        _ => None,
    });
    dims.collect()
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

/// 寸法線・補助線・矢印・数字のどれを押しても選べる。線の間の何も無い所では選べない。
#[test]
fn a_dimension_is_picked_by_any_of_its_parts() {
    let (mut h, ids) = drawing(vec![width(0.0)]);
    let digit = width(0.0).parts().text.strokes()[0].clone();
    for (at, expected, what) in [
        (p(60.0, 50.0), true, "寸法線"),
        (p(0.0, 30.0), true, "補助線"),
        (p(12.0, 51.0), true, "矢印"),
        (digit[0].lerp(digit[1], 0.5), true, "数字"),
        (p(60.0, 25.0), false, "線の間"),
    ] {
        click_model(&mut h, at);
        let expected = if expected { ids.clone() } else { vec![] };
        assert_eq!(selected(&h), expected, "{what}");
        press(&mut h, Key::Escape);
    }
    // 左へ囲む交差選択は、線の一部に触れれば選ぶ。右へ囲む窓選択は、全部を囲んだときだけ。
    let screen = |h: &Harness<'_, CadApp>, at| h.state().viewport.model_to_screen(at);
    for (from, to, expected) in [
        (p(80.0, 60.0), p(60.0, 40.0), true),
        (p(60.0, 40.0), p(80.0, 60.0), false),
        (p(-20.0, -6.0), p(220.0, 120.0), true),
        (p(80.0, 30.0), p(60.0, 20.0), false),
    ] {
        let (from, to) = (screen(&h, from), screen(&h, to));
        drag(&mut h, egui::PointerButton::Primary, from, to);
        assert_eq!(!selected(&h).is_empty(), expected, "{from:?} {to:?}");
        press(&mut h, Key::Escape);
    }
}

/// 測る点のつまみで値が変わり、寸法線のつまみで離れが、文字のつまみで場所が変わる。1 回で戻せる。
#[test]
fn grips_change_the_value_the_line_and_the_text() {
    let (mut h, ids) = drawing(vec![width(0.0)]);
    let text = width(0.0).parts().text.position;
    for (at, input, check) in [
        (
            p(200.0, 0.0),
            "@100,0",
            (|d| d.label() == "300" && eq_len(d.line_ends()[0].y, 50.0)) as fn(&Dimension) -> bool,
        ),
        (p(0.0, 50.0), "@7,30", |d| {
            d.label() == "200" && d.line_ends().iter().all(|e| eq_len(e.y, 80.0))
        }),
        (text, "@40,0", |d| {
            let moved = d.parts().text.position - width(0.0).parts().text.position;
            d.label() == "200" && eq_len(moved.x, 40.0) && eq_len(moved.y, 0.0)
        }),
    ] {
        h.state_mut().session.selection.insert(ids[0]);
        settle(&mut h);
        click_model(&mut h, at);
        assert!(h.state().session.is_gripping(), "{at:?}");
        run(&mut h, input);
        let after = dims(&h).remove(0);
        assert!(check(&after), "{at:?}: {after:?}");
        ctrl(&mut h, Key::Z);
        assert_eq!(dims(&h), [width(0.0)]);
        press(&mut h, Key::Escape);
    }
}

fn select_all(h: &mut Harness<'_, CadApp>) {
    run(h, "SELECTALL");
    run(h, "PR");
    settle(h);
}

/// 中身の欄に打って `Enter`。
fn type_content(h: &mut Harness<'_, CadApp>, text: &str) {
    let field = h.get_by_role(egui::accesskit::Role::MultilineTextInput);
    let at = field.rect().center();
    click(h, at);
    frame(h, [Event::Text(text.to_owned())]);
    press(h, Key::Enter);
    settle(h);
}

/// 項目名の右の、数値の欄に打って `Enter`。
fn set_number(h: &mut Harness<'_, CadApp>, label: &str, value: &str) {
    let label = h.get_by_label(label).rect();
    click(h, egui::pos2(label.left() + 130.0, label.center().y));
    frame(h, [Event::Text(value.to_owned())]);
    press(h, Key::Enter);
    settle(h);
}

/// パネルで、出す文字・大きさ・桁・矢印・文字の場所を変えられる。値そのものは打てない。
#[test]
fn the_panel_edits_how_a_dimension_looks() {
    let mut moved = width(0.0);
    moved.text_at = Some(p(30.0, 50.0));
    let (mut h, _) = drawing(vec![moved]);
    select_all(&mut h);
    for label in ["寸法", "種類", "長さ", "測った値", "矢印の大きさ"] {
        assert!(shows(&h, label), "{label}");
    }
    type_content(&mut h, "4-<>");
    assert_eq!(dims(&h)[0].label(), "4-200");
    for (label, value) in [
        ("文字の高さ", "3.5"),
        ("尺度 1:", "5"),
        ("値の倍率", "1.23456"),
    ] {
        set_number(&mut h, label, value);
    }
    set_number(&mut h, "小数の桁", "3");
    let d = dims(&h).remove(0);
    assert_eq!((d.style.text_height, d.style.scale), (3.5, 5.0));
    assert_eq!(d.label(), "4-246.912");
    set_number(&mut h, "小数の桁", "9");
    assert_eq!(dims(&h)[0], d);
    assert!(shows(&h, crate::properties_edit::BAD_DECIMALS));
    // 1 つ目はレイヤ。
    let list = |h: &Harness<'_, CadApp>| {
        let mut lists = h.query_all_by_role(egui::accesskit::Role::ComboBox);
        lists.nth(1).expect("矢印の形").rect().center()
    };
    let at = list(&h);
    click(&mut h, at);
    settle(&mut h);
    click_label(&mut h, "黒丸");
    settle(&mut h);
    assert_eq!(dims(&h)[0].style.arrow, ArrowShape::Dot);
    click_label(&mut h, "付ける");
    click_label(&mut h, "消す");
    let style = dims(&h)[0].style;
    assert!(style.thousands && !style.trim_zeros);
    click_label(&mut h, "元に戻す");
    settle(&mut h);
    assert_eq!(dims(&h)[0].text_at, None);
    assert!(!shows(&h, "元に戻す"));
}

/// パネルで、文字を線の間に置ける。線の切れた所には何も無く、文字は押せる。1 回で戻る。
#[test]
fn the_panel_puts_the_text_between_the_line() {
    let before = vec![width(0.0), width(300.0)];
    let (mut h, ids) = drawing(before.clone());
    select_all(&mut h);
    let choose = |h: &mut Harness<'_, CadApp>, name: &str| {
        // レイヤと矢印の次。
        let at = {
            let mut lists = h.query_all_by_role(egui::accesskit::Role::ComboBox);
            lists.nth(2).expect("文字の位置").rect().center()
        };
        click(h, at);
        settle(h);
        click_label(h, name);
        settle(h);
    };
    for place in [TextPlace::Between, TextPlace::Level] {
        choose(&mut h, place.label());
        assert!(dims(&h).iter().all(|d| d.style.text_place == place));
    }
    ctrl(&mut h, Key::Z);
    ctrl(&mut h, Key::Z);
    assert_eq!(dims(&h), before);
    choose(&mut h, "線の間");
    press(&mut h, Key::Escape);

    let dim = dims(&h).remove(0);
    let text = dim.parts().text;
    assert!(text.position.eq_tol(p(100.0, 50.0)));
    let gap = 0.5 * text.layout().width() + 0.5 * dim.style.text_gap * dim.style.scale;
    let digit = text.strokes()[0].clone();
    for (at, is_hit) in [
        (p(60.0, 50.0), true),
        (digit[0].lerp(digit[1], 0.5), true),
        (p(100.0 - gap, 50.0), false),
    ] {
        let near = h.state().viewport.px_to_model_len(2.0);
        assert_eq!(dim.dist_to(at) < near, is_hit, "{at:?}");
        if is_hit {
            click_model(&mut h, at);
            assert_eq!(selected(&h), ids[..1], "{at:?}");
            press(&mut h, Key::Escape);
        }
    }
}

/// 寸法だけを複数選ぶと、まとめて変えられ、1 回で戻る。中身を消すと、測った値に戻る。
#[test]
fn several_dimensions_are_changed_together() {
    let mut noted = width(300.0);
    noted.text = Some("<> 以上".to_owned());
    let before = vec![width(0.0), noted];
    let (mut h, _) = drawing(before.clone());
    select_all(&mut h);
    set_number(&mut h, "尺度 1:", "50");
    assert!(dims(&h).iter().all(|d| d.style.scale == 50.0));
    ctrl(&mut h, Key::Z);
    assert_eq!(dims(&h), before);
    type_content(&mut h, "約 <>");
    let labels: Vec<_> = dims(&h).iter().map(Dimension::label).collect();
    assert_eq!(labels, ["約 200", "約 200"]);
    let field = h.get_by_role(egui::accesskit::Role::MultilineTextInput);
    let at = field.rect().center();
    click(&mut h, at);
    frame(
        &mut h,
        key_with(Key::A, Modifiers::CTRL.plus(Modifiers::COMMAND)),
    );
    press(&mut h, Key::Backspace);
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert!(dims(&h).iter().all(|d| d.text.is_none()));
}
