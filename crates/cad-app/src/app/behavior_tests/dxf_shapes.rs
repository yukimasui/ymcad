//! DXF の寸法・表・引き出し線・曲線・塗りを、今ある図形の線で出すこと（Issue #132、ADR-0078）。

use cad_core::geom::{Aabb, Point2};
use cad_core::{EntityId, Geometry};
use egui_kittest::Harness;

use super::autosave::push;
use super::context_menu::drag;
use super::dim_command::labels;
use super::file_dialog::{ctrl, lines_of, shows};
use super::open_file::open;
use super::redo_ids::{click_model, enter_edit, run};
use super::{app, press, CadApp};
use crate::cmdline::LineKind;
use crate::test_util::{write_dxf_with_shapes, TempDir};

/// 寸法線のまん中。
const ON_DIMENSION: Point2 = Point2 { x: 60.0, y: -20.0 };
/// 楕円の線の上（右の端）。
const ON_ELLIPSE: Point2 = Point2 { x: 100.0, y: 50.0 };
/// 寸法の、補助線 2 本・寸法線・矢印 2 つ・数字。
const PARTS: usize = 6;

/// 開いて、作図領域に重なった長い知らせ（ADR-0059）を閉じる。
fn open_and_read(h: &mut Harness<'_, CadApp>, path: &std::path::Path) {
    open(h, path);
    h.run_steps(8);
    press(h, egui::Key::Escape);
}

/// [`write_dxf_with_shapes`] の図面を開く。
fn opened(dir: &TempDir) -> Harness<'static, CadApp> {
    let path = dir.join("板.dxf");
    write_dxf_with_shapes(&path);
    let mut h = app();
    open_and_read(&mut h, &path);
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

