//! DXF の寸法・表・引き出し線・曲線・塗りを、今ある図形の線で出した見た目（ADR-0078）。

use egui_kittest::Harness;

use super::{click, harness, shot, CadApp, STEPS};
use crate::test_util::{write_dxf_with_shapes, TempDir};

fn ctrl(h: &mut Harness<'_, CadApp>, key: egui::Key) {
    h.event(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    h.run_steps(STEPS);
}

/// 開いたとき（近似・簡略化の案内も）・寸法線をクリックしたとき・上書きの前に聞かれたとき。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_dxf_shapes() {
    let dir = TempDir::new("dxf_shapes_shot");
    let path = dir.join("板.dxf");
    write_dxf_with_shapes(&path);
    let mut h = harness();
    h.state_mut().open_path(&path);
    h.run_steps(40); // 全体表示が落ち着くまで
    shot(&mut h, "dxf_shapes_opened");

    let on_dimension = cad_core::geom::Point2::new(60.0, -20.0);
    let pos = h.state().viewport().model_to_screen(on_dimension);
    click(&mut h, pos);
    shot(&mut h, "dxf_shapes_dimension_selected");
    ctrl(&mut h, egui::Key::Num1);
    shot(&mut h, "dxf_shapes_dimension_properties");
    ctrl(&mut h, egui::Key::Num1);

    // 寸法は外して、楕円と自由曲線を選ぶ（混み合ったグリップの間引き）。
    super::press(&mut h, egui::Key::Escape);
    for on_curve in [(100.0, 50.0), (5.0, 10.0)] {
        let at = cad_core::geom::Point2::new(on_curve.0, on_curve.1);
        let pos = h.state().viewport().model_to_screen(at);
        click(&mut h, pos);
    }
    shot(&mut h, "dxf_shapes_curves_selected");

    super::press(&mut h, egui::Key::Delete);
    ctrl(&mut h, egui::Key::S);
    shot(&mut h, "dxf_shapes_overwrite");
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    shot(&mut h, "dxf_shapes_overwrite_800");
}
