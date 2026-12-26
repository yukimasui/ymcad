//! 印刷の窓（Issue #128）。Ctrl+P から、PDF が書けるまで・プリンタへ届くまで。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Line;
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::file_dialog::{
    app_with_fake_dialogs, ctrl, draw_a_line, lines_of, request_close, shows,
};
use super::{click, input_lines, lines, model, press, settle, type_text, CadApp, P1, P2};
use crate::cmdline::LineKind;
use crate::drafting::Mode;
use crate::file_dialog::{DialogReply, DialogRequest, FakeDialogs};
use crate::print::cups::fake;
use crate::print::{PaperChoice, Range, Target};
use crate::test_util::TempDir;

/// 線が 1 本ある図面で、印刷の窓を開いたところ。
fn opened() -> (Harness<'static, CadApp>, FakeDialogs) {
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    ctrl(&mut h, egui::Key::P);
    assert!(is_open(&h), "前提: 窓が出る");
    (h, dialogs)
}

fn is_open(h: &Harness<'_, CadApp>) -> bool {
    shows(h, "閉じる (Esc)")
}

fn click_label(h: &mut Harness<'_, CadApp>, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    click(h, pos);
}

/// 裏の仕事が終わって、`text` を含む行が出るのを待つ。
fn wait_for(h: &mut Harness<'_, CadApp>, kind: LineKind, text: &str) -> String {
    let start = Instant::now();
    loop {
        settle(h);
        let found = lines_of(h, kind).into_iter().find(|l| l.contains(text));
        if let Some(line) = found {
            return line;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "「{text}」が出ない"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Enter で名前を決めるところへ進み、`path` を選ぶ。
fn save_as(h: &mut Harness<'_, CadApp>, dialogs: &FakeDialogs, path: &Path) {
    press(h, egui::Key::Enter);
    assert!(dialogs.reply(DialogReply::Picked(path.to_path_buf())));
    settle(h);
}

fn is_pdf(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.starts_with(b"%PDF-") && b.ends_with(b"%%EOF\n"))
}

/// Ctrl+P → Enter → 名前、で PDF ができる。2 度目は、前の設定で始まる。
#[test]
fn enter_saves_a_pdf_and_the_settings_are_kept() {
    let dir = TempDir::new("print_pdf");
    let (mut h, dialogs) = opened();
    click_label(&mut h, "灰色");
    click_label(&mut h, "縦");
    let path = dir.join("図面.pdf");
    save_as(&mut h, &dialogs, &path);
    let suggested = PathBuf::from("drawing.pdf");
    assert_eq!(dialogs.opened(), vec![DialogRequest::SavePdf { suggested }]);
    let said = wait_for(&mut h, LineKind::Info, "PDF に保存しました");
    assert!(
        said.contains("図面.pdf") && said.contains("A3 縦"),
        "{said}"
    );
    assert!(is_pdf(&path));
    assert!(!is_open(&h));
    assert!(h.state().doc.is_dirty(), "図面を保存したことにはならない");

    ctrl(&mut h, egui::Key::P);
    assert!(shows(&h, "A3 縦"));
}

/// Esc で閉じたら、変えた設定は残らない。図面にも、コマンドラインにも、何も起きない。
#[test]
fn escape_closes_and_forgets_the_changes() {
    let (mut h, dialogs) = opened();
    click_label(&mut h, "縦");
    assert!(shows(&h, "A3 縦"));
    press(&mut h, egui::Key::Escape);
    assert!(!is_open(&h));
    assert!(dialogs.opened().is_empty());
    assert_eq!(lines(&h).len(), 1);
    ctrl(&mut h, egui::Key::P);
    assert!(shows(&h, "A3 横"));
}

/// 欄に打った字は、図面のキーにも、コマンドにもならない。使えない値では、Enter でも進まない。
#[test]
fn typing_in_a_field_stays_in_the_field() {
    let (mut h, dialogs) = opened();
    let before = input_lines(&h);
    let margin = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "余白");
    let pos = margin.rect().center();
    click(&mut h, pos);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Delete);
    assert!(shows(&h, "余白は 0〜1000 の数にしてください"));
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty(), "まだ出せない");
    press(&mut h, egui::Key::Backspace);
    // 打つ場所は字の途中にある。前後の数字はそのままなので、もとの値に戻る。
    assert!(!shows(&h, "数にしてください"));
    press(&mut h, egui::Key::Enter);
    assert_eq!(dialogs.opened().len(), 1, "欄の途中からでも出せる");
    assert_eq!(input_lines(&h), before);
    assert_eq!(h.state().session.active_command(), None);
    assert_eq!(lines(&h).len(), 1);
}

