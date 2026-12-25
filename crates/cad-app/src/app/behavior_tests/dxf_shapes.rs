//! DXF の寸法・表・引き出し線・曲線・塗りを、今ある図形の線で出すこと（Issue #132、ADR-0078）。

use cad_core::geom::{Aabb, Point2};
use cad_core::EntityId;
use egui_kittest::Harness;

use super::file_dialog::{ctrl, lines_of, shows};
use super::open_file::open;
use super::redo_ids::{click_model, run};
use super::{app, press, CadApp};
use crate::cmdline::LineKind;
use crate::test_util::{write_dxf_with_shapes, TempDir};

/// 寸法線のまん中。
const ON_DIMENSION: Point2 = Point2 { x: 60.0, y: -20.0 };
/// 楕円の線の上（右の端）。
const ON_ELLIPSE: Point2 = Point2 { x: 100.0, y: 50.0 };
/// 寸法の、補助線 2 本・寸法線・矢印 2 つ。
const PARTS: usize = 5;

/// [`write_dxf_with_shapes`] の図面を開く。
fn opened(dir: &TempDir) -> Harness<'static, CadApp> {
    let path = dir.join("板.dxf");
    write_dxf_with_shapes(&path);
    let mut h = app();
    open(&mut h, &path);
    h.run_steps(8);
    h
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

/// 選んでいる図形の範囲。
fn area(h: &Harness<'_, CadApp>) -> Aabb {
    let doc = &h.state().doc;
    let boxes = selected(h).into_iter().filter_map(|id| {
        let entity = doc.entities().get(id)?;
        Some(entity.geom.bbox(doc.definitions()))
    });
    boxes.reduce(Aabb::union).expect("選んでいる")
}

/// 寸法はどこをクリックしても全体が選ばれ、消せて、動かせて、ばらせる。
#[test]
fn a_dimension_is_handled_as_a_whole() {
    let dir = TempDir::new("dxf_shapes_whole");
    let mut h = opened(&dir);
    let all = h.state().doc.entities().len();
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), PARTS);

    press(&mut h, egui::Key::Delete);
    assert_eq!(h.state().doc.entities().len(), all - PARTS);
    ctrl(&mut h, egui::Key::Z);
    assert_eq!(h.state().doc.entities().len(), all);

    press(&mut h, egui::Key::Escape);
    click_model(&mut h, ON_DIMENSION);
    let before = area(&h).min;
    run(&mut h, "MOVE");
    run(&mut h, "0,0");
    run(&mut h, "0,6");
    press(&mut h, egui::Key::Escape);
    let moved = Point2::new(ON_DIMENSION.x, ON_DIMENSION.y + 6.0);
    click_model(&mut h, moved);
    assert_eq!(selected(&h).len(), PARTS, "動かしても、まとまったまま");
    let after = area(&h).min;
    assert!(cad_core::geom::tolerance::eq_len(after.y, before.y + 6.0));

    run(&mut h, "UNGROUP");
    press(&mut h, egui::Key::Escape);
    click_model(&mut h, moved);
    assert_eq!(selected(&h).len(), 1, "ばらしたら、寸法線だけ");
}

/// 選んだ寸法を真ん中のグリップでつまんで動かすと、全部が動く。`Ctrl+Z` 1 回で戻る。
#[test]
fn a_dimension_moves_whole_by_its_grip() {
    let dir = TempDir::new("dxf_shapes_grip");
    let mut h = opened(&dir);
    click_model(&mut h, ON_DIMENSION);
    let shapes = |h: &Harness<'_, CadApp>| -> Vec<_> {
        let entities = h.state().doc.entities();
        let ids = selected(h).into_iter();
        ids.map(|id| entities.get(id).expect("ある").geom.clone())
            .collect()
    };
    let before = shapes(&h);
    let grip = area(&h).center();
    click_model(&mut h, grip);
    let hot = h.state().session.hot_grips();
    assert_eq!(hot.len(), PARTS, "全員を掴む");

    run(&mut h, "@0,6");
    let after = shapes(&h);
    assert_eq!(after.len(), PARTS, "選んだまま");
    let up = cad_core::geom::Vec2::new(0.0, 6.0);
    let expected: Vec<_> = before.iter().map(|g| g.translated(up)).collect();
    assert_eq!(after, expected);

    ctrl(&mut h, egui::Key::Z);
    assert_eq!(shapes(&h), before);
}

/// プロパティは、寸法を 1 つのまとまりとして見せる。ほかの図形も選んだら、ふつうの複数選択。
#[test]
fn the_properties_name_the_dimension() {
    let dir = TempDir::new("dxf_shapes_properties");
    let mut h = opened(&dir);
    run(&mut h, "PROPERTIES");
    h.run_steps(4);
    click_model(&mut h, ON_DIMENSION);
    h.run_steps(2);
    assert!(shows(&h, "寸法1（グループ・5 個）"));
    assert!(shows(&h, "1 本ずつ直すには UNGROUP"));
    click_model(&mut h, ON_ELLIPSE);
    h.run_steps(2);
    assert!(shows(&h, "6 個を選択"));
    assert!(!shows(&h, "1 本ずつ直すには UNGROUP"));
}

