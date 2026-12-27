//! 図形のコピー・切り取り・貼り付け（Issue #125、ADR-0064）。
//!
//! 実機では egui-winit が、`Ctrl+C` / `Ctrl+X` / `Ctrl+V` をキーではなく `Event::Copy` / `Cut` / `Paste` で
//! 知らせる。ここでも同じイベントを送り、システムのクリップボードの代わりに文字列を持ち回る。

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, InsertInstance, SetLayerProperties,
};
use cad_core::component::{shown_parts, Placement};
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::{AciColor, Entity, EntityId, Geometry, LayerId};
use egui::Event;
use egui_kittest::Harness;

use super::basic_keys::{ctrl_z, press_with, CTRL};
use super::context_menu::{choose, right_click};
use super::file_dialog::lines_of;
use super::redo_ids::{click_model, enter_edit, errors, run, with_bound_component};
use super::text_entry::double_click;
use super::{
    app, app_with_dynamic, app_with_unsaved_modal, assert_point, click, focus_layer_name_field,
    hover, input_lines, layer_name_field_value, model, preedit, press, settle, type_text, CadApp,
    P1, P2,
};
use crate::clipboard::is_clip;
use crate::cmdline::LineKind;
use crate::render::PREVIEW_COLOR;

const CTRL_SHIFT: egui::Modifiers = CTRL.plus(egui::Modifiers::SHIFT);

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// (x, y) から右へ 30 の線。
fn line(x: f64, y: f64, layer: LayerId) -> Entity {
    Entity::new(Geometry::Line(Line::new(p(x, y), p(x + 30.0, y))), layer)
}

/// 線 2 本（左下は 10,20）の図面で、両方を選んである。
fn two_lines(dynamic: bool) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    let lines = [(10.0, 20.0), (15.0, 50.0)].map(|(x, y)| line(x, y, LayerId::ZERO));
    add(&mut h, lines.to_vec());
    hover(&mut h, P1);
    press_with(&mut h, egui::Key::A, CTRL);
    assert_eq!(h.state().session.selection.len(), 2, "前提");
    h
}

fn add(h: &mut Harness<'_, CadApp>, entities: Vec<Entity>) {
    let add = AddEntities::many("TEST", entities);
    h.state_mut().doc.apply(Box::new(add)).expect("足せる");
    settle(h);
}

/// イベントを 1 つ送り、クリップボードへ置いた文字列を返す。
fn send(h: &mut Harness<'_, CadApp>, event: Event, modifiers: egui::Modifiers) -> Option<String> {
    super::frame(h, [Event::ModifiersChanged(modifiers), event]);
    let copied = copied(h);
    super::frame(h, [Event::ModifiersChanged(egui::Modifiers::NONE)]);
    settle(h);
    copied
}

/// 直前のフレームで、クリップボードへ置いた文字列。
fn copied(h: &Harness<'_, CadApp>) -> Option<String> {
    let commands = &h.output().platform_output.commands;
    commands.iter().find_map(|command| match command {
        egui::OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    })
}

fn copy(h: &mut Harness<'_, CadApp>) -> String {
    send(h, Event::Copy, CTRL).expect("コピーされる")
}

fn paste(h: &mut Harness<'_, CadApp>, text: &str) {
    assert_eq!(send(h, Event::Paste(text.to_owned()), CTRL), None);
}

/// 前のフレームで、クリップボードの中身を頼んだか。頼んでいれば、実機と同じく次のフレームで渡す。
fn answer_request(h: &mut Harness<'_, CadApp>, text: Option<&str>) {
    let asked = |h: &Harness<'_, CadApp>| {
        let mut commands = h
            .output()
            .viewport_output
            .values()
            .flat_map(|v| &v.commands);
        commands.any(|c| *c == egui::ViewportCommand::RequestPaste)
    };
    assert!(asked(h), "クリップボードの中身を頼む");
    h.input_mut()
        .events
        .extend(text.map(|text| Event::Paste(text.to_owned())));
    h.step();
    settle(h);
}