/// 勧めた尺度を押すと、それになる。
#[test]
fn the_suggested_scale_is_one_click() {
    let (mut h, _) = opened();
    let offer = h.query_all_by_label_contains(" にする").next();
    let label = offer
        .and_then(|node| node.accesskit_node().label())
        .expect("勧める");
    click_label(&mut h, &label);
    let ratio = label.trim_end_matches(" にする");
    assert!(shows(&h, &format!("A3 横・{ratio}")), "{ratio}");
    assert!(!shows(&h, " にする"));
}

/// 紙に入らないときは、入る尺度を言う。
#[test]
fn an_overflow_tells_the_scale_that_fits() {
    let (mut h, _) = opened();
    press(&mut h, egui::Key::Escape);
    let mut settings = h.state_mut().files.print().settings();
    settings.zoom = cad_core::pdf::Zoom::Fixed(cad_core::pdf::Ratio::new(100.0, 1.0));
    h.state_mut().files.print().set_settings(settings);
    ctrl(&mut h, egui::Key::P);
    assert!(shows(&h, "紙に入りません（A3 横で "));
}

/// 図面の上で範囲を囲むと窓が戻り、その範囲だけになる。やめても窓は戻る。
#[test]
fn an_area_is_picked_on_the_drawing() {
    let (mut h, _) = opened();
    click_label(&mut h, "窓で選ぶ…");
    assert!(!is_open(&h));
    assert_eq!(h.state().session.active_command(), Some("PRINT"));
    press(&mut h, egui::Key::Escape);
    settle(&mut h);
    assert!(is_open(&h), "やめたら窓へ戻る");
    assert!(!shows(&h, "この範囲には何もありません"));

    // 線の無い所を囲む。
    click_label(&mut h, "窓で選ぶ…");
    click(&mut h, egui::pos2(900.0, 200.0));
    click(&mut h, egui::pos2(1000.0, 260.0));
    settle(&mut h);
    assert!(is_open(&h));
    assert!(shows(&h, "この範囲には何もありません"));

    // 線を囲む。
    click_label(&mut h, "窓で選ぶ…");
    click(&mut h, P1 - egui::vec2(40.0, 40.0));
    click(&mut h, P2 + egui::vec2(40.0, 40.0));
    settle(&mut h);
    assert!(is_open(&h) && !shows(&h, "この範囲には何もありません"));
    assert_eq!(h.state().session.active_command(), None);
    assert_eq!(lines(&h).len(), 1, "図面は変わらない");
}

/// 範囲を選ぶ間に図面が変わったら（大きさは同じでも）、戻った窓の見本も、出てくる紙も変わる。
#[test]
fn a_change_while_picking_is_seen() {
    let (mut h, _) = opened();
    let marks = |h: &mut Harness<'_, CadApp>| h.state_mut().files.print().shown_marks();
    assert_eq!(marks(&mut h), Some(1));
    click_label(&mut h, "窓で選ぶ…");
    let line = lines(&h)[0];
    let half = Geometry::Line(Line::new(line.a, line.a.lerp(line.b, 0.5)));
    let added = AddEntities::one("TEST", Entity::new(half, LayerId::ZERO));
    h.state_mut().doc.apply(Box::new(added)).expect("描ける");
    press(&mut h, egui::Key::Escape);
    settle(&mut h);
    assert_eq!(marks(&mut h), Some(2));
}

