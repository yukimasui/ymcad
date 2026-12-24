//! コマンドの途中で、図面を離れる操作（新規・開く・終了）を頼んだとき（Issue #140）。
//!
//! POLYLINE の区間は、確定するまで図面に入らない。離れる前に入れておかないと、変更の無い図面では
//! 確認も出ずに消え、未保存の図面では「保存する」を選んでもファイルに入らない。

use std::path::Path;

use cad_core::{native, Document, Geometry};
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::file_dialog::{
    app_with_fake_dialogs, ctrl, draw_a_line, lines_of, request_close, write_drawing,
};
use super::open_file::{drop_files, open};
use super::redo_ids::run;
use super::{click, frame, hover, lines, preedit, press, settle, CadApp, LineKind, P1, P2};
use crate::file_dialog::{DialogReply, DialogRequest, FakeDialogs};
use crate::test_util::TempDir;

const P3: egui::Pos2 = egui::pos2(800.0, 250.0);

/// `name` を始めて、`points` をクリックした途中。
fn midway(h: &mut Harness<'_, CadApp>, name: &str, points: impl IntoIterator<Item = egui::Pos2>) {
    hover(h, P1);
    run(h, name);
    for at in points {
        click(h, at);
    }
}

/// 変更の無い図面で、POLYLINE を 2 区間引いた途中。
fn two_segments_in() -> (Harness<'static, CadApp>, FakeDialogs) {
    let (mut h, fake) = app_with_fake_dialogs();
    midway(&mut h, "PL", [P1, P2, P3]);
    assert_still_drawing(&h, "前提");
    (h, fake)
}

/// POLYLINE が続いていて、図面にはまだ何も入っていない。
fn assert_still_drawing(h: &Harness<'_, CadApp>, what: &str) {
    assert_eq!(command(h), Some("POLYLINE"), "{what}");
    assert!(h.state().doc.entities().is_empty(), "{what}");
}

