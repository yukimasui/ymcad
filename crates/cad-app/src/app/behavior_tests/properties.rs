//! プロパティパネル（Issue #31 段階 1）の振る舞い。
//!
//! 開閉（コマンド・リボン・Ctrl+1）、レイヤの変更、コマンド実行中は表示だけ、を
//! 画面なしで動かして固定する。値の並びや要約は `properties.rs` の単体テスト。
//! 数値の編集（段階 2）は子モジュール `edit`。

use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::layer_panel::MOVE_BUSY_NOTE;
use crate::properties::{BUSY_NOTE, EMPTY_NOTE, MIXED_LAYER};
use cad_core::command::{
    AddEntities, AddLayer, DefineComponent, InsertInstance, SetBinding, SetDefinitionParams,
    SetLayerProperties,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::expr::parse;
use cad_core::geom::Line;
use cad_core::{AciColor, Entity, EntityId, Geometry, LayerId};

mod edit;
mod text;

fn open(h: &Harness<'_, CadApp>) -> bool {
    h.state().properties_panel.is_open()
}

fn ctrl_1() -> [egui::Event; 2] {
    key_with(egui::Key::Num1, egui::Modifiers::CTRL)
}

fn press_ctrl_1(h: &mut Harness<'_, CadApp>) {
    frame(h, ctrl_1());
    settle(h);
}

/// パネルからの変更と同じ入口で図面を変える。
fn external(h: &mut Harness<'_, CadApp>, cmd: Box<dyn cad_core::Command>) {
    let app = h.state_mut();
    app.session.apply_external(cmd, &mut app.doc);
    settle(h);
}

fn layer(h: &Harness<'_, CadApp>, name: &str) -> LayerId {
    h.state()
        .doc
        .layers()
        .by_name(name)
        .unwrap_or_else(|| panic!("レイヤ {name} が無い"))
}

/// レイヤ `L1`（普通）、`LOCKED`（ロック）、`HIDDEN`（非表示）を足す。
fn add_layers(h: &mut Harness<'_, CadApp>) {
    for name in ["L1", "LOCKED", "HIDDEN"] {
        external(h, Box::new(AddLayer::new(name, AciColor::WHITE)));
    }
    let (locked, hidden) = (layer(h, "LOCKED"), layer(h, "HIDDEN"));
    external(h, Box::new(SetLayerProperties::new(locked).locked(true)));
    external(h, Box::new(SetLayerProperties::new(hidden).visible(false)));
}

/// 線分を `layer` に足して ID を返す。
fn add_line(h: &mut Harness<'_, CadApp>, layer: LayerId, y: f64) -> EntityId {
    let line = Geometry::Line(Line::new(Point2::new(0.0, y), Point2::new(100.0, y)));
    external(
        h,
        Box::new(AddEntities::one("LINE", Entity::new(line, layer))),
    );
    h.state()
        .doc
        .entities()
        .ids()
        .last()
        .expect("足した図形がある")
}

/// 画面にその文字列のラベルが 1 つ以上ある。
fn has(h: &Harness<'_, CadApp>, text: &str) -> bool {
    h.query_all_by_label(text).next().is_some()
}

/// 数値の欄（`DragValue`）に、その文字の値が出ているものがある（角度は `°` 付き）。
fn has_value(h: &Harness<'_, CadApp>, text: &str) -> bool {
    h.query_all_by_role(egui::accesskit::Role::SpinButton)
        .any(|n| n.value().as_deref() == Some(text))
}

/// レイヤのドロップダウンの表示（選んでいるレイヤ名、または「（混在）」）。
fn dropdown_text(h: &Harness<'_, CadApp>) -> String {
    h.get_by_role(egui::accesskit::Role::ComboBox)
        .value()
        .expect("ドロップダウンは選択中の文字を持つ")
}

/// ドロップダウンが押せない状態か（kittest の `Node` は公開の取り出し口が無いので Debug 表示で見る）。
fn dropdown_disabled(h: &Harness<'_, CadApp>) -> bool {
    format!("{:?}", h.get_by_role(egui::accesskit::Role::ComboBox)).contains("disabled: true")
}

fn select(h: &mut Harness<'_, CadApp>, ids: &[EntityId]) {
    let sel = &mut h.state_mut().session.selection;
    sel.clear();
    for id in ids {
        sel.insert(*id);
    }
    settle(h);
}

fn layers_of(h: &Harness<'_, CadApp>, ids: &[EntityId]) -> Vec<LayerId> {
    ids.iter()
        .map(|id| h.state().doc.entities().get(*id).expect("図形").layer)
        .collect()
}

/// パネルを開いて、レイヤを `ids` の 3 本に割り当てた状態を返す。
/// 3 本とも普通のレイヤ `L1` / `0` にあり、選択はしていない。
struct Scene {
    h: Harness<'static, CadApp>,
    ids: Vec<EntityId>,
}

fn scene() -> Scene {
    let mut h = app();
    add_layers(&mut h);
    let l1 = layer(&h, "L1");
    let ids = vec![
        add_line(&mut h, LayerId::ZERO, 10.0),
        add_line(&mut h, LayerId::ZERO, 20.0),
        add_line(&mut h, l1, 30.0),
    ];
    press_ctrl_1(&mut h);
    assert!(open(&h), "前提: Ctrl+1 でパネルが開く");
    Scene { h, ids }
}

/// ドロップダウンを開いて `label` の項目を押す。
fn choose_layer(h: &mut Harness<'_, CadApp>, label: &str) {
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    settle(h);
    if let Some(item) = h.query_all_by_label(label).last() {
        item.click();
    }
    settle(h);
}

// ---- 開閉 ---------------------------------------------------------------------

/// Ctrl+1 で開閉する。どちらも履歴には何も残さない。
#[test]
fn ctrl_1_toggles_the_panel() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        assert!(!open(&h));
        press_ctrl_1(&mut h);
        assert!(open(&h), "開く（動的入力 {on}）");
        press_ctrl_1(&mut h);
        assert!(!open(&h), "閉じる（動的入力 {on}）");
        assert!(
            input_lines(&h).is_empty(),
            "履歴に残さない（動的入力 {on}）"
        );
    }
}

