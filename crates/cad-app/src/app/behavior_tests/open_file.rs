//! パスを指定して開く（起動時の引数・ドロップ・最近使ったファイル）。Issue #118。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::Placement;
use cad_core::geom::{Aabb, Line, Point2};
use cad_core::{AciColor, Document, Entity, Geometry, Instance, LayerId};
use egui_kittest::kittest::Queryable as _;

use super::file_dialog::{draw_a_line, lines_of, write_drawing};
use super::redo_ids::run;
use super::{app, lines, press, CadApp};
use crate::cmdline::LineKind;
use crate::test_util::TempDir;

/// 起動時に引数のファイルを開くのと同じ呼び方。
pub(super) fn open(h: &mut egui_kittest::Harness<'_, CadApp>, path: &Path) {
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

/// 無いファイル・壊れたファイルなどでも空の図面のまま、理由が履歴に出る。
#[test]
fn a_missing_or_broken_file_leaves_an_empty_drawing_and_says_why() {
    let dir = TempDir::new("open_bad");
    std::fs::write(dir.join("broken.ymc"), "これは図面ではない").expect("書ける");
    std::fs::write(dir.join("autocad.dxf"), b"AC1032\0\0\0").expect("書ける");
    std::fs::create_dir(dir.join("folder.ymc")).expect("作れる");
    for (name, before, after) in [
        ("nai.ymc", "見つかりません: ", ""),
        (
            "broken.ymc",
            "読み込みに失敗しました: ",
            ": 0 バイト目: ymcad の図面ファイルではありません",
        ),
        (
            "autocad.dxf",
            "読み込みに失敗しました: ",
            ": DWG は読めません。元の CAD で DXF に書き出してから開いてください",
        ),
        (
            "folder.ymc",
            "読み込みに失敗しました: ",
            ": ファイルではなく、フォルダーです",
        ),
    ] {
        let path = dir.join(name);
        let mut h = app();
        open(&mut h, &path);
        assert!(lines(&h).is_empty());
        assert_eq!(h.state().doc.path(), None, "題名にファイル名を付けない");
        assert_eq!(h.state().window_title(), "名称未設定 — ymcad");
        let why = format!("{before}{}{after}", path.display());
        assert_eq!(lines_of(&h, LineKind::Error), [why]);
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
pub(super) fn draw_more(h: &mut egui_kittest::Harness<'_, CadApp>) {
    super::type_text(h, "L");
    press(h, egui::Key::Enter);
    super::click(h, super::P1 + egui::vec2(0.0, 60.0));
    super::click(h, super::P2 + egui::vec2(0.0, 60.0));
    press(h, egui::Key::Escape);
    assert!(h.state().doc.is_dirty(), "前提: 未保存");
}

/// `bounds` の全体が作図領域に収まっていて、点のように小さくもない。
fn assert_fitted(h: &egui_kittest::Harness<'_, CadApp>, bounds: Aabb) {
    let app = h.state();
    let rect = app.viewport.rect();
    let a = app.viewport.model_to_screen(bounds.min);
    let c = app.viewport.model_to_screen(bounds.max);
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
    assert_fitted(&h, h.state().doc.bbox());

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

/// 開いたときの全体表示と ZOOM E は、見えている図形に合わせる。隠したレイヤの図形も、部品の中の
/// 隠した図形も数えない。1 つも見えていなければ、隠れているものに合わせる（Issue #147）。
#[test]
fn fitting_the_view_ignores_what_is_hidden() {
    let dir = TempDir::new("open_fit_hidden");
    let path = dir.join("hidden.ymc");
    let mut doc = Document::new();
    for name in ["用紙", "壁"] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .expect("レイヤ");
    }
    let layer = |name| doc.layers().by_name(name).expect("作ったレイヤ");
    let (sheet, wall) = (layer("用紙"), layer("壁"));
    let line = |x, y, layer| {
        let line = Line::new(Point2::ORIGIN, Point2::new(x, y));
        Entity::new(Geometry::Line(line), layer)
    };
    let contents = vec![line(100.0, 40.0, wall), line(3_000.0, 9_000.0, sheet)];
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let part = doc.definitions().by_name("部品").expect("作った定義");
    let part = Instance::new(part, Placement::at(Point2::ORIGIN));
    let part = Entity::new(Geometry::Instance(part), LayerId::ZERO);
    let shapes = vec![part, line(8_000.0, 2_000.0, sheet)];
    doc.apply(Box::new(AddEntities::many("TEST", shapes)))
        .expect("図形");
    doc.apply(Box::new(SetLayerProperties::new(sheet).visible(false)))
        .expect("隠せる");
    cad_core::native::write::write_to_file(&doc, &path).expect("書ける");

    let bounds = |x, y| Aabb::new(Point2::ORIGIN, Point2::new(x, y));
    let mut h = app();
    open(&mut h, &path);
    assert_fitted(&h, bounds(100.0, 40.0));

    let zoom_extents = |h: &mut egui_kittest::Harness<'_, CadApp>| {
        run(h, "Z");
        run(h, "E");
    };
    super::hover(&mut h, super::P1);
    h.state_mut().viewport.zoom_about(super::P1, 0.01);
    zoom_extents(&mut h);
    assert_fitted(&h, bounds(100.0, 40.0));

    let hide = SetLayerProperties::new(wall).visible(false);
    h.state_mut().doc.apply(Box::new(hide)).expect("隠せる");
    zoom_extents(&mut h);
    assert_fitted(&h, bounds(8_000.0, 9_000.0));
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

pub(super) fn drop_files(h: &mut egui_kittest::Harness<'_, CadApp>, paths: &[&Path]) {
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
    assert_fitted(&h, h.state().doc.bbox());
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
        infos.iter().any(|l| l.contains("2 個のうち「a.ymc」だけ")),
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
    // ymcad では開けない CAD の図面は、どうすれば開けるかを言う。
    drop_files(&mut h, &[&dir.join("図面.DWG")]);
    assert_eq!(
        lines_of(&h, LineKind::Error),
        [
            "「memo.txt」は開けません。.ymc か .dxf を落としてください",
            "「図面.DWG」は開けません。DWG は読めません。\
             元の CAD で DXF に書き出してから開いてください",
        ]
    );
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
            autosave: None,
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
pub(super) fn app_with_settings(path: &Path) -> egui_kittest::Harness<'static, CadApp> {
    let mut h = app();
    h.state_mut()
        .use_storage(crate::app::Storage::open(crate::storage::Places {
            settings: Some(path.to_path_buf()),
            recent: None,
            autosave: None,
        }));
    super::settle(&mut h);
    h
}

/// テストの置き場所なしのアプリは、設定・最近使ったファイル・自動保存のどれにも置き場所を持たない。
#[test]
fn a_test_app_has_no_places_for_user_files() {
    let h = app();
    assert!(!h.state().settings_store.has_place());
    assert!(!h.state().recent.has_place());
    assert!(h.state().autosave.place().is_none());
}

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
    for text in ["REC", "F", "7.5"] {
        super::type_text(&mut h, text);
        press(&mut h, egui::Key::Enter);
    }
    press(&mut h, egui::Key::Escape);
    h.run_steps(8);
    let text = std::fs::read_to_string(&path).expect("書かれている");
    assert!(text.contains("fillet_radius = 25\n"), "{text}");
    assert!(text.contains("rectangle_radius = 7.5\n"), "{text}");

    let again = app_with_settings(&path);
    let app = again.state();
    assert!(!app.snap.is_enabled());
    assert!(app.drafting.is_on(crate::drafting::Mode::Ortho));
    assert!(app.drafting.is_on(crate::drafting::Mode::Polar));
    assert!(!app.session.cmdline.is_dynamic());
    assert!(app.layer_panel.is_open());
    assert!(app.component_panel.is_open());
    assert!(app.properties_panel.is_open());
    let tools = app.session.tool_settings();
    assert!(cad_core::geom::tolerance::eq_len(tools.fillet_radius, 25.0));
    assert!(cad_core::geom::tolerance::eq_len(
        tools.rectangle_radius,
        7.5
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

// ---- PR のレビューの指摘（#118） ---------------------------------------------

/// 線分 1 本を引いて、LINE を実行したままにはしない図面を作る。
fn drawing_with_a_line() -> egui_kittest::Harness<'static, CadApp> {
    let mut h = app();
    draw_a_line(&mut h);
    h
}

/// 一覧が開いたまま作図領域を押すと閉じるだけ。点も置かず、選択も TRIM の対象も変えない。
/// ドラッグしても矩形選択にならない。
#[test]
fn a_click_that_closes_the_recent_menu_does_not_reach_the_canvas() {
    let blank = egui::pos2(900.0, 250.0);

    // LINE の実行中: 始点が置かれない。
    let mut h = drawing_with_a_line();
    super::type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    open_recent_menu(&mut h);
    super::click(&mut h, blank);
    assert!(!egui::Popup::is_any_open(&h.ctx), "閉じる");
    assert_eq!(h.state().session.last_point(), None, "点は置かれない");
    super::click(&mut h, blank);
    assert!(h.state().session.last_point().is_some(), "次は効く");

    // LINE の実行中の右クリック: LINE は終わらず、メニューも出ない。
    let mut h = drawing_with_a_line();
    super::type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    open_recent_menu(&mut h);
    super::context_menu::right_click(&mut h, blank);
    assert!(!egui::Popup::is_any_open(&h.ctx), "右クリックでも閉じる");
    assert!(h.state().session.has_active_tool(), "LINE は続く");
    super::context_menu::right_click(&mut h, blank);
    assert!(!h.state().session.has_active_tool(), "次は効く");
    open_recent_menu(&mut h);
    super::context_menu::right_click(&mut h, blank);
    assert!(!h.state().context_menu.is_open(), "閉じるだけ");
    super::context_menu::right_click(&mut h, blank);
    assert!(h.state().context_menu.is_open(), "次は出る");

    // 選択: 外れない。ドラッグしても矩形選択にならない。
    let mut h = drawing_with_a_line();
    let on_line = on_first_line(&h, 0.5);
    super::click(&mut h, on_line);
    assert_eq!(h.state().session.selection.len(), 1, "前提: 選んでいる");
    open_recent_menu(&mut h);
    super::click(&mut h, blank);
    assert_eq!(h.state().session.selection.len(), 1);
    h.get_by_label(crate::ribbon::RECENT_LABEL).click();
    super::settle(&mut h);
    drag(&mut h, egui::pos2(950.0, 200.0), egui::pos2(300.0, 500.0));
    assert!(h.state().rect_drag.is_none());
    assert_eq!(h.state().session.selection.len(), 1);
    assert!(!egui::Popup::is_any_open(&h.ctx), "ドラッグでも閉じる");

    // TRIM の実行中: 切れない（切り取り境界が要るので、2 本目を交差させる）。
    let mut h = drawing_with_a_line();
    super::type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    super::click(&mut h, egui::pos2(800.0, 250.0));
    super::click(&mut h, egui::pos2(500.0, 500.0));
    press(&mut h, egui::Key::Escape);
    super::type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.has_active_tool(), "前提: TRIM 実行中");
    let before: Vec<_> = lines(&h).iter().map(|l| (l.a, l.b)).collect();
    open_recent_menu(&mut h);
    let target = on_first_line(&h, 0.2);
    super::click(&mut h, target);
    let after: Vec<_> = lines(&h).iter().map(|l| (l.a, l.b)).collect();
    assert_eq!(before, after, "切れない");
    let target = on_first_line(&h, 0.2);
    super::click(&mut h, target);
    let cut: Vec<_> = lines(&h).iter().map(|l| (l.a, l.b)).collect();
    assert_ne!(before, cut, "前提: この位置のクリックは切る");
}

/// 1 本目の線の上の、始点から `t` の割合の画面上の位置（作図領域は伸び縮みするので今の値で）。
fn on_first_line(h: &egui_kittest::Harness<'_, CadApp>, t: f64) -> egui::Pos2 {
    let l = lines(h)[0];
    let p = cad_core::geom::Point2::new(l.a.x + (l.b.x - l.a.x) * t, l.a.y + (l.b.y - l.a.y) * t);
    h.state().viewport.model_to_screen(p)
}

fn drag(h: &mut egui_kittest::Harness<'_, CadApp>, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    super::hover(h, from);
    super::frame(h, [button(from, true)]);
    super::frame(h, [egui::Event::PointerMoved(to)]);
    super::frame(h, [button(to, false)]);
    super::settle(h);
}

/// 起動時の最大化は最初のフレームの後に頼み、効くまで覚えた値を上書きしない。
#[test]
fn maximize_is_requested_after_the_first_frame_and_not_overwritten_before_it_works() {
    let dir = TempDir::new("maximize");
    let path = dir.join("settings.conf");
    std::fs::write(&path, "window_maximized = on\nwindow_width = 900\n").expect("書ける");
    let mut h = egui_kittest::Harness::builder()
        .with_size(super::SCREEN)
        .build_eframe(|_cc| CadApp::new(None));
    h.state_mut()
        .use_storage(crate::app::Storage::open(crate::storage::Places {
            settings: Some(path.clone()),
            recent: None,
            autosave: None,
        }));
    let mut asked = 0;
    for _ in 0..6 {
        h.step();
        asked += h.output().viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|c| **c == egui::ViewportCommand::Maximized(true))
            .count();
    }
    assert_eq!(asked, 1);
    // まだ最大化されていない（テストにはウィンドウが無い）。覚えた値のまま。
    assert!(h.state().window.maximized);
    assert!(cad_core::geom::tolerance::eq_len(
        f64::from(h.state().window.size.x),
        900.0
    ));
    let text = std::fs::read_to_string(&path).expect("読める");
    assert!(text.contains("window_maximized = on"), "{text}");
}

/// 開いた案内（警告が何行も出る）で作図領域が縮んでも、縦長の図面が全部見える。
#[test]
fn a_tall_drawing_stays_fitted_when_the_history_grows() {
    let dir = TempDir::new("fit_tall");
    let path = dir.join("tall.dxf");
    let mut text = String::from("0\nSECTION\n2\nENTITIES\n");
    text.push_str("0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n5000\n");
    for kind in [
        "TEXT",
        "MTEXT",
        "DIMENSION",
        "HATCH",
        "ELLIPSE",
        "SPLINE",
        "POINT",
        "SOLID",
        "TRACE",
        "3DFACE",
        "ATTDEF",
        "LEADER",
        "MLINE",
        "RAY",
        "VIEWPORT",
    ] {
        text.push_str(&format!("0\n{kind}\n8\n0\n"));
    }
    text.push_str("0\nENDSEC\n0\nEOF\n");
    std::fs::write(&path, text).expect("書ける");
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(640.0, 480.0))
        .build_eframe(|_cc| CadApp::new(None));
    h.run_steps(super::SETTLE);
    let before = h.state().viewport.rect().height();
    open(&mut h, &path);
    h.run_steps(8);
    assert!(
        h.state().viewport.rect().height() < before,
        "前提: 作図領域が縮んだ"
    );
    assert_fitted(&h, h.state().doc.bbox());
    assert!(h.state().fit_after_open.is_none(), "1 秒ほどで終わる");
}

/// 全体表示の最中に利用者が操作したら、合わせ直さない。
#[test]
fn user_input_ends_the_fitting() {
    let dir = TempDir::new("fit_end");
    let path = dir.join("a.ymc");
    write_drawing(&path, 2);
    let mut h = app();
    h.state_mut().open_path(&path);
    h.step();
    assert!(h.state().fit_after_open.is_some(), "前提");
    super::frame(&mut h, super::key(egui::Key::F8));
    assert!(h.state().fit_after_open.is_none());
}

/// 未保存確認の「保存する」の結果（DXF の警告を含む）は、続きの操作の後も履歴に残る。
#[test]
fn the_save_result_is_kept_when_another_file_follows() {
    let dir = TempDir::new("save_note");
    let good = dir.join("good.ymc");
    write_drawing(&good, 2);
    for next in [Some(good), Some(dir.join("nai.ymc")), None] {
        let mine = dir.join("mine.dxf");
        let mut h = drawing_with_a_line();
        super::type_text(&mut h, "XL");
        press(&mut h, egui::Key::Enter);
        super::click(&mut h, egui::pos2(300.0, 300.0));
        super::click(&mut h, egui::pos2(400.0, 300.0));
        press(&mut h, egui::Key::Escape);
        h.state_mut().doc.mark_saved(Some(mine.clone()));
        draw_more(&mut h);
        match &next {
            Some(path) => open(&mut h, path),
            None => super::file_dialog::ctrl(&mut h, egui::Key::N),
        }
        press(&mut h, egui::Key::Enter);
        let infos = lines_of(&h, LineKind::Info);
        let saved = format!("保存しました: {}", mine.display());
        assert!(infos.contains(&saved), "{next:?}: {infos:?}");
        let warnings = lines_of(&h, LineKind::Warning);
        assert!(
            matches!(&warnings[..], [w] if w.contains("作図線")),
            "{next:?}: {warnings:?}"
        );
        std::fs::remove_file(&mine).expect("次も同じ名前で書く");
    }
}

/// 日本語の変換中は、開く・新規を断る（▾・ドロップ・ショートカット）。
#[test]
fn opening_is_refused_while_composing() {
    let dir = TempDir::new("composing");
    let path = dir.join("a.ymc");
    write_drawing(&path, 2);
    let mut h = app();
    super::hover(&mut h, super::P1);
    super::frame(&mut h, [super::preedit("にほ")]);
    super::settle(&mut h);
    assert!(h.state().session.cmdline.is_composing(), "前提: 変換中");

    drop_files(&mut h, &[&path]);
    open(&mut h, &path);
    super::file_dialog::ctrl(&mut h, egui::Key::N);
    super::file_dialog::ctrl(&mut h, egui::Key::O);
    assert_eq!(h.state().doc.path(), None);
    assert!(!h.state().files.is_modal(), "ダイアログを開かない");
    assert!(h.state().session.cmdline.is_composing(), "変換は続けられる");
    assert_eq!(
        lines_of(&h, LineKind::Error)
            .iter()
            .filter(|l| l.contains("変換中です"))
            .count(),
        4
    );
}

#[test]
fn paths_with_dot_dot_are_recorded_once() {
    let dir = TempDir::new("dotdot");
    std::fs::create_dir(dir.join("sub")).expect("作れる");
    let path = dir.join("a.ymc");
    write_drawing(&path, 1);
    let mut h = app();
    open(&mut h, &path);
    open(&mut h, &dir.join("sub/../a.ymc"));
    let real = std::fs::canonicalize(dir.path())
        .expect("ある")
        .join("a.ymc");
    assert_eq!(h.state().doc.path(), Some(real.as_path()));
    assert_eq!(
        h.state().recent.list().len(),
        1,
        "{:?}",
        h.state().recent.list()
    );
}

#[test]
fn a_drop_opens_the_first_openable_file_or_only_says_why_not() {
    let dir = TempDir::new("drop_mixed");
    let (memo, drawing, png) = (dir.join("memo.txt"), dir.join("a.ymc"), dir.join("b.png"));
    write_drawing(&drawing, 2);
    let mut h = app();
    drop_files(&mut h, &[&memo, &png]);
    assert!(!lines_of(&h, LineKind::Info)
        .iter()
        .any(|l| l.contains("だけを開きます")));
    assert_eq!(lines_of(&h, LineKind::Error).len(), 1);
    drop_files(&mut h, &[&memo, &drawing, &png]);
    assert_eq!(h.state().doc.path(), Some(drawing.as_path()));
    assert_eq!(
        lines_of(&h, LineKind::Error).len(),
        1,
        "「開けません」は出ない"
    );
    assert!(lines_of(&h, LineKind::Info)
        .iter()
        .any(|l| l.contains("3 個のうち「a.ymc」だけ")));
}

/// 幅 640 で長い名前を出しても、一覧の 1 件は画面に収まる。
#[test]
fn a_long_name_fits_in_a_narrow_window() {
    let dir = TempDir::new("long_name");
    let path = dir.join(&format!("{}.ymc", "図".repeat(60)));
    write_drawing(&path, 1);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(640.0, 480.0))
        .build_eframe(|_cc| CadApp::new(None));
    h.run_steps(super::SETTLE);
    open(&mut h, &path);
    open_recent_menu(&mut h);
    let rect = h.get_by_label_contains(".ymc\n").rect();
    assert!(rect.left() >= 0.0 && rect.right() <= 640.0, "{rect:?}");
}