/// 窓が出たら、欄を選んでいなくても、字もキーも図面に効かない。
#[test]
fn keys_do_not_reach_the_drawing_behind_the_window() {
    let (mut h, _) = opened();
    let ortho = h.state().drafting.is_on(Mode::Ortho);
    type_text(&mut h, "C");
    press(&mut h, egui::Key::F8);
    ctrl(&mut h, egui::Key::A);
    assert_eq!(h.state().session.cmdline.input(), "");
    assert_eq!(h.state().drafting.is_on(Mode::Ortho), ortho);
    assert!(h.state().session.selection.is_empty());
    assert!(is_open(&h));
}

/// 範囲を選ぶ途中で、ほかのコマンドを始めたら、印刷の窓は戻らない。
#[test]
fn another_command_ends_the_picking() {
    let (mut h, _) = opened();
    click_label(&mut h, "窓で選ぶ…");
    super::press_ribbon(&mut h, "LINE");
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    press(&mut h, egui::Key::Escape);
    settle(&mut h);
    assert!(!is_open(&h));
}

/// 範囲を選ぶ途中の Ctrl+P は、窓へ戻る。選んでいた設定も残る。
#[test]
fn ctrl_p_while_picking_returns_to_the_window() {
    let (mut h, _) = opened();
    click_label(&mut h, "縦");
    click_label(&mut h, "窓で選ぶ…");
    ctrl(&mut h, egui::Key::P);
    assert!(is_open(&h) && shows(&h, "A3 縦"));
    assert_eq!(h.state().session.active_command(), None);
}

/// 描いている途中でも印刷できて、続きを描ける。範囲だけは選べない。
#[test]
fn a_running_command_survives_printing() {
    let (mut h, _) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    click(&mut h, P2);
    ctrl(&mut h, egui::Key::P);
    assert!(is_open(&h));
    let pick = h.get_by_label("窓で選ぶ…");
    assert!(pick.accesskit_node().is_disabled());
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    let to = egui::pos2(600.0, 500.0);
    click(&mut h, to);
    let drawn = lines(&h);
    assert_eq!(drawn.len(), 2);
    let end = model(&h, P2);
    assert!(eq_len(drawn[1].a.dist(end), 0.0));
}

/// 名前を決めるのをやめたら、設定を変えた窓へ戻る。
#[test]
fn cancelling_the_name_returns_to_the_window() {
    let (mut h, dialogs) = opened();
    click_label(&mut h, "縦");
    press(&mut h, egui::Key::Enter);
    assert!(!is_open(&h));
    assert!(dialogs.reply(DialogReply::Cancelled));
    settle(&mut h);
    assert!(is_open(&h) && shows(&h, "A3 縦"));
}

/// `.pdf` を足したら別のファイルに当たるときは、上書きする前に聞く。
#[test]
fn a_completed_name_asks_before_replacing() {
    let dir = TempDir::new("print_over");
    let path = dir.join("図面.pdf");
    std::fs::write(&path, "大事な PDF").expect("書ける");
    let (mut h, dialogs) = opened();
    save_as(&mut h, &dialogs, &dir.join("図面"));
    assert!(shows(&h, "「図面.pdf」はもうあります"));
    // Enter は安全なほう: 名前を決め直す。
    press(&mut h, egui::Key::Enter);
    assert_eq!(dialogs.opened().len(), 2);
    assert!(dialogs.reply(DialogReply::Picked(dir.join("図面"))));
    settle(&mut h);
    assert_eq!(
        std::fs::read(&path).expect("読める"),
        "大事な PDF".as_bytes()
    );
    click_label(&mut h, "置き換える");
    wait_for(&mut h, LineKind::Info, "PDF に保存しました");
    assert!(is_pdf(&path));
}