/// 部品に付いた文字（属性）は、部品をクリックすると一緒に選ばれ、一緒に動く。
#[test]
fn an_attribute_moves_with_its_part() {
    let dir = TempDir::new("dxf_shapes_attribute");
    let path = dir.join("扉.dxf");
    let line = "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n100\n21\n0\n";
    let block = format!("0\nBLOCK\n2\nDOOR\n70\n2\n10\n0\n20\n0\n{line}0\nENDBLK\n");
    let insert = "0\nINSERT\n8\n0\n66\n1\n2\nDOOR\n10\n0\n20\n0\n";
    let attrib = "0\nATTRIB\n8\n0\n10\n40\n20\n30\n40\n10\n1\nD-1\n2\nNO\n70\n0\n0\nSEQEND\n";
    let section = |name, body: &str| format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n");
    let shapes = section("ENTITIES", &format!("{insert}{attrib}"));
    std::fs::write(&path, section("BLOCKS", &block) + &shapes + "0\nEOF\n").expect("書ける");
    let mut h = app();
    open_and_read(&mut h, &path);

    click_model(&mut h, Point2::new(20.0, 0.0));
    assert_eq!(selected(&h).len(), 2, "部品と文字");
    run(&mut h, "MOVE");
    run(&mut h, "0,0");
    run(&mut h, "0,-50");
    let doc = &h.state().doc;
    let texts = doc.entities().iter().filter_map(|(_, e)| match &e.geom {
        Geometry::Text(text) => Some((text.content.as_str(), text.position)),
        _ => None,
    });
    let expected = ("D-1", Point2::new(40.0, -20.0));
    assert_eq!(texts.collect::<Vec<_>>(), [expected]);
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
    assert!(shows(&h, "寸法1（グループ・6 個）"));
    assert!(shows(&h, "1 本ずつ直すには UNGROUP"));
    click_model(&mut h, ON_ELLIPSE);
    h.run_steps(2);
    assert!(shows(&h, "7 個を選択"));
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

/// 分解を取り消しても、やり直しても、選んだ寸法はまとまったまま。グリップは 1 つで、`Delete` で全部消える。
#[test]
fn an_exploded_dimension_stays_together_through_undo_and_redo() {
    let dir = TempDir::new("dxf_shapes_explode_undo");
    for steps in 0..4 {
        let mut h = opened(&dir);
        let all = h.state().doc.entities().len();
        click_model(&mut h, ON_DIMENSION);
        let whole = selected(&h);
        run(&mut h, "X");
        let exploded = selected(&h);
        for step in 0..steps {
            let (key, expected) = if step % 2 == 0 {
                (egui::Key::Z, &whole)
            } else {
                (egui::Key::Y, &exploded)
            };
            ctrl(&mut h, key);
            assert_eq!(selected(&h), *expected, "{step}");
        }
        let app = h.state();
        let pick = app.viewport.px_to_model_len(crate::app::PICK_RADIUS_PX);
        let grips = app.session.grips(&app.doc, pick);
        assert!(!grips.is_empty());
        assert!(grips.iter().all(|g| g.at == grips[0].at), "グリップは 1 つ");
        press(&mut h, egui::Key::Delete);
        assert_eq!(h.state().doc.entities().len(), all - PARTS, "{steps}");
    }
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
    open_and_read(&mut h, &path);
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
        "読み込めない種類の図形は飛ばしました: ハッチング 1 件",
        "楕円 1 件、自由曲線 1 件は、円弧をつないだポリラインで近似しました",
        "寸法 1 件、引き出し線 1 件、表 1 件は、線と文字のまとまりにしました",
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
    assert!(shows(&h, "消えるもの: ハッチング 1"));
    assert!(shows(
        &h,
        "ただの線や文字になるもの: 寸法 1・引き出し線 1・楕円 1・自由曲線 1・表 1\
         （形は残りますが、寸法や引き出し線としては直せなくなります）"
    ));
}

/// 選んでいる図形の頂点を、x の小さい順に。
fn corners(h: &Harness<'_, CadApp>) -> Vec<Point2> {
    let doc = &h.state().doc;
    let ids = selected(h).into_iter();
    let mut points: Vec<Point2> = ids
        .flat_map(|id| match &doc.entities().get(id).expect("ある").geom {
            Geometry::Line(l) => vec![l.a, l.b],
            Geometry::Polyline(p) => p.points().collect(),
            Geometry::Hatch(h) => h.loops[0].points().collect(),
            Geometry::Text(t) => vec![t.position],
            other => panic!("寸法に無い形: {other:?}"),
        })
        .collect();
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points
}

/// 寸法の片側だけを右から左へ囲んで STRETCH すると、そちら側だけが動く。矢印を分解した後も、それを取り消した
/// 後・やり直した後も同じ。クリックで選んで分解したものは、丸ごと動く。
#[test]
fn a_dimension_stretches_on_the_side_that_was_crossed() {
    let dir = TempDir::new("dxf_shapes_stretch");
    for (is_crossed, steps) in [
        (true, &[][..]),
        (true, &["X"]),
        (true, &["X", "U"]),
        (true, &["X", "U", "REDO"]),
        (false, &["X"]),
        (false, &["X", "U"]),
    ] {
        let what = format!("囲んだ {is_crossed}・{steps:?}");
        let mut h = opened(&dir);
        if is_crossed {
            let screen = |x, y| h.state().viewport.model_to_screen(Point2::new(x, y));
            let (from, to) = (screen(128.0, -30.0), screen(110.0, -1.0));
            drag(&mut h, egui::PointerButton::Primary, from, to);
        } else {
            click_model(&mut h, ON_DIMENSION);
        }
        assert_eq!(selected(&h).len(), PARTS, "{what}");
        for step in steps {
            run(&mut h, step);
            assert_eq!(selected(&h).len() > PARTS, *step != "U", "{what}");
        }
        let before = corners(&h);
        run(&mut h, "S");
        run(&mut h, "0,0");
        run(&mut h, "10,0");
        let moves = |p: &Point2| !is_crossed || p.x > 110.0;
        let expected: Vec<Point2> = before
            .iter()
            .map(|p| Point2::new(p.x + if moves(p) { 10.0 } else { 0.0 }, p.y))
            .collect();
        assert_eq!(corners(&h), expected, "{what}");
        ctrl(&mut h, egui::Key::Z);
        assert_eq!(corners(&h), before, "{what}");
    }
}

/// つまんで動かした後は、囲んだ窓の外へ出ている。STRETCH は、MOVE の後と同じに断る。
#[test]
fn stretching_after_moving_by_the_grip_is_refused_like_after_move() {
    let dir = TempDir::new("dxf_shapes_stretch_moved");
    for by_grip in [true, false] {
        let mut h = opened(&dir);
        let screen = |x, y| h.state().viewport.model_to_screen(Point2::new(x, y));
        let (from, to) = (screen(128.0, -30.0), screen(110.0, -1.0));
        drag(&mut h, egui::PointerButton::Primary, from, to);
        if by_grip {
            let grip = area(&h).center();
            click_model(&mut h, grip);
            assert_eq!(h.state().session.hot_grips().len(), PARTS);
        } else {
            run(&mut h, "MOVE");
            run(&mut h, "0,0");
        }
        run(&mut h, "@0,-60");
        let moved = corners(&h);
        run(&mut h, "S");
        assert!(!h.state().session.has_active_tool(), "つまんだ {by_grip}");
        assert_eq!(corners(&h), moved);
    }
}

/// [`write_dxf_with_shapes`] の図面の下に、寸法の入った部品も置いて開く。部品の寸法線のまん中も返す。
fn opened_with_a_part(dir: &TempDir) -> (Harness<'static, CadApp>, Point2) {
    let path = dir.join("部品.dxf");
    write_dxf_with_shapes(&path);
    let text = std::fs::read_to_string(&path).expect("読める");
    let part = "0\nBLOCK\n2\nPART\n70\n0\n0\nDIMENSION\n8\nDIM\n2\n*D1\n0\nENDBLK\n";
    let text = text.replacen("2\nBLOCKS\n", &format!("2\nBLOCKS\n{part}"), 1);
    let insert = "2\nENTITIES\n0\nINSERT\n8\n0\n2\nPART\n10\n0\n20\n-60\n";
    std::fs::write(&path, text.replacen("2\nENTITIES\n", insert, 1)).expect("書ける");
    let mut h = app();
    open_and_read(&mut h, &path);
    (h, Point2::new(ON_DIMENSION.x, ON_DIMENSION.y - 60.0))
}

/// 部品の中の寸法は、編集中は 1 本ずつの図形（定義の中にグループは無い）。外の寸法は、編集中でも丸ごと動き、
/// 部品には入らない。
#[test]
fn dimensions_can_be_grabbed_during_a_component_edit() {
    let dir = TempDir::new("dxf_shapes_edit");
    let (mut h, inside) = opened_with_a_part(&dir);
    enter_edit(&mut h, inside);

    click_model(&mut h, inside);
    let line = selected(&h);
    assert_eq!(line.len(), 1, "中身は 1 本ずつ");
    click_model(&mut h, inside);
    assert_eq!(h.state().session.hot_grips().len(), 1);
    run(&mut h, "@0,6");
    assert!(cad_core::geom::tolerance::eq_len(area(&h).min.y, -74.0));
    press(&mut h, egui::Key::Escape);

    click_model(&mut h, ON_DIMENSION);
    let outside = selected(&h);
    assert_eq!(outside.len(), PARTS, "外の寸法は丸ごと");
    let grip = area(&h).center();
    click_model(&mut h, grip);
    assert_eq!(h.state().session.hot_grips().len(), PARTS);
    run(&mut h, "@0,-6");
    let moved = corners(&h);

    run(&mut h, "ENDCOMP");
    assert!(h.state().session.editing().is_none());
    let defs = h.state().doc.definitions();
    let part = defs.by_name("PART").and_then(|id| defs.get(id));
    let part = &part.expect("ある").entities;
    assert_eq!(part.len(), PARTS, "外の寸法は入らない");
    let lines = part.iter().filter_map(|e| match &e.geom {
        Geometry::Line(l) if l.a.y.total_cmp(&l.b.y).is_eq() => Some(l.a.y),
        _ => None,
    });
    assert_eq!(lines.collect::<Vec<_>>(), [-14.0], "寸法線だけが上がった");
    click_model(&mut h, Point2::new(ON_DIMENSION.x, ON_DIMENSION.y - 6.0));
    assert_eq!(corners(&h), moved);
}

/// 編集の境目を取り消しで越えたら、丸ごと選んであった外の寸法も選び直さない（ADR-0079）。
#[test]
fn undoing_into_or_out_of_an_edit_leaves_nothing_selected() {
    let dir = TempDir::new("dxf_shapes_edit_undo");
    let (mut h, inside) = opened_with_a_part(&dir);
    enter_edit(&mut h, inside);
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), PARTS, "前提: 外の寸法を丸ごと");
    ctrl(&mut h, egui::Key::Z);
    assert!(h.state().session.editing().is_none(), "前提: 編集の外へ");
    assert_eq!(selected(&h), []);

    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), PARTS);
    ctrl(&mut h, egui::Key::Y);
    assert!(h.state().session.editing().is_some(), "前提: 編集の中へ");
    assert_eq!(selected(&h), []);
}

