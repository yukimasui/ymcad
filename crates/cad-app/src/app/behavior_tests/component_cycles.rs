//! 図面を成り立たなくする操作を、画面が始める前に断ること（Issue #131、ADR-0067）。
//!
//! - 編集中のコンポーネントの中に、自分自身を置く。置いたまま編集を終えると自分を含む定義になり、
//!   保存したファイルが二度と開けなかった
//! - コンポーネントの中身だけが使っているレイヤを削除する

use cad_core::command::{AddLayer, DefineComponent, InsertInstance, SetLayerProperties};
use cad_core::component::{DefinitionId, Placement};
use cad_core::geom::{Line, Point2};
use cad_core::native::{read::read_from_bytes, write::write_to_bytes};
use cad_core::{AciColor, Document, Entity, Geometry, Instance, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::file_dialog::lines_of;
use super::redo_ids::{drawing, enter_edit, errors, run, select_at};
use super::{app, app_with_dynamic, click, frame, hover, key_with, press, settle, CadApp, P1, P2};
use crate::cmdline::LineKind;
use crate::file_dialog::{DialogReply, FakeDialogs};
use crate::file_ops::FileOps;
use crate::test_util::TempDir;

/// 1 つ目の「枠」のインスタンスの上の点。編集はここから入る。
const ON_FRAME: Point2 = Point2 { x: 115.0, y: 100.0 };
/// 2 つ目の「枠」のインスタンスの上の点。
const ON_OTHER_FRAME: Point2 = Point2 { x: 115.0, y: 140.0 };

fn define(doc: &mut Document, name: &str, geom: Geometry) -> DefinitionId {
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        name,
        Point2::ORIGIN,
        vec![Entity::new(geom, LayerId::ZERO)],
    )))
    .expect("定義");
    doc.definitions().by_name(name).expect("作った定義")
}

/// 「枠」（線 1 本）と、枠を含む「扉」と、枠を含まない「窓」。枠は 2 つ置いてある。
fn drawing_with_frames(dynamic: bool) -> (Harness<'static, CadApp>, DefinitionId) {
    let mut h = app_with_dynamic(dynamic);
    let line = |x: f64| Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(x, 0.0)));
    let doc = &mut h.state_mut().doc;
    let frame = define(doc, "枠", line(30.0));
    let inner = Instance::new(frame, Placement::at(Point2::ORIGIN));
    define(doc, "扉", Geometry::Instance(inner));
    define(doc, "窓", line(20.0));
    for at in [Point2::new(100.0, 100.0), Point2::new(100.0, 140.0)] {
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            frame,
            Placement::at(at),
            LayerId::ZERO,
        )))
        .expect("配置");
    }
    settle(&mut h);
    hover(&mut h, P1);
    (h, frame)
}

fn reopens(h: &Harness<'_, CadApp>) -> bool {
    read_from_bytes(&write_to_bytes(&h.state().doc)).is_ok()
}

/// INSERT は名前を決めた時点で断り、別の名前を打ち直せる。
#[test]
fn insert_refuses_the_component_being_edited_and_asks_again() {
    for on in [false, true] {
        for (name, reason) in [
            (
                "枠",
                "「枠」は編集中のコンポーネントなので、この中には置けません",
            ),
            (
                "扉",
                "「扉」は編集中の「枠」を含んでいるので、この中には置けません",
            ),
        ] {
            let (mut h, _) = drawing_with_frames(on);
            enter_edit(&mut h, ON_FRAME);
            let before = drawing(&h);

            run(&mut h, "INSERT");
            run(&mut h, name);
            assert_eq!(errors(&h), [reason], "動的入力 {on}");
            assert_eq!(
                h.state().session.prompt(),
                "コンポーネント名を入力:",
                "打ち直せる（動的入力 {on}）"
            );
            assert_eq!(drawing(&h), before, "まだ何も置いていない");

            // 枠を含まないコンポーネントは置ける。
            run(&mut h, "窓");
            click(&mut h, P2);
            press(&mut h, egui::Key::Enter);
            press(&mut h, egui::Key::Enter);
            assert_eq!(drawing(&h).len(), before.len() + 1, "動的入力 {on}");
            run(&mut h, "ENDCOMP");
            assert!(h.state().session.editing().is_none(), "動的入力 {on}");
            assert!(reopens(&h), "保存したファイルが開ける（動的入力 {on}）");
        }
    }
}