// ---- 実物の DXF の揺れ（#110） -----------------------------------------------

/// 線分が 1 本の、シフト JIS の DXF。レイヤは「壁・ソファ」（「ソ」の 2 バイト目は `\`）。
fn shift_jis_dxf(header: &str, end: &str) -> Vec<u8> {
    let name = b"\x95\xC7\x81\x45\x83\x5C\x83\x74\x83\x40";
    let shape = "\n10\n0\n20\n0\n11\n5\n21\n5\n";
    let before = format!("{header}0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n");
    [before.as_bytes(), name, shape.as_bytes(), end.as_bytes()].concat()
}

/// シフト JIS の DXF のレイヤ名は、レイヤの一覧に正しく出て、`.ymc` に保存して開き直しても変わらない。
#[test]
fn a_shift_jis_dxf_shows_its_layer_names_and_keeps_them_in_ymc() {
    let dir = TempDir::new("open_sjis");
    let (dxf, ymc) = (dir.join("図面.dxf"), dir.join("図面.ymc"));
    let header = "0\nSECTION\n2\nHEADER\n9\n$DWGCODEPAGE\n3\nANSI_932\n0\nENDSEC\n";
    std::fs::write(&dxf, shift_jis_dxf(header, "0\nENDSEC\n0\nEOF\n")).expect("書ける");

    let mut h = app();
    h.state_mut().layer_panel.toggle();
    open(&mut h, &dxf);
    assert_eq!(lines(&h).len(), 1);
    assert!(h.query_by_label("壁・ソファ").is_some());
    let warnings = lines_of(&h, LineKind::Warning);
    assert_eq!(warnings, [""; 0], "化けていないのに言わない");

    cad_core::native::write::write_to_file(&h.state().doc, &ymc).expect("書ける");
    super::file_dialog::ctrl(&mut h, egui::Key::N);
    assert!(h.query_by_label("壁・ソファ").is_none(), "前提: 新規");
    open(&mut h, &ymc);
    assert!(h.query_by_label("壁・ソファ").is_some());
}

/// 文字コードの推測と、途中で終わっていることを、開いたときに警告の色で伝える。
#[test]
fn a_guessed_encoding_and_a_cut_file_are_told_when_opening() {
    let dir = TempDir::new("open_cut");
    let path = dir.join("cut.dxf");
    std::fs::write(&path, shift_jis_dxf("", "0\nCIRCLE\n10\n1")).expect("書ける");
    let mut h = app();
    open(&mut h, &path);
    assert_eq!(lines(&h).len(), 1, "切れる前の線は読む");
    let warning = lines_of(&h, LineKind::Warning).pop().expect("警告");
    for needle in [
        "シフト JIS（cp932）として読み込みました",
        "その前までの図形 1 個を読み込みました",
    ] {
        assert!(warning.contains(needle), "{warning}");
    }
}
