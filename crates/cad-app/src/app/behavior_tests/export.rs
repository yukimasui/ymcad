//! SVG・PNG への書き出し（Issue #128）。`EXPORT` と `Ctrl+P` から、ファイルができるまで。

use std::path::PathBuf;

use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::{app_with_fake_dialogs, ctrl, draw_a_line, lines_of, shows};
use super::print::{click_label, is_open, save_as, wait_for};
use super::{press, settle, type_text, CadApp};
use crate::cmdline::LineKind;
use crate::file_dialog::{DialogReply, DialogRequest, FakeDialogs};
use crate::notice::Notice;
use crate::print::{FileKind, PaperChoice, Purpose, Target};
use crate::test_util::TempDir;

fn export(h: &mut Harness<'_, CadApp>) {
    type_text(h, "EXPORT");
    press(h, egui::Key::Enter);
    settle(h);
}

/// 線が 1 本ある図面で、`EXPORT` を始めたところ。
fn opened() -> (Harness<'static, CadApp>, FakeDialogs) {
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    export(&mut h);
    assert!(is_open(&h), "前提: 窓が出る");
    (h, dialogs)
}

/// 画像を小さくする。300 dpi のままだと、最適化しないビルドでは 1 枚に何秒もかかる。
fn small_images(h: &mut Harness<'_, CadApp>) {
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Export);
    settings.dpi = 50.0;
    desk.set_settings(Purpose::Export, settings);
}

fn starts_with(path: &std::path::Path, head: &[u8]) -> bool {
    std::fs::read(path).is_ok_and(|b| b.starts_with(head))
}

/// `EXPORT` → Enter → 名前、で PNG ができる。図面を保存したことにはならず、元のファイルも、最近使った
/// ファイルも変わらない。
#[test]
fn enter_saves_a_png_and_the_drawing_is_untouched() {
    let dir = TempDir::new("export_png");
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let source = dir.join("平面図.ymc");
    h.state_mut().doc.mark_saved(Some(source.clone()));
    draw_a_line_more(&mut h);
    small_images(&mut h);
    let revision = h.state().doc.revision();
    export(&mut h);
    // 160mm が、50 dpi で 315 画素。
    assert!(shows(&h, "書き出し") && shows(&h, "315"));
    assert!(!shows(&h, "プリンタ"), "プリンタは探さない");

    let path = dir.join("図.png");
    save_as(&mut h, &dialogs, &path);
    let (kind, suggested) = (FileKind::Png, dir.join("平面図.png"));
    assert_eq!(
        dialogs.opened(),
        vec![DialogRequest::Export { kind, suggested }]
    );
    wait_for(&mut h, LineKind::Info, "PNG を作っています…");
    let said = wait_for(&mut h, LineKind::Info, "PNG に保存しました");
    assert!(
        said.contains("図.png") && said.contains("315") && said.contains("画素"),
        "{said}"
    );
    assert!(starts_with(&path, b"\x89PNG\r\n"));

    let state = h.state_mut();
    assert!(state.doc.is_dirty(), "未保存のまま");
    assert_eq!(state.doc.path(), Some(source.as_path()));
    assert_eq!(state.doc.revision(), revision);
    assert!(state.recent.list().is_empty());
}

fn draw_a_line_more(h: &mut Harness<'_, CadApp>) {
    use cad_core::command::AddEntities;
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, Geometry, LayerId};
    let line = Line::new(Point2::new(0.0, 0.0), Point2::new(50.0, 80.0));
    let entity = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let add = AddEntities::many("ADD", vec![entity]);
    h.state_mut().doc.apply(Box::new(add)).expect("足せる");
    settle(h);
}

