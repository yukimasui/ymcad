//! パスを指定して開く（起動時の引数・ドロップ・最近使ったファイル）。Issue #118。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui_kittest::kittest::Queryable as _;

use super::file_dialog::{draw_a_line, lines_of, write_drawing};
use super::{app, lines, press, CadApp};
use crate::cmdline::LineKind;
use crate::test_util::TempDir;

/// 起動時に引数のファイルを開くのと同じ呼び方。
fn open(h: &mut egui_kittest::Harness<'_, CadApp>, path: &Path) {
    h.state_mut().open_path(path);
    super::settle(h);
}

#[test]
fn a_file_given_at_startup_opens() {
    let dir = TempDir::new("open_arg");
    let path = dir.join("図面.ymc");
    write_drawing(&path, 2);
    let mut h = app();
    open(&mut h, &path);
    assert_eq!(lines(&h).len(), 2);
    assert_eq!(h.state().doc.path(), Some(path.as_path()));
    assert!(!h.state().doc.is_dirty());
}

/// 無いファイル・壊れたファイルでも空の図面のまま、理由が履歴に出る。
#[test]
fn a_missing_or_broken_file_leaves_an_empty_drawing_and_says_why() {
    let dir = TempDir::new("open_bad");
    let broken = dir.join("broken.ymc");
    std::fs::write(&broken, "これは図面ではない").expect("書ける");
    for path in [dir.join("nai.ymc"), broken] {
        let mut h = app();
        open(&mut h, &path);
        assert!(lines(&h).is_empty());
        assert_eq!(h.state().doc.path(), None, "題名にファイル名を付けない");
        assert_eq!(h.state().window_title(), "名称未設定 — ymcad");
        let errors = lines_of(&h, LineKind::Error);
        assert!(
            errors
                .iter()
                .any(|l| l.contains("読み込みに失敗しました")
                    && l.contains(&path.display().to_string())),
            "{errors:?}"
        );
    }
}

/// 未保存の変更があれば聞く。Esc でやめ、Enter（保存する）で保存してから開く。
#[test]
fn opening_a_path_over_unsaved_changes_asks_first() {
    let dir = TempDir::new("open_dirty");
    let path = dir.join("other.ymc");
    write_drawing(&path, 3);
    let mine = dir.join("mine.ymc");

    let mut h = app();
    draw_a_line(&mut h);
    h.state_mut().doc.mark_saved(Some(mine.clone()));
    // 保存先を持つが未保存の図面にする（もう 1 本引く）。
    draw_more(&mut h);
    open(&mut h, &path);
    assert!(h.state().files.is_confirming(), "確認を出す");
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().files.is_modal());
    assert_eq!(
        h.state().doc.path(),
        Some(mine.as_path()),
        "やめたら開かない"
    );

    open(&mut h, &path);
    press(&mut h, egui::Key::Enter);
    assert!(mine.exists(), "保存してから");
    assert_eq!(h.state().doc.path(), Some(path.as_path()), "開く");
    assert_eq!(lines(&h).len(), 3);
}

/// 線分をもう 1 本引いて未保存にする。
fn draw_more(h: &mut egui_kittest::Harness<'_, CadApp>) {
    super::type_text(h, "L");
    press(h, egui::Key::Enter);
    super::click(h, super::P1 + egui::vec2(0.0, 60.0));
    super::click(h, super::P2 + egui::vec2(0.0, 60.0));
    press(h, egui::Key::Escape);
    assert!(h.state().doc.is_dirty(), "前提: 未保存");
}

/// 図面の全体が作図領域に収まっていて、点のように小さくもない。
fn assert_fitted(h: &egui_kittest::Harness<'_, CadApp>) {
    let app = h.state();
    let b = app.doc.bbox();
    let rect = app.viewport.rect();
    let a = app.viewport.model_to_screen(b.min);
    let c = app.viewport.model_to_screen(b.max);
    let drawn = egui::Rect::from_two_pos(a, c);
    assert!(
        rect.expand(1.0).contains_rect(drawn),
        "{drawn:?} / {rect:?}"
    );
    assert!(
        drawn.width() > rect.width() * 0.5 || drawn.height() > rect.height() * 0.5,
        "小さすぎる: {drawn:?}"
    );
}