fn command(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

/// 図面にあるポリラインの、頂点の数。
fn polylines(doc: &Document) -> Vec<usize> {
    let vertices = |g: &Geometry| match g {
        Geometry::Polyline(p) => Some(p.vertices.len()),
        _ => None,
    };
    let entities = doc.entities().iter();
    entities.filter_map(|(_, e)| vertices(&e.geom)).collect()
}

fn saved(path: &Path) -> Document {
    native::read::read_from_file(path).expect("保存された")
}

/// どの離れ方でも、引いた区間を先に図面へ残し、確認を出す。やめれば、残した図面へ戻る。
#[test]
fn leaving_midway_keeps_the_segments_and_asks() {
    type Leave<'a> = &'a dyn Fn(&mut Harness<'_, CadApp>);
    let dir = TempDir::new("leave_midway");
    let other = dir.join("other.ymc");
    write_drawing(&other, 1);
    let ways: [(&str, Leave<'_>); 6] = [
        ("Ctrl+Q", &|h| ctrl(h, egui::Key::Q)),
        ("✕", &|h| request_close(h)),
        ("Ctrl+N", &|h| ctrl(h, egui::Key::N)),
        ("Ctrl+O", &|h| ctrl(h, egui::Key::O)),
        ("ドロップ", &|h| drop_files(h, &[&other])),
        ("最近使ったファイル", &|h| open(h, &other)),
    ];
    for (way, leave) in ways {
        let (mut h, fake) = two_segments_in();
        leave(&mut h);
        assert!(h.state().files.is_confirming(), "{way}: 確認が出る");
        assert!(fake.opened().is_empty(), "{way}: 「開く」はまだ");
        assert_eq!(polylines(&h.state().doc), [3], "{way}: 2 区間");
        assert_eq!(
            lines_of(&h, LineKind::Info).last().map(String::as_str),
            Some("ここまでの 2 区間を残しました（Ctrl+Z で消せます）"),
            "{way}"
        );

        press(&mut h, egui::Key::Escape);
        assert!(!h.state().files.is_modal(), "{way}");
        assert!(!h.state().quitting, "{way}");
        assert_eq!(command(&h), None, "{way}");
        assert_eq!(polylines(&h.state().doc), [3], "{way}");
        ctrl_z(&mut h);
        assert!(h.state().doc.entities().is_empty(), "{way}: 1 回で消える");
    }
}

/// 「保存する」で書いたファイルにも入る。
#[test]
fn the_kept_segments_go_into_the_saved_file() {
    let dir = TempDir::new("leave_saved");

    let (mut h, fake) = two_segments_in();
    request_close(&mut h);
    press(&mut h, egui::Key::Enter);
    assert!(fake.reply(DialogReply::Picked(dir.join("quit.ymc"))));
    settle(&mut h);
    assert_eq!(polylines(&saved(&dir.join("quit.ymc"))), [3]);
    assert!(h.state().quitting, "保存してから終わる");

    // 未保存の図面でも同じ。
    let (mut h, fake) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    midway(&mut h, "PL", [P1, P2, P3]);
    ctrl(&mut h, egui::Key::N);
    press(&mut h, egui::Key::Enter);
    assert!(fake.reply(DialogReply::Picked(dir.join("new.ymc"))));
    settle(&mut h);
    let file = saved(&dir.join("new.ymc"));
    assert_eq!((file.entities().len(), polylines(&file)), (2, vec![3]));
    assert!(h.state().doc.entities().is_empty(), "新規図面へ");
}

/// 残すものの無いコマンドは中断しない。離れるのをやめれば、続きが引ける。
#[test]
fn a_command_with_nothing_to_keep_goes_on() {
    // 確認の窓をやめる。引き終えた線は、もう図面に入っている。
    let (mut h, _) = app_with_fake_dialogs();
    midway(&mut h, "L", [P1, P2]);
    ctrl(&mut h, egui::Key::O);
    assert!(h.state().files.is_confirming());
    press(&mut h, egui::Key::Escape);
    assert_eq!(command(&h), Some("LINE"));
    click(&mut h, P3);
    let drawn = lines(&h);
    assert_eq!(drawn.len(), 2);
    assert_eq!(drawn[0].b, drawn[1].a, "前の線の続き");

    // 変更が無ければ、すぐにダイアログが出る。始点だけの POLYLINE には、残すものが無い。
    for name in ["L", "PL"] {
        let (mut h, fake) = app_with_fake_dialogs();
        midway(&mut h, name, [P1]);
        let running = command(&h);
        ctrl(&mut h, egui::Key::O);
        assert_eq!(fake.opened(), [DialogRequest::Open], "{name}: 聞かない");
        assert!(fake.reply(DialogReply::Cancelled));
        settle(&mut h);
        assert_eq!(command(&h), running, "{name}");
        click(&mut h, P2);
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.state().doc.entities().len(), 1, "{name}: 続きが引けた");
    }
}

/// 断った操作と保存では、描きかけに触らない。
#[test]
fn refused_requests_and_saving_do_not_touch_what_is_being_drawn() {
    // 変換中の新規・開くは断る。
    let (mut h, _) = two_segments_in();
    frame(&mut h, [preedit("にほ")]);
    settle(&mut h);
    ctrl(&mut h, egui::Key::N);
    ctrl(&mut h, egui::Key::O);
    assert!(h.state().session.cmdline.is_composing(), "変換も続く");
    assert_still_drawing(&h, "変換中");
    // 終了は変換中でも始まるので、残す。やめた後は、「変換中」が残らずに打てる。
    ctrl(&mut h, egui::Key::Q);
    assert!(h.state().files.is_confirming());
    assert_eq!(polylines(&h.state().doc), [3]);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "L");
    assert_eq!(command(&h), Some("LINE"));

    // 保存は描きかけを入れない。保存先を選んでいる間の ✕ は断る。
    let dir = TempDir::new("leave_not");
    let path = dir.join("a.ymc");
    let (mut h, fake) = two_segments_in();
    ctrl(&mut h, egui::Key::S);
    assert!(h.state().files.is_choosing_file(), "前提");
    request_close(&mut h);
    assert!(!h.state().quitting);
    assert_still_drawing(&h, "保存先を選んでいる間の ✕");
    assert!(fake.reply(DialogReply::Picked(path.clone())));
    settle(&mut h);
    assert!(saved(&path).entities().is_empty());
    assert_still_drawing(&h, "保存した後");
}