/// 作図線はそのまま読めるが、上書きすると長い線分になるので、その前に聞く。
#[test]
fn a_construction_line_is_told_before_overwriting() {
    let dir = TempDir::new("dxf_shapes_xline");
    let path = dir.join("作図線.dxf");
    let xline = "0\nXLINE\n8\n0\n10\n0\n20\n5\n11\n1\n21\n0\n";
    let text = format!("0\nSECTION\n2\nENTITIES\n{xline}0\nENDSEC\n0\nEOF\n");
    std::fs::write(&path, &text).expect("書ける");
    let mut h = app();
    open_and_read(&mut h, &path);
    let shapes: Vec<_> = h.state().doc.entities().iter().collect();
    assert!(matches!(shapes[..], [(_, e)] if matches!(e.geom, Geometry::Xline(_))));
    // 開いた時点では何も変わっていないので、警告はしない。上書きしたときのことだけ言う。
    assert_eq!(lines_of(&h, LineKind::Warning), Vec::<String>::new());
    let told = lines_of(&h, LineKind::Info).join("\n");
    let said = "上書きすると、作図線はただの線になります。\
                元の DXF を残すなら .ymc で保存してください（Ctrl+Shift+S）";
    assert!(told.contains(said), "{told}");

    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, "このまま DXF に上書きすると、元に戻せません"));
    assert!(shows(
        &h,
        "ただの線になるもの: 作図線 1（端のある、長い線分になります）"
    ));
    assert_eq!(std::fs::read_to_string(&path).expect("読める"), text);
}

