//! リボンのレイヤの欄: 現在レイヤの切り替えと、選んだ図形のレイヤ替えが 2 クリックでできる（Issue #121）。

use cad_core::command::{AddLayer, SetLayerProperties};
use cad_core::{AciColor, LayerId};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::autosave::draw_line;
use super::file_dialog::ctrl;
use super::redo_ids::{drawing, run};
use super::{app, app_with_width, click, hover, press, press_tab, settle, CadApp, P1, P2};

/// レイヤ「壁」「建具」と、壁の線 1 本・レイヤ 0 の線 1 本。保存した直後の状態にする。
fn plan() -> Harness<'static, CadApp> {
    let mut h = app();
    add_layers(&mut h);
    draw_line(&mut h, 0.0);
    let wall = layer(&h, "壁");
    h.state_mut().doc.set_current_layer(wall).expect("壁");
    draw_line(&mut h, 40.0);
    h.state_mut()
        .doc
        .set_current_layer(LayerId::ZERO)
        .expect("0");
    h.state_mut().doc.mark_saved(None);
    settle(&mut h);
    let layers: Vec<_> = drawing(&h).iter().map(|(_, e)| e.layer).collect();
    assert_eq!(layers, [LayerId::ZERO, wall], "前提");
    h
}

fn add_layers(h: &mut Harness<'_, CadApp>) {
    for name in ["壁", "建具"] {
        let add = AddLayer::new(name, AciColor::RED);
        h.state_mut().doc.apply(Box::new(add)).expect("レイヤ");
    }
    settle(h);
}

fn layer(h: &Harness<'_, CadApp>, name: &str) -> LayerId {
    h.state().doc.layers().by_name(name).expect("ある")
}

fn current(h: &Harness<'_, CadApp>) -> String {
    let layers = h.state().doc.layers();
    layers.get(layers.current()).expect("ある").name.clone()
}

/// 欄に出ている言葉（「現在レイヤ: 0」など）。
fn shown(h: &Harness<'_, CadApp>) -> String {
    let found = ["現在レイヤ: ", "選んだ図形: "]
        .iter()
        .find_map(|what| h.query_by_label_contains(what)?.accesskit_node().label());
    found.expect("いつも出ている")
}

/// 欄を開く（1 クリック目）。
fn open(h: &mut Harness<'_, CadApp>) {
    let label = shown(h);
    let at = h.get_by_label(&label).rect().center();
    click(h, at);
}

/// 一覧の `name` を押す（2 クリック目）。
fn choose(h: &mut Harness<'_, CadApp>, name: &str) {
    let at = h.get_by_label(name).rect().center();
    click(h, at);
}

fn select(h: &mut Harness<'_, CadApp>, nth: usize) {
    let id = drawing(h)[nth].0;
    h.state_mut().session.selection.insert(id);
    settle(h);
}

fn undo_depth(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.history().len()
}

/// 2 クリックで切り替わる。未保存にも、取り消しの 1 手にもならない。
#[test]
fn two_clicks_change_the_current_layer() {
    let mut h = plan();
    let depth = undo_depth(&h);
    assert_eq!(shown(&h), "現在レイヤ: 0");
    open(&mut h);
    choose(&mut h, "壁");
    assert_eq!(current(&h), "壁");
    assert_eq!(shown(&h), "現在レイヤ: 壁");
    assert!(h.query_by_label("これから描くレイヤ").is_none(), "閉じた");
    assert!(!h.state().doc.is_dirty());
    assert_eq!(undo_depth(&h), depth);
}

/// 選ぶと、その図形のレイヤが出る。選んだだけでは、現在レイヤも図面も変わらない。
#[test]
fn choosing_shapes_only_shows_their_layer() {
    let mut h = plan();
    let depth = undo_depth(&h);
    select(&mut h, 1);
    assert_eq!(shown(&h), "選んだ図形: 壁");
    select(&mut h, 0);
    assert_eq!(shown(&h), "選んだ図形: （複数）");
    press(&mut h, egui::Key::Escape);
    assert_eq!(shown(&h), "現在レイヤ: 0");
    assert_eq!(current(&h), "0");
    assert!(!h.state().doc.is_dirty());
    assert_eq!(undo_depth(&h), depth);
}