/// 編集していなければ、どのコンポーネントも置ける。
#[test]
fn insert_accepts_every_component_outside_an_edit() {
    let (mut h, _) = drawing_with_frames(false);
    for name in ["枠", "扉"] {
        run(&mut h, "INSERT");
        run(&mut h, name);
        assert_eq!(h.state().session.prompt(), "挿入位置を指定:", "{name}");
        press(&mut h, egui::Key::Escape);
    }
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// INSERT 以外（複写など）で入り込んだ自分自身と、それを含むものは、ENDCOMP が断る。心当たりが
/// 無くても直せるように、原因の配置を選択して、何をすればよいかまで出す。編集は続き、そのとおりにすれば
/// 終えられる。
#[test]
fn endcomp_refuses_a_copy_of_the_component_and_the_edit_goes_on() {
    /// 「扉」のインスタンスの上の点。
    const ON_DOOR: Point2 = Point2 { x: 115.0, y: 180.0 };
    const COPIES: [(Point2, &str); 2] = [
        (
            ON_OTHER_FRAME,
            "編集を終えられません: コンポーネント「枠」の中に「枠」自身は入れられません\n  \
             原因の配置 1 個を選択しました。Delete で消すか、U で戻してから ENDCOMP してください",
        ),
        (
            ON_DOOR,
            "編集を終えられません: コンポーネント「枠」の中に「扉」は入れられません\
             （「扉」が「枠」を含んでいます）\n  \
             原因の配置 1 個を選択しました。Delete で消すか、U で戻してから ENDCOMP してください",
        ),
    ];
    type Fix = fn(&mut Harness<'static, CadApp>);
    const FIXES: [(&str, Fix); 2] = [
        ("消す", |h| press(h, egui::Key::Delete)),
        ("U で戻す", |h| run(h, "U")),
    ];
    for (outside, refusal) in COPIES {
        for (what, fix) in FIXES {
            let (mut h, frame) = drawing_with_frames(false);
            let doc = &mut h.state_mut().doc;
            let door = doc.definitions().by_name("扉").expect("ある");
            let at = Placement::at(Point2::new(100.0, 180.0));
            let insert = InsertInstance::new("INSERT", door, at, LayerId::ZERO);
            doc.apply(Box::new(insert)).expect("配置");
            let definition = |h: &Harness<'_, CadApp>| {
                let d = h.state().doc.definitions().get(frame);
                d.expect("定義は残っているはず").clone()
            };
            let before = definition(&h);
            enter_edit(&mut h, ON_FRAME);
            select_at(&mut h, outside);
            run(&mut h, "COPY");
            click(&mut h, P1);
            click(&mut h, P2);
            press(&mut h, egui::Key::Enter);
            assert!(!h.state().session.has_active_tool(), "前提: COPY を終えた");
            let copied = drawing(&h);

            run(&mut h, "ENDCOMP");
            assert_eq!(errors(&h), [refusal]);
            assert!(h.state().session.editing().is_some(), "編集は続く");
            assert_eq!(drawing(&h), copied, "図面はそのまま");
            assert_eq!(definition(&h), before, "定義もそのまま");
            let copy = drawing(&h).last().expect("複写したもの").0;
            assert_eq!(h.state().session.selection.to_vec(), [copy]);

            fix(&mut h);
            run(&mut h, "ENDCOMP");
            assert!(h.state().session.editing().is_none(), "{what}: {refusal}");
            assert!(reopens(&h), "{what}: {refusal}");
        }
    }
}

/// 原因の配置が画面の外にあれば、見える所まで動かす。もう見えていれば、視点は変えない。いくつあっても
/// 全部を選び、外に元からある配置は選ばない。
#[test]
fn endcomp_brings_every_culprit_into_view() {
    for (copies, moves) in [
        (&["200,0"][..], false),
        (&["90000,0"], true),
        (&["200,0", "-90000,50000"], true),
    ] {
        let (mut h, _) = drawing_with_frames(false);
        enter_edit(&mut h, ON_FRAME);
        select_at(&mut h, ON_OTHER_FRAME);
        run(&mut h, "COPY");
        run(&mut h, "0,0");
        for to in copies {
            run(&mut h, to);
        }
        press(&mut h, egui::Key::Enter);
        let all = drawing(&h);
        let made = &all[all.len() - copies.len()..];
        let before = h.state().viewport.clone();

        run(&mut h, "ENDCOMP");
        let ids: Vec<_> = made.iter().map(|(id, _)| *id).collect();
        assert_eq!(h.state().session.selection.to_vec(), ids, "{copies:?}");
        let error = errors(&h).pop().expect("断った");
        let count = format!("原因の配置 {} 個を選択しました", copies.len());
        assert!(error.contains(&count), "{error}");
        let app = h.state();
        let seen = app.viewport.visible_model_rect();
        for (_, entity) in made {
            assert!(
                seen.contains_aabb(&entity.bbox(app.doc.definitions())),
                "{copies:?}: {seen:?}"
            );
        }
        let moved = app.viewport.center() != before.center();
        assert_eq!(moved, moves, "{copies:?}");
    }
}

/// 原因の配置が隠れていたら、選択できない代わりに、どのレイヤにあるかを言う。
#[test]
fn endcomp_names_the_layer_hiding_the_culprit() {
    let (mut h, frame) = drawing_with_frames(false);
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
        .expect("追加");
    let walls = doc.layers().by_name("壁").expect("ある");
    enter_edit(&mut h, ON_FRAME);
    let app = h.state_mut();
    let at = Placement::at(Point2::new(200.0, 100.0));
    let copy = InsertInstance::new("COPY", frame, at, walls);
    app.session.apply_external(Box::new(copy), &mut app.doc);
    let hide = SetLayerProperties::new(walls).visible(false);
    app.session.apply_external(Box::new(hide), &mut app.doc);
    settle(&mut h);

    run(&mut h, "ENDCOMP");
    assert!(h.state().session.selection.is_empty());
    let error = errors(&h).pop().expect("断った");
    assert!(error.contains("（複写した）「枠」を消すか"), "{error}");
    assert_eq!(
        lines_of(&h, LineKind::Warning),
        [
            "「枠」が中にありますが、置いたレイヤ「壁」が非表示なので見えません。\
          出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください\
          （Ctrl+Z で取り消し）"
        ]
    );
}

/// 中身をすべて消したままでは編集を終えられず、編集は続く。
#[test]
fn endcomp_refuses_an_edit_with_nothing_left() {
    let (mut h, frame) = drawing_with_frames(false);
    enter_edit(&mut h, ON_FRAME);
    select_at(&mut h, ON_FRAME);
    run(&mut h, "ERASE");
    run(&mut h, "ENDCOMP");
    assert_eq!(
        errors(&h),
        ["編集を終えられません: 中身がすべて消されています\n  \
          U で戻すか、1 つ以上描いてから ENDCOMP してください"]
    );
    assert!(h.state().session.editing().is_some(), "編集は続く");
    let def = h.state().doc.definitions().get(frame);
    assert_eq!(def.map(|d| d.entities.len()), Some(1), "定義はそのまま");
}

/// `label` のボタンの `nth` 個目。押せるかと、中心の位置。
pub(super) fn button(h: &Harness<'_, CadApp>, label: &str, nth: usize) -> (bool, egui::Pos2) {
    let mut buttons = h.query_all_by_role_and_label(Role::Button, label);
    let node = buttons.nth(nth).expect("ボタンがあるはず");
    (!node.accesskit_node().is_disabled(), node.rect().center())
}

/// `at` にマウスを載せて待つと、`text` のツールチップが出るか。
pub(super) fn explains(h: &mut Harness<'_, CadApp>, at: egui::Pos2, text: &str) -> bool {
    hover(h, at);
    h.run_steps(20);
    let shown = h.query_by_label(text).is_some();
    hover(h, P1);
    shown
}

/// パネルの「配置」は、編集中に置けないコンポーネントでは押せず、理由がホバーで出る。
#[test]
fn the_panel_does_not_place_the_component_being_edited() {
    let (mut h, _) = drawing_with_frames(false);
    h.state_mut().component_panel.toggle();
    settle(&mut h);
    for row in 0..3 {
        assert!(button(&h, "配置", row).0, "編集していなければどれも置ける");
    }

    enter_edit(&mut h, ON_FRAME);
    for (row, reason) in [
        "「枠」は編集中のコンポーネントなので、この中には置けません",
        "「扉」は編集中の「枠」を含んでいるので、この中には置けません",
    ]
    .into_iter()
    .enumerate()
    {
        let (enabled, at) = button(&h, "配置", row);
        assert!(!enabled, "{reason}");
        assert!(explains(&mut h, at, reason), "{reason}");
        click(&mut h, at);
        assert!(!h.state().session.has_active_tool(), "{reason}");
    }

    let (enabled, at) = button(&h, "配置", 2);
    assert!(enabled, "枠を含まない「窓」は置ける");
    click(&mut h, at);
    assert_eq!(h.state().session.prompt(), "挿入位置を指定:");
}

/// レイヤパネルの削除は、できないときは押せず、理由がホバーで出る。中身が使っているときは外し方も
/// 出て、そのとおりにすれば消せる。
#[test]
fn the_layer_panel_explains_why_a_layer_cannot_be_deleted() {
    const IN_USE: &str = "レイヤ「壁」はコンポーネント「枠」の中身が使っているので削除できません\n\
        EDITCOMP で中身を別のレイヤへ移し、ENDCOMP してから削除してください";
    let mut h = app();
    let doc = &mut h.state_mut().doc;
    for name in ["壁", "柱"] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .expect("レイヤ");
    }
    let wall = doc.layers().by_name("壁").expect("作ったレイヤ");
    let line = Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(30.0, 0.0)));
    let contents = vec![Entity::new(line, wall)];
    let define = DefineComponent::new("COMPONENT", "枠", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let frame = doc.definitions().by_name("枠").expect("作った定義");
    let at = Placement::at(Point2::new(100.0, 100.0));
    let insert = InsertInstance::new("INSERT", frame, at, LayerId::ZERO);
    doc.apply(Box::new(insert)).expect("配置");
    h.state_mut().layer_panel.toggle();
    settle(&mut h);

    for (row, reason) in ["レイヤ 0 は削除できません", IN_USE]
        .into_iter()
        .enumerate()
    {
        let (enabled, at) = button(&h, "🗑", row);
        assert!(!enabled, "{reason}");
        assert!(explains(&mut h, at, reason), "{reason}");
    }
    let (enabled, at) = button(&h, "🗑", 2);
    assert!(enabled, "何も使っていない「柱」は消せる");
    click(&mut h, at);
    assert!(h.state().doc.layers().by_name("柱").is_none());

    enter_edit(&mut h, ON_FRAME);
    select_at(&mut h, ON_FRAME);
    // 1 つ目の「0」はレイヤの行の名前、2 つ目が「選択中の図形を移動」のボタン。
    let (_, to_layer_0) = button(&h, "0", 1);
    click(&mut h, to_layer_0);
    let (enabled, at) = button(&h, "🗑", 1);
    assert!(!enabled, "ENDCOMP するまでは、定義の中身が使っている");
    assert!(explains(&mut h, at, IN_USE));
    run(&mut h, "ENDCOMP");
    let (enabled, at) = button(&h, "🗑", 1);
    assert!(enabled, "言われたとおりにすれば消せる");
    click(&mut h, at);
    assert!(h.state().doc.layers().by_name("壁").is_none());
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 前の版で自分を含んでしまったファイルも、直して開き、何を外したかを警告の色で履歴に出す。
#[test]
fn a_file_broken_by_an_older_version_opens_with_a_warning() {
    const BROKEN: &[u8] =
        include_bytes!("../../../../cad-core/tests/fixtures/component_inside_itself_v3.ymc");
    let dir = TempDir::new("component_cycle");
    let path = dir.join("古い版.ymc");
    std::fs::write(&path, BROKEN).expect("書ける");

    let mut h = app();
    let fake = FakeDialogs::default();
    h.state_mut().files = FileOps::with_backend(Box::new(fake.clone()));
    frame(&mut h, key_with(egui::Key::O, egui::Modifiers::CTRL));
    settle(&mut h);
    assert!(fake.reply(DialogReply::Picked(path)));
    settle(&mut h);

    assert_eq!(drawing(&h).len(), 4, "図面の図形は残る: {:?}", errors(&h));
    let warnings = lines_of(&h, LineKind::Warning);
    let [warning] = &warnings[..] else {
        panic!("{warnings:?}")
    };
    let removed = "輪を作っていた「枠」「扉」の配置を 2 件外しました";
    assert!(warning.contains(removed), "{warning}");
}
