//! 入れ子で図形が何億にもなる部品（Issue #114、ADR-0093）。

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use cad_core::command::{AddEntities, DefineComponent, DeleteEntities};
use cad_core::component::{DefinitionId, FrameLimit, Placement};
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::{Document, Entity, Geometry, Instance, LayerId};
use eframe::egui_wgpu::RendererOptions;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use egui_kittest::Harness;

use super::dim_command::hover_model;
use super::file_dialog::{ctrl, lines_of};
use super::open_file::open;
use super::redo_ids::{click_model, enter_edit, run};
use super::{app, lines, press, CadApp};
use crate::cmdline::LineKind;
use crate::selection::ScanAll;
use crate::session::{ClickTarget, Session};
use crate::test_util::{average_time, TempDir};

/// 線 1 本の部品「段0」を、1 段に 10 個ずつ、`levels` 段重ねた部品を 1 つ置いた DXF。
fn write_tree(path: &Path, levels: u32) {
    let insert = |level: u32, x: u64| format!("0\nINSERT\n8\n0\n2\nL{level}\n10\n{x}\n20\n0\n");
    let mut blocks = String::new();
    let mut block = |level: u32, body: &str| {
        write!(
            blocks,
            "0\nBLOCK\n8\n0\n2\nL{level}\n70\n0\n10\n0\n20\n0\n{body}0\nENDBLK\n"
        )
        .expect("文字列に書ける");
    };
    block(0, "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n9\n");
    for level in 1..=levels {
        let step = 2 * 10_u64.pow(level - 1);
        let ten: String = (0..10).map(|n| insert(level - 1, n * step)).collect();
        block(level, &ten);
    }
    let placed = insert(levels, 0);
    let text = format!(
        "0\nSECTION\n2\nBLOCKS\n{blocks}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{placed}0\nENDSEC\n0\nEOF\n"
    );
    std::fs::write(path, text).expect("書ける");
}

/// `f` が 1 秒以内に終わること。展開すると、何十秒もかかってメモリが尽きる。
fn at_once(what: &str, mut f: impl FnMut()) {
    let took = average_time(1, &mut f);
    assert!(took < Duration::from_secs(1), "{what}: {took:?}");
}

fn warnings(h: &Harness<'_, CadApp>) -> String {
    lines_of(h, LineKind::Warning).join("\n")
}

/// 1 億の図形がある部品の図面を、開く・全体表示・全部選ぶ・置く・動かす・書き出すのどれも、すぐに終わる。
/// 枠だけを見せていることを言い、書き出したファイルには中身が残る。
#[test]
fn a_part_of_a_hundred_million_shapes_opens_and_saves() {
    let dir = TempDir::new("huge_parts");
    let path = dir.join("1億.dxf");
    write_tree(&path, 8);
    let mut h = app();
    at_once("開く", || open(&mut h, &path));
    let told = warnings(&h);
    assert!(
        told.contains("「L8」は、中身が多すぎるので（図形は約 1 億個）、枠だけで表示しています"),
        "{told}"
    );
    press(&mut h, egui::Key::Escape);
    let fitted = h.state().viewport.scale();
    let far = h.state().doc.shown_bbox().max;
    h.state_mut().viewport.zoom_about(super::P1, 50.0);
    at_once("全体表示", || {
        run(&mut h, "ZOOM");
        run(&mut h, "E");
    });
    assert!(lines_of(&h, LineKind::Error).is_empty());
    assert!((h.state().viewport.scale() / fitted - 1.0).abs() < 0.01);
    let corner = h.state().viewport.model_to_screen(far);
    assert!(
        h.state().viewport.rect().contains(corner),
        "枠の端まで見える"
    );
    at_once("全部選ぶ", || ctrl(&mut h, egui::Key::A));
    assert_eq!(h.state().session.selection.len(), 1);
    at_once("動かす", || {
        run(&mut h, "MOVE");
        run(&mut h, "0,0");
        run(&mut h, "5,5");
    });
    press(&mut h, egui::Key::Escape);

    at_once("置く", || {
        run(&mut h, "INSERT");
        run(&mut h, "L8");
        run(&mut h, "0,100");
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Enter);
    });
    press(&mut h, egui::Key::Escape);
    assert_eq!(h.state().doc.entities().len(), 2);
    assert!(warnings(&h).contains("「L8」を置きましたが、中身が多すぎる"));

    let doc = &h.state().doc;
    let contents = |doc: &Document| {
        let shapes = doc.definitions().iter().map(|(_, d)| d.entities.len());
        shapes.sum::<usize>()
    };
    for name in ["out.dxf", "out.ymc"] {
        let out = dir.join(name);
        at_once(name, || match name {
            "out.dxf" => {
                cad_core::dxf::write::write_to_file(doc, &out).expect("書ける");
            }
            _ => cad_core::native::write::write_to_file(doc, &out).expect("書ける"),
        });
        let back = match name {
            "out.dxf" => {
                cad_core::dxf::read::read_from_file(&out)
                    .expect("読める")
                    .document
            }
            _ => cad_core::native::read::read_from_file(&out).expect("読める"),
        };
        assert_eq!(contents(&back), 81, "{name}");
        assert_eq!(back.entities().len(), 2, "{name}");
    }
}

