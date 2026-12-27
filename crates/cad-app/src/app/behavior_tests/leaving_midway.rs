//! コマンドの途中で、図面を離れる操作（新規・開く・終了）と保存を頼んだとき（Issue #140）。
//!
//! POLYLINE の区間は、確定するまで図面に入らない。離れる前に入れておかないと、変更の無い図面では
//! 確認も出ずに消え、未保存の図面では「保存する」を選んでもファイルに入らない。保存はコマンドを
//! 中断しないので入れず、入っていないことを伝える。

use std::path::Path;

use cad_core::{native, Document, Geometry};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::file_dialog::{
    app_with_fake_dialogs, ctrl, ctrl_shift, draw_a_line, lines_of, request_close, write_drawing,
};
use super::open_file::{drop_files, open};
use super::redo_ids::run;
use super::{
    click, frame, hover, lines, preedit, press, press_ribbon, settle, CadApp, LineKind, P1, P2,
};
use crate::file_dialog::{DialogReply, DialogRequest, FakeDialogs};
use crate::render::PREVIEW_COLOR;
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

/// 断った操作では、描きかけに触らない。
#[test]
fn refused_requests_do_not_touch_what_is_being_drawn() {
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

    // 保存先を選んでいる間の ✕ は断る。
    let (mut h, _) = two_segments_in();
    ctrl(&mut h, egui::Key::S);
    assert!(h.state().files.is_choosing_file(), "前提");
    request_close(&mut h);
    assert!(!h.state().quitting);
    assert_still_drawing(&h, "保存先を選んでいる間の ✕");
}

/// 保存はコマンドを中断せず、描きかけも入れない。「保存しました」だけだと入ったと思うので、入って
/// いないことを伝える。どの保存でも、結果が後から届くときも同じ。
#[test]
fn saving_midway_says_what_is_not_in_the_file() {
    let dir = TempDir::new("save_midway");
    let [a, b] = ["a.ymc", "b.ymc"].map(|name| dir.join(name));
    let warned = |h: &Harness<'_, CadApp>, times: usize, what: &str| {
        let warning = "注意: 描きかけの図形は、まだ保存に入っていません\
                       （Enter で終えてから、もう一度保存してください）";
        let expected = vec![warning; times];
        assert_eq!(lines_of(h, LineKind::Warning), expected, "{what}");
    };

    let (mut h, fake) = two_segments_in();
    ctrl(&mut h, egui::Key::S);
    warned(&h, 0, "保存先を選んでいる間");
    assert!(fake.reply(DialogReply::Picked(a.clone())));
    settle(&mut h);
    warned(&h, 1, "名前の無い図面");
    ctrl(&mut h, egui::Key::S);
    warned(&h, 2, "Ctrl+S");
    press_ribbon(&mut h, "SAVE");
    warned(&h, 3, "保存のボタン");
    ctrl_shift(&mut h, egui::Key::S);
    assert!(fake.reply(DialogReply::Picked(b.clone())));
    settle(&mut h);
    warned(&h, 4, "名前を付けて保存");
    for path in [&a, &b] {
        assert!(saved(path).entities().is_empty());
    }
    assert_still_drawing(&h, "保存した後");

    // 保存した後でも、終わろうとすれば残して聞く。残した後の保存には入っている。
    assert!(!h.state().doc.is_dirty(), "前提");
    request_close(&mut h);
    assert!(h.state().files.is_confirming());
    press(&mut h, egui::Key::Escape);
    ctrl(&mut h, egui::Key::S);
    assert_eq!(polylines(&saved(&b)), [3]);
    warned(&h, 4, "入っている");

    // LINE の引いた線は、もう図面に入っている。
    let (mut h, fake) = app_with_fake_dialogs();
    midway(&mut h, "L", [P1, P2]);
    ctrl(&mut h, egui::Key::S);
    let line = dir.join("line.ymc");
    assert!(fake.reply(DialogReply::Picked(line.clone())));
    settle(&mut h);
    assert_eq!(saved(&line).entities().len(), 1);
    assert_eq!(command(&h), Some("LINE"));
    warned(&h, 0, "LINE の途中");

    // 保存しなかったとき。
    let (mut h, _) = two_segments_in();
    ctrl(&mut h, egui::Key::S);
    let give_up = h.get_by_label("待つのをやめる").rect().center();
    click(&mut h, give_up);
    assert!(!h.state().files.is_modal(), "前提");
    warned(&h, 0, "待つのをやめた");
}