fn entities(h: &Harness<'_, CadApp>) -> Vec<Entity> {
    h.state()
        .doc
        .entities()
        .iter()
        .map(|(_, e)| e.clone())
        .collect()
}

fn count(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.entities().len()
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

fn active(h: &Harness<'_, CadApp>) -> Option<&'static str> {
    h.state().session.active_command()
}

fn infos(h: &Harness<'_, CadApp>) -> Vec<String> {
    lines_of(h, LineKind::Info)
}

fn last_info(h: &Harness<'_, CadApp>) -> String {
    infos(h).pop().unwrap_or_default()
}

/// 仮の形の線（モデル座標）。
fn ghost(h: &Harness<'_, CadApp>) -> Vec<Line> {
    let shapes = h.output().shapes.iter();
    let line = |shape: &egui::epaint::ClippedShape| match shape.shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == PREVIEW_COLOR => {
            Some(Line::new(model(h, points[0]), model(h, points[1])))
        }
        _ => None,
    };
    shapes.filter_map(line).collect()
}

/// 図形の始点。線でなければ失敗する。
fn start(entity: &Entity) -> Point2 {
    match &entity.geom {
        Geometry::Line(l) => l.a,
        other => panic!("線のはず: {other:?}"),
    }
}

/// 選んで Ctrl+C → Ctrl+V → クリックで複製でき、Ctrl+Z 1 回で戻る（受け入れ基準 1）。
/// 左下がカーソルに付き、置いた図形が選ばれる。
#[test]
fn copy_and_paste_with_the_keys() {
    for dynamic in [false, true] {
        let mut h = two_lines(dynamic);
        let before = selected(&h);
        let text = copy(&mut h);
        assert!(is_clip(&text));
        assert_eq!(selected(&h), before, "コピーでは選択を変えない");
        assert_eq!(last_info(&h), "2 個のオブジェクトをコピーしました");

        paste(&mut h, &text);
        assert_eq!(active(&h), Some("PASTECLIP"));
        assert_eq!(h.state().session.cmdline.input(), "", "欄に文字を入れない");
        hover(&mut h, P2);
        let at = model(&h, P2);
        let [first, second] = ghost(&h)[..] else {
            panic!("仮の形が 2 本: {:?}", ghost(&h));
        };
        let off = |a: Point2, b: Point2| {
            let screen = |p| h.state().viewport.model_to_screen(p);
            screen(a).distance(screen(b))
        };
        assert!(off(first.a, at) < 1.0, "左下がカーソルに付く");
        assert!(off(second.a, at + Vec2::new(5.0, 30.0)) < 1.0, "2 本目");

        click_model(&mut h, p(200.0, 100.0));
        assert_eq!((count(&h), active(&h)), (4, None), "1 回置いて終わる");
        let placed = &entities(&h)[2..];
        let off = |a: Point2, b: Point2| {
            let screen = |p| h.state().viewport.model_to_screen(p);
            screen(a).distance(screen(b))
        };
        assert!(off(start(&placed[0]), p(200.0, 100.0)) < 1.0, "1 本目");
        let apart = start(&placed[1]) - start(&placed[0]);
        assert_point(Point2::ORIGIN + apart, p(5.0, 30.0), "2 本の間は変わらない");
        let new: Vec<_> = h.state().doc.entities().ids().skip(2).collect();
        assert_eq!(selected(&h), new, "置いた図形が選ばれる");
        assert_eq!(
            last_info(&h),
            "2 個のオブジェクトを貼り付けました（Enter でもう一度）"
        );

        ctrl_z(&mut h);
        assert_eq!(count(&h), 2, "Ctrl+Z 1 回で戻る");
        assert_eq!(errors(&h), Vec::<String>::new());
    }
}

/// 別の新しい図面へ貼って、形・レイヤの色・まとまりが同じ（受け入れ基準 2・5）。
#[test]
fn everything_needed_goes_to_another_drawing() {
    let mut from = app();
    let doc = &mut from.state_mut().doc;
    let color = AciColor(30);
    doc.apply(Box::new(AddLayer::new("建具（仮）", color)))
        .expect("レイヤ");
    let layer = doc.layers().by_name("建具（仮）").expect("ある");
    let contents = vec![line(0.0, 0.0, layer)];
    let define = DefineComponent::new("COMPONENT", "片開きドア", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let def = doc.definitions().by_name("片開きドア").expect("ある");
    let at = Placement::at(p(40.0, 40.0));
    doc.apply(Box::new(InsertInstance::new("INSERT", def, at, layer)))
        .expect("配置");
    add(&mut from, vec![line(10.0, 20.0, layer)]);
    let doc = &mut from.state_mut().doc;
    let ids: Vec<_> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "入口", ids)))
        .expect("グループ");
    settle(&mut from);
    hover(&mut from, P1);
    press_with(&mut from, egui::Key::A, CTRL);
    let text = copy(&mut from);

    let mut to = app();
    hover(&mut to, P1);
    paste(&mut to, &text);
    hover(&mut to, P2);
    assert_eq!(
        ghost(&to).len(),
        2,
        "まだ無いコンポーネントも、置く前に見える"
    );
    run(&mut to, "110,120");

    let look = |h: &Harness<'_, CadApp>, shift: Vec2| -> Vec<_> {
        let doc = &h.state().doc;
        let layer_name = |e: &Entity| doc.layers().get(e.layer).map(|l| l.name.clone());
        let parts = |e: &Entity| {
            let parts = shown_parts(e, doc.definitions(), doc.layers(), &doc.frame_limit());
            let look = parts.map(|part| (part.geom.translated(shift), part.look));
            (layer_name(e), look.collect::<Vec<_>>())
        };
        entities(h).iter().map(parts).collect()
    };
    assert_eq!(look(&to, Vec2::ZERO), look(&from, Vec2::new(100.0, 100.0)));
    let doc = &to.state().doc;
    assert!(doc.definitions().by_name("片開きドア").is_some());
    let group = entities(&to)[0].group.expect("グループ");
    assert!(
        entities(&to).iter().all(|e| e.group == Some(group)),
        "まとまり"
    );
    assert_eq!(selected(&to).len(), 2);
}