/// 日本語の変換中は Ctrl+1 を奪わない。確定か取り消した後なら効く。
#[test]
fn ctrl_1_does_nothing_while_composing() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        frame(&mut h, [preedit("に")]);
        settle(&mut h);
        assert!(h.state().session.cmdline.is_composing(), "前提: 変換中");

        press_ctrl_1(&mut h);
        assert!(!open(&h), "変換中は開かない（動的入力 {on}）");

        frame(&mut h, [preedit("")]);
        settle(&mut h);
        assert!(
            !h.state().session.cmdline.is_composing(),
            "前提: 変換が終わった"
        );
        press_ctrl_1(&mut h);
        assert!(open(&h), "終わった後は開く（動的入力 {on}）");
    }
}

/// パネルの入力欄にフォーカスがあるときは Ctrl+1 を奪わない（ADR-0035）。
#[test]
fn ctrl_1_does_nothing_while_a_panel_field_has_focus() {
    let mut h = app();
    focus_layer_name_field(&mut h);
    press_ctrl_1(&mut h);
    assert!(!open(&h), "レイヤパネルの入力欄を編集中は開かない");
}

/// モーダル（未保存確認）が出ている間は Ctrl+1 を奪わない。
#[test]
fn ctrl_1_does_nothing_while_the_modal_is_open() {
    let (mut h, _dir) = app_with_unsaved_modal(true, "ctrl1");
    press_ctrl_1(&mut h);
    assert!(!open(&h), "モーダル表示中は開かない");
    assert!(h.state().files.is_confirming(), "モーダルはそのまま");
}

/// リボンのボタンとコマンド名（PR / PROPERTIES）でも開閉する。
#[test]
fn ribbon_button_and_command_toggle_the_panel() {
    let mut h = app_where_the_ribbon_fits();
    hover(&mut h, P1);
    press_ribbon(&mut h, "PROPERTIES");
    assert!(open(&h), "ボタンで開く");
    assert_eq!(input_lines(&h), vec!["> PROPERTIES"]);
    press_ribbon(&mut h, "PROPERTIES");
    assert!(!open(&h), "もう一度で閉じる");

    type_text(&mut h, "PR");
    press(&mut h, egui::Key::Enter);
    assert!(open(&h), "PR で開く");
    type_text(&mut h, "properties");
    press(&mut h, egui::Key::Enter);
    assert!(!open(&h), "PROPERTIES で閉じる");
}

/// 開閉は実行中のコマンドを中断しない（LINE の 1 点目も、打ちかけの文字も残る）。
#[test]
fn toggling_keeps_the_running_line() {
    for via_key in [true, false] {
        let mut h = app_where_the_ribbon_fits();
        hover(&mut h, P1);
        type_text(&mut h, "L");
        press(&mut h, egui::Key::Enter);
        click(&mut h, P1);
        let first = h.state().session.last_point();
        assert!(first.is_some(), "前提: LINE の 1 点目がある");
        let history = input_lines(&h);

        if via_key {
            press_ctrl_1(&mut h);
        } else {
            press_ribbon(&mut h, "PROPERTIES");
        }
        assert!(open(&h), "開く（キー {via_key}）");
        assert_eq!(
            h.state().session.active_command(),
            Some("LINE"),
            "LINE は続く（キー {via_key}）"
        );
        assert_eq!(h.state().session.last_point(), first, "1 点目が残る");
        assert!(
            !h.state()
                .session
                .cmdline
                .history()
                .any(|l| l.text == "*取り消し*"),
            "中断の履歴が無い（キー {via_key}）"
        );
        let mut expected = history;
        if !via_key {
            expected.push("> PROPERTIES".to_owned());
        }
        assert_eq!(input_lines(&h), expected);

        // 続きを描ける。
        click(&mut h, P2);
        press(&mut h, egui::Key::Enter);
        assert_eq!(lines(&h).len(), 1, "線が引ける（キー {via_key}）");
    }
}