/// 座標の大きい図面を開くと全体が見える。NEW は視点を変えない（Issue #113）。
#[test]
fn opening_fits_the_view_and_new_keeps_it() {
    let dir = TempDir::new("open_fit");
    let path = dir.join("far.dxf");
    let mut doc = cad_core::Document::new();
    let p = |x, y| cad_core::geom::Point2::new(x, y);
    doc.apply(Box::new(cad_core::command::AddEntities::one(
        "TEST",
        cad_core::Entity::new(
            cad_core::Geometry::Line(cad_core::geom::Line::new(
                p(1_000_000.0, 2_000_000.0),
                p(1_003_000.0, 2_001_000.0),
            )),
            cad_core::LayerId::ZERO,
        ),
    )))
    .expect("追加できる");
    cad_core::dxf::write::write_to_file(&doc, &path).expect("書ける");

    let mut h = app();
    open(&mut h, &path);
    assert_fitted(&h);

    let scale = h.state().viewport.scale();
    let center = h.state().viewport.screen_to_model(super::P1);
    super::file_dialog::ctrl(&mut h, egui::Key::N);
    assert!(lines(&h).is_empty(), "前提: 新規になった");
    assert!(cad_core::geom::tolerance::eq_len(
        h.state().viewport.scale(),
        scale
    ));
    let after = h.state().viewport.screen_to_model(super::P1);
    assert!(cad_core::geom::tolerance::eq_len(after.x, center.x));
}

/// 空の図面を開いても視点は変えない。
#[test]
fn opening_an_empty_drawing_keeps_the_view() {
    let dir = TempDir::new("open_empty");
    let path = dir.join("empty.ymc");
    write_drawing(&path, 0);
    let mut h = app();
    let scale = h.state().viewport.scale();
    open(&mut h, &path);
    assert_eq!(h.state().doc.path(), Some(path.as_path()), "前提: 開いた");
    assert!(cad_core::geom::tolerance::eq_len(
        h.state().viewport.scale(),
        scale
    ));
}

/// 落とされたファイルの代わり。
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn drop_files(h: &mut egui_kittest::Harness<'_, CadApp>, paths: &[&Path]) {
    for path in paths {
        h.input_mut()
            .dropped_files
            .push(Arc::new(Dropped(path.to_path_buf())));
    }
    h.step();
    super::settle(h);
}

fn hover_file(h: &mut egui_kittest::Harness<'_, CadApp>, path: Option<&Path>) {
    h.input_mut().hovered_files = path
        .into_iter()
        .map(|p| egui::HoveredFile {
            path: Some(p.to_path_buf()),
            ..Default::default()
        })
        .collect();
    super::settle(h);
}

fn shows(h: &egui_kittest::Harness<'_, CadApp>, text: &str) -> bool {
    h.query_by_label(text).is_some()
}

#[test]
fn dropping_a_file_opens_it() {
    let dir = TempDir::new("drop");
    let path = dir.join("a.ymc");
    write_drawing(&path, 2);
    let mut h = app();
    drop_files(&mut h, &[&path]);
    assert_eq!(h.state().doc.path(), Some(path.as_path()));
    assert_eq!(lines(&h).len(), 2);
    assert_fitted(&h);
}

