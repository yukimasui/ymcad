//! 現在レイヤが図面と一緒に保存され、取り消しの 1 手にも未保存の変更にもならないこと（Issue #138、ADR-0082）。

use cad_core::command::{AddLayer, SetLayerProperties};
use cad_core::{AciColor, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::autosave::{draw_line, push, Pc};
use super::file_dialog::{app_with_fake_dialogs, ctrl, shows, write_drawing};
use super::open_file::open;
use super::{app, click, settle, CadApp};
use crate::test_util::TempDir;

/// レイヤパネルの、上から `nth` 番目のレイヤの丸を押す。
fn choose(h: &mut Harness<'_, CadApp>, nth: usize) {
    let mut radios: Vec<_> = h
        .query_all_by_role(egui::accesskit::Role::RadioButton)
        .map(|n| n.rect().center())
        .collect();
    radios.sort_by(|a, b| a.y.total_cmp(&b.y));
    click(h, radios[nth]);
}

/// 現在レイヤの名前。
fn current(h: &Harness<'_, CadApp>) -> String {
    let layers = h.state().doc.layers();
    layers.get(layers.current()).expect("ある").name.clone()
}

fn add_layer(h: &mut Harness<'_, CadApp>, name: &str) -> LayerId {
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
        .expect("レイヤ");
    let id = doc.layers().by_name(name).expect("足した");
    settle(h);
    id
}

/// 「壁」を現在レイヤにして Ctrl+S で保存し、開き直すと、「壁」のまま。続けて描いた線は「壁」に入る。
/// 非表示にして保存しても同じ。
#[test]
fn the_current_layer_is_still_current_after_saving_and_opening() {
    let dir = TempDir::new("current_layer");
    let path = dir.join("間取り.ymc");
    write_drawing(&path, 1);
    for hidden in [false, true] {
        let (mut h, _fake) = app_with_fake_dialogs();
        open(&mut h, &path);
        h.state_mut().layer_panel.toggle();
        settle(&mut h);
        if hidden {
            assert_eq!(current(&h), "壁", "前提: 前に保存したもの");
            let wall = h.state().doc.layers().current();
            let hide = SetLayerProperties::new(wall).visible(false);
            h.state_mut().doc.apply(Box::new(hide)).expect("隠せる");
        } else {
            add_layer(&mut h, "壁");
            choose(&mut h, 1);
        }
        assert_eq!(current(&h), "壁");
        ctrl(&mut h, egui::Key::S);
        assert!(!h.state().doc.is_dirty(), "前提: 保存できた");

        let (mut h, _fake) = app_with_fake_dialogs();
        open(&mut h, &path);
        assert_eq!(current(&h), "壁", "非表示 {hidden}");
        assert!(!h.state().doc.is_dirty());
        draw_line(&mut h, 0.0);
        let doc = &h.state().doc;
        let (_, last) = doc.entities().iter().last().expect("描いた");
        assert_eq!(last.layer, doc.layers().current(), "非表示 {hidden}");
    }
}

/// 切り替えただけでは未保存にならず、Ctrl+Z も切り替えではなく、その前の作図を取り消す。
/// それでも Ctrl+S を押せば、切り替えたとおりに書く。
#[test]
fn switching_is_neither_an_unsaved_change_nor_an_undo_step() {
    let dir = TempDir::new("current_layer_undo");
    let path = dir.join("間取り.ymc");
    write_drawing(&path, 1);
    let (mut h, _fake) = app_with_fake_dialogs();
    open(&mut h, &path);
    h.state_mut().layer_panel.toggle();
    add_layer(&mut h, "壁");
    draw_line(&mut h, 0.0);
    ctrl(&mut h, egui::Key::S);
    choose(&mut h, 1);
    assert_eq!(current(&h), "壁");
    assert!(!h.state().doc.is_dirty());

    ctrl(&mut h, egui::Key::S);
    let (mut again, _fake) = app_with_fake_dialogs();
    open(&mut again, &path);
    assert_eq!(current(&again), "壁");

    ctrl(&mut h, egui::Key::Z);
    assert_eq!(h.state().doc.entities().len(), 1, "描いた線を取り消した");
    assert_eq!(current(&h), "壁");
    assert!(h.state().doc.is_dirty());
}

/// 足したレイヤを現在レイヤにしてから、足す前まで取り消すと、レイヤ 0 に描く。やり直すと、また足した
/// レイヤになる。
#[test]
fn undoing_the_new_layer_falls_back_to_zero_until_it_is_redone() {
    let mut h = app();
    h.state_mut().layer_panel.toggle();
    add_layer(&mut h, "壁");
    choose(&mut h, 1);
    ctrl(&mut h, egui::Key::Z);
    assert_eq!(current(&h), "0");
    ctrl(&mut h, egui::Key::Y);
    assert_eq!(current(&h), "壁");
}

/// 描いた後に切り替えてから急に終わっても、自動保存から、切り替えた後の現在レイヤで開く。
#[test]
fn the_autosaved_drawing_keeps_the_current_layer() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    h.state_mut().layer_panel.toggle();
    add_layer(&mut h, "壁");
    draw_line(&mut h, 0.0);
    super::autosave::wait(&mut h);
    choose(&mut h, 1);
    super::autosave::wait(&mut h);
    pc.kill(100, h);

    let mut h = pc.start(200, None);
    assert!(shows(&h, "図形 1 個"), "前提: 開き直す窓");
    push(&mut h, "開く", 0);
    assert_eq!(h.state().doc.entities().len(), 1, "前提: 開いた");
    assert_eq!(current(&h), "壁");
}