// ---- 表示 ---------------------------------------------------------------------

/// 選択が無ければ案内、1 つ選べば種類ごとの項目、複数なら個数と種類ごとの件数。
#[test]
fn panel_shows_a_note_values_or_a_summary() {
    let Scene { mut h, ids } = scene();
    assert!(has(&h, EMPTY_NOTE));

    select(&mut h, &ids[..1]);
    assert!(!has(&h, EMPTY_NOTE));
    assert!(has(&h, "線分"));
    assert!(has(&h, "長さ"));
    assert!(has_value(&h, "100.0000"), "終点 X と長さ");
    assert!(has(&h, "角度"));
    assert!(has_value(&h, "0.0000°"));
    assert!(has(&h, "50.0000"), "中点 X は表示だけ");

    select(&mut h, &ids);
    assert!(has(&h, "3 個を選択"));
    assert!(has(&h, "線分 3"));
    assert!(!has(&h, "長さ"), "複数選択では個々の値を出さない");
    assert_eq!(dropdown_text(&h), MIXED_LAYER, "レイヤがまたがる");
}

// ---- レイヤの変更 -------------------------------------------------------------

/// 複数選択でレイヤを変えると、選択全部がまとめて移り、Undo 1 回で全部戻る。
#[test]
fn changing_the_layer_moves_the_whole_selection_with_one_undo() {
    let Scene { mut h, ids } = scene();
    let before = layers_of(&h, &ids);
    let l1 = layer(&h, "L1");
    assert_ne!(before[0], l1, "前提: 移し先と違うレイヤの図形がある");
    select(&mut h, &ids);

    choose_layer(&mut h, "L1");
    assert_eq!(layers_of(&h, &ids), vec![l1; 3], "3 本とも L1 へ移る");
    assert_eq!(
        h.state().session.selection.len(),
        3,
        "L1 は普通のレイヤ。選択は残る"
    );
    assert_eq!(dropdown_text(&h), "L1", "共通のレイヤの名前が出る");

    type_text(&mut h, "U");
    press(&mut h, egui::Key::Enter);
    assert_eq!(
        layers_of(&h, &ids),
        before,
        "Undo 1 回で全部が元のレイヤへ戻る"
    );
}

/// 今のレイヤを選び直しても何もしない（Undo の履歴に空の操作を積まない）。
#[test]
fn choosing_the_current_layer_again_does_nothing() {
    let Scene { mut h, ids } = scene();
    select(&mut h, &ids[2..]);
    let undo_depth = h.state().doc.history().len();
    let dirty = h.state().doc.is_dirty();
    let before = layers_of(&h, &ids);
    choose_layer(&mut h, "L1");
    assert_eq!(h.state().doc.history().len(), undo_depth, "履歴は増えない");
    assert_eq!(h.state().doc.is_dirty(), dirty, "未保存の印も変わらない");
    assert_eq!(layers_of(&h, &ids), before, "レイヤは変わらない");
    assert_eq!(h.state().session.selection.len(), 1, "選択もそのまま");
}

/// レイヤパネルの「移動」の行で `name` のボタンを押す（行は一番下なので最後に見つかるラベル）。
fn press_move_button(h: &mut Harness<'_, CadApp>, name: &str) {
    let button = h
        .query_all_by_label(name)
        .last()
        .unwrap_or_else(|| panic!("「移動」の行に {name} のボタンが無い"));
    button.click();
    settle(h);
}

fn open_layer_panel(h: &mut Harness<'_, CadApp>) {
    if !h.state().layer_panel.is_open() {
        h.state_mut().layer_panel.toggle();
    }
    settle(h);
}

/// レイヤパネルのいちばん下の行の、現在レイヤの丸を押す。
fn press_last_layer_radio(h: &mut Harness<'_, CadApp>) {
    let radio = h
        .query_all_by_role(egui::accesskit::Role::RadioButton)
        .map(|n| n.rect().center())
        // 文字の揃えのボタンも同じ役割。レイヤパネルはいちばん右にある。
        .max_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)))
        .expect("レイヤの行");
    click(h, radio);
}

fn info_lines(h: &Harness<'_, CadApp>) -> Vec<String> {
    h.state()
        .session
        .cmdline
        .history()
        .filter(|l| l.kind == LineKind::Info)
        .map(|l| l.text.clone())
        .collect()
}

