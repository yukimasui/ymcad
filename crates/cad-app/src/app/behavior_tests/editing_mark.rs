//! コンポーネントの編集中であることが、ステータスバーでずっと分かること（Issue #140）。
//!
//! 幅を実機に合わせるため、日本語フォントを入れたアプリ（[`app_with_width`]）で確かめる。

use cad_core::command::{AddEntities, DefineComponent};
use cad_core::component::Placement;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, Instance, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::lines_of;
use super::redo_ids::{enter_edit, errors, run};
use super::{app_with_width, click, hover, press, settle, CadApp, LineKind, P1, P2, SCREEN};

/// 配置の線の上の点。
const ON_DOOR: Point2 = Point2 { x: 110.0, y: 100.0 };

/// `name` という名前のコンポーネント（線 1 本）を 1 つ置いた、幅 `width` のアプリ。
fn app_with_component(width: f32, name: &str) -> Harness<'static, CadApp> {
    let mut h = app_with_width(width);
    let app = h.state_mut();
    let line = Line::new(Point2::ORIGIN, Point2::new(30.0, 0.0));
    let part = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, vec![part]);
    app.doc.apply(Box::new(define)).expect("作れる");
    let def = app.doc.definitions().by_name(name).expect("作った");
    let instance = Instance::new(def, Placement::at(Point2::new(100.0, 100.0)));
    let placed = Entity::new(Geometry::Instance(instance), LayerId::ZERO);
    app.doc
        .apply(Box::new(AddEntities::one("TEST", placed)))
        .expect("置ける");
    settle(&mut h);
    hover(&mut h, P1);
    h
}

fn rect(h: &Harness<'_, CadApp>, label: &str) -> Option<egui::Rect> {
    h.query_by_label(label).map(|n| n.rect())
}

/// 横の位置。縦は、履歴の行が増えるとステータスバーごと上がるので比べない。
fn across(h: &Harness<'_, CadApp>, label: &str) -> Option<egui::Rangef> {
    rect(h, label).map(|r| r.x_range())
}

/// いつも出ている部品と項目の横の位置。
fn fixed_items(h: &Harness<'_, CadApp>, labels: &[&str]) -> Vec<egui::Rangef> {
    let place = |l: &&str| across(h, l).unwrap_or_else(|| panic!("{l} が出ている"));
    labels.iter().map(place).collect()
}

/// 広いウィンドウでは、名前つきで出し続ける。コマンドの実行中も「実行中」と並ぶ。
#[test]
fn the_status_bar_says_which_component_is_being_edited() {
    let mut h = app_with_component(SCREEN.x, "扉");
    let toggles = ["OSNAP", "ortho", "polar", "DYN", "HINT"];
    let before = fixed_items(&h, &toggles);
    const EDITING: &str = "「扉」を編集中";
    assert!(rect(&h, EDITING).is_none(), "前提: まだ編集していない");

    enter_edit(&mut h, ON_DOOR);
    let mark = across(&h, EDITING).expect("編集中と出る");
    assert_eq!(fixed_items(&h, &toggles), before, "切り替え部品は動かない");
    assert!(rect(&h, "選択 0").is_some(), "レイヤと選択も残る");

    // 描いている間も、同じ所に出ている。
    run(&mut h, "L");
    click(&mut h, P1);
    let running = across(&h, "実行中").expect("実行中も出る");
    assert!(running.max < mark.min);
    assert_eq!(across(&h, EDITING), Some(mark), "動かない");
    click(&mut h, P2);
    press(&mut h, egui::Key::Enter);
    assert_eq!(across(&h, EDITING), Some(mark));

    // 乗せると終え方が出る。クリックで終わり、消える。
    let mark = rect(&h, EDITING).expect("出ている").center();
    hover(&mut h, mark);
    let cursor = h.output().platform_output.cursor_icon;
    assert_eq!(cursor, egui::CursorIcon::PointingHand);
    h.run_steps(8);
    assert!(
        h.query_by_label_contains("ENDCOMP（BC）で終える").is_some(),
        "ツールチップ"
    );
    click(&mut h, mark);
    assert!(h.state().session.editing().is_none());
    assert!(rect(&h, EDITING).is_none());
    let input = lines_of(&h, LineKind::Input);
    assert_eq!(input.last().map(String::as_str), Some("> ENDCOMP"));

    // 書き戻しを取り消すと編集の続きに戻り、編集に入る前まで戻すと消える。
    run(&mut h, "U");
    assert!(rect(&h, EDITING).is_some(), "編集の続き");
    run(&mut h, "U"); // 線
    assert!(rect(&h, EDITING).is_some());
    run(&mut h, "U"); // 編集に入ったこと
    assert!(rect(&h, EDITING).is_none(), "編集の前");
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 編集中に `END` を打っても、編集は終わらない（Issue #117）。候補から自分で選べば終わる。
#[test]
fn the_word_for_an_endpoint_does_not_end_the_edit() {
    let mut h = app_with_component(SCREEN.x, "扉");
    enter_edit(&mut h, ON_DOOR);
    run(&mut h, "END");
    assert!(h.state().session.editing().is_some(), "編集は続く");
    assert_eq!(
        errors(&h),
        ["END（端点）は、点を聞かれている間に使います。コマンドなら ENDCOMP"]
    );
    super::type_text(&mut h, "END");
    press(&mut h, egui::Key::ArrowDown);
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.editing().is_none(), "選んだので終わる");
}

/// 狭いウィンドウでは、「実行中」の欄に「編集中」とだけ出す。レイヤと選択は押し出さない。
#[test]
fn a_narrow_window_keeps_the_layer_and_the_selection() {
    for (width, items) in [
        (
            800.0,
            &["OSNAP", "ortho", "DYN", "HINT", "レイヤ 0", "選択 0"][..],
        ),
        (640.0, &["OSNAP", "ortho", "DYN", "HINT"]),
    ] {
        let mut h = app_with_component(width, "扉");
        let before = fixed_items(&h, items);
        enter_edit(&mut h, ON_DOOR);
        let mark = across(&h, "編集中").expect("編集中と出る");
        assert!(mark.max <= width, "幅 {width}: 画面の中 ({mark:?})");
        assert_eq!(fixed_items(&h, items), before, "幅 {width}: 何も動かない");

        hover(&mut h, P1); // 線から離す（吸い付くと OSNAP の欄に種類が出る）
        run(&mut h, "L");
        assert_eq!(across(&h, "編集中"), Some(mark), "幅 {width}: 実行中も");
        assert_eq!(fixed_items(&h, items), before, "幅 {width}: 実行中も");
        press(&mut h, egui::Key::Escape);

        let mark = rect(&h, "編集中").expect("出ている").center();
        click(&mut h, mark);
        assert!(h.state().session.editing().is_none(), "幅 {width}: 終わる");
        assert!(rect(&h, "編集中").is_none(), "幅 {width}");
    }
}

/// 長い名前は切って、後ろの項目を押し出さない。全文はツールチップで見せる。
#[test]
fn a_long_component_name_is_cut() {
    let name = "とても長い名前のコンポーネントその1その2その3";
    let mut h = app_with_component(SCREEN.x, name);
    enter_edit(&mut h, ON_DOOR);
    let mark = rect(&h, "「とても長い名前のコンポーネント…」を編集中").expect("切って出る");
    assert!(rect(&h, "選択 0").is_some());
    hover(&mut h, mark.center());
    h.run_steps(8);
    let tip = format!("コンポーネント「{name}」を編集中");
    assert!(h.query_by_label_contains(&tip).is_some(), "全文");
}
