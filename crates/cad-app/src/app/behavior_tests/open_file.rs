//! パスを指定して開く（起動時の引数・ドロップ・最近使ったファイル）。Issue #118。

use std::path::Path;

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