/// 何を書くかは、拡張子で決まる。次の `EXPORT` は、書いた形で始まる。
#[test]
fn the_extension_decides_what_is_written() {
    let dir = TempDir::new("export_ext");
    let (mut h, dialogs) = opened();
    click_label(&mut h, "透明");
    let path = dir.join("図.svg");
    save_as(&mut h, &dialogs, &path);
    wait_for(&mut h, LineKind::Info, "SVG に保存しました");
    let text = std::fs::read_to_string(&path).expect("読める");
    assert!(text.contains(r#"width="160mm""#) && !text.contains("#ffffff"));

    export(&mut h);
    assert!(shows(&h, "SVG に保存… (Enter)"));
    assert!(!shows(&h, "画素"), "解像度は PNG だけ");
}

/// 図面の名前を打っても、図面には上書きしない。足した名前のファイルがもうあれば聞く。
#[test]
fn a_completed_name_never_hits_the_drawing_and_asks_before_replacing() {
    let dir = TempDir::new("export_over");
    let (drawing, taken) = (dir.join("平面図.ymc"), dir.join("平面図.ymc.png"));
    std::fs::write(&drawing, "図面").expect("書ける");
    std::fs::write(&taken, "前の画像").expect("書ける");
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    small_images(&mut h);
    export(&mut h);
    save_as(&mut h, &dialogs, &drawing);
    assert!(shows(&h, "「平面図.ymc.png」はもうあります"));
    // Enter は安全なほう: 同じ形で、名前を決め直す。
    press(&mut h, egui::Key::Enter);
    let (kind, suggested) = (FileKind::Png, taken.clone());
    let again = DialogRequest::Export { kind, suggested };
    assert_eq!(dialogs.opened().last(), Some(&again));
    assert!(dialogs.reply(DialogReply::Picked(drawing.clone())));
    settle(&mut h);
    click_label(&mut h, "置き換える");
    wait_for(&mut h, LineKind::Info, "PNG に保存しました");
    assert!(starts_with(&taken, b"\x89PNG"));
    assert!(starts_with(&drawing, "図面".as_bytes()));
}

/// 書き出しで決めたことは `Ctrl+P` に残らず、次の `EXPORT` に残る。`Ctrl+P` → Enter の癖で、違う紙に出さない。
#[test]
fn printing_and_exporting_remember_separately() {
    let dir = TempDir::new("export_then_print");
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Print);
    settings.target = Target::Printer("Office_A3".to_owned());
    desk.set_settings(Purpose::Print, settings.clone());
    let mut exporting = desk.settings(Purpose::Export);
    exporting.paper = PaperChoice::Named(0);
    desk.set_settings(Purpose::Export, exporting);
    export(&mut h);
    click_label(&mut h, "縦");
    click_label(&mut h, "灰色");
    save_as(&mut h, &dialogs, &dir.join("図.svg"));
    wait_for(&mut h, LineKind::Info, "SVG に保存しました");

    let kept = h.state_mut().files.print().settings(Purpose::Print);
    assert_eq!(kept, settings);
    ctrl(&mut h, egui::Key::P);
    assert!(shows(&h, "印刷する") && shows(&h, "A3 横"));
    press(&mut h, egui::Key::Escape);
    export(&mut h);
    assert!(shows(&h, "SVG に保存… (Enter)") && shows(&h, "A4 縦"));
}

/// 初めの紙は、図に余白だけを足した大きさ。長いほうの辺か尺度で大きさが決まり、線は縁で切れない。
#[test]
fn the_first_paper_wraps_the_drawing() {
    use cad_core::command::AddEntities;
    use cad_core::geom::{Point2, Polyline};
    use cad_core::pdf::{Ratio, Zoom};
    use cad_core::{Entity, Geometry, LayerId};

    let dir = TempDir::new("export_fitted");
    let (mut h, dialogs) = app_with_fake_dialogs();
    let room = Polyline::rectangle(Point2::new(500.0, 500.0), Point2::new(4500.0, 2500.0));
    let room = Entity::new(Geometry::Polyline(room), LayerId::ZERO);
    let add = AddEntities::many("ADD", vec![room]);
    h.state_mut().doc.apply(Box::new(add)).expect("足せる");
    export(&mut h);
    // 余白 2mm と線の半分を両側に: (160 - 4.25) / 2 + 4.25。
    assert!(shows(&h, "160×82.1mm・"));
    assert!(!shows(&h, "向き") && !shows(&h, "紙の真ん中に置く"));

    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "大きさ");
    let pos = field.rect().center();
    super::click(&mut h, pos);
    type_text(&mut h, "5");
    assert!(shows(&h, "大きさは 10〜5080 の数にしてください"));
    press(&mut h, egui::Key::Backspace);
    type_text(&mut h, "84.25");
    assert!(shows(&h, "84.3×44.3mm・1:50"));
    let path = dir.join("図.svg");
    save_as(&mut h, &dialogs, &path);
    wait_for(&mut h, LineKind::Info, "SVG に保存しました");
    let text = std::fs::read_to_string(&path).expect("読める");
    assert!(
        text.contains(r#"width="84.25mm" height="44.25mm""#),
        "{text}"
    );

    // 尺度で決めると、大きさの欄は要らない。大きすぎれば、直し方を言う。
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Export);
    settings.zoom = Zoom::Fixed(Ratio::new(1.0, 20.0));
    desk.set_settings(Purpose::Export, settings.clone());
    export(&mut h);
    assert!(shows(&h, "204.3×104.3mm・1:20") && !shows(&h, "長いほうの辺"));
    press(&mut h, egui::Key::Escape);
    settings.zoom = Zoom::Fixed(Ratio::new(10.0, 1.0));
    h.state_mut()
        .files
        .print()
        .set_settings(Purpose::Export, settings);
    export(&mut h);
    assert!(shows(&h, "この尺度では 5080mm を超えます"));
}

