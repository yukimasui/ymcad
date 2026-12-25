//! 文字（Issue #10 段階 1、ADR-0074）の見た目。

use cad_core::command::{AddEntities, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Line, Point2};
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{AciColor, ColorSpec, Entity, Geometry, LayerId, Text};
use egui_kittest::Harness;

use super::{harness, hover, press, shot, type_text, CadApp, CANVAS_CENTER, STEPS};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn apply(h: &mut Harness<'_, CadApp>, command: Box<dyn cad_core::Command>) {
    let (doc, session) = h.state_mut().parts_mut();
    session.apply_external(command, doc);
    h.run_steps(STEPS);
}

fn add(h: &mut Harness<'_, CadApp>, texts: Vec<Text>) {
    let texts = texts.into_iter().map(Geometry::Text);
    let entities = texts.map(|geom| Entity::new(geom, LayerId::ZERO)).collect();
    apply(h, Box::new(AddEntities::many("TEST", entities)));
}

/// 揃え・何行もある文字・回した文字・色つき。基準点に十字を置く。続けて、読めないほど小さい注記。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_layout() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let mut texts = Vec::new();
    for (x, align) in [
        (40.0, HAlign::Left),
        (160.0, HAlign::Center),
        (280.0, HAlign::Right),
    ] {
        for (y, v) in [
            (270.0, VAlign::Top),
            (235.0, VAlign::Middle),
            (200.0, VAlign::Baseline),
        ] {
            texts.push(Text {
                align: TextAlign::new(align, v),
                ..Text::new(p(x, y), 10.0, "玄関 R45")
            });
        }
    }
    let crosses = texts.iter().flat_map(|t| {
        let (x, y) = (t.position.x, t.position.y);
        [
            Line::new(p(x - 5.0, y), p(x + 5.0, y)),
            Line::new(p(x, y - 5.0), p(x, y + 5.0)),
        ]
    });
    let crosses = crosses.map(|line| {
        let mut cross = Entity::new(Geometry::Line(line), LayerId::ZERO);
        cross.color = ColorSpec::Aci(AciColor(1));
        cross
    });
    let crosses = crosses.collect();
    texts.push(Text {
        wrap_width: Some(110.0),
        ..Text::new(
            p(30.0, 80.0),
            8.0,
            "仕上げ: ビニルクロス貼り、下地は石膏ボード 12.5mm。\n\nPaint all steel parts.",
        )
    });
    texts.push(Text {
        rotation: 0.4,
        align: TextAlign::new(HAlign::Center, VAlign::Middle),
        ..Text::new(p(230.0, 110.0), 16.0, "φ30 ±0.5\n設計変更")
    });
    texts.push(Text {
        rotation: std::f64::consts::FRAC_PI_2,
        width_factor: 0.7,
        ..Text::new(p(330.0, 60.0), 12.0, "縦の寸法 1,820")
    });
    for (i, height) in [5.0, 4.0, 3.0, 2.0, 1.0].into_iter().enumerate() {
        let row = u32::try_from(i).expect("5 つ");
        let at = p(350.0, 100.0 - 10.0 * f64::from(row));
        texts.push(Text::new(at, height, "部品番号 A-102 を参照"));
    }
    add(&mut h, texts);
    apply(&mut h, Box::new(AddEntities::many("TEST", crosses)));
    shot(&mut h, "text_a_layout");
}

/// 選んだ文字（パネルつき）、乗せたところ、MIRROR のラバーバンド、反転して置いた部品の中の文字。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_editing() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let label = |x, y| Text {
        rotation: 0.3,
        ..Text::new(p(x, y), 14.0, "片開き戸の吊元を確認すること")
    };
    let sign = vec![
        Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(60.0, 0.0))),
            LayerId::ZERO,
        ),
        Entity::new(
            Geometry::Text(Text::new(p(0.0, 5.0), 14.0, "入口")),
            LayerId::ZERO,
        ),
    ];
    apply(
        &mut h,
        Box::new(DefineComponent::new("COMPONENT", "札", p(0.0, 0.0), sign)),
    );
    let sign = h
        .state_mut()
        .parts_mut()
        .0
        .definitions()
        .by_name("札")
        .expect("ある");
    for (x, flipped) in [(60.0, false), (240.0, true)] {
        let at = Placement::new(p(x, 220.0), 0.2, 1.0, flipped).expect("置ける");
        apply(
            &mut h,
            Box::new(InsertInstance::new("INSERT", sign, at, LayerId::ZERO)),
        );
    }
    add(&mut h, vec![label(60.0, 60.0)]);
    let (doc, session) = h.state_mut().parts_mut();
    let id = doc.entities().ids().last().expect("足した");
    session.selection.insert(id);
    type_text(&mut h, "PROPERTIES");
    press(&mut h, egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "text_b_selected");
    for text in ["MIRROR", "220,0"] {
        type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    let at = h.state().viewport().model_to_screen(p(225.0, 150.0));
    hover(&mut h, at);
    shot(&mut h, "text_c_mirror_band");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    let on = label(60.0, 60.0).strokes()[0][0];
    let at = h.state().viewport().model_to_screen(on);
    hover(&mut h, at);
    shot(&mut h, "text_d_hover");
}

/// 小さい字。左から順に、画面で 3〜14 px の高さの漢字と英数字、選んだもの。続けて、画面を埋める注記を、
/// 4〜6 px に見える倍率で。つぶれて真っ白にならず、大きさを変えても濃さが急に変わらないこと。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_small() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let scale = h.state().viewport().scale();
    let row = |x: f64| {
        let mut y = 270.0;
        let heights = [
            3.0, 3.9, 4.1, 5.0, 5.9, 6.1, 7.0, 8.0, 10.0, 11.9, 12.1, 14.0,
        ];
        heights.map(|px: f64| {
            let height = px / scale;
            y -= 2.2 * height + 4.0;
            Text::new(
                p(x, y),
                height,
                format!("{px} 部品番号 A-102 仕上げ確認 1,820"),
            )
        })
    };
    add(&mut h, [row(10.0), row(210.0)].concat());
    let (doc, session) = h.state_mut().parts_mut();
    for id in doc.entities().ids().skip(12) {
        session.selection.insert(id);
    }
    h.run_steps(STEPS);
    shot(&mut h, "text_e_small");

    for (px, name) in [(4.1, "4"), (5.0, "5"), (6.1, "6")] {
        let mut h = harness();
        hover(&mut h, CANVAS_CENTER);
        let height = px / h.state().viewport().scale();
        let notes = (0..2_500_u32).map(|i| {
            let (column, row) = (f64::from(i % 25), f64::from(i / 25));
            let at = p(column * 11.0 * height - 110.0, 320.0 - row * 2.0 * height);
            Text::new(at, height, format!("部品番号{i:04}"))
        });
        add(&mut h, notes.collect());
        shot(&mut h, &format!("text_f_dense_{name}"));
    }
}
