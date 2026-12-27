//! 数値を打つ所での計算（Issue #135、ADR-0073）。

use cad_core::expr::Value;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Point2;
use cad_core::Geometry;
use egui::Key;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::redo_ids::run;
use super::{
    app_with_dynamic, assert_point, click, frame, hover, input_rect, line_with_first_point, lines,
    preedit, press, press_ribbon, press_tab, settle, type_text, CadApp, P1,
};
use crate::cmdline::LineKind;

fn history(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    lines.map(|l| l.text.clone()).collect()
}

fn last_error(h: &Harness<'_, CadApp>) -> String {
    let lines = h.state().session.cmdline.history();
    let errors = lines.filter(|l| l.kind == LineKind::Error);
    errors.last().map(|l| l.text.clone()).unwrap_or_default()
}

/// 入力欄のそばに出ている答え。
fn answer(h: &Harness<'_, CadApp>) -> Option<String> {
    let shown = h.state().session.cmdline.attached_shown()?;
    shown.answer.clone()
}

fn input(h: &Harness<'_, CadApp>) -> String {
    h.state().session.cmdline.input().to_owned()
}

/// 長さの欄に式を打つと、欄は動かずに答えが出て、`Enter` でその長さの線になる。
#[test]
fn a_length_can_be_an_expression() {
    let (mut h, _) = line_with_first_point(true);
    let before = input_rect(&h);
    for (typed, expected) in [
        ("1200", None),
        ("-", None),
        ("45", Some("1155")),
        ("*", None),
        ("2", Some("1110")),
    ] {
        type_text(&mut h, typed);
        assert_eq!(answer(&h).as_deref(), expected, "{}", input(&h));
        assert_eq!(input_rect(&h), before, "{}", input(&h));
    }
    press(&mut h, Key::Enter);
    let drawn = lines(&h);
    assert_eq!(drawn.len(), 1);
    assert!(eq_len(drawn[0].length(), 1110.0));
    assert!(history(&h).contains(&"長さ: 1200-45*2 = 1110".to_owned()));
    assert_eq!(answer(&h), None, "打ち終えたら消える");
}

/// 動的入力がオフでも、全角でも、同じ長さになる。
#[test]
fn a_full_width_expression_works_without_dynamic_input() {
    let (mut h, _) = line_with_first_point(false);
    type_text(&mut h, "１２００－４５＊２");
    press(&mut h, Key::Enter);
    assert!(eq_len(lines(&h)[0].length(), 1110.0));
    assert!(history(&h).contains(&"長さ: 1200-45*2 = 1110".to_owned()));
}

/// `Tab` で固定する値も式でよい。計算できなければ、固定せずに理由を出す。
#[test]
fn tab_locks_the_calculated_value() {
    let (mut h, base) = line_with_first_point(true);
    type_text(&mut h, "100/");
    press(&mut h, Key::Tab);
    assert_eq!(last_error(&h), "式が途中です: 「100/」");
    assert_eq!(input(&h), "100/", "続きを打てる");
    type_text(&mut h, "4");
    press(&mut h, Key::Tab);
    type_text(&mut h, "360/4");
    press(&mut h, Key::Enter);
    let end = Point2::new(base.x, base.y + 25.0);
    assert_point(lines(&h)[0].b, end, "真上に 25");
    let history = history(&h);
    for line in ["長さ: 100/4 = 25", "角度: 360/4 = 90"] {
        assert!(history.contains(&line.to_owned()), "{line}: {history:?}");
    }
}

/// 座標の 2 つの値に式を使える。同じ式なら、ぴったり同じ点になる。
#[test]
fn coordinates_can_be_expressions() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    for text in ["L", "0,0", "100/3,0", "@50<360/8", "100/3,0"] {
        type_text(&mut h, text);
        press(&mut h, Key::Enter);
    }
    let drawn = lines(&h);
    assert_eq!(drawn.len(), 3);
    assert_eq!(drawn[0].b.x.to_bits(), (100.0_f64 / 3.0).to_bits());
    assert_eq!(drawn[0].b, drawn[2].b, "ぴったり同じ");
    assert!(eq_len(drawn[1].length(), 50.0));
    let history = history(&h);
    for line in ["100/3,0 = 33.3333,0", "@50<360/8 = @50<45"] {
        assert!(history.contains(&line.to_owned()), "{line}: {history:?}");
    }
}

