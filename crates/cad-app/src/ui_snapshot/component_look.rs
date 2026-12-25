//! コンポーネントの中身の見た目と、色の番号ごとの見え方（Issue #147）。

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::layer::LineType;
use cad_core::{AciColor, ColorSpec, Entity, Geometry, Instance, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text};
use crate::app::CadApp;

fn line(from: (f64, f64), to: (f64, f64)) -> Geometry {
    let point = |(x, y)| Point2::new(x, y);
    Geometry::Line(Line::new(point(from), point(to)))
}

/// 中身のレイヤ・色・線種が違う部品を 2 つ置いた画面。左は白いレイヤ、右は橙のレイヤにある。
///
/// - 枠と、右下の円（紫の指定）はレイヤ 0。枠の色だけが、置いた側で変わる
/// - 横の線は「壁」（赤）、縦の線は「中心線」（水色、一点鎖線）、右上の円は「設備」（暗い青）
/// - 斜めの線は、隠したレイヤにあるので出ない
///
/// 撮るのは、選択していない・左を選択・左を編集中の 3 枚。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_component_look() {
    let mut h = harness();
    let doc = h.state_mut().parts_mut().0;
    for (name, color, linetype) in [
        ("壁", 1, LineType::Continuous),
        ("中心線", 4, LineType::Center),
        ("設備", 176, LineType::Continuous),
        ("下書き", 2, LineType::Continuous),
        ("家具", 30, LineType::Continuous),
    ] {
        doc.apply(Box::new(AddLayer::new(name, AciColor(color))))
            .expect("レイヤ");
        let id = doc.layers().by_name(name).expect("作ったレイヤ");
        let props = SetLayerProperties::new(id).linetype(linetype);
        doc.apply(Box::new(props.visible(name != "下書き")))
            .expect("レイヤ");
    }
    let on = |name: &str, geom| {
        let layer = doc.layers().by_name(name).expect("作ったレイヤ");
        Entity::new(geom, layer)
    };
    let circle = |x, y| Geometry::Circle(Circle::new(Point2::new(x, y), 22.0));
    let frame = Polyline::rectangle(Point2::ORIGIN, Point2::new(200.0, 160.0));
    let mut purple = Entity::new(circle(160.0, 40.0), LayerId::ZERO);
    purple.color = ColorSpec::Aci(AciColor(6));
    let contents = vec![
        Entity::new(Geometry::Polyline(frame), LayerId::ZERO),
        purple,
        on("壁", line((20.0, 80.0), (180.0, 80.0))),
        on("中心線", line((100.0, 10.0), (100.0, 150.0))),
        on("設備", circle(160.0, 120.0)),
        on("下書き", line((0.0, 0.0), (200.0, 160.0))),
    ];
    let orange = doc.layers().by_name("家具").expect("作ったレイヤ");
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let part = doc.definitions().by_name("部品").expect("作った定義");
    let place = |x, layer| {
        let part = Instance::new(part, Placement::at(Point2::new(x, 80.0)));
        Entity::new(Geometry::Instance(part), layer)
    };
    let placed = vec![place(30.0, LayerId::ZERO), place(290.0, orange)];
    doc.apply(Box::new(AddEntities::many("INSERT", placed)))
        .expect("配置");

    let aside = egui::pos2(1150.0, 200.0);
    let on_the_left = |h: &Harness<'_, CadApp>| {
        let on_the_wall = Point2::new(30.0 + 40.0, 80.0 + 80.0);
        h.state().viewport().model_to_screen(on_the_wall)
    };
    hover(&mut h, aside);
    shot(&mut h, "component_look_a_unselected");

    let at = on_the_left(&h);
    click(&mut h, at);
    hover(&mut h, aside);
    shot(&mut h, "component_look_b_left_selected");

    press(&mut h, egui::Key::Escape);
    type_text(&mut h, "BE");
    press(&mut h, egui::Key::Enter);
    let at = on_the_left(&h);
    click(&mut h, at);
    hover(&mut h, aside);
    shot(&mut h, "component_look_c_left_edited");
}

