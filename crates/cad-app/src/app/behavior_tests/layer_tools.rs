//! レイヤを図形から操作する（Issue #133、ADR-0071）。実際のクリックとキーで確かめる。

use cad_core::command::{AddEntities, AddLayer, MoveEntitiesToLayer, SetLayerProperties};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, EntityId, Geometry, LayerId};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::basic_keys::ctrl_z;
use super::context_menu::{button, choose, right_click};
use super::file_dialog::ctrl;
use super::redo_ids::run;
use super::{
    app, app_with_width, click, frame, hover, press, settle, type_text, CadApp, P1, SCREEN,
};
use crate::test_util::average_time;

/// `names` のレイヤを足し、レイヤごとに横の線を 1 本ずつ引く。レイヤ 0 の線が y = 50、そのあと 20 おき。
fn plan(h: &mut Harness<'_, CadApp>, names: &[&str]) {
    hover(h, P1);
    let doc = &mut h.state_mut().doc;
    for name in names {
        let add = AddLayer::new(*name, AciColor::RED);
        doc.apply(Box::new(add)).expect("レイヤ");
    }
    let layers: Vec<_> = doc.layers().iter().map(|(id, _)| id).collect();
    let mut y = 50.0;
    for layer in layers {
        let line = Line::new(Point2::new(100.0, y), Point2::new(200.0, y));
        let line = Entity::new(Geometry::Line(line), layer);
        doc.apply(Box::new(AddEntities::one("LINE", line)))
            .expect("線");
        y += 20.0;
    }
    settle(h);
}

fn flat() -> Harness<'static, CadApp> {
    let mut h = app();
    plan(&mut h, &["壁", "家具", "下書き"]);
    set(&mut h, "下書き", |p| p.visible(false));
    h
}

fn id(h: &Harness<'_, CadApp>, name: &str) -> LayerId {
    h.state().doc.layers().by_name(name).expect("ある")
}

fn set(
    h: &mut Harness<'_, CadApp>,
    name: &str,
    how: impl FnOnce(SetLayerProperties) -> SetLayerProperties,
) {
    let cmd = how(SetLayerProperties::new(id(h, name)));
    h.state_mut().doc.apply(Box::new(cmd)).expect("レイヤ");
    settle(h);
}

/// `name` の線の真ん中（画面）。
fn on(h: &Harness<'_, CadApp>, name: &str) -> egui::Pos2 {
    let layer = id(h, name);
    let mut entities = h.state().doc.entities().iter();
    let (_, entity) = entities.find(|(_, e)| e.layer == layer).expect("ある");
    let Geometry::Line(line) = &entity.geom else {
        panic!("線のはず");
    };
    let at = Point2::new(line.a.x + 40.0, line.a.y);
    h.state().viewport.model_to_screen(at)
}

fn click_on(h: &mut Harness<'_, CadApp>, name: &str) {
    let at = on(h, name);
    click(h, at);
}

fn shown(h: &Harness<'_, CadApp>) -> Vec<String> {
    let layers = h.state().doc.layers().iter();
    let shown = layers.filter(|(_, l)| l.visible);
    shown.map(|(_, l)| l.name.clone()).collect()
}

fn locked(h: &Harness<'_, CadApp>) -> Vec<String> {
    let layers = h.state().doc.layers().iter();
    let locked = layers.filter(|(_, l)| l.locked);
    locked.map(|(_, l)| l.name.clone()).collect()
}

fn current(h: &Harness<'_, CadApp>) -> String {
    let layers = h.state().doc.layers();
    layers.get(layers.current()).expect("ある").name.clone()
}

fn last_line(h: &Harness<'_, CadApp>) -> String {
    let history = h.state().session.cmdline.history();
    history.last().map(|l| l.text.clone()).unwrap_or_default()
}

fn selected(h: &Harness<'_, CadApp>) -> Vec<EntityId> {
    h.state().session.selection.to_vec()
}

/// 右クリックから 2 クリックで絞れて、2 クリックで戻る。元から隠れていたレイヤは隠れたまま。絞っている間は、
/// 描いた線が見えるレイヤが現在レイヤになる。
#[test]
fn two_clicks_isolate_a_layer_and_two_more_bring_the_rest_back() {
    let mut h = flat();
    let at = on(&h, "壁");
    right_click(&mut h, at);
    choose(&mut h, "このレイヤだけ表示");
    assert_eq!(shown(&h), ["壁"]);
    assert_eq!(current(&h), "壁");
    assert!(last_line(&h).starts_with("レイヤ「壁」だけを表示しています。現在レイヤは「壁」"));

    right_click(&mut h, P1);
    choose(&mut h, "レイヤの表示を戻す");
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
    assert_eq!(current(&h), "0");
}