#[test]
fn dropping_over_unsaved_changes_asks_first_and_ignores_more_drops() {
    let dir = TempDir::new("drop_dirty");
    let (a, b) = (dir.join("a.ymc"), dir.join("b.ymc"));
    write_drawing(&a, 2);
    write_drawing(&b, 3);
    let mut h = app();
    draw_a_line(&mut h);
    drop_files(&mut h, &[&a]);
    assert!(h.state().files.is_confirming());
    assert_eq!(lines(&h).len(), 1, "まだ開かない");
    // 確認の間に落としても受けず、掴んでいる案内も出さない。
    hover_file(&mut h, Some(&b));
    assert!(!shows(&h, "ここに落とすと開きます"));
    hover_file(&mut h, None);
    drop_files(&mut h, &[&b]);
    h.get_by_label("保存しない").click();
    super::settle(&mut h);
    assert_eq!(h.state().doc.path(), Some(a.as_path()), "先に落とした方");
}

#[test]
fn dropping_two_files_opens_the_first_and_says_so() {
    let dir = TempDir::new("drop_two");
    let (a, b) = (dir.join("a.ymc"), dir.join("b.ymc"));
    write_drawing(&a, 2);
    write_drawing(&b, 3);
    let mut h = app();
    drop_files(&mut h, &[&a, &b]);
    assert_eq!(h.state().doc.path(), Some(a.as_path()));
    let infos = lines_of(&h, LineKind::Info);
    assert!(
        infos
            .iter()
            .any(|l| l.contains("2 個のうち、1 つ目の「a.ymc」だけ")),
        "{infos:?}"
    );
}

#[test]
fn dropping_something_else_is_refused() {
    let dir = TempDir::new("drop_other");
    let path = dir.join("memo.txt");
    std::fs::write(&path, "x").expect("書ける");
    let mut h = app();
    draw_a_line(&mut h);
    drop_files(&mut h, &[&path]);
    assert!(!h.state().files.is_modal(), "確認も出さない");
    assert_eq!(lines(&h).len(), 1);
    assert!(lines_of(&h, LineKind::Error)
        .iter()
        .any(|l| l.contains(".ymc か .dxf を落としてください")));
}

#[test]
fn hovering_a_file_shows_what_dropping_would_do() {
    let mut h = app();
    assert!(!shows(&h, "ここに落とすと開きます"));
    hover_file(&mut h, Some(Path::new("/tmp/A.DXF")));
    assert!(shows(&h, "ここに落とすと開きます"));
    hover_file(&mut h, Some(Path::new("/tmp/a.png")));
    assert!(shows(&h, ".ymc か .dxf を落としてください"));
    hover_file(&mut h, None);
    assert!(!shows(&h, ".ymc か .dxf を落としてください"));
}

/// 「表示・ファイル」タブの ▾ を開く。
fn open_recent_menu(h: &mut egui_kittest::Harness<'_, CadApp>) {
    h.get_by_label("表示・ファイル").click();
    super::settle(h);
    h.get_by_label(crate::ribbon::RECENT_LABEL).click();
    super::settle(h);
}

/// 開いた・保存したファイルが ▾ に並び、選ぶと開く。消えたファイルは案内して外す。
#[test]
fn recent_files_are_listed_and_open_in_two_clicks() {
    let dir = TempDir::new("recent_ui");
    let (a, b) = (dir.join("first.ymc"), dir.join("second.ymc"));
    write_drawing(&a, 2);
    write_drawing(&b, 3);
    let store = dir.join("state/recent");
    let mut h = app();
    h.state_mut()
        .use_storage(crate::app::Storage::open(crate::storage::Places {
            recent: Some(store.clone()),
            settings: None,
        }));
    open(&mut h, &a);
    open(&mut h, &b);
    let listed = || crate::recent::RecentFiles::load(Some(store.clone()));
    assert_eq!(listed().list(), [b.clone(), a.clone()]);

    open_recent_menu(&mut h);
    h.get_by_label_contains("first.ymc\n").click();
    super::settle(&mut h);
    assert_eq!(h.state().doc.path(), Some(a.as_path()));
    assert_eq!(listed().list(), [a.clone(), b.clone()], "先頭に来る");

    std::fs::remove_file(&b).expect("消せる");
    h.get_by_label(crate::ribbon::RECENT_LABEL).click();
    super::settle(&mut h);
    h.get_by_label_contains("second.ymc\n").click();
    super::settle(&mut h);
    assert_eq!(
        h.state().doc.path(),
        Some(a.as_path()),
        "今の図面はそのまま"
    );
    assert_eq!(listed().list(), [a]);
    assert!(lines_of(&h, LineKind::Error)
        .iter()
        .any(|l| l.contains("見つかりません")));
}