/// GPU の描き方でも、中身を開かずに枠だけを置く。動かしている途中も。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_part_of_a_hundred_million_shapes_opens_at_once_on_the_gpu() {
    let state = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let dir = TempDir::new("huge_parts_gpu");
    let path = dir.join("1億.dxf");
    write_tree(&path, 8);
    let mut h = app();
    assert!(h.state_mut().use_gpu(&state));
    let is_small = |h: &Harness<'_, CadApp>, what: &str| {
        let on_gpu = h.state().resolved.on_gpu();
        assert!(on_gpu.is_shown(), "{what}");
        assert!(on_gpu.bytes() < 10_000, "{what}: {}", on_gpu.bytes());
    };
    at_once("開く", || open(&mut h, &path));
    is_small(&h, "開いた");
    press(&mut h, egui::Key::Escape);
    at_once("選んで動かす", || {
        ctrl(&mut h, egui::Key::A);
        run(&mut h, "MOVE");
        run(&mut h, "0,0");
        h.run();
        is_small(&h, "動かす途中");
        run(&mut h, "5,5");
    });
    let middle = h.state().doc.shown_bbox().center();
    press(&mut h, egui::Key::Escape);
    at_once("編集に入る", || enter_edit(&mut h, middle));
    assert_eq!(h.state().doc.entities().len(), 10);
    is_small(&h, "中に入った");
}

/// 枠だけの部品は、分解を断る。中へ入って、内側の部品から直していける。
#[test]
fn a_framed_part_is_not_exploded_but_can_be_entered() {
    let dir = TempDir::new("huge_parts_edit");
    let path = dir.join("1億.dxf");
    write_tree(&path, 8);
    let mut h = app();
    open(&mut h, &path);
    press(&mut h, egui::Key::Escape);
    ctrl(&mut h, egui::Key::A);
    at_once("分解", || run(&mut h, "EXPLODE"));
    assert_eq!(h.state().doc.entities().len(), 1);
    assert!(lines(&h).is_empty(), "枠を線にしない");
    let errors = lines_of(&h, LineKind::Error).join("\n");
    assert!(errors.contains("中身が多すぎて分解できない"), "{errors}");

    press(&mut h, egui::Key::Escape);
    // 枠の対角線の交わる所。
    let middle = h.state().doc.shown_bbox().center();
    at_once("編集に入る", || enter_edit(&mut h, middle));
    let inside = h.state().doc.entities();
    assert_eq!(inside.len(), 10, "内側の部品が 10 個出る");
    assert!(inside
        .iter()
        .all(|(_, e)| matches!(e.geom, Geometry::Instance(_))));
    at_once("終える", || run(&mut h, "ENDCOMP"));
    assert_eq!(h.state().doc.entities().len(), 1);
    assert!(warnings(&h).contains("「L8」を図面に戻しましたが、中身が多すぎる"));
}