/// `LAYISO` は、選んでからでも、打ってからでもよい。もう一度打つと戻る。どれも `Ctrl+Z` 1 回で戻り、
/// 戻した後は、また絞れる。
#[test]
fn typing_layiso_again_restores_and_undo_follows() {
    let mut h = flat();
    run(&mut h, "LAYISO");
    click_on(&mut h, "壁");
    click_on(&mut h, "家具");
    press(&mut h, egui::Key::Enter);
    assert_eq!(shown(&h), ["壁", "家具"]);
    assert_eq!(current(&h), "壁");
    run(&mut h, "LAYISO");
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
    assert_eq!(current(&h), "0");
    assert_eq!(h.state().session.active_command(), None, "選ばせない");

    // 戻したのを取り消すと、絞った状態。もう 1 回で、絞る前。
    ctrl_z(&mut h);
    assert_eq!((shown(&h).len(), current(&h).as_str()), (2, "壁"));
    ctrl_z(&mut h);
    assert_eq!((shown(&h).len(), current(&h).as_str()), (3, "0"));
    // 絞っていないので、次の LAYISO は、また絞る。
    press(&mut h, egui::Key::Escape);
    click_on(&mut h, "家具");
    run(&mut h, "LAYISO");
    assert_eq!(shown(&h), ["家具"]);
    ctrl_z(&mut h);
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
    ctrl(&mut h, egui::Key::Y);
    assert_eq!((shown(&h).len(), current(&h).as_str()), (1, "家具"));
    run(&mut h, "LAYISO");
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
}

/// 絞っている間にさらに絞っても、戻る先は最初の表示。間に表示したレイヤは、そのまま。
#[test]
fn narrowing_twice_still_returns_to_the_first_view() {
    let mut h = flat();
    for name in ["壁", "家具"] {
        click_on(&mut h, name);
    }
    run(&mut h, "LAYISO");
    press(&mut h, egui::Key::Escape);
    let at = on(&h, "家具");
    right_click(&mut h, at);
    choose(&mut h, "このレイヤだけ表示");
    assert_eq!(shown(&h), ["家具"]);
    set(&mut h, "下書き", |p| p.visible(true));
    run(&mut h, "LAYISO");
    assert_eq!(shown(&h), ["0", "壁", "家具", "下書き"]);
    assert_eq!(current(&h), "0");
}

/// `LAYOFF` は続けて何枚でも。`U` で 1 枚ずつ戻る。現在レイヤは断る。
#[test]
fn layoff_hides_one_after_another() {
    let mut h = flat();
    run(&mut h, "LO");
    click_on(&mut h, "壁");
    click_on(&mut h, "家具");
    assert_eq!(shown(&h), ["0"]);
    assert_eq!(last_line(&h), "レイヤ「家具」を隠しました");
    run(&mut h, "U");
    assert_eq!(shown(&h), ["0", "家具"]);
    let depth = h.state().doc.history().len();
    click_on(&mut h, "0");
    assert_eq!(shown(&h), ["0", "家具"], "現在レイヤは隠さない");
    assert!(last_line(&h).starts_with("「0」は現在レイヤなので隠せません"));
    assert_eq!(h.state().doc.history().len(), depth);
    assert_eq!(h.state().session.active_command(), Some("LAYOFF"));
    press(&mut h, egui::Key::Enter);
    ctrl_z(&mut h);
    assert_eq!(shown(&h), ["0", "壁", "家具"]);

    // 選んであれば、すぐ。現在レイヤの図形が混ざっていれば、残したと言う。隠れた図形は選択から外れる。
    click_on(&mut h, "0");
    click_on(&mut h, "壁");
    run(&mut h, "LO");
    assert_eq!(shown(&h), ["0", "家具"]);
    assert_eq!(
        last_line(&h),
        "レイヤ「壁」を隠しました。現在レイヤ「0」は残しました"
    );
    assert_eq!(selected(&h).len(), 1);
    assert_eq!(h.state().session.active_command(), None);
}

/// 隠したのを取り消し、そのレイヤを現在レイヤにしてからやり直しても、隠れた現在レイヤは残らない。
#[test]
fn redoing_never_leaves_the_current_layer_hidden() {
    let mut h = flat();
    click_on(&mut h, "壁");
    run(&mut h, "LO");
    ctrl_z(&mut h);
    press(&mut h, egui::Key::Escape);
    click_on(&mut h, "壁");
    run(&mut h, "LMC");
    assert_eq!(current(&h), "壁");
    ctrl(&mut h, egui::Key::Y);
    assert_eq!(shown(&h), ["0", "家具"]);
    assert_eq!(current(&h), "0");
    assert_eq!(last_line(&h), "現在レイヤが隠れたので、「0」に替えました");
}