/// ロック・非表示のレイヤへ移すと選択から外れる。移し先の名前と理由つきの案内が、コマンドラインと
/// 開いている両方のパネルに出る。プロパティパネルのドロップダウンからでも、レイヤパネルの
/// 「移動」の行からでも同じ（案内は `Session::apply_external` が出す）。
fn moving_to_an_uneditable_layer_drops_the_selection_with_a_note(via_layer_panel: bool) {
    for (target, label, note) in [
        (
            "LOCKED",
            "LOCKED（ロック中）",
            "2 個を「LOCKED」へ移しました。ロック中のレイヤなので選択から外れます（U で戻せます）",
        ),
        (
            "HIDDEN",
            "HIDDEN（非表示）",
            "2 個を「HIDDEN」へ移しました。非表示のレイヤなので画面から消え、選択から外れます（U で戻せます）",
        ),
    ] {
        let Scene { mut h, ids } = scene();
        // ドロップダウンはレイヤパネルの線種の欄と区別がつかなくなるので、レイヤパネルは後で開く。
        if via_layer_panel {
            open_layer_panel(&mut h);
        }
        select(&mut h, &ids[..2]);
        assert!(!has(&h, note), "{target}: 前提: 移す前は案内が無い");
        if via_layer_panel {
            press_move_button(&mut h, target);
        } else {
            choose_layer(&mut h, label);
            open_layer_panel(&mut h);
        }

        let dest = layer(&h, target);
        assert_eq!(layers_of(&h, &ids[..2]), vec![dest; 2], "{target}: 移る");
        assert!(
            h.state().session.selection.is_empty(),
            "{target}: 選択から外れる"
        );
        assert!(has(&h, EMPTY_NOTE));
        assert!(
            info_lines(&h).iter().any(|t| t == note),
            "{target}: コマンドラインに案内が出る: {:?}",
            info_lines(&h)
        );
        assert_eq!(
            h.query_all_by_label(note).count(),
            3,
            "{target}: コマンドラインの履歴に加えて、プロパティとレイヤの両方のパネルにも出る"
        );

        // 選び直したら古い案内は消える（次の選択まで出し続けるだけ）。
        select(&mut h, &ids[2..]);
        assert!(h.state().session.drop_note(&h.state().doc).is_none());
        assert_eq!(
            h.query_all_by_label(note).count(),
            1,
            "{target}: 選び直したらパネルの案内は消える（履歴の 1 行だけ残る）"
        );

        type_text(&mut h, "U");
        press(&mut h, egui::Key::Enter);
        assert_eq!(
            layers_of(&h, &ids[..2]),
            vec![LayerId::ZERO; 2],
            "{target}: Undo で戻る"
        );
    }
}

/// ロック・非表示のレイヤへも移せる（プロパティパネルのドロップダウンから）。
#[test]
fn moving_to_a_locked_or_hidden_layer_drops_the_selection_with_a_note() {
    moving_to_an_uneditable_layer_drops_the_selection_with_a_note(false);
}

/// 同じことをレイヤパネルの「移動」の行からしても、同じ案内が出る
/// （修正前はプロパティパネルだけが、しかも曖昧な文言で案内していた）。
#[test]
fn moving_from_the_layer_panel_gives_the_same_note() {
    moving_to_an_uneditable_layer_drops_the_selection_with_a_note(true);
}

/// 普通のレイヤへ移したときは案内を出さない（選択も残る）。
#[test]
fn moving_to_an_ordinary_layer_gives_no_note() {
    let Scene { mut h, ids } = scene();
    open_layer_panel(&mut h);
    select(&mut h, &ids[..2]);
    let infos = info_lines(&h);
    press_move_button(&mut h, "L1");
    assert_eq!(h.state().session.selection.len(), 2, "選択は残る");
    assert_eq!(info_lines(&h), infos, "案内は増えない");
    assert!(h.state().session.drop_note(&h.state().doc).is_none());
}

// ---- コマンド実行中は表示だけ -----------------------------------------------------