/// 開いただけ・取り消して戻しただけの図面は、未保存ではない。それでも、上書きすると消えるものがあれば聞く。
/// 上書きした後は、もう聞かない。
#[test]
fn an_unchanged_drawing_still_asks_before_overwriting() {
    let dir = TempDir::new("dxf_shapes_unchanged");
    let mut h = opened(&dir);
    let asks =
        |h: &Harness<'_, CadApp>| shows(h, "このまま DXF に上書きすると、消えるものがあります");
    assert!(!h.state().doc.is_dirty(), "開いただけ");
    click_model(&mut h, ON_DIMENSION);
    press(&mut h, egui::Key::Delete);
    assert!(h.state().doc.is_dirty());
    ctrl(&mut h, egui::Key::Z);
    assert!(!h.state().doc.is_dirty(), "取り消して戻した");

    ctrl(&mut h, egui::Key::S);
    assert!(asks(&h));
    push(&mut h, "DXF に上書き", 0);
    assert!(!asks(&h) && !h.state().doc.is_dirty());
    click_model(&mut h, ON_DIMENSION);
    press(&mut h, egui::Key::Delete);
    ctrl(&mut h, egui::Key::S);
    assert!(
        !asks(&h) && !h.state().doc.is_dirty(),
        "消えるものは、もう無い"
    );
}

