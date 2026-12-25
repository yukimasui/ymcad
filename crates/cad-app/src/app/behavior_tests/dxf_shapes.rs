//! DXF の寸法・表・引き出し線・曲線・塗りを、今ある図形の線で出すこと（Issue #132、ADR-0078）。

use cad_core::geom::Point2;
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

/// 選んでいる図形の左下。
fn corner(h: &Harness<'_, CadApp>) -> Point2 {
    let doc = &h.state().doc;
    let boxes = selected(h).into_iter().filter_map(|id| {
        let entity = doc.entities().get(id)?;
        Some(entity.geom.bbox(doc.definitions()))
    });
    boxes.reduce(|a, b| a.union(b)).expect("選んでいる").min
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
    let before = corner(&h);
    run(&mut h, "MOVE");
    run(&mut h, "0,0");
    run(&mut h, "0,6");
    press(&mut h, egui::Key::Escape);
    let moved = Point2::new(ON_DIMENSION.x, ON_DIMENSION.y + 6.0);
    click_model(&mut h, moved);
    assert_eq!(selected(&h).len(), PARTS, "動かしても、まとまったまま");
    let after = corner(&h);
    assert!(cad_core::geom::tolerance::eq_len(after.y, before.y + 6.0));

    run(&mut h, "UNGROUP");
    press(&mut h, egui::Key::Escape);
    click_model(&mut h, moved);
    assert_eq!(selected(&h).len(), 1, "ばらしたら、寸法線だけ");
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
        "寸法 1 件、引き出し線 1 件、表 1 件は、線だけを表示しています（文字はまだ出ません）",
        "塗りつぶし 1 件は、輪郭だけを表示しています",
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
    assert!(shows(&h, "（画面に出ている線は残ります）"));
}