/// コマンド実行中（選択待ちを含む）は案内が出て、レイヤは変えられない。
/// 終わればまた変えられる。
#[test]
fn the_panel_is_display_only_while_a_command_runs() {
    let Scene { mut h, ids } = scene();
    select(&mut h, &ids[..2]);
    hover(&mut h, P1);
    assert!(!has(&h, BUSY_NOTE), "前提: 待機中は案内が出ない");

    // 点の入力待ち（LINE）と、選択待ち（ERASE。選択を空にして始め、選択待ちの間に選び直す）。
    for name in ["LINE", "ERASE"] {
        let undo_depth = h.state().doc.history().len();
        let before = layers_of(&h, &ids);
        select(&mut h, &[]);
        type_text(&mut h, name);
        press(&mut h, egui::Key::Enter);
        assert!(
            h.state().session.active_command().is_some(),
            "前提: {name} 実行中"
        );
        select(&mut h, &ids[..2]);
        assert!(has(&h, BUSY_NOTE), "{name}: 案内が出る");
        assert!(dropdown_disabled(&h), "{name}: ドロップダウンは押せない");

        choose_layer(&mut h, "L1");
        assert_eq!(layers_of(&h, &ids), before, "{name}: 変わらない");
        assert_eq!(
            h.state().doc.history().len(),
            undo_depth,
            "{name}: 履歴も増えない"
        );

        press(&mut h, egui::Key::Escape);
        assert!(h.state().session.active_command().is_none());
        assert!(!has(&h, BUSY_NOTE), "{name}: 終われば案内が消える");
        assert!(!has(&h, MOVE_BUSY_NOTE), "{name}: 移動の案内も消える");
    }

    // 選択が空なら、レイヤパネルは実行中の案内を出さない（移すものが無い）。
    select(&mut h, &[]);
    type_text(&mut h, "LINE");
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.active_command().is_some(), "前提: 実行中");
    assert!(!has(&h, MOVE_BUSY_NOTE), "選択が空なら案内を出さない");
    press(&mut h, egui::Key::Escape);

    // 終わった後は変えられる（上の検査が、操作の失敗で偶然通ったのではないことの対照）。
    select(&mut h, &ids[..2]);
    assert!(!dropdown_disabled(&h), "終われば押せる");
    choose_layer(&mut h, "L1");
    let l1 = layer(&h, "L1");
    assert_eq!(layers_of(&h, &ids[..2]), vec![l1; 2]);
}

/// コマンド実行中（選択待ちを含む）は、レイヤパネルの「移動」の行も押せない。プロパティパネルと
/// 同じ案内が出る。修正前は「移動」の行だけ押せて、実行中のコマンドの下でレイヤが変わった。
#[test]
fn the_layer_panels_move_row_is_disabled_while_a_command_runs() {
    let Scene { mut h, ids } = scene();
    open_layer_panel(&mut h);
    assert!(
        BUSY_NOTE.contains("中断すると選択も外れます"),
        "案内に、中断すると選択も外れることを添える"
    );
    // MOVE（基点待ち。選択済みで始める）と ERASE（選択待ち。選択を空にして始め、待つ間に選び直す）。
    for (name, select_first) in [("MOVE", true), ("ERASE", false)] {
        let before = layers_of(&h, &ids);
        let undo_depth = h.state().doc.history().len();
        select(&mut h, if select_first { &ids[..2] } else { &[] });
        hover(&mut h, P1);
        type_text(&mut h, name);
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.state().session.active_command(), Some(name), "前提");
        select(&mut h, &ids[..2]);
        assert_eq!(
            h.query_all_by_label(BUSY_NOTE).count(),
            1,
            "{name}: プロパティパネルに案内が出る"
        );
        assert_eq!(
            h.query_all_by_label(MOVE_BUSY_NOTE).count(),
            1,
            "{name}: レイヤパネルには「移動」だけが使えない旨の案内が出る"
        );

        press_move_button(&mut h, "L1");
        assert_eq!(layers_of(&h, &ids), before, "{name}: レイヤは変わらない");
        assert_eq!(
            h.state().doc.history().len(),
            undo_depth,
            "{name}: 履歴も同じ"
        );
        assert_eq!(
            h.state().session.active_command(),
            Some(name),
            "{name}: 続く"
        );

        press(&mut h, egui::Key::Escape);
        assert!(!has(&h, BUSY_NOTE), "{name}: 終われば案内が消える");
    }

    // 対照: 終われば押せる。
    select(&mut h, &ids[..2]);
    press_move_button(&mut h, "L1");
    let l1 = layer(&h, "L1");
    assert_eq!(layers_of(&h, &ids[..2]), vec![l1; 2], "終われば移せる");
}

/// 右側のパネルを 3 枚開いても、作図領域は最小幅を保ち、どのパネルも中身が隣へはみ出さない。
/// 修正前は 1280px で作図領域が約 60px になった（レイヤ・コンポーネント各 460px ＋ プロパティ 300px）。
#[test]
fn three_side_panels_leave_the_canvas_its_minimum_width() {
    let Scene { mut h, ids } = scene();
    let wide = h.state().viewport.rect().width();
    open_layer_panel(&mut h);
    let with_layers = h.state().viewport.rect().width();
    assert!(with_layers < wide, "前提: パネルを開くと作図領域は狭まる");

    h.state_mut().component_panel.toggle();
    select(&mut h, &ids[..1]);
    assert!(open(&h), "前提: 3 枚目まで開いた");
    assert!(h.state().layer_panel.is_open() && h.state().component_panel.is_open());
    let canvas = h.state().viewport.rect();
    assert!(
        canvas.width() >= crate::app::MIN_CANVAS_WIDTH - 1.0,
        "作図領域が最小幅を保つ: {}px",
        canvas.width()
    );
    assert!(
        canvas.width() < 800.0,
        "前提: 3 枚開いたので、確かに狭まっている: {}px",
        canvas.width()
    );

    // 内側のパネル（プロパティ）が、最小幅も取れずに隣へはみ出していない。
    // 項目名の欄はパネルの左端に置かれるので、作図領域の右端より右にあるはず。
    let label = h.get_by_label("長さ").rect();
    assert!(
        label.left() >= canvas.right(),
        "プロパティの中身が作図領域に食い込んでいる: 項目名 {label:?} / 作図領域 {canvas:?}"
    );
}

