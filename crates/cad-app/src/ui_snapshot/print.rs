//! 印刷の窓（Issue #128）の見た目。

use std::f64::consts::FRAC_PI_4;

use cad_core::command::{AddEntities, AddLayer, SetLayerProperties};
use cad_core::geom::{Circle, Hatch, HatchFill, HatchLine, Line, Point2, Polyline};
use cad_core::layer::LineType;
use cad_core::pdf::{Ink, Ratio, Zoom};
use cad_core::{
    AciColor, DimShape, DimStyle, Dimension, Document, Entity, Geometry, LayerId, Text,
};
use egui_kittest::Harness;

use super::{harness, shot, CadApp, STEPS};
use crate::print::cups::fake;
use crate::print::{FileKind, PaperChoice, PrintSettings, Purpose, Target};
use crate::test_util::TempDir;

/// 1:50 の A3 横にちょうど入るくらいの間取り。壁・通り芯・寸法・室名。
fn draw(doc: &mut Document) {
    let p = Point2::new;
    let mut layer = |name: &str, color, linetype| {
        doc.apply(Box::new(AddLayer::new(name.to_owned(), AciColor(color))))
            .expect("足せる");
        let id = doc.layers().by_name(name).expect("ある");
        doc.apply(Box::new(SetLayerProperties::new(id).linetype(linetype)))
            .expect("変えられる");
        id
    };
    let axis = layer("通り芯", 1, LineType::Center);
    let dims = layer("寸法", 3, LineType::Continuous);
    let on = |layer, geom| Entity::new(geom, layer);
    let line = |a, b| Geometry::Line(Line::new(a, b));
    let room = |x0, y0, x1, y1| Geometry::Polyline(Polyline::rectangle(p(x0, y0), p(x1, y1)));
    let mut shapes = vec![
        on(LayerId::ZERO, room(-75.0, -75.0, 12_075.0, 7_275.0)),
        on(LayerId::ZERO, room(75.0, 75.0, 5_925.0, 7_125.0)),
        on(LayerId::ZERO, room(6_075.0, 75.0, 11_925.0, 3_525.0)),
        on(LayerId::ZERO, room(6_075.0, 3_675.0, 11_925.0, 7_125.0)),
        on(
            LayerId::ZERO,
            Geometry::Circle(Circle::new(p(3_000.0, 2_000.0), 600.0)),
        ),
    ];
    // 壁の中の塗りつぶしと、台所の床の模様。
    let loops: Vec<Polyline> = shapes[..4]
        .iter()
        .filter_map(|e| match &e.geom {
            Geometry::Polyline(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    let floor = [HatchLine::parallel(p(0.0, 0.0), FRAC_PI_4, 300.0)];
    for (loops, fill) in [
        (loops.clone(), HatchFill::Solid),
        (vec![loops[2].clone()], HatchFill::Lines(floor.to_vec())),
    ] {
        let hatch = Hatch::new(loops, fill).expect("塗れる");
        shapes.push(on(LayerId::ZERO, Geometry::Hatch(hatch)));
    }
    for x in [0.0, 6_000.0, 12_000.0] {
        shapes.push(on(axis, line(p(x, -900.0), p(x, 8_100.0))));
    }
    for y in [0.0, 7_200.0] {
        shapes.push(on(axis, line(p(-900.0, y), p(12_900.0, y))));
    }
    for (at, name) in [
        (p(2_300.0, 4_500.0), "居間"),
        (p(8_300.0, 1_600.0), "台所"),
        (p(8_300.0, 5_200.0), "和室"),
    ] {
        shapes.push(on(
            LayerId::ZERO,
            Geometry::Text(Text::new(at, 350.0, name)),
        ));
    }
    let style = DimStyle {
        scale: 100.0,
        ..DimStyle::default()
    };
    for (a, b) in [(0.0, 6_000.0), (6_000.0, 12_000.0)] {
        let shape = DimShape::Linear {
            a: p(a, 7_200.0),
            b: p(b, 7_200.0),
            angle: None,
            line_at: p(a, 8_500.0),
        };
        let dimension = Dimension::new(shape, style);
        shapes.push(on(dims, Geometry::Dimension(Box::new(dimension))));
    }
    doc.apply(Box::new(AddEntities::many("TEST", shapes)))
        .expect("描ける");
}

fn open(h: &mut Harness<'_, CadApp>) {
    h.event(egui::Event::Key {
        key: egui::Key::P,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    h.run_steps(STEPS);
    // プリンタは裏で探す。
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.run_steps(STEPS);
}

fn close(h: &mut Harness<'_, CadApp>) {
    h.key_press(egui::Key::Escape);
    h.run_steps(STEPS);
}

fn start() -> Harness<'static, CadApp> {
    let mut h = harness();
    draw(h.state_mut().parts_mut().0);
    h.run_steps(STEPS);
    h
}

fn set(h: &mut Harness<'_, CadApp>, change: impl FnOnce(&mut PrintSettings)) {
    set_for(h, Purpose::Print, change);
}

fn set_for(h: &mut Harness<'_, CadApp>, purpose: Purpose, change: impl FnOnce(&mut PrintSettings)) {
    let desk = h.state_mut().file_ops_mut().print();
    let mut settings = desk.settings(purpose);
    change(&mut settings);
    desk.set_settings(purpose, settings);
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_print() {
    // 初めて開いたとき。プリンタは無い。
    let mut h = start();
    open(&mut h);
    shot(&mut h, "print_first_time");
    close(&mut h);

    // 小さい画面で、プリンタが無い。
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    open(&mut h);
    shot(&mut h, "print_no_printer_smallest_screen");
    close(&mut h);
    h.set_size(super::SCREEN);
    h.run_steps(STEPS);

    // プリンタがあり、尺度を決めて、色のまま。
    let dir = TempDir::new("print_shot");
    h.state_mut().file_ops_mut().print().set_cups(fake(&dir));
    set(&mut h, |s| {
        s.target = Target::Printer("Office_A3".to_owned());
        s.zoom = Zoom::Fixed(Ratio::new(1.0, 50.0));
        s.ink = Ink::Color;
    });
    open(&mut h);
    shot(&mut h, "print_to_printer");
    close(&mut h);

    // 紙に入らない。
    set(&mut h, |s| {
        s.target = Target::File(FileKind::Pdf);
        s.paper = PaperChoice::Named(0);
        s.zoom = Zoom::Fixed(Ratio::new(1.0, 30.0));
    });
    open(&mut h);
    shot(&mut h, "print_too_large");
    close(&mut h);

    // 紙に入らないままプリンタへ出そうとして、Enter を押した。範囲は 1 度囲んである。
    set(&mut h, |s| {
        s.target = Target::Printer("Office_A3".to_owned());
    });
    let area = cad_core::geom::Aabb::new(Point2::new(0.0, 0.0), Point2::new(12_000.0, 7_200.0));
    h.state_mut().file_ops_mut().print().remember_area(area);
    open(&mut h);
    h.key_press(egui::Key::Enter);
    h.run_steps(STEPS);
    shot(&mut h, "print_refused_by_enter");
    close(&mut h);

    // 小さい画面。任意の用紙と、打った尺度で、行がいちばん多い。
    set(&mut h, |s| {
        s.target = Target::Printer("Office_A3".to_owned());
        s.paper = PaperChoice::Custom(cad_core::pdf::Paper::new(1000.0, 420.0));
        s.zoom = Zoom::Fixed(Ratio::new(1.0, 75.0));
    });
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    open(&mut h);
    shot(&mut h, "print_small_screen");
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    shot(&mut h, "print_smallest_screen");
}

/// 書き出しの窓。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_export() {
    let open = |h: &mut Harness<'_, CadApp>| {
        super::type_text(h, "EXPORT");
        super::press(h, egui::Key::Enter);
        h.run_steps(STEPS);
    };
    let mut h = start();
    open(&mut h);
    shot(&mut h, "export_first_time");
    close(&mut h);

    set_for(&mut h, Purpose::Export, |s| {
        s.zoom = Zoom::Fixed(Ratio::new(1.0, 50.0));
    });
    open(&mut h);
    shot(&mut h, "export_by_scale");
    close(&mut h);

    set_for(&mut h, Purpose::Export, |s| {
        s.clear = true;
        s.ink = Ink::Color;
        s.paper = PaperChoice::Named(4);
    });
    open(&mut h);
    shot(&mut h, "export_clear_too_large");
    close(&mut h);

    set_for(&mut h, Purpose::Export, |s| {
        s.target = Target::File(FileKind::Svg);
        s.zoom = Zoom::Fit;
        s.paper = PaperChoice::Fitted;
    });
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    open(&mut h);
    shot(&mut h, "export_svg_smallest_screen");
}