/// 同じ名前で中身の違うコンポーネントがあっても、貼った図形の形は変わらず、別名を知らせる
/// （受け入れ基準 3）。
#[test]
fn a_component_with_the_same_name_keeps_its_shape() {
    let with_door = |y: f64| {
        let mut h = app();
        let doc = &mut h.state_mut().doc;
        let contents = vec![line(0.0, y, LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "ドア", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("ドア").expect("ある");
        let at = Placement::at(p(10.0, 10.0));
        let insert = InsertInstance::new("INSERT", def, at, LayerId::ZERO);
        doc.apply(Box::new(insert)).expect("配置");
        settle(&mut h);
        hover(&mut h, P1);
        press_with(&mut h, egui::Key::A, CTRL);
        h
    };
    let text = copy(&mut with_door(5.0));
    let mut h = with_door(0.0);
    paste(&mut h, &text);
    run(&mut h, "100,100");
    let doc = &h.state().doc;
    let pasted = &entities(&h)[1];
    let mut parts = shown_parts(pasted, doc.definitions(), doc.layers(), &doc.frame_limit());
    let part = parts.next().expect("中身").geom.into_owned();
    assert_eq!(part, line(100.0, 100.0, LayerId::ZERO).geom);
    assert!(
        last_info(&h)
            .contains("同じ名前で中身の違うコンポーネントがあるので、「ドア_2」として入れました"),
        "{}",
        last_info(&h)
    );
}

/// 切り取りは、コピーして消す。Ctrl+Z 1 回で戻る。コマンドの途中では使えない。
#[test]
fn cut_copies_and_erases() {
    let mut h = two_lines(true);
    let text = send(&mut h, Event::Cut, CTRL).expect("クリップボードに置く");
    assert_eq!((count(&h), selected(&h)), (0, vec![]));
    assert_eq!(last_info(&h), "2 個のオブジェクトを切り取りました");
    ctrl_z(&mut h);
    assert_eq!(count(&h), 2);
    paste(&mut h, &text);
    run(&mut h, "0,0");
    assert_eq!(count(&h), 4);

    run(&mut h, "M");
    assert_eq!(active(&h), Some("MOVE"), "前提");
    assert_eq!(send(&mut h, Event::Cut, CTRL), None);
    assert_eq!((count(&h), active(&h)), (4, Some("MOVE")));
    assert!(last_info(&h).contains("コマンドの途中では使えません"));
    assert!(send(&mut h, Event::Copy, CTRL).is_some(), "コピーは使える");
    assert_eq!(active(&h), Some("MOVE"), "中断しない");
}

#[test]
fn nothing_selected_is_explained() {
    let mut h = app();
    hover(&mut h, P1);
    assert_eq!(send(&mut h, Event::Copy, CTRL), None);
    assert_eq!(last_info(&h), "コピーする図形を選んでください");
    assert_eq!(send(&mut h, Event::Cut, CTRL), None);
    assert_eq!(last_info(&h), "切り取る図形を選んでください");
}

/// 文字を打つ欄では、コピーも貼り付けも文字のもの（受け入れ基準 4）。図形は欄に入れない。
#[test]
fn fields_keep_the_text_clipboard() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    let lines = infos(&h).len();

    type_text(&mut h, "LI");
    assert_eq!(
        send(&mut h, Event::Copy, CTRL),
        None,
        "打ちかけの文字がある"
    );
    assert_eq!(infos(&h).len(), lines + 1);
    assert_eq!(
        last_info(&h),
        "打ちかけの文字があるので、図形はコピーしていません"
    );
    assert_eq!(send(&mut h, Event::Cut, CTRL), None);
    assert_eq!(
        last_info(&h),
        "打ちかけの文字があるので、図形は切り取っていません"
    );
    let lines = infos(&h).len();
    press_with(&mut h, egui::Key::A, CTRL);
    let field = send(&mut h, Event::Copy, CTRL);
    assert_eq!(
        field.as_deref(),
        Some("LI"),
        "欄の文字を選んでいれば、その文字"
    );
    assert_eq!(infos(&h).len(), lines, "何も言わない");
    press(&mut h, egui::Key::End);
    send(&mut h, Event::Paste("NE".to_owned()), CTRL);
    assert_eq!(
        h.state().session.cmdline.input(),
        "LINE",
        "ただの文字は欄へ"
    );
    paste(&mut h, &text);
    assert_eq!(
        h.state().session.cmdline.input(),
        "",
        "図形は、打ちかけがあっても図面へ"
    );
    assert_eq!(active(&h), Some("PASTECLIP"));
    press(&mut h, egui::Key::Escape);

    press_with(&mut h, egui::Key::A, CTRL);
    focus_layer_name_field(&mut h);
    send(&mut h, Event::Paste("壁".to_owned()), CTRL);
    assert_eq!(layer_name_field_value(&h), "壁");
    assert_eq!(send(&mut h, Event::Cut, CTRL), None);
    paste(&mut h, &text);
    assert_eq!(layer_name_field_value(&h), "壁", "図形は欄に入れない");
    assert_eq!((count(&h), active(&h)), (2, None));
    assert!(last_info(&h).starts_with("図形は文字の欄には貼り付けられません"));
}

/// 図面の上で文字を打っている間も、図形の長い文字列を入れない。打った文字は残る。
#[test]
fn typing_text_on_the_drawing_is_not_interrupted() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "TEXT");
    run(&mut h, "100,100");
    type_text(&mut h, "玄関");
    paste(&mut h, &text);
    let typed = h
        .state()
        .session
        .text_entry()
        .map(|e| e.text.content.clone());
    assert_eq!(typed.as_deref(), Some("玄関"));
    assert_eq!(count(&h), 2);
    assert!(last_info(&h).contains("Enter で文字を確定してから Ctrl+V"));
    press(&mut h, egui::Key::Enter);
    paste(&mut h, &text);
    assert_eq!(active(&h), Some("PASTECLIP"), "案内のとおりにすると貼れる");
    assert_eq!(count(&h), 3, "打った文字も残る");
}