/// パラメータを持つインスタンス（コンポーネントパネルの中身が最大になる）を選び、長い名前の
/// レイヤを足して、3 枚とも開いた状態。インスタンスは図面レイヤ 0 にある。
fn crowded(width: f32) -> Harness<'static, CadApp> {
    let mut h = app_with_width(width);
    external(
        &mut h,
        Box::new(AddLayer::new("外壁_RC造_耐火被覆あり_2F", AciColor::WHITE)),
    );
    external(
        &mut h,
        Box::new(DefineComponent::new(
            "COMPONENT",
            "窓",
            Point2::ORIGIN,
            vec![Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0))),
                LayerId::ZERO,
            )],
        )),
    );
    let def = h.state().doc.definitions().by_name("窓").expect("定義");
    let params = vec![
        ParamDecl::number("開口幅", 900.0).with_range(300.0, 3000.0),
        ParamDecl::boolean("網戸", false),
        ParamDecl::choice("種別", vec!["引違い".to_owned(), "開き".to_owned()]).expect("候補"),
    ];
    external(
        &mut h,
        Box::new(SetDefinitionParams::new("PARAM", def, params)),
    );
    external(
        &mut h,
        Box::new(SetBinding::new(
            "BIND",
            def,
            Binding::new(0, Slot::LineBx, parse("開口幅").expect("解析")),
        )),
    );
    external(
        &mut h,
        Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::ORIGIN),
            LayerId::ZERO,
        )),
    );
    let instance = h.state().doc.entities().ids().last().expect("インスタンス");
    open_layer_panel(&mut h);
    h.state_mut().component_panel.toggle();
    press_ctrl_1(&mut h);
    select(&mut h, &[instance]);
    assert!(h.state().layer_panel.is_open() && h.state().component_panel.is_open() && open(&h));
    h
}

/// 3 枚のパネルが互いに重ならず、作図領域にも食い込まない。内側のパネルほど画面の左にある
/// （作図領域 | プロパティ | コンポーネント | レイヤ）。
///
/// 中身が最大になる状態で見る。修正前（1280px）は、コンポーネントパネルの中身が割り当てより
/// 広く、左側（見出し・「配置」ボタン・パラメータ名）がプロパティパネルの下に隠れた。
fn assert_three_panels_do_not_overlap(h: &Harness<'_, CadApp>, width: f32) {
    let canvas = h.state().viewport.rect();
    let expected_min = crate::app::MIN_CANVAS_WIDTH.min(width - 770.0);
    assert!(
        canvas.width() >= expected_min - 1.0,
        "{width}px: 作図領域は最小幅 {expected_min}px を保つ: {}px",
        canvas.width()
    );
    // プロパティパネルの右端は、インスタンスのレイヤのドロップダウン（値は「0」）の右端。
    let props_combo = h
        .query_all_by_role(egui::accesskit::Role::ComboBox)
        .find(|n| n.value().as_deref() == Some("0"))
        .expect("プロパティのレイヤのドロップダウン")
        .rect();
    let props_label = h.get_by_label("倍率").rect();
    assert!(
        props_label.left() >= canvas.right(),
        "{width}px: プロパティの中身が作図領域に食い込んでいる: {props_label:?} / {canvas:?}"
    );
    // コンポーネントパネルの左側（「配置」ボタン）が、プロパティパネルの右に出ている。
    let place = h
        .query_all_by_role_and_label(egui::accesskit::Role::Button, "配置")
        .next()
        .expect("「配置」ボタン")
        .rect();
    assert!(
        place.left() >= props_combo.right(),
        "{width}px: コンポーネントパネルの左側がプロパティパネルの下に隠れている: \
         配置 {place:?} / プロパティ {props_combo:?}"
    );
}

/// 1280px で 3 枚、パラメータを持つインスタンスを選び、長いレイヤ名があっても重ならない。
#[test]
fn crowded_three_panels_do_not_overlap_at_1280() {
    let h = crowded(1280.0);
    assert_three_panels_do_not_overlap(&h, 1280.0);
}

/// 狭い画面（1024px・800px）では、作図領域の最小幅よりパネルの最小幅を優先する。
/// プロパティの幅が 0 になったり、隣のパネルを覆ったりしない。
#[test]
fn crowded_three_panels_keep_their_minimum_widths_on_narrow_screens() {
    for width in [1024.0, 800.0] {
        let h = crowded(width);
        assert_three_panels_do_not_overlap(&h, width);
    }
}