/// 1〜255 番の線を、番号の順に 16 本ずつ並べた画面（左上の 1 つ目は 0 番なので空き）。どの色も暗い
/// 背景で読めること。レイヤパネルの色見本は番号の色そのもので、暗くても枠で分かり、指すと番号が出る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_all_colors() {
    let mut h = harness();
    let doc = h.state_mut().parts_mut().0;
    for number in [250, 18, 178, 7] {
        let name = format!("{number} 番");
        doc.apply(Box::new(AddLayer::new(name, AciColor(number))))
            .expect("レイヤ");
    }
    let lines = (1..=u8::MAX).map(|number| {
        let (row, column) = (f64::from(number / 16), f64::from(number % 16));
        let (x, y) = (10.0 + column * 27.0, 285.0 - row * 17.0);
        let mut entity = Entity::new(line((x, y), (x + 21.0, y)), LayerId::ZERO);
        entity.color = ColorSpec::Aci(AciColor(number));
        entity
    });
    doc.apply(Box::new(AddEntities::many("TEST", lines.collect())))
        .expect("線");
    type_text(&mut h, "LA");
    press(&mut h, egui::Key::Enter);
    // 色見本は行の順。「250 番」のを押して、選べる色を並べてから、「178 番」のを指す。
    let swatch = |h: &Harness<'_, CadApp>, row| {
        let mut swatches = h.query_all_by_role_and_label(Role::Button, "");
        swatches.nth(row).expect("色見本").rect().center()
    };
    let of_250 = swatch(&h, 1);
    click(&mut h, of_250);
    let of_178 = swatch(&h, 3 + 9);
    hover(&mut h, of_178);
    h.run_steps(20);
    shot(&mut h, "all_colors_on_the_dark_canvas");
}

/// 結果が見えないことの知らせ（部品を置いたとき・編集に入ったとき）が、狭い画面でも履歴に収まること。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_unseen_results() {
    for width in [1280.0, 800.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 800.0));
        h.run_steps(20);
        let doc = h.state_mut().parts_mut().0;
        for name in ["KABE", "KAGU"] {
            doc.apply(Box::new(AddLayer::new(name, AciColor(3))))
                .expect("レイヤ");
        }
        let layer = |name| doc.layers().by_name(name).expect("作ったレイヤ");
        let (walls, furniture) = (layer("KABE"), layer("KAGU"));
        let circle = Geometry::Circle(Circle::new(Point2::new(30.0, 30.0), 25.0));
        let side = line((0.0, 0.0), (60.0, 0.0));
        let mixed = vec![
            Entity::new(side.clone(), LayerId::ZERO),
            Entity::new(circle.clone(), walls),
        ];
        let one = vec![Entity::new(circle, walls)];
        for (name, contents) in [("MARU", one), ("BUHIN", mixed)] {
            let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, contents);
            doc.apply(Box::new(define)).expect("定義");
        }
        let part = doc.definitions().by_name("BUHIN").expect("作った定義");
        let part = Instance::new(part, Placement::at(Point2::new(100.0, 100.0)));
        let part = Entity::new(Geometry::Instance(part), furniture);
        doc.apply(Box::new(AddEntities::one("INSERT", part)))
            .expect("配置");
        let set_visible = |h: &mut Harness<'_, CadApp>, layer, visible| {
            let set = SetLayerProperties::new(layer).visible(visible);
            let doc = h.state_mut().parts_mut().0;
            doc.apply(Box::new(set)).expect("レイヤ");
        };
        let run = |h: &mut Harness<'_, CadApp>, typed: &str| {
            type_text(h, typed);
            press(h, egui::Key::Enter);
        };

        set_visible(&mut h, walls, false);
        for typed in ["LA", "I", "MARU", "200,100", "", ""] {
            run(&mut h, typed);
        }
        shot(&mut h, &format!("unseen_{width}_a_insert"));

        set_visible(&mut h, walls, true);
        set_visible(&mut h, LayerId::ZERO, false);
        run(&mut h, "BE");
        let on_circle = Point2::new(105.0, 130.0);
        let on_circle = h.state().viewport().model_to_screen(on_circle);
        click(&mut h, on_circle);
        shot(&mut h, &format!("unseen_{width}_b_edit"));
    }
}