/// 変換中と、確認の窓が出ている間は、何もしない。
#[test]
fn composing_and_dialogs_block_the_clipboard() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    super::frame(&mut h, [preedit("ま")]);
    let cut = send(&mut h, Event::Cut, CTRL);
    assert!(
        cut.is_none_or(|text| !is_clip(&text)),
        "切り取るのは欄の文字"
    );
    paste(&mut h, &text);
    assert_eq!((count(&h), active(&h)), (2, None), "変換中");

    let (mut h, _dir) = app_with_unsaved_modal(true, "clipboard_modal");
    let before = (count(&h), active(&h));
    assert_ne!(before.1, Some("PASTECLIP"), "前提");
    let said = infos(&h);
    paste(&mut h, &text);
    assert_eq!((count(&h), active(&h)), before, "確認の窓");
    assert_eq!(infos(&h), said, "窓に隠れた図面のことは言わない");
}

/// Ctrl+Shift+C は基点を聞く。貼るときは、その点がカーソルに付く。
#[test]
fn copying_with_a_base_point() {
    let mut h = two_lines(true);
    assert_eq!(send(&mut h, Event::Copy, CTRL_SHIFT), None);
    assert_eq!(active(&h), Some("COPYBASE"));
    let pos = h.state().viewport.model_to_screen(p(40.0, 20.0));
    // 置いたフレームで取り出す。
    let button = |pressed| super::context_menu::button(pos, egui::PointerButton::Primary, pressed);
    super::frame(&mut h, [Event::PointerMoved(pos), button(true)]);
    super::frame(&mut h, [button(false)]);
    let text = copied(&h).expect("コピーされる");
    settle(&mut h);
    assert_eq!((active(&h), selected(&h).len()), (None, 2));
    paste(&mut h, &text);
    run(&mut h, "200,100");
    assert_point(
        start(&entities(&h)[2]),
        p(170.0, 100.0),
        "右端がカーソルに付く",
    );
}