/// 1 つずつは上限までの部品も、合わせて多すぎれば枠にする。1000 万個の部品の中へ案内どおりに入ると、
/// 100 万個の部品が 10 個並ぶ。動かしている間も枠のままで、減らせば中身が出る。
#[test]
fn parts_that_are_too_many_together_become_frames() {
    let dir = TempDir::new("huge_parts_total");
    let path = dir.join("1000万.dxf");
    write_tree(&path, 7);
    let mut h = app();
    open(&mut h, &path);
    press(&mut h, egui::Key::Escape);
    let middle = h.state().doc.shown_bbox().center();
    at_once("編集に入る", || enter_edit(&mut h, middle));
    let told = warnings(&h);
    assert!(
        told.contains(
            "「L6」など 10 個の部品は、図面にある部品の中身が、合わせて多すぎるので、枠だけ"
        ),
        "{told}"
    );
    let limit = h.state().doc.frame_limit();
    at_once("動かす", || {
        ctrl(&mut h, egui::Key::A);
        run(&mut h, "MOVE");
        run(&mut h, "0,0");
        h.run();
        run(&mut h, "5,5");
    });
    assert_eq!(h.state().doc.entities().len(), 10);
    assert_eq!(h.state().doc.frame_limit(), limit);
    press(&mut h, egui::Key::Escape);

    at_once("分解", || {
        ctrl(&mut h, egui::Key::A);
        run(&mut h, "EXPLODE");
    });
    let errors = lines_of(&h, LineKind::Error).join("\n");
    assert!(errors.contains("何回かに分けて分解"), "{errors}");
    assert_eq!(h.state().doc.entities().len(), 10);
}

/// 寸法を付ける図形としては、枠を指せない。図面に無い線の長さが、寸法として残る。
#[test]
fn a_frame_is_not_measured() {
    let dir = TempDir::new("huge_parts_dim");
    let path = dir.join("1億.dxf");
    write_tree(&path, 8);
    let mut h = app();
    open(&mut h, &path);
    press(&mut h, egui::Key::Escape);
    // 対角線の上で、端も中点も交点も無い所。
    let b = h.state().doc.shown_bbox();
    let on_diagonal = b.min + (b.max - b.min) * 0.3;
    run(&mut h, "DIMALIGNED");
    click_model(&mut h, on_diagonal);
    run(&mut h, "0,-1000");
    assert_eq!(h.state().doc.entities().len(), 1, "寸法は増えない");
}

pub(super) fn put(id: DefinitionId) -> Entity {
    let part = Instance::new(id, Placement::at(Point2::ORIGIN));
    Entity::new(Geometry::Instance(part), LayerId::ZERO)
}

pub(super) fn define(doc: &mut Document, name: &str, contents: Vec<Entity>) -> DefinitionId {
    let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    doc.definitions().by_name(name).expect("作った")
}

/// 長さ 100 の線。
pub(super) fn long_line() -> Entity {
    let line = Line::new(Point2::ORIGIN, Point2::new(100.0, 0.0));
    Entity::new(Geometry::Line(line), LayerId::ZERO)
}

/// 重なった部品の上で寸法のカーソルを動かしても、枠にする部品を決めるために図面を数えるのは 1 回だけ。
/// 部品 1 つごとに数えると、部品の数の 2 乗の時間がかかる。
#[test]
fn parts_under_the_cursor_of_a_dimension_are_counted_once() {
    let mut doc = Document::new();
    let id = define(&mut doc, "部品", vec![long_line()]);
    let add = |doc: &mut Document| {
        let parts = AddEntities::many("TEST", vec![put(id); 100]);
        doc.apply(Box::new(parts)).expect("配置");
    };
    add(&mut doc);
    let mut s = Session::new();
    s.start_command_from_ui("DIM", &mut doc);
    let hover = |s: &mut Session, doc: &Document| {
        for x in [20.0, 30.0, 70.0] {
            let at = Point2::new(x, 0.0);
            s.set_cursor(Some(at));
            let target = s.click_target(at, 1.0, false, doc, &mut ScanAll);
            assert!(matches!(target, ClickTarget::Entity { .. }), "{target:?}");
        }
    };
    hover(&mut s, &doc);
    assert_eq!(s.frame_runs(), 1);
    // 図面が変わったら数え直す。
    add(&mut doc);
    hover(&mut s, &doc);
    assert_eq!(s.frame_runs(), 2);
}