/// レイヤパネル 1 枚だけでも、長いレイヤ名で行の右端（線種・削除）や「移動」の行のボタンが
/// パネルの外へ押し出されない。名前が省略される。既定の幅（1280px）と最小幅（330px）で見る。
/// 修正前は名前の分だけ行が広がり、削除ボタンが見えなかった（横スクロールの外）。
#[test]
fn long_layer_names_do_not_push_the_row_out_of_the_layer_panel() {
    use egui::accesskit::Role;
    // 730px だと、作図領域の最小幅（400px）を除いた残りがレイヤパネルの最小幅 330px になる。
    for width in [1280.0, 730.0] {
        let mut h = app_with_width(width);
        // 3 つめは、「移動」の行 1 行より長い名前。
        let names = [
            "外壁_RC造_耐火被覆あり_2F",
            "A-WALL-EXTR-FIRE-RATED-2HR",
            "非常に長いレイヤ名をつけたときの動作を確かめるためのレイヤ_その一_その二_その三",
        ];
        for name in names {
            external(&mut h, Box::new(AddLayer::new(name, AciColor::WHITE)));
        }
        let id = add_line(&mut h, LayerId::ZERO, 10.0);
        open_layer_panel(&mut h);
        select(&mut h, &[id]);
        let canvas = h.state().viewport.rect();
        let (left, right) = (canvas.right(), width);

        let deletes: Vec<_> = h
            .query_all_by_role_and_label(Role::Button, "🗑")
            .map(|n| n.rect())
            .collect();
        assert_eq!(deletes.len(), 4, "{width}px: レイヤ 4 行の削除ボタン");
        for r in deletes {
            assert!(
                r.left() >= left && r.right() <= right,
                "{width}px: 削除ボタンがパネルの外にある: {r:?} / パネル {left}..{right}"
            );
        }
        for combo in h.query_all_by_role(Role::ComboBox) {
            let r = combo.rect();
            assert!(
                r.left() >= left && r.right() <= right,
                "{width}px: 線種のドロップダウンがパネルの外にある: {r:?}"
            );
        }
        // 「移動」の行（最後に見つかるラベル）のボタンも、パネルの中に収まる。
        for name in names {
            let r = h
                .query_all_by_label(name)
                .last()
                .expect("「移動」の行のボタン")
                .rect();
            assert!(
                r.left() >= left && r.right() <= right,
                "{width}px: 「移動」の行の {name} がパネルの外にある: {r:?}"
            );
        }
    }
}

/// 長い名前の「移動」ボタンが、残りの狭い行の端で潰れずに（egui が先に折り返して）これ以上の幅になる。
const MOVE_BUTTON_MIN_WIDTH: f32 = 70.0;

/// 省略されうる長いレイヤ名は、レイヤの行の名前も「移動」の行のボタンも、ホバーで全体の名前が
/// ツールチップに出る。日本語（全角は文字の切れ目で数 px の余りが出る）と英字、最小幅と既定幅で見る。
/// 修正前は「幅いっぱいまで省略したか」で判定していて、全角の名前では出なかった。
/// 「移動」の行の長い名前のボタンは、行の端の狭い残りに押し込まれず `MOVE_BUTTON_MIN_WIDTH` 以上の幅になる。
/// （短い名前を先に足して、残り幅をいろいろに変えている。`end_row()` を手で呼ぶ必要は無かった。）
#[test]
fn long_layer_names_show_their_full_name_in_a_tooltip() {
    for width in [1280.0, 730.0] {
        let mut h = app_with_width(width);
        let names = [
            "外壁_RC造_耐火被覆あり_2F",
            "外壁_RC造_耐火被覆あり_3F",
            "A-WALL-EXTR-FIRE-RATED-2HR",
        ];
        // 短い名前を先に足して、長い名前のボタンの手前の「残り幅」をいろいろに変える
        // （残りが狭いときは先に改行される）。
        for filler in ["a", "bb", "ccc", "dddd", "eeeee", "ffffff", "ggggggg"] {
            external(&mut h, Box::new(AddLayer::new(filler, AciColor::WHITE)));
        }
        for name in names {
            external(&mut h, Box::new(AddLayer::new(name, AciColor::WHITE)));
        }
        let id = add_line(&mut h, LayerId::ZERO, 10.0);
        open_layer_panel(&mut h);
        select(&mut h, &[id]);

        for name in names {
            // 画面に現れる順は、レイヤの行の名前、「移動」の行のボタン。
            let count = |h: &Harness<'_, CadApp>| h.query_all_by_label(name).count();
            for (which, nth) in [("レイヤの行", 0), ("「移動」の行", 1)] {
                let before = count(&h);
                let node = h
                    .query_all_by_label(name)
                    .nth(nth)
                    .unwrap_or_else(|| panic!("{width}px: {which}の {name} が無い"));
                if nth == 1 {
                    assert!(
                        node.rect().width() >= MOVE_BUTTON_MIN_WIDTH,
                        "{width}px: 「移動」の行の {name} が狭すぎる（改行されていない）: {:?}",
                        node.rect()
                    );
                }
                node.hover();
                h.run_steps(20);
                assert!(
                    count(&h) > before,
                    "{width}px: {which}の {name} にホバーしても全体の名前が出ない"
                );
                // ホバーを外してツールチップを消す（730px だと P1 はパネルの上なので、作図領域の左端へ）。
                hover(&mut h, egui::pos2(20.0, 300.0));
            }
        }
    }
}