/// 打ったコマンドは、クリップボードの中身を頼んでから貼る。空の Enter で同じものをもう一度貼れる。
#[test]
fn commands_ask_the_system_for_the_clipboard() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    let enter = |h: &mut Harness<'_, CadApp>, text: Option<&str>| {
        super::frame(h, super::key(egui::Key::Enter));
        answer_request(h, text);
    };
    type_text(&mut h, "PASTEORIG");
    enter(&mut h, Some(&text));
    assert_eq!(entities(&h)[2..], entities(&h)[..2], "元の座標");
    assert_eq!(selected(&h).len(), 2);

    type_text(&mut h, "PASTECLIP");
    enter(&mut h, Some(&text));
    run(&mut h, "200,100");
    assert_eq!(count(&h), 6);
    enter(&mut h, Some(&text));
    assert_eq!(active(&h), Some("PASTECLIP"), "空の Enter でもう一度");
    run(&mut h, "200,200");
    assert_eq!(count(&h), 8);
    assert_eq!(errors(&h), Vec::<String>::new());

    for nothing in [None, Some("買い物メモ")] {
        let before = errors(&h).len();
        enter(&mut h, nothing);
        assert_eq!(errors(&h).len(), before + 1, "{nothing:?}");
        assert!(errors(&h)[before].starts_with("貼り付けられる図形がありません"));
        assert_eq!((count(&h), active(&h)), (8, None));
        assert_eq!(h.state().session.cmdline.input(), "", "文字を欄に入れない");
    }
}

/// 壊れた中身は、理由を出して何も変えない。実行中のコマンドも続く。
#[test]
fn broken_shapes_change_nothing() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    press(&mut h, egui::Key::Escape);
    run(&mut h, "L");
    let revision = h.state().doc.revision();
    paste(&mut h, &text[..text.len() / 2 / 4 * 4 + 3]);
    assert!(errors(&h).pop().is_some_and(|e| e.contains("壊れていて")));
    assert_eq!(h.state().doc.revision(), revision);
    assert_eq!(active(&h), Some("LINE"));
}

