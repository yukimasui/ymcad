//! 確認の窓（上書きする前・保存していないとき）と、開いたときの警告の見た目。

use std::path::Path;

use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{harness, shot, STEPS};
use crate::app::CadApp;
use crate::file_dialog::{DialogReply, FakeDialogs};
use crate::file_ops::FileOps;
use crate::test_util::TempDir;

/// 平面図のつもりの線と、ymcad が読まない `kinds` 種類の図形がある DXF。
fn write_dxf(path: &Path, kinds: usize) {
    const UNREAD: [&str; 8] = [
        "OLE2FRAME",
        "DIMENSION",
        "HATCH",
        "TOLERANCE",
        "ATTDEF",
        "IMAGE",
        "MLINE",
        "3DSOLID",
    ];
    let mut text = String::from("0\nSECTION\n2\nENTITIES\n");
    let corners = [(0, 0), (0, 60), (90, 60), (90, 0), (0, 0)];
    for pair in corners.windows(2) {
        let ((x1, y1), (x2, y2)) = (pair[0], pair[1]);
        text += &format!("0\nLINE\n8\n壁\n10\n{x1}\n20\n{y1}\n11\n{x2}\n21\n{y2}\n");
    }
    for (index, kind) in UNREAD.iter().take(kinds).enumerate() {
        text += &format!("0\n{kind}\n8\n0\n").repeat(12 - index);
    }
    text += "0\nENDSEC\n0\nEOF\n";
    std::fs::write(path, text).expect("書ける");
}

/// 線種・線の太さのある線と、凍結したレイヤの図形と、`hatches` 個のハッチングがある DXF。
fn write_dxf_with_looks(path: &Path, hatches: usize) {
    let layer =
        |name, frozen, weight| format!("0\nLAYER\n2\n{name}\n70\n{frozen}\n62\n7\n370\n{weight}\n");
    let line = |layer: &str, y: usize, looks: &str| {
        format!("0\nLINE\n8\n{layer}\n{looks}10\n0\n20\n{y}\n11\n90\n21\n{y}\n")
    };
    let section = |name, body: &str| format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n");
    let layers = layer("壁", 0, 50) + &layer("家具", 1, 35);
    let mut shapes = "0\nHATCH\n8\n0\n".repeat(hatches);
    for n in 0..12 {
        let weight = if n < 7 { "370\n100\n" } else { "" };
        shapes += &line("壁", n * 5, &format!("6\nDASHED\n{weight}"));
    }
    shapes += &line("家具", 70, "").repeat(30);
    let text = section("TABLES", &layers) + &section("ENTITIES", &shapes) + "0\nEOF\n";
    std::fs::write(path, text).expect("書ける");
}

fn ctrl(h: &mut Harness<'_, CadApp>, key: egui::Key, shift: bool) {
    let modifiers = egui::Modifiers {
        shift,
        ..egui::Modifiers::CTRL
    };
    for pressed in [true, false] {
        h.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
    }
    h.run_steps(STEPS);
}

fn open(h: &mut Harness<'_, CadApp>, path: &Path) {
    h.state_mut().open_path(path);
    h.run_steps(40); // 全体表示が落ち着くまで
}

/// 全部消して、未保存にする。
fn erase_all(h: &mut Harness<'_, CadApp>) {
    ctrl(h, egui::Key::A, false);
    super::type_text(h, "ERASE");
    super::press(h, egui::Key::Enter);
}

/// 読み込まなかったもののある DXF を開いたとき・保存するとき・別の所でも変わっているとき。
/// いちばん長い窓（終了の前に、聞いている間にまた変わった）も、いちばん小さいウィンドウで読める。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_overwrite_dxf() {
    let dir = TempDir::new("overwrite_shot");
    let path = dir.join("1階平面図.dxf");
    write_dxf(&path, 3);
    let mut h = harness();
    open(&mut h, &path);
    shot(&mut h, "overwrite_dxf_opened");
    ctrl(&mut h, egui::Key::S, false);
    shot(&mut h, "overwrite_dxf");
    h.get_by_label("キャンセル (Esc)").click();
    h.run_steps(STEPS);

    write_dxf(&path, 8);
    open(&mut h, &path);
    write_dxf(&path, 1);
    ctrl(&mut h, egui::Key::S, false);
    shot(&mut h, "overwrite_dxf_changed_too");
    h.get_by_label("キャンセル (Esc)").click();
    h.run_steps(STEPS);
    erase_all(&mut h);
    ctrl(&mut h, egui::Key::Q, false);
    super::press(&mut h, egui::Key::Enter);
    write_dxf(&path, 2);
    h.get_by_label("DXF に上書き").click();
    h.run_steps(STEPS);
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    shot(&mut h, "overwrite_dxf_changed_too_small");
}