/// 100 枚あっても、名前を探さずに、指した図形のレイヤを現在レイヤにできる。取り消しの手は増えない。
#[test]
fn pointing_at_a_shape_makes_its_layer_current_among_a_hundred() {
    let mut h = app();
    let names: Vec<String> = (1..100).map(|n| format!("L{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    plan(&mut h, &names);
    let depth = h.state().doc.history().len();
    run(&mut h, "LAYMCUR");
    click_on(&mut h, "L007");
    assert_eq!(current(&h), "L007");
    assert_eq!(last_line(&h), "現在レイヤを「L007」にしました");
    let at = on(&h, "L004");
    right_click(&mut h, at);
    choose(&mut h, "現在レイヤにする");
    assert_eq!(current(&h), "L004");
    assert_eq!(h.state().doc.history().len(), depth);
}

/// ロックすると選べなくなり、`LAYULK` だけは、その図形を指して外せる。
#[test]
fn a_locked_shape_can_be_pointed_at_only_to_unlock_it() {
    let mut h = flat();
    let at = on(&h, "壁");
    right_click(&mut h, at);
    choose(&mut h, "このレイヤをロック");
    assert_eq!(locked(&h), ["壁"]);
    assert_eq!(selected(&h), [], "選べない図形は、選択に残さない");
    click_on(&mut h, "壁");
    assert_eq!(selected(&h), []);

    run(&mut h, "LAYULK");
    click_on(&mut h, "家具");
    assert_eq!(last_line(&h), "図形の上をクリックしてください");
    click_on(&mut h, "壁");
    assert_eq!(locked(&h), [""; 0]);
    press(&mut h, egui::Key::Enter);
    run(&mut h, "LAYULK");
    assert_eq!(h.state().session.active_command(), None, "外すものが無い");
    click_on(&mut h, "壁");
    assert_eq!(selected(&h).len(), 1);
}

/// 部品を指すと、部品の置かれたレイヤが対象になる。中身のレイヤではない。乗せたときと、隠した後に名前が出る。
#[test]
fn pointing_at_a_component_means_the_layer_it_is_placed_on() {
    let mut h = flat();
    click_on(&mut h, "壁");
    let made = id(&h, "家具");
    for text in ["B", "100,70", "棚"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    // 中身は壁のまま、部品だけを家具へ。
    let part = h.state().doc.entities().iter().last().expect("部品").0;
    let shift = MoveEntitiesToLayer::new(vec![part], made);
    h.state_mut().doc.apply(Box::new(shift)).expect("移せる");
    settle(&mut h);
    let part = h.state().doc.entities().iter().last().expect("部品").1;
    assert!(matches!(part.geom, Geometry::Instance(_)));
    assert_eq!(part.layer, made, "前提: 家具に置いた");
    let at = Point2::new(140.0, 70.0);
    let at = h.state().viewport.model_to_screen(at);
    run(&mut h, "LO");
    hover(&mut h, at);
    let note = h.state().hover.note().map(str::to_owned);
    assert_eq!(note.as_deref(), Some("レイヤ「家具」"));
    click(&mut h, at);
    assert_eq!(shown(&h), ["0", "壁"]);
    assert_eq!(last_line(&h), "レイヤ「家具」を隠しました");
}

/// コンポーネントの編集中は、指した中身の図形のレイヤが対象。
#[test]
fn while_editing_a_component_the_contents_are_what_you_point_at() {
    let mut h = flat();
    for name in ["壁", "家具"] {
        click_on(&mut h, name);
    }
    for text in ["B", "100,70", "棚"] {
        run(&mut h, text);
    }
    run(&mut h, "BE");
    if h.state().session.editing().is_none() {
        let at = h.state().viewport.model_to_screen(Point2::new(140.0, 70.0));
        click(&mut h, at);
    }
    assert!(h.state().session.editing().is_some(), "前提");
    run(&mut h, "LO");
    click_on(&mut h, "壁");
    assert_eq!(shown(&h), ["0", "家具"]);
    press(&mut h, egui::Key::Enter);
    run(&mut h, "LAYON");
    assert_eq!(shown(&h).len(), 4);
}

/// `LAYON` は、描きかけを中断しない（一覧の下のボタンから）。隠れたものが無ければ、履歴に何も積まない。
#[test]
fn showing_everything_does_not_interrupt_drawing() {
    let mut h = flat();
    run(&mut h, "L");
    run(&mut h, "0,0");
    let at = h.get_by_label("現在レイヤ: 0").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("すべて表示").rect().center();
    click(&mut h, at);
    assert_eq!(shown(&h).len(), 4);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
    press(&mut h, egui::Key::Escape);
    let depth = h.state().doc.history().len();
    run(&mut h, "LAYON");
    assert_eq!(last_line(&h), "隠れているレイヤはありません");
    assert_eq!(h.state().doc.history().len(), depth);
}

/// 一覧の下のボタン。選んでいれば、その図形にすぐ効く。選んでいなければ、指してもらう。
#[test]
fn the_buttons_under_the_layer_list_work_on_shapes() {
    let mut h = flat();
    click_on(&mut h, "壁");
    let at = h.get_by_label("選んだ図形: 壁").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("これだけ表示").rect().center();
    click(&mut h, at);
    assert_eq!(shown(&h), ["壁"]);
    press(&mut h, egui::Key::Escape);
    let at = h.get_by_label("現在レイヤ: 壁").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("絞る前に戻す").rect().center();
    click(&mut h, at);
    assert_eq!(shown(&h), ["0", "壁", "家具"]);

    let at = h.get_by_label("現在レイヤ: 0").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("隠す").rect().center();
    click(&mut h, at);
    assert_eq!(h.state().session.active_command(), Some("LAYOFF"));
    click_on(&mut h, "家具");
    assert_eq!(shown(&h), ["0", "壁"]);
}

/// レイヤが 100 枚あっても、低い画面で、一覧の下のボタンに手が届く。
#[test]
fn the_buttons_stay_on_screen_with_a_hundred_layers() {
    let mut h = app();
    let names: Vec<String> = (1..100).map(|n| format!("L{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    plan(&mut h, &names);
    h.set_size(egui::vec2(800.0, 600.0));
    settle(&mut h);
    let at = h.get_by_label("現在レイヤ: 0").rect().center();
    click(&mut h, at);
    for label in ["これだけ表示", "ロックを外す", "絞る前に戻す"] {
        let rect = h.get_by_label(label).rect();
        assert!(
            rect.bottom() <= 600.0 && rect.right() <= 800.0,
            "{label}: {rect:?}"
        );
    }
}

/// 隠れている枚数がステータスバーに出て、押すと戻せる。`Esc` はメニューだけを閉じる。
#[test]
fn the_status_bar_counts_hidden_layers_and_brings_them_back() {
    let mut h = flat();
    let label = "レイヤ 0（1 枚を非表示）";
    click_on(&mut h, "壁");
    let at = h.get_by_label(label).rect().center();
    click(&mut h, at);
    assert!(h.query_by_label("絞る前の表示に戻す").is_none());
    press(&mut h, egui::Key::Escape);
    // 出てくるのは、右クリックのメニューと同じ名前。
    assert!(h.query_by_label("レイヤをすべて表示").is_none(), "閉じた");
    assert_eq!(selected(&h).len(), 1, "選択は残る");

    run(&mut h, "LAYISO");
    let at = h.get_by_label("レイヤ 壁（3 枚を非表示）").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("絞る前の表示に戻す").rect().center();
    click(&mut h, at);
    assert_eq!(shown(&h).len(), 3);
    let at = h.get_by_label(label).rect().center();
    click(&mut h, at);
    let at = h.get_by_label("レイヤをすべて表示").rect().center();
    click(&mut h, at);
    assert_eq!(shown(&h).len(), 4);
    assert!(h.query_by_label("レイヤ 0").is_some());
}

/// 幅が足りなければ枚数を省き、選択の数は押し出さない。枚数を書けない 800px でも、押せば戻せる。
#[test]
fn the_hidden_count_never_pushes_the_selection_out() {
    for (width, label) in [
        (1280.0, "レイヤ 0（1 枚を非表示）"),
        (1040.0, "レイヤ 0（1 枚を非表示）"),
        (900.0, "レイヤ 0（1 枚を非表示）"),
        (800.0, "レイヤ 0"),
    ] {
        let mut h = app_with_width(width);
        plan(&mut h, &["壁"]);
        set(&mut h, "壁", |p| p.visible(false));
        let selection = h.get_by_label("選択 0").rect();
        assert!(selection.right() <= width, "幅 {width}: {selection:?}");
        let at = h.get_by_label(label).rect().center();
        click(&mut h, at);
        let at = h.get_by_label("レイヤをすべて表示").rect().center();
        click(&mut h, at);
        assert_eq!(shown(&h).len(), 2, "幅 {width}");
    }
}

/// レイヤパネルの、名前の絞り込みの欄。
fn filter_field(h: &mut Harness<'_, CadApp>) {
    if !h.state().layer_panel.is_open() {
        h.state_mut().layer_panel.toggle();
        settle(h);
    }
    let row = h.get_by_label("絞り込み:").rect();
    click(h, egui::pos2(row.right() + 40.0, row.center().y));
}

fn many() -> Harness<'static, CadApp> {
    let mut h = app();
    let names = [
        "1F カベ",
        "2F カベ",
        "1F 家具",
        "2F 家具",
        "ﾏﾄﾞ",
        "寸法",
        "文字",
        "下書き",
    ];
    plan(&mut h, &names);
    h
}

/// レイヤの行（現在レイヤの丸）の数。
fn rows(h: &Harness<'_, CadApp>) -> usize {
    h.query_all_by_role(egui::accesskit::Role::RadioButton)
        .count()
}

/// かな・全角半角を区別せずに絞れる。欄の中の `Delete` と `Ctrl+Z` は図面に効かない。
#[test]
fn the_filter_narrows_the_rows_and_keeps_its_keys_to_itself() {
    let mut h = many();
    click_on(&mut h, "1F カベ");
    let before = h.state().doc.revision();
    filter_field(&mut h);
    assert_eq!(rows(&h), 9);
    type_text(&mut h, "かべ");
    assert_eq!(rows(&h), 2);
    assert!(h.query_by_label("2 / 9 枚").is_some());
    press(&mut h, egui::Key::Delete);
    ctrl_z(&mut h);
    assert_eq!(h.state().doc.revision(), before);
    assert_eq!(selected(&h).len(), 1);

    // 欄の中の Ctrl+Z で、打った文字だけが消えている。
    type_text(&mut h, "かべ");
    let at = h.get_by_label("×").rect().center();
    // パネルの見出しの × と取り違えない。
    let field = h.get_by_label("絞り込み:").rect();
    assert!((at.y - field.center().y).abs() < 4.0);
    click(&mut h, at);
    assert_eq!(rows(&h), 9);
    filter_field(&mut h);
    type_text(&mut h, "まど");
    assert_eq!(rows(&h), 1);
    type_text(&mut h, "ない名前");
    assert!(h.query_by_label("当てはまるレイヤはありません").is_some());
}

/// 足したレイヤが、絞り込みで隠れない。レイヤが少なければ、欄は出ない。
#[test]
fn a_new_layer_is_never_hidden_by_the_filter() {
    let mut h = many();
    filter_field(&mut h);
    type_text(&mut h, "かべ");
    let row = h.get_by_label("新規:").rect();
    click(&mut h, egui::pos2(row.right() + 40.0, row.center().y));
    type_text(&mut h, "配管");
    let at = h.get_by_label("追加").rect().center();
    click(&mut h, at);
    assert_eq!(rows(&h), 10);

    let mut h = flat();
    h.state_mut().layer_panel.toggle();
    settle(&mut h);
    assert!(h.query_by_label("絞り込み:").is_none());
}

/// 行の右クリックから、そのレイヤだけの表示と、図形の全選択。`Esc` はメニューだけを閉じる。
#[test]
fn the_row_menu_isolates_a_layer_and_selects_its_shapes() {
    let mut h = flat();
    h.state_mut().layer_panel.toggle();
    settle(&mut h);
    click_on(&mut h, "0");
    let open = |h: &mut Harness<'_, CadApp>, name: &str| {
        // 選択があると、移す先のボタンにも同じ名前が出る。上にあるほうが行。
        let named = h.query_all_by_label(name).map(|n| n.rect().center());
        let at = named.min_by(|a, b| a.y.total_cmp(&b.y)).expect("ある");
        frame(
            h,
            [
                egui::Event::PointerMoved(at),
                button(at, egui::PointerButton::Secondary, true),
            ],
        );
        frame(h, [button(at, egui::PointerButton::Secondary, false)]);
        settle(h);
    };
    let pick = |h: &mut Harness<'_, CadApp>, text: &str| {
        let at = h.get_by_label(text).rect().center();
        click(h, at);
    };
    let all = "このレイヤの図形をすべて選ぶ";
    open(&mut h, "家具");
    press(&mut h, egui::Key::Escape);
    assert!(h.query_by_label(all).is_none(), "閉じた");
    assert_eq!(selected(&h).len(), 1, "選択は残る");

    open(&mut h, "家具");
    pick(&mut h, all);
    let chosen = selected(&h);
    let layers: Vec<_> = chosen
        .iter()
        .map(|id| h.state().doc.entities().get(*id).expect("ある").layer)
        .collect();
    assert_eq!(layers, [id(&h, "家具")]);

    // 隠れているレイヤも、これで出せる。戻すと、また隠れる。
    open(&mut h, "下書き");
    pick(&mut h, "このレイヤだけ表示");
    assert_eq!(shown(&h), ["下書き"]);
    assert_eq!(current(&h), "下書き");
    assert_eq!(selected(&h), [], "隠れた図形は選択から外れる");
    // 行のメニューからも戻せる。メニューは、押した名前に重ならない。
    let named = h.query_all_by_label("下書き").map(|n| n.rect());
    let name = named
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("ある");
    open(&mut h, "下書き");
    let row = h.get_by_label("このレイヤだけ表示").rect();
    assert!(!row.intersects(name), "{row:?} / {name:?}");
    pick(&mut h, "レイヤの表示を戻す");
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
    assert_eq!(current(&h), "0");
    open(&mut h, "下書き");
    assert!(h.query_by_label("レイヤの表示を戻す").is_none());
}

/// メニューは、いちばん長い状態でも、低い画面に収まる。
#[test]
fn the_menu_fits_on_a_low_screen() {
    let mut h = flat();
    h.set_size(egui::vec2(SCREEN.x, 720.0));
    settle(&mut h);
    let at = on(&h, "壁");
    right_click(&mut h, at);
    for label in ["元に戻す Ctrl+Z", "プロパティ Ctrl+1"] {
        let node = h.get_by_label(label);
        assert!(!node.accesskit_node().is_disabled());
        let rect = node.rect();
        assert!(rect.top() >= 0.0 && rect.bottom() <= 720.0, "{rect:?}");
    }
}

/// レイヤ 100 枚の絞り込みと一覧。1 回が、60 fps の 1 コマの半分に収まる。
#[test]
fn a_hundred_layers_are_listed_quickly() {
    let mut h = app();
    let names: Vec<String> = (1..100).map(|n| format!("設備ﾊﾟｲﾌﾟ-{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    plan(&mut h, &names);
    let filter = average_time(50, || {
        let filter = crate::name_filter::NameFilter::new("ぱいぷ 09");
        let layers = h.state().doc.layers().iter();
        assert_eq!(layers.filter(|(_, l)| filter.matches(&l.name)).count(), 11);
    });
    let closed = average_time(20, || h.run_steps(1));
    filter_field(&mut h);
    let open = average_time(20, || h.run_steps(1));
    println!("絞り込み {filter:?} / 1 コマ 閉 {closed:?} 開 {open:?}");
    let limit = std::time::Duration::from_millis(if cfg!(debug_assertions) { 80 } else { 8 });
    assert!(filter < limit / 8, "{filter:?}");
    assert!(open.saturating_sub(closed) < limit, "{closed:?} → {open:?}");
}

fn lock(h: &mut Harness<'_, CadApp>, name: &str) {
    set(h, name, |p| p.locked(true));
}

fn note(h: &Harness<'_, CadApp>) -> Option<String> {
    h.state().hover.note().map(str::to_owned)
}

/// ロックしたレイヤの図形も、隠す・現在レイヤにする・絞るときは指せる。選んだままにはならない。
#[test]
fn a_locked_layer_can_be_hidden_isolated_and_made_current_by_pointing() {
    let mut h = flat();
    lock(&mut h, "壁");
    run(&mut h, "LO");
    click_on(&mut h, "壁");
    assert_eq!(shown(&h), ["0", "家具"]);
    press(&mut h, egui::Key::Enter);
    ctrl_z(&mut h);

    run(&mut h, "LMC");
    click_on(&mut h, "壁");
    assert_eq!(current(&h), "壁");
    let warned = "現在レイヤを「壁」にしました。ロックしているので、描いた図形は選べません";
    assert_eq!(last_line(&h), warned);

    run(&mut h, "LAYISO");
    let at = on(&h, "壁");
    hover(&mut h, at);
    assert_eq!(note(&h).as_deref(), Some("レイヤ「壁」"));
    click(&mut h, at);
    click_on(&mut h, "家具");
    // 1 手戻っても、残りの手で選んだロック中の図形は残る。
    run(&mut h, "U");
    assert_eq!(selected(&h).len(), 1);
    press(&mut h, egui::Key::Enter);
    assert_eq!(shown(&h), ["壁"]);
    assert_eq!(selected(&h), []);
    // ほかのコマンドの選択待ちでは、今までどおり選べない。
    run(&mut h, "E");
    click_on(&mut h, "壁");
    assert_eq!(selected(&h), []);
}

/// ロックした図形に、ふつうの図形が重なっていれば、ふつうの図形を指す。
#[test]
fn an_unlocked_shape_wins_over_a_locked_one_under_it() {
    let mut h = flat();
    let under = id(&h, "壁");
    let line = Line::new(Point2::new(100.0, 90.0), Point2::new(200.0, 90.0));
    let line = Entity::new(Geometry::Line(line), under);
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(AddEntities::one("LINE", line)))
        .expect("線");
    lock(&mut h, "壁");
    run(&mut h, "LO");
    click_on(&mut h, "家具");
    assert_eq!(shown(&h), ["0", "壁"]);
}

/// ロックした図形の上の右クリックでは、レイヤの行だけが、そのレイヤに効く。
#[test]
fn the_menu_on_a_locked_shape_offers_only_the_layer_rows() {
    let mut h = flat();
    lock(&mut h, "壁");
    click_on(&mut h, "家具");
    let at = on(&h, "壁");
    right_click(&mut h, at);
    assert_eq!(
        selected(&h).len(),
        1,
        "選んであるものは、近くの下図で外れない"
    );
    // 指した下図のほうが消えると思わせない（Issue #155）。
    assert!(h.query_by_label("このレイヤを隠す").is_none());
    choose(&mut h, "選んだ図形のレイヤを隠す");
    assert_eq!(shown(&h), ["0", "壁"], "効くのは選んだ図形のレイヤ");
    ctrl_z(&mut h);
    press(&mut h, egui::Key::Escape);
    click_on(&mut h, "家具");
    let chosen = on(&h, "家具");
    for (at, label) in [
        (chosen, "このレイヤをロック"),
        (P1, "選んだ図形のレイヤをロック"),
    ] {
        right_click(&mut h, at);
        assert!(h.query_by_label(label).is_some(), "{label}");
        press(&mut h, egui::Key::Escape);
    }
    press(&mut h, egui::Key::Escape);

    // 何も選んでいなければ、ロックした図形のレイヤに効く。
    right_click(&mut h, at);
    assert_eq!(selected(&h), []);
    let erase = h.get_by_label("消す Delete");
    assert!(erase.accesskit_node().is_disabled());
    choose(&mut h, "このレイヤを隠す");
    assert_eq!(shown(&h), ["0", "家具"]);
    assert_eq!(last_line(&h), "レイヤ「壁」を隠しました");
    ctrl_z(&mut h);

    for (label, expected) in [
        ("このレイヤだけ表示", vec!["壁"]),
        ("レイヤの表示を戻す", vec!["0", "壁", "家具"]),
    ] {
        right_click(&mut h, at);
        choose(&mut h, label);
        assert_eq!(shown(&h), expected);
    }
    right_click(&mut h, at);
    choose(&mut h, "現在レイヤにする");
    assert_eq!(current(&h), "壁");
    right_click(&mut h, at);
    choose(&mut h, "このレイヤのロックを外す");
    assert_eq!(locked(&h), [""; 0]);
    // 次に何も無い所で開いたメニューには、残っていない。
    right_click(&mut h, P1);
    let hide = h.get_by_label("このレイヤを隠す");
    assert!(hide.accesskit_node().is_disabled());
}

/// 何枚ものレイヤに効くときは、押す前に枚数が分かる。
#[test]
fn the_menu_says_how_many_layers_it_will_change() {
    let mut h = flat();
    for name in ["壁", "家具"] {
        click_on(&mut h, name);
    }
    run(&mut h, "G");
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Escape);
    let at = on(&h, "壁");
    right_click(&mut h, at);
    choose(&mut h, "選んだ図形のレイヤ（2 枚）を隠す");
    assert_eq!(shown(&h), ["0"]);
}

/// 絞った直後に空の `Enter` を押しても、絞りは解けない。
#[test]
fn an_empty_enter_does_not_undo_the_isolation() {
    let mut h = flat();
    run(&mut h, "LAYON");
    set(&mut h, "下書き", |p| p.visible(false));
    click_on(&mut h, "壁");
    run(&mut h, "LAYISO");
    press(&mut h, egui::Key::Escape);
    let last = h.state().session.cmdline.last_command().map(str::to_owned);
    assert_eq!(last.as_deref(), Some("LAYON"), "その前のコマンドのまま");

    let mut h = flat();
    click_on(&mut h, "壁");
    run(&mut h, "LAYISO");
    press(&mut h, egui::Key::Enter);
    assert_eq!(shown(&h), ["壁"]);
    run(&mut h, "LAYISO");
    press(&mut h, egui::Key::Enter);
    assert_eq!(shown(&h), ["0", "壁", "家具"]);
}

/// ステータスバーのメニューから、隠れているレイヤを 1 枚だけ出せる。多ければ 12 枚まで並べる。
#[test]
fn one_hidden_layer_can_be_shown_from_the_status_bar() {
    let mut h = app();
    let names: Vec<String> = (1..20).map(|n| format!("L{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    plan(&mut h, &names);
    click_on(&mut h, "0");
    run(&mut h, "LAYISO");
    let at = h.get_by_label("レイヤ 0（19 枚を非表示）").rect().center();
    click(&mut h, at);
    let row = h.get_by_label("L003").rect();
    assert!(row.bottom() <= SCREEN.y, "{row:?}");
    click(&mut h, row.center());
    assert_eq!(shown(&h), ["0", "L003"]);
    assert_eq!(last_line(&h), "レイヤ「L003」を表示しました");

    // 一覧に収まらないレイヤも、スクロールして押せる（Issue #155）。
    let at = h.get_by_label("レイヤ 0（18 枚を非表示）").rect().center();
    click(&mut h, at);
    let at = h.get_by_label("L002").rect().center();
    scroll_down(&mut h, at);
    let row = h.get_by_label("L019").rect();
    assert!(row.bottom() <= SCREEN.y, "{row:?}");
    click(&mut h, row.center());
    assert_eq!(shown(&h), ["0", "L003", "L019"]);
}

/// `at` の上で、下の端までホイールを回す。
fn scroll_down(h: &mut Harness<'_, CadApp>, at: egui::Pos2) {
    hover(h, at);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    frame(h, [wheel]);
    h.run_steps(20);
}

/// レイヤが多くても、パネルの「新規」と「移動」の行はいつも見えている。一覧だけが動く（Issue #155）。
#[test]
fn the_add_and_move_rows_stay_while_the_layer_list_scrolls() {
    let mut h = app();
    let names: Vec<String> = (1..80).map(|n| format!("L{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    plan(&mut h, &names);
    click_on(&mut h, "0");
    for others in [&[][..], &["COMPONENTS", "PROPERTIES"][..]] {
        for name in ["LAYER"].iter().filter(|_| others.is_empty()).chain(others) {
            run(&mut h, name);
        }
        settle(&mut h);
        let (_, body) = (h.state().side)
            .drawn(crate::side_column::Part::Layers)
            .expect("開いている");
        let rows = |h: &Harness<'_, CadApp>| {
            ["新規:", "絞り込み:", "選択中の 1 個を移動:"].map(|label| h.get_by_label(label).rect())
        };
        let before = rows(&h);
        for row in before {
            assert!(body.contains_rect(row), "{body:?} {row:?}");
        }
        let in_list = |h: &Harness<'_, CadApp>, name: &str| {
            let mut found = h.query_all_by_label(name).map(|n| n.rect());
            found.next().expect("行がある")
        };
        assert!(in_list(&h, "L079").top() > before[2].bottom());
        scroll_down(&mut h, before[1].center_bottom() + egui::vec2(0.0, 20.0));
        assert_eq!(rows(&h), before, "上下の行は動かない");
        let last = in_list(&h, "L079");
        assert!(last.bottom() <= before[2].top(), "{last:?} {before:?}");
    }
}

/// グループの一部だけがロックか非表示だと、消した・切り取った後に、残した数を言う（Issue #155）。
#[test]
fn erasing_part_of_a_group_tells_what_was_kept() {
    use crate::cmdline::keys::DrawingKey;
    let ways = [
        (Some(DrawingKey::Erase), "消しました"),
        (Some(DrawingKey::Cut), "切り取りました"),
        (None, "消しました"),
    ];
    let kept = [
        (&["壁"][..], &[][..], "ロックしたレイヤの 1 個"),
        (&[], &["壁"], "隠れているレイヤの 1 個"),
        (&["壁"], &["0"], "ロックしたレイヤ・隠れているレイヤの 2 個"),
    ];
    let all = ways
        .iter()
        .flat_map(|way| kept.iter().map(move |k| (way, k)));
    for ((key, done), (locked, hidden, whose)) in all {
        let mut h = flat();
        for name in ["0", "壁", "家具"]
            .iter()
            .filter(|n| hidden.contains(&"0") || **n != "0")
        {
            click_on(&mut h, name);
        }
        run(&mut h, "G");
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Escape);
        for name in *locked {
            lock(&mut h, name);
        }
        for name in *hidden {
            set(&mut h, name, |p| p.visible(false));
        }
        click_on(&mut h, "家具");
        if let Some(key) = key {
            let app = h.state_mut();
            app.session.handle_drawing_key(*key, &mut app.doc);
            settle(&mut h);
        } else {
            run(&mut h, "E");
        }
        let note = format!("1 個のオブジェクトを{done}。{whose}は残しました");
        assert_eq!(last_line(&h), note, "{key:?}");
        let lines = h.state().session.cmdline.history();
        let told = lines
            .filter(|l| l.text.contains("個のオブジェクトを"))
            .count();
        assert_eq!(told, 1, "2 回は言わない");
    }
}