/// 右クリックのメニューから、コピー・切り取り・貼り付けができる。
#[test]
fn the_context_menu_has_the_three() {
    let mut h = two_lines(true);
    let text = copy(&mut h);
    let on_line = h.state().viewport.model_to_screen(p(20.0, 20.0));
    right_click(&mut h, on_line);
    choose(&mut h, "コピー Ctrl+C");
    assert_eq!(last_info(&h), "2 個のオブジェクトをコピーしました");
    right_click(&mut h, on_line);
    choose(&mut h, "切り取り Ctrl+X");
    assert_eq!(count(&h), 0);
    right_click(&mut h, on_line);
    // 頼むのは選んだフレーム。待つ間に、実機と同じく次のフレームで届く。
    let item = {
        use egui_kittest::kittest::Queryable as _;
        h.get_by_label("貼り付け Ctrl+V").rect().center()
    };
    let button = |pressed| super::context_menu::button(item, egui::PointerButton::Primary, pressed);
    super::frame(&mut h, [Event::PointerMoved(item), button(true)]);
    super::frame(&mut h, [button(false)]);
    answer_request(&mut h, Some(&text));
    assert_eq!(active(&h), Some("PASTECLIP"));
    press(&mut h, egui::Key::Escape);
    assert_eq!((count(&h), active(&h)), (0, None), "Esc でやめる");
    assert!(
        input_lines(&h).is_empty(),
        "打った扱いにしない: {:?}",
        input_lines(&h)
    );

    right_click(&mut h, on_line);
    paste(&mut h, &text);
    assert!(
        !h.state().context_menu.is_open(),
        "Ctrl+V でメニューを閉じる"
    );
}

/// 編集中のコンポーネントの中へ、それ自身は貼れない。置く場所を聞く前に断る。
#[test]
fn a_component_cannot_be_pasted_into_itself() {
    let mut h = app();
    hover(&mut h, P1);
    let (_, on_instance) = with_bound_component(&mut h);
    press_with(&mut h, egui::Key::A, CTRL);
    let text = copy(&mut h);
    press(&mut h, egui::Key::Escape);
    enter_edit(&mut h, on_instance);
    let revision = h.state().doc.revision();
    paste(&mut h, &text);
    assert_eq!(active(&h), None);
    let why = "「窓」は編集中のコンポーネントなので、この中には貼り付けられません";
    assert_eq!(errors(&h), [why]);
    assert_eq!(h.state().doc.revision(), revision);
}

/// 同じ名前のレイヤが非表示なら、貼ったものが見えないことを言う。ロックしたレイヤのものは選ばない。
#[test]
fn hidden_and_locked_layers_are_explained() {
    let with_layer = || {
        let mut h = app();
        let add = AddLayer::new("壁", AciColor::RED);
        h.state_mut().doc.apply(Box::new(add)).expect("レイヤ");
        let layer = h.state().doc.layers().by_name("壁").expect("ある");
        hover(&mut h, P1);
        (h, layer)
    };
    let (mut from, layer) = with_layer();
    add(&mut from, vec![line(0.0, 0.0, layer)]);
    press_with(&mut from, egui::Key::A, CTRL);
    let text = copy(&mut from);

    for (set, seen) in [
        (
            SetLayerProperties::new(layer).visible(false),
            "非表示のレイヤ「壁」",
        ),
        (
            SetLayerProperties::new(layer).locked(true),
            "ロック中のレイヤ",
        ),
    ] {
        let (mut h, _) = with_layer();
        h.state_mut().doc.apply(Box::new(set)).expect("レイヤ");
        settle(&mut h);
        paste(&mut h, &text);
        run(&mut h, "50,50");
        assert_eq!((count(&h), selected(&h).len()), (1, 0), "{seen}");
        let mut said = infos(&h);
        said.extend(lines_of(&h, LineKind::Warning));
        assert!(said.iter().any(|l| l.contains(seen)), "{seen}: {said:?}");
    }
}