/// 混ざっている図形をまとめて移し、1 回の Ctrl+Z で全部戻る。現在レイヤは変わらず、選択も残る。
#[test]
fn two_clicks_move_the_chosen_shapes_and_one_undo_brings_them_back() {
    let mut h = plan();
    let before: Vec<_> = drawing(&h).iter().map(|(_, e)| e.layer).collect();
    select(&mut h, 0);
    select(&mut h, 1);
    open(&mut h);
    choose(&mut h, "建具");
    let door = layer(&h, "建具");
    assert!(drawing(&h).iter().all(|(_, e)| e.layer == door));
    assert_eq!(shown(&h), "選んだ図形: 建具");
    assert_eq!(current(&h), "0");
    // 現在レイヤを替えたつもりの人が気づけるように、移したことを 1 行で言う。
    let told = |h: &Harness<'_, CadApp>| {
        let lines = h.state().session.cmdline.history();
        let lines = lines.filter(|l| l.text.contains("へ移しました"));
        lines.map(|l| l.text.clone()).collect::<Vec<_>>()
    };
    let note = "2 個を「建具」へ移しました。現在レイヤは「0」のままです";
    assert_eq!(told(&h), [note]);
    assert_eq!(h.state().session.selection.len(), 2);

    // いまのレイヤを選び直しても、空の 1 手を積まない。
    let depth = undo_depth(&h);
    open(&mut h);
    choose(&mut h, "建具");
    assert_eq!(undo_depth(&h), depth);
    assert_eq!(told(&h), [note], "移していなければ言わない");

    ctrl(&mut h, egui::Key::Z);
    let after: Vec<_> = drawing(&h).iter().map(|(_, e)| e.layer).collect();
    assert_eq!(after, before);
}

/// LINE の途中で切り替えても続けて描け、確定した線は切り替えた先に入る。図形を選んだまま始めた
/// コマンドの途中でも、欄は現在レイヤのまま。
#[test]
fn the_layer_can_be_changed_while_drawing() {
    let mut h = plan();
    select(&mut h, 1);
    run(&mut h, "MOVE");
    assert_eq!(shown(&h), "現在レイヤ: 0");
    press(&mut h, egui::Key::Escape);

    run(&mut h, "LINE");
    click(&mut h, P1);
    hover(&mut h, P2);
    open(&mut h);
    choose(&mut h, "建具");
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    click(&mut h, P2);
    press(&mut h, egui::Key::Escape);
    let drawn = drawing(&h);
    assert_eq!(drawn.len(), 3, "一覧へのクリックで点は入らない");
    assert_eq!(drawn[2].1.layer, layer(&h, "建具"));
}

/// 開いている間の Esc と、外のクリックは、一覧を閉じるだけ。描いている途中の点は増えず、コマンドも続く。
#[test]
fn escape_and_a_click_outside_only_close_the_list() {
    let mut h = plan();
    run(&mut h, "LINE");
    click(&mut h, P1);
    for by_escape in [true, false] {
        open(&mut h);
        assert!(h.query_by_label("これから描くレイヤ").is_some(), "開いた");
        if by_escape {
            press(&mut h, egui::Key::Escape);
        } else {
            click(&mut h, P2);
        }
        assert!(h.query_by_label("これから描くレイヤ").is_none(), "閉じた");
        assert_eq!(h.state().session.active_command(), Some("LINE"));
        assert_eq!(drawing(&h).len(), 2);
    }
    // キーはコマンドラインに残っている。
    run(&mut h, "@30,0");
    press(&mut h, egui::Key::Escape);
    assert_eq!(drawing(&h).len(), 3);
}