/// 計算できない式では点を置かず、理由を出して、打った文字を残す。直せばそのまま続けられる。
#[test]
fn a_broken_expression_is_kept_for_correction() {
    for dynamic in [true, false] {
        let (mut h, _) = line_with_first_point(dynamic);
        for (text, why) in [
            ("1/0", "0 で割れません"),
            ("(1+2", "式が途中です: 「(1+2」"),
            ("100*foo", "「foo」は使えません"),
            ("1/0,5", "0 で割れません"),
        ] {
            type_text(&mut h, text);
            press(&mut h, Key::Enter);
            assert!(last_error(&h).contains(why), "{text}: {}", last_error(&h));
            assert_eq!(input(&h), text, "入力は残る");
            assert!(lines(&h).is_empty(), "{text}");
            while !input(&h).is_empty() {
                press(&mut h, Key::Backspace);
            }
        }
        type_text(&mut h, "1/0");
        press(&mut h, Key::Enter);
        type_text(&mut h, ".5");
        press(&mut h, Key::Enter);
        assert!(eq_len(lines(&h)[0].length(), 2.0), "1/0.5");
    }
}

/// 変換中の文字は計算しない（ADR-0002）。
#[test]
fn nothing_is_calculated_while_composing() {
    let (mut h, _) = line_with_first_point(true);
    type_text(&mut h, "1+2");
    assert_eq!(answer(&h).as_deref(), Some("3"));
    let before = input_rect(&h);
    frame(&mut h, [preedit("＊２")]);
    settle(&mut h);
    assert_eq!(answer(&h), None);
    assert_eq!(input_rect(&h), before);
    press(&mut h, Key::Enter);
    assert!(lines(&h).is_empty(), "変換中の Enter では確定しない");
}

/// 計算した値も、クリックで確定できる（OFFSET の距離）。
#[test]
fn a_click_confirms_the_calculated_distance() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    for text in ["L", "-500,0", "500,0"] {
        type_text(&mut h, text);
        press(&mut h, Key::Enter);
    }
    press(&mut h, Key::Escape);
    type_text(&mut h, "OFFSET");
    press(&mut h, Key::Enter);
    let on_line = h.state().viewport.model_to_screen(Point2::new(20.0, 0.0));
    click(&mut h, on_line);
    let above = on_line - egui::vec2(0.0, 60.0);
    hover(&mut h, above);
    type_text(&mut h, "100/8");
    click(&mut h, above);
    let drawn = lines(&h);
    assert_eq!(drawn.len(), 2, "{:?}", history(&h));
    assert!(eq_len(drawn[1].a.y, 12.5), "{:?}", drawn[1]);
}