/// 寸法を分解しても、矢印の中身はまとまりに残る。ばらし方は案内する。
#[test]
fn an_exploded_dimension_stays_together() {
    let dir = TempDir::new("dxf_shapes_explode");
    let mut h = opened(&dir);
    click_model(&mut h, ON_DIMENSION);
    let before = h.state().doc.entities().len();
    run(&mut h, "X");
    let after = h.state().doc.entities().len();
    assert!(after > before, "前提: 矢印が分かれた");
    let whole = selected(&h);
    assert_eq!(whole.len(), PARTS + after - before, "全部を選んだまま");
    let said = "グループはまとまったままです。まとまりを解くには UNGROUP";
    assert_eq!(lines_of(&h, LineKind::Info).last().unwrap(), said);

    press(&mut h, egui::Key::Escape);
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h), whole, "選び直しても全部");
    run(&mut h, "UNGROUP");
    press(&mut h, egui::Key::Escape);
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), 1);
}

/// 選んだ楕円には、線の上をもう一度クリックできるすき間がある。寄ると、間引いた所も掴める。
#[test]
fn a_selected_curve_can_still_be_clicked() {
    let dir = TempDir::new("dxf_shapes_curve");
    let mut h = opened(&dir);
    click_model(&mut h, ON_ELLIPSE);
    let ids = selected(&h);
    assert_eq!(ids.len(), 1, "前提: 楕円");
    let all = {
        let entity = h.state().doc.entities().get(ids[0]).expect("ある");
        crate::grips::grips_of(&entity.geom)
    };
    // 画面で、出ているグリップの掴める四角の外にあるグリップ。
    let hidden = |h: &Harness<'_, CadApp>| -> Vec<Point2> {
        let app = h.state();
        let pick = app.viewport.px_to_model_len(crate::app::PICK_RADIUS_PX);
        let shown = app.session.grips(&app.doc, pick);
        let apart = |a: Point2, b: Point2| (a.x - b.x).abs().max((a.y - b.y).abs()) > pick;
        let outside = all.iter().map(|(_, at)| *at);
        outside
            .filter(|at| shown.iter().all(|g| apart(g.at, *at)))
            .collect()
    };
    let thinned = hidden(&h);
    assert!(
        thinned.len() * 3 > all.len(),
        "{} / {}",
        thinned.len(),
        all.len()
    );

    click_model(&mut h, thinned[0]);
    assert!(!h.state().session.is_gripping());
    assert_eq!(selected(&h), ids, "選んだまま");

    h.state_mut()
        .viewport
        .zoom_to_fit(Aabb::new(thinned[0], thinned[0]).expanded(1.0), 0.0);
    h.run_steps(2);
    assert!(hidden(&h).is_empty(), "寄ると全部出る");
    click_model(&mut h, thinned[0]);
    assert!(h.state().session.is_gripping());
}

/// `.ymc` に保存して開いても、寸法はまとまったまま。
#[test]
fn a_dimension_stays_whole_in_ymc() {
    let dir = TempDir::new("dxf_shapes_ymc");
    let h = opened(&dir);
    let path = dir.join("板.ymc");
    cad_core::native::write::write_to_file(&h.state().doc, &path).expect("書ける");
    let mut h = app();
    open(&mut h, &path);
    h.run_steps(8);
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), PARTS);
    assert_eq!(lines_of(&h, LineKind::Warning), Vec::<String>::new());
}

/// 線だけ・近似で出したことは、開いたときに知らせる。上書きの前に聞くときは、線が残ることも言う。
#[test]
fn simplified_shapes_are_told_when_opening_and_overwriting() {
    let dir = TempDir::new("dxf_shapes_told");
    let mut h = opened(&dir);
    let warnings = lines_of(&h, LineKind::Warning).join("\n");
    for said in [
        "読み込めない種類の図形は飛ばしました: 文字 1 件",
        "楕円 1 件、自由曲線 1 件は、円弧をつないだポリラインで近似しました",
        "寸法 1 件、引き出し線 1 件、表 1 件は、線だけを読み込みました（文字はまだ出ません）",
        "塗りつぶし 1 件は、輪郭だけを読み込みました",
    ] {
        assert!(warnings.contains(said), "{said}\n{warnings}");
    }
    click_model(&mut h, ON_DIMENSION);
    press(&mut h, egui::Key::Delete);
    ctrl(&mut h, egui::Key::S);
    assert!(shows(
        &h,
        "このまま DXF に上書きすると、消えるものがあります"
    ));
    assert!(shows(&h, "消えるもの: 文字 1"));
    assert!(shows(
        &h,
        "ただの線になるもの: 塗りつぶし 1・寸法 1・引き出し線 1・楕円 1・自由曲線 1・ほか 1 種類\
         （形は残りますが、塗りつぶしや寸法としては直せなくなります）"
    ));
}