/// 表示とロックは、一覧を開いたまま続けて切り替えられる。どちらも 1 手で戻せる。
#[test]
fn visibility_and_lock_can_be_flipped_one_after_another() {
    let mut h = plan();
    let door = layer(&h, "建具");
    open(&mut h);
    // 上から 0・壁・建具。
    let last = |h: &Harness<'_, CadApp>, role, label: Option<&str>| {
        let nodes = h.query_all_by_role(role);
        let nodes =
            nodes.filter(|n| label.is_none() || n.accesskit_node().label().as_deref() == label);
        nodes
            .map(|n| n.rect().center())
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .expect("一覧の行")
    };
    let check = last(&h, egui::accesskit::Role::CheckBox, None);
    click(&mut h, check);
    let lock = last(&h, egui::accesskit::Role::Button, Some("🔓"));
    click(&mut h, lock);
    let now = h.state().doc.layers().get(door).expect("建具").clone();
    assert!(!now.visible && now.locked);
    assert!(
        h.query_by_label("これから描くレイヤ").is_some(),
        "開いたまま"
    );
    press(&mut h, egui::Key::Escape);
    ctrl(&mut h, egui::Key::Z);
    ctrl(&mut h, egui::Key::Z);
    let now = h.state().doc.layers().get(door).expect("建具");
    assert!(now.visible && !now.locked);
}

/// 「現在に」で、選んだ図形のレイヤが現在レイヤになる。図形は動かない。
#[test]
fn the_button_makes_the_layer_of_the_chosen_shape_current() {
    let mut h = plan();
    let press_button = |h: &mut Harness<'_, CadApp>| {
        let at = h.get_by_label("現在に").rect().center();
        click(h, at);
    };
    press_button(&mut h);
    assert_eq!(current(&h), "0", "何も選んでいなければ押せない");
    select(&mut h, 1);
    press_button(&mut h);
    assert_eq!(current(&h), "壁");
    assert!(!h.state().doc.is_dirty());
    assert_eq!(h.state().session.selection.len(), 1);
}

/// ロックしたレイヤへ移すと、選択から外れることを言う（プロパティパネルから移したときと同じ）。
#[test]
fn moving_to_a_locked_layer_says_why_the_selection_is_gone() {
    let mut h = plan();
    let door = layer(&h, "建具");
    let lock = SetLayerProperties::new(door).locked(true);
    h.state_mut().doc.apply(Box::new(lock)).expect("ロック");
    select(&mut h, 0);
    open(&mut h);
    choose(&mut h, "建具");
    let lines = h.state().session.cmdline.history();
    let told: Vec<_> = lines.filter(|l| l.text.contains("へ移しました")).collect();
    assert_eq!(told.len(), 1, "2 回は言わない");
    assert!(told[0]
        .text
        .contains("ロック中のレイヤなので選択から外れます"));
    assert_eq!(shown(&h), "現在レイヤ: 0");
}

/// 欄はどのタブでも、狭い画面でも、全部見えていて押せる。レイヤが多くても、下のほうへ届く。
#[test]
fn the_box_is_reachable_on_every_tab_and_width() {
    for width in [1280.0, 800.0, 640.0] {
        let mut h = app_with_width(width);
        add_layers(&mut h);
        for tab in ["コンポーネント", "表示・ファイル", "ホーム"] {
            press_tab(&mut h, tab);
            let list = h.get_by_label("現在レイヤ: 0").rect();
            let button = h.get_by_label("現在に").rect();
            assert!(list.width() >= 90.0, "{width}: {list:?}");
            assert!(button.right() <= width, "{width}: {button:?}");
        }
        open(&mut h);
        choose(&mut h, "建具");
        assert_eq!(current(&h), "建具", "{width}");
    }
}

/// 図面を入れ替えたら、前の図面の選択のレイヤは出さない。
#[test]
fn a_new_drawing_starts_from_its_own_current_layer() {
    let mut h = plan();
    select(&mut h, 1);
    ctrl(&mut h, egui::Key::N);
    assert!(drawing(&h).is_empty(), "前提: 新しい図面");
    assert_eq!(shown(&h), "現在レイヤ: 0");
}