/// 大きすぎる画像は、作る前に断り、いくつなら作れるかを言う。そのとおりに打てば出せる。
#[test]
fn an_image_too_large_is_refused_with_a_way_out() {
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Export);
    settings.paper = PaperChoice::Named(4);
    desk.set_settings(Purpose::Export, settings);
    export(&mut h);
    assert!(shows(&h, "解像度を 254 dpi 以下にしてください"));
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty());

    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "解像度");
    let pos = field.rect().center();
    super::click(&mut h, pos);
    type_text(&mut h, "254");
    assert!(!shows(&h, "画像が大きすぎます"));
    press(&mut h, egui::Key::Enter);
    let (kind, suggested) = (FileKind::Png, PathBuf::from("drawing.png"));
    assert_eq!(
        dialogs.opened(),
        vec![DialogRequest::Export { kind, suggested }]
    );
}

/// 書けない場所なら、理由を出す。
#[test]
fn a_failure_is_told() {
    let dir = TempDir::new("export_fail");
    // フォルダのつもりの所が、ファイル。
    std::fs::write(dir.join("メモ"), "").expect("書ける");
    let (mut h, dialogs) = opened();
    save_as(&mut h, &dialogs, &dir.join("メモ/図.svg"));
    wait_for(&mut h, LineKind::Error, "SVG を保存できませんでした");
}

/// 何も無い図面では、窓を出さずに言う。
#[test]
fn an_empty_drawing_has_nothing_to_export() {
    let (mut h, _) = app_with_fake_dialogs();
    export(&mut h);
    assert!(!is_open(&h));
    let errors = lines_of(&h, LineKind::Error);
    assert!(errors
        .iter()
        .any(|l| l.contains("書き出す図形がありません")));
}

/// 前の PNG を作っている間は、次の PNG を始めない。理由を出し、終われば保存できる。
#[test]
fn images_are_made_one_at_a_time() {
    let (mut h, dialogs) = opened();
    let reason = "前の PNG を作っています";
    assert!(!shows(&h, reason));
    let done = h.state_mut().files.print().pretend_to_make_an_image();
    settle(&mut h);
    assert!(shows(&h, reason));
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty());

    done.send(Ok(Notice::new("前の PNG"))).expect("届く");
    settle(&mut h);
    assert!(!shows(&h, reason));
    press(&mut h, egui::Key::Enter);
    assert_eq!(dialogs.opened().len(), 1);
}

/// SVG を選んで `.png` と名前を付けても、2 枚は同時に作らない。窓に戻って理由を出す。
#[test]
fn a_png_name_does_not_start_a_second_image() {
    let dir = TempDir::new("export_second");
    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Export);
    settings.target = Target::File(FileKind::Svg);
    desk.set_settings(Purpose::Export, settings);
    let _done = desk.pretend_to_make_an_image();
    export(&mut h);
    assert!(!shows(&h, "前の PNG を作っています"), "SVG は書ける");
    let path = dir.join("図.png");
    save_as(&mut h, &dialogs, &path);
    assert!(is_open(&h) && shows(&h, "前の PNG を作っています"));
    assert!(!path.exists());
}

/// 図に合わせた紙でも、作れない大きさや、大きさの無い範囲では、理由と直し方を出す。
#[test]
fn a_fitted_paper_that_cannot_be_made_says_why() {
    use cad_core::geom::{Aabb, Point2};

    use crate::print::Range;

    let (mut h, dialogs) = app_with_fake_dialogs();
    draw_a_line(&mut h);
    let desk = h.state_mut().files.print();
    let mut settings = desk.settings(Purpose::Export);
    settings.long_side = 500.0;
    settings.dpi = 1200.0;
    desk.set_settings(Purpose::Export, settings.clone());
    export(&mut h);
    assert!(shows(&h, "画像が大きすぎます") && shows(&h, "dpi 以下にしてください"));
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty());
    press(&mut h, egui::Key::Escape);

    // 初めの大きさなら、いちばん細かい解像度でも作れる。
    settings.long_side = 160.0;
    let desk = h.state_mut().files.print();
    desk.set_settings(Purpose::Export, settings.clone());
    export(&mut h);
    assert!(!shows(&h, "画像が大きすぎます"));
    press(&mut h, egui::Key::Escape);

    settings.range = Range::Window;
    let desk = h.state_mut().files.print();
    let dot = Point2::new(1.0, 1.0);
    desk.remember_area(Aabb::new(dot, dot));
    desk.set_settings(Purpose::Export, settings);
    export(&mut h);
    assert!(shows(&h, "範囲の大きさが 0 なので") && shows(&h, "尺度を選んでください"));
    press(&mut h, egui::Key::Enter);
    assert!(is_open(&h) && dialogs.opened().is_empty());
}