/// パラメータ `幅`（900）を持つ配置を 1 つ選び、コンポーネントのパネルを開く。返すのは `幅` の欄。
fn with_a_parameter() -> (Harness<'static, CadApp>, egui::Rect) {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    for text in ["L", "0,0", "100,0"] {
        type_text(&mut h, text);
        press(&mut h, Key::Enter);
    }
    press(&mut h, Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    for text in ["COMPONENT", "0,0", "部品", "PARAM", "部品", "幅", "900"] {
        type_text(&mut h, text);
        press(&mut h, Key::Enter);
    }
    press(&mut h, Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    app.component_panel.toggle();
    settle(&mut h);
    let field = h
        .query_all_by_role(egui::accesskit::Role::SpinButton)
        .find(|n| n.value().is_some_and(|v| v.starts_with("900")))
        .expect("幅の欄")
        .rect();
    (h, field)
}

fn width(h: &Harness<'_, CadApp>) -> Option<Value> {
    let (_, placed) = h.state().doc.entities().iter().last().expect("配置");
    let Geometry::Instance(placed) = &placed.geom else {
        panic!("配置ではない");
    };
    placed.overrides.get("幅").cloned()
}

/// コンポーネントのパネルの、パラメータの値の欄にも式を使える。束縛にはならず、答えの値が入る。
#[test]
fn a_parameter_value_can_be_an_expression() {
    let (mut h, field) = with_a_parameter();
    click(&mut h, field.center());
    type_text(&mut h, "100/3");
    press(&mut h, Key::Enter);
    assert_eq!(width(&h), Some(Value::Number(100.0 / 3.0)));
    // 桁を空白で区切った数値も、今までどおり読む。
    click(&mut h, field.center());
    type_text(&mut h, "1 000");
    press(&mut h, Key::Enter);
    assert_eq!(width(&h), Some(Value::Number(1000.0)));
}

/// パラメータの値の欄に読めないものを打って確定すると、行の下に理由が出る。Esc では出ず、
/// 次に打ち始めると消える。
#[test]
fn an_unreadable_parameter_value_tells_why() {
    let (mut h, field) = with_a_parameter();
    for (text, why) in [
        ("1/0", "0 で割れません"),
        ("(1+2", "式が途中です"),
        ("abc", "数値として読めません"),
    ] {
        let told = |h: &Harness<'_, CadApp>| h.query_by_label_contains(why).is_some();
        click(&mut h, field.center());
        type_text(&mut h, text);
        assert!(!told(&h), "{text}: 打っている途中");
        press(&mut h, Key::Enter);
        settle(&mut h);
        assert!(told(&h), "{text}");
        click(&mut h, field.center());
        assert!(!told(&h), "{text}: 打ち直し");
        type_text(&mut h, text);
        press(&mut h, Key::Escape);
        settle(&mut h);
        assert!(!told(&h), "{text}: 取り消し");
    }
}

/// 値の欄は、打ち終えたときに 1 回だけ入る。打っている間は図面を変えず、取り消しも 1 回。
#[test]
fn a_parameter_value_goes_in_once_when_done() {
    let (mut h, field) = with_a_parameter();
    click(&mut h, field.center());
    let before = h.state().doc.revision();
    for part in ["1", "2", "00"] {
        type_text(&mut h, part);
        assert_eq!(width(&h), None, "打っている途中");
    }
    assert_eq!(h.state().doc.revision(), before);
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(width(&h), Some(Value::Number(1200.0)));
    assert_eq!(h.state().doc.revision(), before + 1, "1 手");
    let app = h.state_mut();
    app.doc.undo().expect("取り消せる");
    assert_eq!(width(&h), None);

    // 図面を押して離れたときも入り、`Esc` では入らない。
    click(&mut h, field.center());
    type_text(&mut h, "1300");
    click(&mut h, P1);
    assert_eq!(width(&h), Some(Value::Number(1300.0)));
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    click(&mut h, field.center());
    type_text(&mut h, "1400");
    press(&mut h, Key::Escape);
    settle(&mut h);
    assert_eq!(width(&h), Some(Value::Number(1300.0)));
}

/// 計算できない式では、途中の値が残らない。押しただけで離れても、値は変わらない。
#[test]
fn a_broken_expression_leaves_the_parameter_alone() {
    let (mut h, field) = with_a_parameter();
    click(&mut h, field.center());
    for part in ["1", "0", "0", "/", "0"] {
        type_text(&mut h, part);
    }
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(width(&h), None);
    assert!(h.query_by_label_contains("0 で割れません").is_some());

    click(&mut h, field.center());
    type_text(&mut h, "100/3");
    press(&mut h, Key::Enter);
    settle(&mut h);
    let revision = h.state().doc.revision();
    click(&mut h, field.center());
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(width(&h), Some(Value::Number(100.0 / 3.0)), "丸めない");
    assert_eq!(h.state().doc.revision(), revision);
}

/// 2 つ選んで変えても、取り消しは 1 回。打ちかけのまま保存や終了へ進んでも、値は図面に入る。
#[test]
fn a_parameter_of_two_parts_is_one_step() {
    let (mut h, _) = with_a_parameter();
    let app = h.state_mut();
    let part = app.session.selection.to_vec()[0];
    let to = cad_core::geom::Vec2::new(0.0, 300.0);
    let copy = cad_core::command::CopyEntities::new("COPY", vec![part], to);
    app.doc.apply(Box::new(copy)).expect("写せる");
    app.session.select_all(&app.doc);
    settle(&mut h);
    let field = h
        .query_all_by_role(egui::accesskit::Role::SpinButton)
        .find(|n| n.value().is_some_and(|v| v.starts_with("900")))
        .expect("幅の欄")
        .rect();
    let before = h.state().doc.revision();
    click(&mut h, field.center());
    type_text(&mut h, "700");
    h.state_mut().finish_panel_content();
    assert_eq!(h.state().doc.revision(), before + 1);
    assert_eq!(width(&h), Some(Value::Number(700.0)));
    h.state_mut().doc.undo().expect("取り消せる");
    assert_eq!(width(&h), None);
}

/// `幅`（900）と `奥`（500）を持つ配置を 1 つ選んだところ。返すのは、それぞれの欄。
fn with_two_parameters() -> (Harness<'static, CadApp>, egui::Pos2, egui::Pos2) {
    let (mut h, _) = with_a_parameter();
    click(&mut h, P1);
    for text in ["PARAM", "部品", "奥", "500"] {
        type_text(&mut h, text);
        press(&mut h, Key::Enter);
    }
    press(&mut h, Key::Escape);
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    settle(&mut h);
    let (first, second) = (field(&h, "900"), field(&h, "500"));
    (h, first, second)
}

/// `value` で始まる数値の欄の真ん中。
fn field(h: &Harness<'_, CadApp>, value: &str) -> egui::Pos2 {
    let mut fields = h.query_all_by_role(egui::accesskit::Role::SpinButton);
    let found = fields.find(|n| n.value().is_some_and(|v| v.starts_with(value)));
    let found = found.unwrap_or_else(|| panic!("{value} の欄が無い: {:?}", history(h)));
    found.rect().center()
}

fn overridden(h: &Harness<'_, CadApp>, name: &str) -> Option<Value> {
    let mut entities = h.state().doc.entities().iter();
    entities.find_map(|(_, e)| match &e.geom {
        Geometry::Instance(placed) => placed.overrides.get(name).cloned(),
        _ => None,
    })
}

/// 打ったままリボンを押すと、値が入ってからコマンドが走る。UNDO は打った値だけを取り消して、前の作業と
/// やり直しを残す。中身の編集を始めても、値は消えない。
#[test]
fn a_ribbon_button_waits_for_the_typed_parameter() {
    let (mut h, first, _) = with_two_parameters();
    click(&mut h, first);
    type_text(&mut h, "1200");
    press_ribbon(&mut h, "UNDO");
    settle(&mut h);
    assert_eq!(overridden(&h, "幅"), None);
    assert_eq!(h.state().doc.entities().len(), 1, "前の作業は残る");
    let app = h.state_mut();
    app.doc.redo().expect("やり直せる");
    assert_eq!(overridden(&h, "幅"), Some(Value::Number(1200.0)));

    // タブを押すと欄を離れるので、先に開いておく。
    press_tab(&mut h, "コンポーネント");
    settle(&mut h);
    let first = field(&h, "1200");
    click(&mut h, first);
    type_text(&mut h, "1300");
    assert_eq!(overridden(&h, "幅"), Some(Value::Number(1200.0)), "前提");
    press_ribbon(&mut h, "EDITCOMP");
    settle(&mut h);
    assert!(h.state().session.editing().is_some(), "前提");
    type_text(&mut h, "ENDCOMP");
    press(&mut h, Key::Enter);
    settle(&mut h);
    assert_eq!(overridden(&h, "幅"), Some(Value::Number(1300.0)));
}

/// **打ったまま、パネルの外のどこからコマンドを走らせても、打った値が先に入る。** 入り口を増やしたら、ここに足す。
///
/// 「元に戻す」なら、消えるのは打った値だけ。前の作業は残り、やり直せば打った値が戻る。
#[test]
fn every_entrance_waits_for_the_typed_parameter() {
    type Act = fn(&mut Harness<'static, CadApp>);
    struct Entrance {
        name: &'static str,
        /// 欄に打つ前に済ませておくこと。
        before: Act,
        press: Act,
        /// 押したことが効いたか。「元に戻す」なら `None`。
        works: Option<fn(&CadApp) -> bool>,
    }
    fn click_on(h: &mut Harness<'_, CadApp>, label: &str) {
        let at = h.get_by_label(label).rect().center();
        click(h, at);
        settle(h);
    }
    let entrances = [
        Entrance {
            name: "リボン",
            before: |_| {},
            press: |h| press_ribbon(h, "UNDO"),
            works: None,
        },
        Entrance {
            name: "右クリック",
            before: |_| {},
            press: |h| {
                super::context_menu::right_click(h, P1);
                super::context_menu::choose(h, "元に戻す Ctrl+Z");
            },
            works: None,
        },
        Entrance {
            name: "F1 の一覧",
            before: |_| {},
            press: |h| {
                press(h, Key::F1);
                type_text(h, "UNDO");
                press(h, Key::Enter);
            },
            works: None,
        },
        Entrance {
            // 欄にいる間の Ctrl+Z は、打った文字を戻す。図面に効くのは、欄を離れてから。
            name: "Ctrl+Z",
            before: |_| {},
            press: |h| {
                let revision = h.state().doc.revision();
                super::basic_keys::ctrl_z(h);
                assert_eq!(h.state().doc.revision(), revision);
                type_text(h, "1200");
                click(h, P1);
                super::basic_keys::ctrl_z(h);
            },
            works: None,
        },
        Entrance {
            name: "プロンプトの選択肢",
            before: |h| {
                let placed = h.state().session.selection.to_vec();
                for text in ["L", "0,50", "50,50", "50,90"] {
                    run(h, text);
                }
                for id in placed {
                    h.state_mut().session.selection.insert(id);
                }
                settle(h);
            },
            press: |h| {
                click_on(h, "閉じる(C)");
                assert_eq!(h.state().doc.entities().len(), 4, "前提");
                // 後から押した「閉じる」が、先に戻る。
                h.state_mut().doc.undo().expect("戻せる");
            },
            works: Some(|app| app.doc.entities().len() == 3),
        },
        Entrance {
            name: "画面下のレイヤ",
            before: |h| {
                let app = h.state_mut();
                let red = cad_core::layer::AciColor::RED;
                let add = cad_core::command::AddLayer::new("壁", red);
                app.session.apply_external(Box::new(add), &mut app.doc);
                let wall = app.doc.layers().by_name("壁").expect("足した");
                let hide = cad_core::command::SetLayerProperties::new(wall).visible(false);
                app.session.apply_external(Box::new(hide), &mut app.doc);
                settle(h);
            },
            press: |h| {
                click_on(h, "レイヤ 0（1 枚を非表示）");
                click_on(h, "レイヤをすべて表示");
            },
            works: Some(|app| app.doc.layers().iter().all(|(_, l)| l.visible)),
        },
        Entrance {
            name: "画面下の編集中",
            before: |h| {
                for text in [
                    "COMPONENT",
                    "0,0",
                    "外",
                    "SELECTALL",
                    "EDITCOMP",
                    "SELECTALL",
                ] {
                    run(h, text);
                }
            },
            press: |h| click_on(h, "「外」を編集中"),
            works: Some(|app| app.session.editing().is_none()),
        },
    ];
    for entrance in entrances {
        let name = entrance.name;
        let (mut h, ..) = with_two_parameters();
        (entrance.before)(&mut h);
        let first = field(&h, "900");
        click(&mut h, first);
        type_text(&mut h, "1200");
        (entrance.press)(&mut h);
        settle(&mut h);
        let entered = |h: &Harness<'_, CadApp>| {
            let doc = &h.state().doc;
            let inside = doc.definitions().iter().flat_map(|(_, d)| &d.entities);
            let mut all = doc.entities().iter().map(|(_, e)| e).chain(inside);
            all.any(|e| match &e.geom {
                Geometry::Instance(placed) => {
                    placed.overrides.get("幅") == Some(&Value::Number(1200.0))
                }
                _ => false,
            })
        };
        if let Some(works) = entrance.works {
            assert!(works(h.state()), "{name}: 押したことが効く");
        } else {
            assert!(!entered(&h), "{name}: 打った値を取り消す");
            assert_eq!(h.state().doc.entities().len(), 1, "{name}: 前の作業は残る");
            h.state_mut().doc.redo().expect("やり直せる");
        }
        assert!(entered(&h), "{name}: 打った値が入る");
        // 後からもう一度入らない。
        let revision = h.state().doc.revision();
        settle(&mut h);
        assert_eq!(h.state().doc.revision(), revision, "{name}");
    }
}

/// 1 つ目の欄に打ったまま 2 つ目の欄を引くと、1 つ目が決まり、2 つ目は引いた分だけ動く。
#[test]
fn dragging_another_field_settles_the_typed_one() {
    let (mut h, first, second) = with_two_parameters();
    click(&mut h, first);
    type_text(&mut h, "1200");
    let to = second + egui::vec2(60.0, 0.0);
    super::context_menu::drag(&mut h, egui::PointerButton::Primary, second, to);
    assert_eq!(overridden(&h, "幅"), Some(Value::Number(1200.0)));
    let Some(Value::Number(depth)) = overridden(&h, "奥") else {
        panic!("奥が動いていない");
    };
    assert!(depth > 500.0, "{depth}");
    // 後から打ちかけの値がもう一度入らない。
    let revision = h.state().doc.revision();
    click(&mut h, P1);
    settle(&mut h);
    assert_eq!(h.state().doc.revision(), revision);
}

/// 計算できない式のまま隣の欄へ移っても、理由は欄の下にも履歴にも残る。
#[test]
fn moving_to_the_next_field_keeps_the_reason() {
    for by_tab in [true, false] {
        let (mut h, first, second) = with_two_parameters();
        click(&mut h, first);
        type_text(&mut h, "100/0");
        if by_tab {
            press(&mut h, Key::Tab);
        } else {
            click(&mut h, second);
        }
        settle(&mut h);
        let below = h.query_all_by_label("0 で割れません").count();
        assert_eq!(below, 1, "Tab {by_tab}: 欄の下");
        let told = history(&h);
        let told = told.iter().filter(|t| t.contains("0 で割れません"));
        assert_eq!(told.count(), 1, "Tab {by_tab}: 履歴");
        assert_eq!(overridden(&h, "幅"), None);
    }
}

/// 打ったまま同じ欄の「戻す」を押すと、打ちかけは捨てて既定値に戻る。取り消しも 1 回。
#[test]
fn resetting_drops_what_was_being_typed() {
    let (mut h, first, _) = with_two_parameters();
    click(&mut h, first);
    type_text(&mut h, "1200");
    press(&mut h, Key::Enter);
    settle(&mut h);
    let first = field(&h, "1200");
    click(&mut h, first);
    type_text(&mut h, "1300");
    let revision = h.state().doc.revision();
    let reset = h.get_by_label("戻す").rect().center();
    click(&mut h, reset);
    settle(&mut h);
    assert_eq!(overridden(&h, "幅"), None);
    assert_eq!(h.state().doc.revision(), revision + 1);
}

/// 図面が入れ替わったら、前の図面で打ちかけた値は入れない。
#[test]
fn a_replaced_drawing_forgets_the_typed_parameter() {
    let (mut h, first, _) = with_two_parameters();
    click(&mut h, first);
    type_text(&mut h, "1200");
    let app = h.state_mut();
    app.drop_derived_state();
    app.finish_panel_content();
    settle(&mut h);
    assert_eq!(overridden(&h, "幅"), None);
}

/// 動的入力がオフでも、打っている間の答えが、画面下の欄に出る。欄は動かず、変換中は出さない。
#[test]
fn the_answer_shows_in_the_bottom_field_too() {
    let (mut h, _) = line_with_first_point(false);
    let shown = |h: &Harness<'_, CadApp>| h.state().session.cmdline.answer().map(str::to_owned);
    let before = input_rect(&h);
    type_text(&mut h, "1200-45*2");
    assert_eq!(shown(&h).as_deref(), Some("1110"));
    assert_eq!(input_rect(&h), before);
    press(&mut h, Key::Enter);
    assert_eq!(shown(&h), None);
    assert!(eq_len(lines(&h)[0].length(), 1110.0));
}
