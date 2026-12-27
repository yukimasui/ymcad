//! 図形を変えたときに、測っている寸法がどうなるか（Issue #153、ADR-0069 決定 5）。

use cad_core::command::{
    DefineComponent, InsertInstance, SetBinding, SetDefinitionParams, SetInstanceOverride,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::expr::{parse, Value};
use cad_core::geom::corner::{all_corners, CornerKind};
use cad_core::geom::{Point2, Polyline};
use cad_core::{Entity, EntityId, Geometry, LayerId};

use super::context_menu::drag;
use super::dim_command::{add, dims, hover_model, labels, line, p, preview, shows, with};
use super::redo_ids::{click_model, drawing, run};
use super::{press, settle};

fn length(a: Point2, b: Point2, line_at: Point2) -> Geometry {
    let shape = DimShape::Linear {
        a,
        b,
        angle: None,
        line_at,
    };
    Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())))
}

/// 4 つの角を丸めた 300 × 200 の矩形と、下の辺・右の辺の寸法。
fn rounded() -> Vec<Geometry> {
    let sharp = Polyline::rectangle(p(100.0, 100.0), p(400.0, 300.0));
    let kind = CornerKind::Fillet { radius: 40.0 };
    let corner = p(400.0, 100.0);
    vec![
        all_corners(&sharp, kind).unwrap().first,
        length(p(100.0, 100.0), corner, p(100.0, 60.0)),
        length(corner, p(400.0, 300.0), p(440.0, 100.0)),
    ]
}

/// 受け入れ基準: 角を全部丸めた矩形。MOVE では一緒に動き、STRETCH では値が変わり、置いていくコマンドでは知らせる。
#[test]
fn a_rounded_rectangle_keeps_its_dimensions_true() {
    for (how, words, after, told) in [
        ("MOVE", &["0,0", "50,20"][..], ["300", "200"], None),
        (
            "ROTATE",
            &["0,0", "90"][..],
            ["300", "200"],
            Some("寸法 2 つは付いてきていません"),
        ),
        // 移動だけなら MOVE と、向きも合わせれば ROTATE と同じ。
        ("ALIGN", &["0,0", "50,20", ""][..], ["300", "200"], None),
        (
            "ALIGN",
            &["0,0", "50,20", "10,0", "50,30"][..],
            ["300", "200"],
            Some("寸法 2 つは付いてきていません"),
        ),
        (
            "MIRROR",
            &["450,0", "450,100"][..],
            ["300", "200"],
            Some("寸法 2 つは付いてきていません"),
        ),
    ] {
        let mut h = with(rounded());
        let before = drawing(&h);
        h.state_mut().session.selection.insert(before[0].0);
        run(&mut h, how);
        for word in words {
            run(&mut h, word);
        }
        if how == "MIRROR" {
            run(&mut h, "Y");
        }
        assert_ne!(drawing(&h)[0], before[0], "{how}: 矩形は動いた");
        assert_eq!(labels(&h), after, "{how}");
        assert_eq!(shows(&h, "付いてきていません"), told.is_some(), "{how}");
        if let Some(told) = told {
            assert!(shows(&h, told), "{how}");
        } else {
            let by = p(50.0, 20.0) - Point2::ORIGIN;
            let moved = |g: &Geometry| g.translated(by);
            let expected: Vec<Geometry> = rounded()[1..].iter().map(moved).collect();
            let now = drawing(&h).into_iter().skip(1).map(|(_, e)| e.geom);
            assert_eq!(now.collect::<Vec<_>>(), expected);
        }
        press(&mut h, egui::Key::Escape);
        run(&mut h, "U");
        assert_eq!(drawing(&h), before, "{how}");
    }
}

/// つまみを引いている間も、付いてくる寸法が見える。離したときと同じ形。
#[test]
fn dragging_a_grip_shows_the_dimension_it_will_have() {
    let (a, b) = (p(100.0, 100.0), p(400.0, 100.0));
    let mut h = with(vec![
        line((a.x, a.y), (b.x, b.y)),
        length(a, b, p(100.0, 60.0)),
    ]);
    click_model(&mut h, p(200.0, 100.0));
    click_model(&mut h, b);
    hover_model(&mut h, p(500.0, 100.0));
    let shown: Vec<Dimension> = preview(&h)
        .into_iter()
        .filter_map(|g| match g {
            Geometry::Dimension(d) => Some(*d),
            _ => None,
        })
        .collect();
    assert_eq!(shown.len(), 1);
    assert_ne!(shown[0].label(), "300");
    assert_eq!(labels(&h), ["300"], "図面はまだ変わっていない");
    click_model(&mut h, p(500.0, 100.0));
    assert_eq!(dims(&h), shown);
}