/// 元の座標が画面の外なら、見る方法を言う。画面の中なら言わない。
#[test]
fn pasting_out_of_sight_is_explained() {
    for (x, is_told) in [(1.0e7, true), (10.0, false)] {
        let mut h = app();
        add(&mut h, vec![line(x, 20.0, LayerId::ZERO)]);
        hover(&mut h, P1);
        press_with(&mut h, egui::Key::A, CTRL);
        let text = copy(&mut h);
        type_text(&mut h, "PASTEORIG");
        super::frame(&mut h, super::key(egui::Key::Enter));
        answer_request(&mut h, Some(&text));
        assert_eq!(count(&h), 2);
        let told = last_info(&h).contains("画面の外にあります（Z → O で見えます）");
        assert_eq!(told, is_told, "{x}: {}", last_info(&h));
    }
}

/// 同じ名前で色の違うレイヤへ貼ったときだけ、色が変わることを言う。
#[test]
fn a_layer_with_another_color_is_explained() {
    let with_layer = |color| {
        let mut h = app();
        let add_layer = AddLayer::new("建具", color);
        h.state_mut()
            .doc
            .apply(Box::new(add_layer))
            .expect("レイヤ");
        let layer = h.state().doc.layers().by_name("建具").expect("ある");
        add(&mut h, vec![line(0.0, 0.0, layer)]);
        hover(&mut h, P1);
        h
    };
    let mut from = with_layer(AciColor::RED);
    press_with(&mut from, egui::Key::A, CTRL);
    let text = copy(&mut from);
    for (color, is_told) in [(AciColor::RED, false), (AciColor(5), true)] {
        let mut h = with_layer(color);
        paste(&mut h, &text);
        run(&mut h, "50,50");
        let told = last_info(&h).contains("レイヤ「建具」は、この図面の色になります");
        assert_eq!(told, is_told, "{}", last_info(&h));
    }
}

/// 置くクリックがダブルクリックになっても、置いた図形のグリップを掴まず、選択も変えない。
/// 間をあければ掴める。
#[test]
fn a_double_click_does_not_grab_what_was_just_placed() {
    let mut pasting = two_lines(true);
    let text = copy(&mut pasting);
    paste(&mut pasting, &text);
    let mut moving = two_lines(true);
    run(&mut moving, "M");
    run(&mut moving, "10,20");
    for mut h in [pasting, moving] {
        double_click(&mut h, P2);
        assert_eq!((active(&h), selected(&h).len()), (None, 2));
        let before = entities(&h);
        click(&mut h, P1);
        assert_eq!(entities(&h), before, "次のクリックで形が変わらない");
    }

    let mut h = two_lines(true);
    paste(&mut h, &text);
    click(&mut h, P2);
    h.run_steps(8);
    click(&mut h, P2);
    assert!(h.state().session.is_gripping(), "間をあければ掴める");
}

/// 履歴の文字を選んでいるときの `Ctrl+C` は、図形ではなくその文字のコピー。
#[test]
fn selected_history_text_is_copied_as_text() {
    use egui_kittest::kittest::Queryable as _;

    let mut h = two_lines(true);
    h.state_mut().session.cmdline.info("履歴の文字");
    settle(&mut h);
    let line = h.get_by_label("履歴の文字").rect();
    let (from, to) = (line.left_center(), line.right_center());
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    super::frame(&mut h, [Event::PointerMoved(from), button(from, true)]);
    super::frame(&mut h, [Event::PointerMoved(to)]);
    super::frame(&mut h, [button(to, false)]);
    settle(&mut h);
    assert_eq!(selected(&h).len(), 2, "前提: 図形も選んである");
    let text = send(&mut h, Event::Copy, CTRL);
    assert_eq!(text.as_deref(), Some("履歴の文字"));
}

/// `Ctrl+X` を押し続けても、切り取った後に「選んでください」と言わない。離して押し直せば言う。
#[test]
fn holding_the_cut_key_does_not_complain() {
    let mut h = two_lines(true);
    for _ in 0..3 {
        super::frame(&mut h, [Event::ModifiersChanged(CTRL), Event::Cut]);
    }
    assert_eq!(count(&h), 0);
    assert_eq!(last_info(&h), "2 個のオブジェクトを切り取りました");
    let release = Event::Key {
        key: egui::Key::X,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: CTRL,
    };
    super::frame(&mut h, [release]);
    send(&mut h, Event::Cut, CTRL);
    assert_eq!(last_info(&h), "切り取る図形を選んでください");
}