/// 線種・線の太さだけが消える DXF（別の所でも変わったときも）と、文字も消える DXF を、開いたとき・
/// 保存するとき。幅 800 px でも。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_overwrite_dxf_looks() {
    let dir = TempDir::new("overwrite_looks_shot");
    let path = dir.join("1階平面図.dxf");
    for (name, hatches, changed) in [
        ("looks", 0, false),
        ("looks_changed_too", 0, true),
        ("both", 5, false),
    ] {
        write_dxf_with_looks(&path, hatches);
        let mut h = harness();
        open(&mut h, &path);
        if changed {
            write_dxf(&path, 0);
        } else {
            shot(&mut h, &format!("overwrite_dxf_{name}_opened"));
        }
        ctrl(&mut h, egui::Key::S, false);
        shot(&mut h, &format!("overwrite_dxf_{name}"));
        h.set_size(egui::vec2(800.0, 600.0));
        h.run_steps(STEPS);
        shot(&mut h, &format!("overwrite_dxf_{name}_800"));
    }
}

/// 何行もある文字だけの DXF を、開いたとき・保存するとき。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_overwrite_dxf_split() {
    let dir = TempDir::new("overwrite_split_shot");
    let path = dir.join("注記.dxf");
    let note = r"注記\P1. 寸法は mm とする\P2. 指示のない角は面取りする";
    let text = format!(
        "0\nSECTION\n2\nENTITIES\n0\nMTEXT\n8\n0\n10\n0\n20\n60\n40\n3\n71\n1\n1\n{note}\n\
         0\nENDSEC\n0\nEOF\n"
    );
    std::fs::write(&path, text).expect("書ける");
    let mut h = harness();
    open(&mut h, &path);
    shot(&mut h, "overwrite_dxf_split_opened");
    ctrl(&mut h, egui::Key::S, false);
    shot(&mut h, "overwrite_dxf_split");
}

/// 消えるものの無い DXF を開いたとき・別の所で変わったとき・拡張子を足した名前がもうあったとき。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_overwrite_other() {
    let dir = TempDir::new("overwrite_other_shot");
    let path = dir.join("1階平面図.dxf");
    write_dxf(&path, 0);
    let mut h = harness();
    let fake = FakeDialogs::default();
    h.state_mut()
        .set_file_ops(FileOps::with_backend(Box::new(fake.clone())));
    open(&mut h, &path);
    shot(&mut h, "overwrite_plain_dxf_opened");

    let save_as = |h: &mut Harness<'_, CadApp>, name: &str| {
        ctrl(h, egui::Key::S, true);
        assert!(fake.reply(DialogReply::Picked(dir.join(name))));
        h.run_steps(STEPS);
    };
    save_as(&mut h, "図面 2");
    let saved = dir.join("図面 2.ymc");
    std::fs::write(&saved, "別の所で変わった").expect("書ける");
    ctrl(&mut h, egui::Key::S, false);
    shot(&mut h, "overwrite_changed");
    std::fs::write(&saved, "また変わった").expect("書ける");
    h.get_by_label("上書きする").click();
    h.run_steps(STEPS);
    shot(&mut h, "overwrite_changed_again");
    h.get_by_label("キャンセル (Esc)").click();
    h.run_steps(STEPS);

    std::fs::write(dir.join("壁.ymc"), "もうある").expect("書ける");
    save_as(&mut h, "壁");
    shot(&mut h, "overwrite_named");
}

/// 保存しないで終わろうとしたとき。終えられない編集の警告が付いて、いちばん長い窓。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_overwrite_unsaved() {
    let mut h = harness();
    super::properties::in_component_edit(&mut h, 0.0);
    erase_all(&mut h);
    ctrl(&mut h, egui::Key::Q, false);
    shot(&mut h, "overwrite_unsaved");
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    shot(&mut h, "overwrite_unsaved_small");
}