/// 受け入れ基準: 部品の値・既定値を変えると、測っている寸法の値も変わり、1 回で両方戻る。中身を編集しても同じ。
#[test]
fn a_part_carries_its_dimension() {
    let mut h = with(vec![]);
    let app = h.state_mut();
    let contents = vec![Entity::new(line((0.0, 0.0), (200.0, 0.0)), LayerId::ZERO)];
    let define = DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, contents);
    app.session.apply_external(Box::new(define), &mut app.doc);
    let def = app.doc.definitions().by_name("窓").unwrap();
    for at in [p(100.0, 100.0), p(100.0, 300.0)] {
        let insert = InsertInstance::new("INSERT", def, Placement::at(at), LayerId::ZERO);
        app.session.apply_external(Box::new(insert), &mut app.doc);
    }
    let measured = |y| length(p(100.0, y), p(300.0, y), p(100.0, y - 40.0));
    add(&mut h, vec![measured(100.0), measured(300.0)]);
    let parts: Vec<EntityId> = drawing(&h).iter().take(2).map(|(id, _)| *id).collect();

    // 中身を編集して抜けると、編集した所でも、もう 1 つの配置でも変わる。
    let before = drawing(&h);
    h.state_mut().session.selection.insert(parts[0]);
    run(&mut h, "EDITCOMP");
    click_model(&mut h, p(200.0, 100.0));
    click_model(&mut h, p(300.0, 100.0));
    run(&mut h, "@50,0");
    assert_eq!(labels(&h), ["250", "200"]);
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "ENDCOMP");
    assert_eq!(labels(&h), ["250", "250"]);
    assert!(shows(&h, "寸法 1 つの値が変わりました"));
    run(&mut h, "U");
    assert_eq!(labels(&h), ["250", "200"], "1 回で、編集の終わりの手前へ");
    run(&mut h, "U");
    run(&mut h, "U");
    assert_eq!(drawing(&h), before);

    let apply = |h: &mut egui_kittest::Harness<'_, super::CadApp>, cmd| {
        let app = h.state_mut();
        app.session.apply_external(cmd, &mut app.doc);
        settle(h);
    };
    let params = vec![ParamDecl::number("幅", 200.0)];
    apply(
        &mut h,
        Box::new(SetDefinitionParams::new("PARAM", def, params)),
    );
    let bind = Binding::new(0, Slot::LineBx, parse("幅").unwrap());
    apply(&mut h, Box::new(SetBinding::new("BIND", def, bind)));
    let before = drawing(&h);
    let wider = SetInstanceOverride::set("PARAM", parts[0], "幅", Value::Number(350.0));
    apply(&mut h, Box::new(wider));
    assert_eq!(labels(&h), ["350", "200"]);
    let params = vec![ParamDecl::number("幅", 120.0)];
    apply(
        &mut h,
        Box::new(SetDefinitionParams::new("PARAM", def, params)),
    );
    assert_eq!(
        labels(&h),
        ["350", "120"],
        "値を決めた配置は、既定値では変わらない"
    );
    run(&mut h, "U");
    run(&mut h, "U");
    assert_eq!(drawing(&h), before);
}

/// 幅 200 の「窓」（横の線の右端と縦の線が、式「幅」で決まる）を (100, 100) に置いた図面と、その配置。
fn window() -> (egui_kittest::Harness<'static, super::CadApp>, EntityId) {
    let mut h = with(vec![]);
    let app = h.state_mut();
    let shapes = [
        line((0.0, 0.0), (200.0, 0.0)),
        line((200.0, 0.0), (200.0, 80.0)),
    ];
    let contents = shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
    let define = DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, contents);
    app.session.apply_external(Box::new(define), &mut app.doc);
    let def = app.doc.definitions().by_name("窓").unwrap();
    let params = vec![ParamDecl::number("幅", 200.0)];
    let mut commands: Vec<Box<dyn cad_core::Command>> =
        vec![Box::new(SetDefinitionParams::new("PARAM", def, params))];
    for (entity, slot) in [(0, Slot::LineBx), (1, Slot::LineAx), (1, Slot::LineBx)] {
        let bind = Binding::new(entity, slot, parse("幅").unwrap());
        commands.push(Box::new(SetBinding::new("BIND", def, bind)));
    }
    let at = Placement::at(p(100.0, 100.0));
    commands.push(Box::new(InsertInstance::new(
        "INSERT",
        def,
        at,
        LayerId::ZERO,
    )));
    for cmd in commands {
        app.session.apply_external(cmd, &mut app.doc);
    }
    let part = drawing(&h)[0].0;
    (h, part)
}

/// `part` の編集に入り、右から左へ囲んだ図形に `words` を打って、編集を終える。
fn edit(
    h: &mut egui_kittest::Harness<'_, super::CadApp>,
    part: EntityId,
    right_to_left: [Point2; 2],
    words: [&str; 3],
) {
    h.state_mut().session.selection.insert(part);
    run(h, "EDITCOMP");
    let [from, to] = right_to_left.map(|p| h.state().viewport.model_to_screen(p));
    drag(h, egui::PointerButton::Primary, from, to);
    for word in words {
        run(h, word);
    }
    press(h, egui::Key::Escape);
    run(h, "ENDCOMP");
}