/// コマンド実行中は「移動」の行のボタンが無効になるが、ホバーすれば全体の名前が出る。
#[test]
fn disabled_move_buttons_still_show_the_full_name() {
    let mut h = app_with_width(1280.0);
    let name = "外壁_RC造_耐火被覆あり_2F";
    external(&mut h, Box::new(AddLayer::new(name, AciColor::WHITE)));
    let id = add_line(&mut h, LayerId::ZERO, 10.0);
    open_layer_panel(&mut h);
    select(&mut h, &[id]);
    hover(&mut h, egui::pos2(20.0, 300.0));
    type_text(&mut h, "LINE");
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.active_command().is_some(), "前提: 実行中");
    let before = h.query_all_by_label(name).count();
    h.query_all_by_label(name)
        .last()
        .expect("「移動」の行のボタン")
        .hover();
    h.run_steps(20);
    assert!(
        h.query_all_by_label(name).count() > before,
        "無効のボタンでも全体の名前が出る"
    );
}

/// レイヤ 0 の名前のツールチップは、全体の名前と「名前を変更できません」の両方を伝える。
#[test]
fn layer_zero_tooltip_keeps_both_the_name_and_the_note() {
    let mut h = app();
    open_layer_panel(&mut h);
    let node = h
        .query_all_by_label("0")
        .find(|n| n.rect().left() > h.state().viewport.rect().right())
        .expect("レイヤ 0 の行の名前");
    node.hover();
    h.run_steps(20);
    assert!(
        has(&h, "0\nレイヤ 0 は名前を変更できません"),
        "全体の名前と、変更できない旨の両方が出る"
    );
}

/// 移して選択から外れた案内は、Undo で戻したら消える（図形は元のレイヤへ戻っている）。
/// 修正前は選択の版番号だけを見ていたので、選択が空のまま進む Undo では残った。
#[test]
fn the_moved_out_note_disappears_after_undo() {
    let Scene { mut h, ids } = scene();
    select(&mut h, &ids[..2]);
    choose_layer(&mut h, "LOCKED（ロック中）");
    let note =
        "2 個を「LOCKED」へ移しました。ロック中のレイヤなので選択から外れます（U で戻せます）";
    assert!(
        h.state().session.drop_note(&h.state().doc).is_some(),
        "前提"
    );
    assert_eq!(h.query_all_by_label(note).count(), 2, "前提: パネルと履歴");

    type_text(&mut h, "U");
    press(&mut h, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(
        layers_of(&h, &ids[..2]),
        vec![LayerId::ZERO; 2],
        "前提: 戻った"
    );
    assert!(
        h.state().session.selection.is_empty(),
        "前提: 選択は空のまま"
    );
    assert!(
        h.state().session.drop_note(&h.state().doc).is_none(),
        "Undo の後は案内を出さない"
    );
    assert_eq!(h.query_all_by_label(note).count(), 1, "履歴の 1 行だけ残る");
}

/// 図面が入れ替わったら（NEW / OPEN）、前の図面のレイヤ名を出した案内は消える。
#[test]
fn the_moved_out_note_disappears_when_the_drawing_is_replaced() {
    let Scene { mut h, ids } = scene();
    select(&mut h, &ids[..2]);
    choose_layer(&mut h, "HIDDEN（非表示）");
    assert!(
        h.state().session.drop_note(&h.state().doc).is_some(),
        "前提"
    );

    h.state_mut()
        .report_file_outcome(crate::file_ops::FileOutcome::Replaced("新規".to_owned()));
    settle(&mut h);
    assert!(
        h.state().session.drop_note(&h.state().doc).is_none(),
        "図面の入れ替え後は案内を出さない"
    );
}

/// 要約のキャッシュは、同じ図面・同じ選択のフレームでは作り直さない。
/// 図面か選択が変わると作り直す。
#[test]
fn the_summary_is_cached_across_frames() {
    let Scene { mut h, ids } = scene();
    select(&mut h, &ids);
    let n = h.state().properties_panel.summary_recomputed();
    h.run_steps(10);
    assert_eq!(
        h.state().properties_panel.summary_recomputed(),
        n,
        "変化が無ければ数え直さない"
    );
    select(&mut h, &ids[..1]);
    assert!(
        h.state().properties_panel.summary_recomputed() > n,
        "選択が変わった"
    );
}
