//! 部品を置く前の仮の形と、編集を終えられないときの原因の配置（Issue #142）。

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::Placement;
use cad_core::geom::{Arc, Point2, Polyline};
use cad_core::{AciColor, Entity, Geometry, Instance, LayerId};
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, STEPS};
use crate::app::CadApp;

/// 枠と開く向きの弧からなる「扉」を 1 つ置いた、幅 `width` の画面。
fn door_at(width: f32) -> Harness<'static, CadApp> {
    let mut h = harness();
    h.set_size(egui::vec2(width, 800.0));
    h.run_steps(STEPS);
    let doc = h.state_mut().parts_mut().0;
    let on = |geom| Entity::new(geom, LayerId::ZERO);
    let leaf = Polyline::rectangle(Point2::ORIGIN, Point2::new(8.0, 80.0));
    let quarter = std::f64::consts::FRAC_PI_2;
    let swing = Arc::new(Point2::ORIGIN, 80.0, 0.0, quarter);
    let contents = vec![on(Geometry::Polyline(leaf)), on(Geometry::Arc(swing))];
    let define = DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let door = doc.definitions().by_name("扉").expect("作った定義");
    let at = Placement::at(Point2::new(60.0, 60.0));
    let placed = on(Geometry::Instance(Instance::new(door, at)));
    doc.apply(Box::new(AddEntities::one("INSERT", placed)))
        .expect("配置");
    h
}

fn run(h: &mut Harness<'_, CadApp>, typed: &str) {
    type_text(h, typed);
    press(h, egui::Key::Enter);
}

/// 位置・回転角・倍率を決めている間の仮の形と、値の表示。入力欄や極トラッキングの角度と重ならないこと。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_insert_ghost() {
    for width in [1280.0, 800.0] {
        let mut h = door_at(width);
        let at = egui::pos2(width * 0.45, 420.0);
        press(&mut h, egui::Key::F10);
        run(&mut h, "I");
        run(&mut h, "扉");
        hover(&mut h, at);
        shot(&mut h, &format!("insert_{width}_a_position"));
        click(&mut h, at);
        hover(&mut h, at + egui::vec2(90.0, -52.0));
        shot(&mut h, &format!("insert_{width}_b_angle"));
        hover(&mut h, at + egui::vec2(90.0, -1.0));
        shot(&mut h, &format!("insert_{width}_c_angle_tracked"));
        run(&mut h, "30");
        hover(&mut h, at + egui::vec2(90.0, -52.0));
        type_text(&mut h, "1.5");
        shot(&mut h, &format!("insert_{width}_d_scale"));
    }
}

/// 置いても見えない部品を選んだときの、位置を聞く前の案内。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_insert_unseen() {
    for width in [1280.0, 800.0] {
        let mut h = door_at(width);
        let doc = h.state_mut().parts_mut().0;
        doc.apply(Box::new(AddLayer::new("KABE", AciColor(3))))
            .expect("レイヤ");
        let hide = SetLayerProperties::new(LayerId::ZERO).visible(false);
        doc.apply(Box::new(hide)).expect("レイヤ");
        run(&mut h, "I");
        run(&mut h, "扉");
        hover(&mut h, egui::pos2(width * 0.45, 420.0));
        shot(&mut h, &format!("insert_{width}_e_unseen"));
    }
}

/// 自分自身を画面の外へ複写して ENDCOMP を断られたら、原因の配置が選択されて、見える所へ動くこと。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_endcomp_refused() {
    for width in [1280.0, 800.0] {
        let mut h = door_at(width);
        let doc = h.state_mut().parts_mut().0;
        let door = doc.definitions().by_name("扉").expect("作った定義");
        let far = Instance::new(door, Placement::at(Point2::new(900.0, 60.0)));
        run(&mut h, "BE");
        let on_leaf = Point2::new(60.0, 100.0);
        let on_leaf = h.state().viewport().model_to_screen(on_leaf);
        click(&mut h, on_leaf);
        let doc = h.state_mut().parts_mut().0;
        let copy = Entity::new(Geometry::Instance(far), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("COPY", copy)))
            .expect("複写");
        run(&mut h, "ENDCOMP");
        hover(&mut h, egui::pos2(width * 0.6, 200.0));
        shot(&mut h, &format!("endcomp_refused_{width}"));
    }
}

/// 回転角の数字がスナップの名前と重ならないことと、倍率の段階のクリック・STRETCH の断りが収まること。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_insert_beside_snap() {
    for width in [1280.0, 800.0] {
        let mut h = door_at(width);
        run(&mut h, "I");
        run(&mut h, "扉");
        click(&mut h, egui::pos2(width * 0.6, 420.0));
        let model = Point2::new(60.0, 60.0);
        let corner = h.state().viewport().model_to_screen(model);
        hover(&mut h, corner + egui::vec2(3.0, 4.0));
        shot(&mut h, &format!("insert_{width}_f_beside_snap"));
        press(&mut h, egui::Key::Enter);
        let corner = h.state().viewport().model_to_screen(model);
        click(&mut h, corner + egui::vec2(3.0, 4.0));
        shot(&mut h, &format!("insert_{width}_g_scale_clicked"));
        type_text(&mut h, "1e300");
        shot(&mut h, &format!("insert_{width}_h_scale_huge"));
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);

        // 扉の弧にだけ掛かる窓。
        run(&mut h, "S");
        for x in [150.0, 100.0] {
            let at = Point2::new(x, if x > 120.0 { 125.0 } else { 105.0 });
            let at = h.state().viewport().model_to_screen(at);
            hover(&mut h, at);
            let pressed = x > 120.0;
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(STEPS);
        }
        press(&mut h, egui::Key::Enter);
        shot(&mut h, &format!("stretch_refused_{width}"));
    }
}