/// レイヤ 0 を隠した図面で寸法を分解すると、中の部品のレイヤ 0 の中身は見えなくなるので、それを言う。見えない
/// 中身も同じグループに入るが、選ばれはしない。
#[test]
fn exploding_a_dimension_tells_what_is_hidden() {
    let dir = TempDir::new("dxf_shapes_hidden");
    let path = dir.join("隠れ.dxf");
    write_dxf_with_shapes(&path);
    let mut text = std::fs::read_to_string(&path).expect("読める");
    let line = |layer: &str| format!("0\nLINE\n8\n{layer}\n10\n0\n20\n0\n11\n0\n21\n5\n");
    let mark = format!(
        "0\nBLOCK\n2\nMARK\n70\n0\n{}{}0\nENDBLK\n",
        line("0"),
        line("PLATE")
    );
    for (at, added) in [
        ("0\nENDTAB\n", "0\nLAYER\n2\n0\n70\n1\n62\n7\n0\nENDTAB\n"),
        ("2\nBLOCKS\n", &format!("2\nBLOCKS\n{mark}")),
        (
            "2\n*D1\n70\n1\n",
            "2\n*D1\n70\n1\n0\nINSERT\n8\n0\n2\nMARK\n10\n60\n20\n-20\n",
        ),
    ] {
        assert!(text.contains(at), "{at}");
        text = text.replacen(at, added, 1);
    }
    std::fs::write(&path, text).expect("書ける");
    let mut h = app();
    open_and_read(&mut h, &path);
    click_model(&mut h, ON_DIMENSION);
    assert_eq!(selected(&h).len(), PARTS + 1, "前提: 印の部品もある");
    run(&mut h, "X");
    let warned = lines_of(&h, LineKind::Warning);
    let last = warned.last().expect("ある");
    assert!(
        last.starts_with("中身の 1 個は、非表示のレイヤ「0」にあるので見えません"),
        "{last}"
    );
    let doc = &h.state().doc;
    let shown = selected(&h);
    let group = doc.entities().get(shown[0]).expect("ある").group;
    let members = doc.entities().iter().filter(|(_, e)| e.group == group);
    assert_eq!(members.count(), shown.len() + 1);
}

/// DXF から読んだ寸法は、測っている線を伸ばすと値が変わる。上書きしても、何も聞かれず、寸法のまま残る
/// （Issue #9、ADR-0085）。
#[test]
fn a_dimension_from_a_dxf_measures_again() {
    let dir = TempDir::new("dxf_shapes_measures");
    let path = dir.join("寸法.dxf");
    let line = "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n300\n21\n0\n";
    let points = "10\n300\n20\n40\n13\n0\n23\n0\n14\n300\n24\n0\n";
    let dimension = format!("0\nDIMENSION\n8\n0\n2\n*D1\n3\nS\n70\n0\n{points}");
    let style = "0\nDIMSTYLE\n2\nS\n40\n5\n41\n2.5\n42\n1\n44\n1.5\n140\n2.5\n147\n0.6\n78\n8\n";
    let table = format!("0\nTABLE\n2\nDIMSTYLE\n{style}0\nENDTAB\n");
    let section = |name, body: &str| format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n");
    let shapes = section("ENTITIES", &format!("{line}{dimension}"));
    std::fs::write(&path, section("TABLES", &table) + &shapes + "0\nEOF\n").expect("書ける");
    let mut h = app();
    open_and_read(&mut h, &path);
    assert_eq!(labels(&h), ["300"]);

    click_model(&mut h, Point2::new(60.0, 40.0));
    assert_eq!(selected(&h).len(), 1, "1 つの図形");
    press(&mut h, egui::Key::Escape);
    click_model(&mut h, Point2::new(60.0, 0.0));
    click_model(&mut h, Point2::new(300.0, 0.0));
    run(&mut h, "@100,0");
    press(&mut h, egui::Key::Escape);
    assert_eq!(labels(&h), ["400"]);

    ctrl(&mut h, egui::Key::S);
    h.run_steps(8);
    assert!(!h.state().doc.is_dirty(), "聞かれずに保存できる");
    let mut again = app();
    open_and_read(&mut again, &path);
    assert_eq!(labels(&again), ["400"]);
}