#[test]
fn saving_records_the_file_and_escape_closes_the_menu_only() {
    let dir = TempDir::new("recent_save");
    let path = dir.join("saved.ymc");
    let mut h = app();
    draw_a_line(&mut h);
    h.state_mut().doc.mark_saved(Some(path.clone()));
    draw_more(&mut h);
    super::file_dialog::ctrl(&mut h, egui::Key::S);
    assert_eq!(h.state().recent.list(), [path]);

    // LINE の実行中に一覧を開いて Esc で閉じても、LINE は続く。
    super::type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    open_recent_menu(&mut h);
    assert!(h.query_by_label_contains("saved.ymc\n").is_some());
    press(&mut h, egui::Key::Escape);
    assert!(h.query_by_label_contains("saved.ymc\n").is_none(), "閉じる");
    assert!(h.state().session.has_active_tool(), "コマンドは中断しない");
}

/// 設定を置いたアプリ（起動し直すのと同じように、毎回読み直す）。
fn app_with_settings(path: &Path) -> egui_kittest::Harness<'static, CadApp> {
    let mut h = app();
    h.state_mut()
        .use_storage(crate::app::Storage::open(crate::storage::Places {
            settings: Some(path.to_path_buf()),
            recent: None,
        }));
    super::settle(&mut h);
    h
}

/// テストの置き場所なしのアプリは、設定にも最近使ったファイルにも置き場所を持たない。
/// 画面で変えた設定は 1 秒ほどで書かれ、次の起動で同じ状態になる。
#[test]
fn settings_survive_a_restart() {
    let dir = TempDir::new("settings_ui");
    let path = dir.join("ymcad/settings.conf");
    let mut h = app_with_settings(&path);
    assert!(!path.exists(), "変えていないので書かない");

    for key in [egui::Key::F3, egui::Key::F8, egui::Key::F10, egui::Key::F12] {
        press(&mut h, key);
    }
    super::file_dialog::ctrl(&mut h, egui::Key::Num1);
    for command in ["LA", "COMPONENTS", "F"] {
        super::type_text(&mut h, command);
        press(&mut h, egui::Key::Enter);
    }
    super::type_text(&mut h, "R");
    press(&mut h, egui::Key::Enter);
    super::type_text(&mut h, "25");
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Escape);
    h.run_steps(8);
    let text = std::fs::read_to_string(&path).expect("書かれている");
    assert!(text.contains("fillet_radius = 25\n"), "{text}");

    let again = app_with_settings(&path);
    let app = again.state();
    assert!(!app.snap.is_enabled());
    assert!(app.drafting.is_on(crate::drafting::Mode::Ortho));
    assert!(app.drafting.is_on(crate::drafting::Mode::Polar));
    assert!(!app.session.cmdline.is_dynamic());
    assert!(app.layer_panel.is_open());
    assert!(app.component_panel.is_open());
    assert!(app.properties_panel.is_open());
    assert!(cad_core::geom::tolerance::eq_len(
        app.session.tool_settings().fillet_radius,
        25.0
    ));
}

#[test]
fn a_broken_settings_file_still_starts_and_says_so_once() {
    let dir = TempDir::new("settings_broken");
    let path = dir.join("settings.conf");
    std::fs::write(&path, b"\xff\xfe broken\northo = on\n").expect("書ける");
    let h = app_with_settings(&path);
    assert!(h.state().drafting.is_on(crate::drafting::Mode::Ortho));
    let notes = lines_of(&h, LineKind::Info);
    assert_eq!(
        notes.iter().filter(|l| l.contains("設定ファイル")).count(),
        1,
        "{notes:?}"
    );
}