/// 値を上書きしていない配置から編集しても同じ。式で決まる所を動かすと、終えたときに式の値へ戻るので、編集中に
/// 付いていった寸法も一緒に戻る。
#[test]
fn a_dimension_returns_with_the_places_a_formula_decides() {
    let (mut h, part) = window();
    let (start, corner, top) = (p(100.0, 100.0), p(300.0, 100.0), p(300.0, 180.0));
    let dims = vec![
        length(start, corner, p(100.0, 60.0)),
        length(corner, top, p(340.0, 100.0)),
        length(p(500.0, 100.0), p(500.0, 180.0), p(540.0, 100.0)),
    ];
    add(&mut h, dims);
    let before = drawing(&h);
    let across = [p(120.0, 120.0), p(80.0, 80.0)];
    let upright = [p(320.0, 200.0), p(280.0, 165.0)];
    for (what, picked, by, labels_after) in [
        ("横の線を右へ", across, "50,0", ["150", "80", "80"]),
        ("縦の線を右へ", upright, "30,0", ["200", "80", "80"]),
        ("縦の線を上へ", upright, "0,30", ["200", "80", "80"]),
    ] {
        edit(&mut h, part, picked, ["MOVE", "0,0", by]);
        assert_eq!(labels(&h), labels_after, "{what}");
        if labels_after[0] == "150" {
            assert!(shows(&h, "寸法 1 つの値が変わりました"), "{what}");
        }
        assert!(!shows(&h, "付いてきていません"), "{what}");
        // 測る点は、どれも戻った配置の点の上にある。
        let after = drawing(&h);
        let shape = match &after[0].1.geom {
            Geometry::Instance(i) => cad_core::component::resolve(i, h.state().doc.definitions()),
            other => panic!("配置のはず: {other:?}"),
        };
        let ends: Vec<Point2> = shape
            .iter()
            .flat_map(|g| match g {
                Geometry::Line(l) => [l.a, l.b],
                other => panic!("線のはず: {other:?}"),
            })
            .collect();
        for dim in &self::dims(&h)[..2] {
            for q in dim.shape.measured_points() {
                assert!(ends.iter().any(|e| e.eq_tol(q)), "{what}: {q:?} {ends:?}");
            }
        }
        assert_eq!(after[3], before[3], "{what}: 関係の無い寸法は動かない");
        for _ in 0..3 {
            run(&mut h, "U");
        }
        assert_eq!(drawing(&h), before, "{what}");
    }
}

/// 値を上書きした配置を入口に、部品を編集する。上書きした形を測る寸法は、編集を終えたときに新しい形へ付いていく。
/// 合わせられなければ知らせる。
#[test]
fn an_overridden_part_carries_its_dimension_out_of_the_edit() {
    let (mut h, part) = window();
    let wider = SetInstanceOverride::set("PARAM", part, "幅", Value::Number(350.0));
    let app = h.state_mut();
    app.session.apply_external(Box::new(wider), &mut app.doc);
    let corner = p(450.0, 100.0);
    let dims = vec![
        length(p(100.0, 100.0), corner, p(100.0, 60.0)),
        length(corner, p(450.0, 180.0), p(490.0, 100.0)),
    ];
    add(&mut h, dims);
    let before = drawing(&h);

    // 縦の線の上の端だけを伸ばす。編集中は既定の幅（x = 300）に見えている。
    let top = [p(320.0, 200.0), p(280.0, 165.0)];
    edit(&mut h, part, top, ["S", "0,0", "0,40"]);
    assert_eq!(labels(&h), ["350", "120"]);
    assert!(shows(&h, "寸法 1 つの値が変わりました"));
    assert!(!shows(&h, "付いてきていません"));
    for _ in 0..3 {
        run(&mut h, "U");
    }
    assert_eq!(drawing(&h), before);

    // 横の線の左端だけを引く。寸法は編集中に付いていくので、もう一度は動かさない。
    let left_end = [p(120.0, 120.0), p(80.0, 80.0)];
    edit(&mut h, part, left_end, ["S", "0,0", "50,0"]);
    assert_eq!(labels(&h), ["300", "80"]);
    assert!(!shows(&h, "付いてきていません"));
    for _ in 0..3 {
        run(&mut h, "U");
    }
    assert_eq!(drawing(&h), before);

    // 横の線を丸ごと右へ。右端は式の値へ戻るので、一緒に動いた寸法は形と合わなくなる。
    edit(&mut h, part, left_end, ["MOVE", "0,0", "50,0"]);
    assert!(shows(&h, "寸法 1 つは付いてきていません"));
}