/// 消した部品を取り消しで戻して、合計が多すぎるようになったときも、枠だけになったことを言う。
#[test]
fn undoing_back_into_frames_says_so() {
    let mut h = app();
    let doc = &mut h.state_mut().doc;
    // 図形の無い入れ子も、たどる手間を数える。線は 1000 本でも、重さは 100 万ほど。
    let empty = define(doc, "空", Vec::new());
    let mut contents = vec![put(empty); 998];
    contents.push(long_line());
    let row = define(doc, "列", contents);
    let heavy = define(doc, "重い", vec![put(row); 1000]);
    let add = AddEntities::many("ADD", vec![put(heavy); 5]);
    doc.apply(Box::new(add)).expect("配置");
    assert_ne!(doc.frame_limit(), FrameLimit::default(), "前提");
    let last = doc.entities().ids().last().expect("5 個ある");
    doc.apply(Box::new(DeleteEntities::new("ERASE", vec![last])))
        .expect("消せる");
    assert_eq!(doc.frame_limit(), FrameLimit::default(), "前提");
    h.run();
    assert_eq!(warnings(&h), "");
    run(&mut h, "U");
    let told = warnings(&h);
    assert!(
        told.contains("「重い」など 5 個の部品は、図面にある部品の中身が、合わせて多すぎる"),
        "{told}"
    );
}

/// 枠だけの部品は、乗せたときはカーソルの横で、選んだときはプロパティで、何の枠なのかを言う。ふつうの部品では
/// 言わない。
#[test]
fn a_frame_tells_what_it_is() {
    let mut h = app();
    let doc = &mut h.state_mut().doc;
    let mut id = define(doc, "点", vec![long_line()]);
    let small = id;
    for level in 1..=7 {
        id = define(doc, &format!("点群{level}"), vec![put(id); 10]);
    }
    let at = |id, y| {
        let inst = Instance::new(id, Placement::at(Point2::new(0.0, y)));
        Entity::new(Geometry::Instance(inst), LayerId::ZERO)
    };
    doc.apply(Box::new(AddEntities::many(
        "ADD",
        vec![at(id, 0.0), at(small, 50.0)],
    )))
    .expect("配置");
    let about = "「点群7」は、中身が多いので枠だけで表示しています";
    let ids: Vec<_> = doc.entities().ids().collect();
    let on_frame = Point2::new(30.0, 0.0);
    run(&mut h, "PROPERTIES");
    hover_model(&mut h, on_frame);
    assert_eq!(h.state().hover.note(), Some(about));
    assert!(h.query_by_label(about).is_none());
    click_model(&mut h, on_frame);
    assert!(h.state().session.selection.iter().eq([ids[0]]), "前提");
    assert!(h.query_by_label(about).is_some());

    press(&mut h, egui::Key::Escape);
    let on_small = on_frame + Vec2::new(0.0, 50.0);
    hover_model(&mut h, on_small);
    assert_eq!(h.state().hover.note(), None);
    click_model(&mut h, on_small);
    assert!(h.state().session.selection.iter().eq([ids[1]]), "前提");
    assert!(h.query_by_label(about).is_none());
}

/// 上限までの部品は、これまでどおり中身を見せる。
#[test]
fn an_ordinary_nest_is_shown_in_full() {
    let dir = TempDir::new("huge_parts_small");
    let path = dir.join("千.dxf");
    write_tree(&path, 3);
    let mut h = app();
    open(&mut h, &path);
    assert!(!warnings(&h).contains("枠だけ"));
}