/// 書けない場所なら、理由を出す。
#[test]
fn a_failure_is_told() {
    let dir = TempDir::new("print_fail");
    // フォルダのつもりの所が、ファイル。
    std::fs::write(dir.join("メモ"), "").expect("書ける");
    let (mut h, dialogs) = opened();
    save_as(&mut h, &dialogs, &dir.join("メモ/図面.pdf"));
    wait_for(&mut h, LineKind::Error, "PDF を保存できませんでした");
}

/// プリンタを選ぶと、部数と紙と PDF が `lp` へ届く。
#[test]
fn a_printer_gets_the_pdf() {
    let dir = TempDir::new("print_lp");
    let (mut h, dialogs) = app_with_fake_dialogs();
    h.state_mut().files.print().set_cups(fake(&dir));
    draw_a_line(&mut h);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings();
    settings.target = Target::Printer("Office_A3".to_owned());
    settings.paper = PaperChoice::Named(0);
    desk.set_settings(settings);
    ctrl(&mut h, egui::Key::P);
    let start = Instant::now();
    while shows(&h, "確かめています") {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(10));
        settle(&mut h);
    }
    press(&mut h, egui::Key::Enter);
    let said = wait_for(&mut h, LineKind::Info, "プリンタ「Office_A3」へ送りました");
    assert!(said.contains("1 部"), "{said}");
    assert!(dialogs.opened().is_empty());
    assert!(is_pdf(&dir.join("got")));
    let args = std::fs::read_to_string(dir.join("args")).expect("読める");
    assert!(args.contains("media=iso_a4_210x297mm"), "{args}");
}

/// 覚えていたプリンタが無ければ、送らずに言う。
#[test]
fn a_missing_printer_is_not_used() {
    let (mut h, dialogs) = opened();
    press(&mut h, egui::Key::Escape);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings();
    settings.target = Target::Printer("Gone".to_owned());
    desk.set_settings(settings);
    ctrl(&mut h, egui::Key::P);
    let start = Instant::now();
    while !shows(&h, "「Gone」が見つかりません") {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(10));
        settle(&mut h);
    }
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty());
}

/// 図形が無ければ、窓を出さずに言う。
#[test]
fn an_empty_drawing_is_not_printed() {
    let (mut h, _) = app_with_fake_dialogs();
    ctrl(&mut h, egui::Key::P);
    assert!(!is_open(&h));
    let errors = lines_of(&h, LineKind::Error);
    assert!(errors
        .iter()
        .any(|l| l.contains("印刷する図形がありません")));
}

/// 窓を出したまま ✕ を押しても、保存していない変更を確かめる。
#[test]
fn closing_the_app_still_asks_about_unsaved_changes() {
    let (mut h, _) = opened();
    request_close(&mut h);
    assert!(shows(&h, "保存する"));
    assert!(!h.state().quitting);
}

/// 開いている一覧の Esc は、一覧だけを閉じる。
#[test]
fn escape_closes_an_open_list_first() {
    let (mut h, _) = opened();
    let pos = h
        .get_all_by_role(egui::accesskit::Role::ComboBox)
        .nth(1)
        .expect("用紙")
        .rect()
        .center();
    click(&mut h, pos);
    assert!(shows(&h, "はがき"));
    press(&mut h, egui::Key::Escape);
    assert!(is_open(&h) && !shows(&h, "はがき"));
    press(&mut h, egui::Key::Escape);
    assert!(!is_open(&h));
}

/// 図面を開き直したら、前の図面で囲んだ範囲は使わない。
#[test]
fn an_area_does_not_outlive_the_drawing() {
    let (mut h, _) = opened();
    let area = cad_core::geom::Aabb::new(model(&h, P1), model(&h, P2));
    h.state_mut().files.print().picked(Some(area));
    let mut settings = h.state_mut().files.print().settings();
    settings.range = Range::Window;
    let state = h.state_mut();
    state.files.print().set_settings(settings);
    state.files.print().drawing_replaced();
    settle(&mut h);
    ctrl(&mut h, egui::Key::P);
    assert!(is_open(&h));
    assert!(!shows(&h, "この範囲には何もありません"));
}