/// カーソルが作図領域の外へ出ても、引き終えた区間は見えている。
#[test]
fn the_drawn_segments_stay_while_the_cursor_is_outside() {
    let (mut h, _) = two_segments_in();
    let shown = |h: &Harness<'_, CadApp>| {
        let shapes = h
            .state()
            .session
            .preview(h.state().cursor_model, &h.state().doc);
        let [Geometry::Polyline(p)] = &shapes[..] else {
            panic!("1 本: {shapes:?}");
        };
        p.vertex_count()
    };
    assert_eq!(shown(&h), 4, "カーソルまで");
    let status = h.state().viewport.rect().center_bottom() + egui::vec2(0.0, 12.0);
    let ribbon = h.state().viewport.rect().center_top() - egui::vec2(0.0, 40.0);
    for outside in [status, ribbon] {
        hover(&mut h, outside);
        assert_eq!(h.state().cursor_model, None, "前提");
        assert_eq!(shown(&h), 3);
        assert!(window_has_preview(&h), "描いている");
    }
}

/// 仮の形の色の線が画面に出ているか。
fn window_has_preview(h: &Harness<'_, CadApp>) -> bool {
    let is_line = |shape: &egui::Shape| match shape {
        egui::Shape::LineSegment { stroke, .. } => stroke.color == PREVIEW_COLOR,
        egui::Shape::Path(p) => p.stroke.color == egui::epaint::ColorMode::Solid(PREVIEW_COLOR),
        _ => false,
    };
    h.output().shapes.iter().any(|s| is_line(&s.shape))
}

/// 新しい図面で描いて全部戻せば、閉じるときも新規でも聞かれない。やり直せば聞く。
#[test]
fn a_new_drawing_undone_to_the_start_is_not_asked_about() {
    let (mut h, _) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    ctrl_z(&mut h);
    assert!(h.state().doc.entities().is_empty(), "前提");
    ctrl(&mut h, egui::Key::Y);
    request_close(&mut h);
    assert!(h.state().files.is_confirming());
    press(&mut h, egui::Key::Escape);
    ctrl_z(&mut h);
    request_close(&mut h);
    assert!(!h.state().files.is_confirming() && h.state().quitting);
}

/// 押して、動かして、離すまでが 1 フレームに収まっても、点が入り、囲みで選べる。
#[test]
fn a_press_that_moves_within_one_frame_is_not_lost() {
    use super::window_select::{around, button, selected, three_lines};
    let flick = |h: &mut Harness<'_, CadApp>, from: egui::Pos2, to: egui::Pos2| {
        let moved = egui::Event::PointerMoved;
        frame(
            h,
            [
                moved(from),
                button(from, true),
                moved(to),
                button(to, false),
            ],
        );
        settle(h);
    };
    let (mut h, _) = app_with_fake_dialogs();
    midway(&mut h, "L", [P1]);
    flick(&mut h, P2 - egui::vec2(40.0, 0.0), P2);
    let ends = lines(&h)[0];
    let end = h.state().viewport.model_to_screen(ends.b);
    assert!(end.distance(P2) < 1.0, "見えている点に入る: {end:?}");
    let (mut h, ids) = three_lines();
    let (from, to) = around(&h, &ids);
    flick(&mut h, from, to);
    assert_eq!(selected(&h), ids);
    // 作図領域の外で押したものは使わない。
    press(&mut h, egui::Key::Escape);
    let outside = h.state().viewport.rect().center_top() - egui::vec2(0.0, 40.0);
    flick(&mut h, outside, to);
    assert!(selected(&h).is_empty());
}
