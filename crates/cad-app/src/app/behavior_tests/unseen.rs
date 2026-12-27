//! 操作の結果が見えないときは、理由と出し方を必ず言うこと（Issue #147）。

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::{shown_parts, Placement};
use cad_core::geom::{Line, Point2, Polyline};
use cad_core::{AciColor, Entity, Geometry, Instance, LayerId};
use egui_kittest::Harness;

use super::component_cycles::{button, explains};
use super::file_dialog::lines_of;
use super::redo_ids::{click_model, run};
use super::{app, click, press, settle, CadApp, P1};
use crate::cmdline::LineKind;

const HOW: &str = "出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください\
                   （Ctrl+Z で取り消し）";
const LAYERS: [&str; 5] = ["壁", "家具", "柱", "窓", "床"];

fn layer(h: &Harness<'_, CadApp>, name: &str) -> LayerId {
    let layers = h.state().doc.layers();
    layers.by_name(name).expect("作ったレイヤ")
}

/// 表示しているかを変える。
fn set_visible(h: &mut Harness<'_, CadApp>, name: &str, visible: bool) {
    let set = SetLayerProperties::new(layer(h, name)).visible(visible);
    h.state_mut().doc.apply(Box::new(set)).expect("レイヤ");
    settle(h);
}

fn set_current(h: &mut Harness<'_, CadApp>, name: &str) {
    let layer = layer(h, name);
    let doc = &mut h.state_mut().doc;
    doc.set_current_layer(layer).expect("現在レイヤ");
}

/// `at` から右へ 100 の線。
fn line(at: Point2, layer: LayerId) -> Entity {
    let to = Point2::new(at.x + 100.0, at.y);
    Entity::new(Geometry::Line(Line::new(at, to)), layer)
}

/// `names` のレイヤの線を 1 本ずつ持つ部品「MARU」がある図面。
fn drawing_with(names: &[&str]) -> Harness<'static, CadApp> {
    let mut h = app();
    for name in LAYERS {
        let add = AddLayer::new(name, AciColor::RED);
        h.state_mut().doc.apply(Box::new(add)).expect("レイヤ");
    }
    let contents = names.iter().zip(0_u8..).map(|(name, row)| {
        let at = Point2::new(0.0, f64::from(row) * 20.0);
        line(at, layer(&h, name))
    });
    let define = DefineComponent::new("COMPONENT", "MARU", Point2::ORIGIN, contents.collect());
    h.state_mut().doc.apply(Box::new(define)).expect("定義");
    settle(&mut h);
    h
}

/// 部品を 100,100 に置く（コマンドを通さない）。
fn place(h: &mut Harness<'_, CadApp>, on: &str) {
    let part = h.state().doc.definitions().by_name("MARU").expect("定義");
    let at = Placement::at(Point2::new(100.0, 100.0));
    let placed = Geometry::Instance(Instance::new(part, at));
    let placed = Entity::new(placed, layer(h, on));
    let add = AddEntities::one("INSERT", placed);
    h.state_mut().doc.apply(Box::new(add)).expect("配置");
    settle(h);
}

fn warnings(h: &Harness<'_, CadApp>) -> Vec<String> {
    lines_of(h, LineKind::Warning)
}

/// 置いた部品が全部隠れていれば、どのレイヤのせいかと出し方を言う。
#[test]
fn a_part_placed_out_of_sight_says_which_layers_hide_it() {
    let inserted = |contents: &[&str], hidden: &[&str]| {
        let mut h = drawing_with(contents);
        set_current(&mut h, "家具");
        for name in hidden {
            set_visible(&mut h, name, false);
        }
        for typed in ["I", "MARU", "100,100", "", ""] {
            run(&mut h, typed);
        }
        assert_eq!(h.state().doc.entities().len(), 1);
        warnings(&h)
    };
    let said = |hiding: &str| {
        let what = "「MARU」を置きましたが、";
        vec![format!("{what}{hiding}が非表示なので見えません。{HOW}")]
    };
    for (contents, hidden, hiding) in [
        (&["壁"][..], &["壁"][..], "中身のレイヤ「壁」"),
        (&["0"], &["家具"], "置いたレイヤ「家具」"),
        (&["壁", "柱"], &["壁", "柱"], "中身のレイヤ「壁」「柱」"),
        (
            &["0", "壁"],
            &["家具", "壁"],
            "置いたレイヤ「家具」と、中身のレイヤ「壁」",
        ),
        (
            &["壁", "柱", "窓", "床"],
            &["壁", "柱", "窓", "床"],
            "中身のレイヤ「壁」「柱」「窓」ほか 1 枚",
        ),
    ] {
        assert_eq!(inserted(contents, hidden), said(hiding), "{hidden:?}");
    }
    // 1 つでも見えていれば、言わない。
    assert_eq!(inserted(&["0", "壁"], &["壁"]), Vec::<String>::new());
    assert_eq!(inserted(&["壁"], &["柱"]), Vec::<String>::new());
}

/// パネルの「配置」で続けて置いても、同じ文は 1 行だけで、いつも最後に出る。
#[test]
fn placing_many_unseen_parts_keeps_one_line() {
    let mut h = drawing_with(&["壁"]);
    set_visible(&mut h, "壁", false);
    h.state_mut().component_panel.toggle();
    settle(&mut h);
    for count in 1..=3 {
        let (_, at) = button(&h, "配置", 0);
        click(&mut h, at);
        click(&mut h, P1);
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.state().doc.entities().len(), count);
        assert_eq!(warnings(&h).len(), 1);
        let last = h.state().session.cmdline.history().last();
        assert_eq!(last.map(|l| l.kind), Some(LineKind::Warning));
    }
}

/// 分解・編集で、レイヤ 0 の中身が見えなくなったら言う。前から隠れていた中身は数えない。
#[test]
fn contents_that_vanish_with_the_part_are_counted() {
    let said = format!("中身の 2 個は、非表示のレイヤ「0」にあるので見えません。{HOW}");
    for command in ["X", "BE"] {
        for (zero_shown, expected) in [(true, vec![]), (false, vec![said.clone()])] {
            let mut h = drawing_with(&["0", "柱", "0", "壁"]);
            place(&mut h, "家具");
            set_visible(&mut h, "壁", false);
            set_visible(&mut h, "0", zero_shown);
            run(&mut h, command);
            click_model(&mut h, Point2::new(130.0, 120.0));
            if command == "X" {
                run(&mut h, "");
            }
            assert_eq!(h.state().doc.entities().len(), 4, "{command}");
            assert_eq!(warnings(&h), expected, "{command}");
        }
    }
}

/// 新しく見えなくなった中身は、同時に見えるようになった中身と打ち消さずに数える。ポリラインを一緒に
/// 分解しても、同じ部品を 2 つ分解しても、消すだけのときも、数を間違えない。
#[test]
fn contents_that_appear_do_not_hide_the_ones_that_vanish() {
    let drawing = |parts: &[f64], polyline: bool| {
        let mut h = drawing_with(&["柱"]);
        let inner = h.state().doc.definitions().by_name("MARU").expect("定義");
        let nested = Instance::new(inner, Placement::at(Point2::new(0.0, 40.0)));
        let contents = vec![
            line(Point2::ORIGIN, LayerId::ZERO),
            line(Point2::new(0.0, 20.0), layer(&h, "床")),
            Entity::new(Geometry::Instance(nested), layer(&h, "壁")),
        ];
        let define = DefineComponent::new("COMPONENT", "SOTO", Point2::ORIGIN, contents);
        let shown = layer(&h, "家具");
        let doc = &mut h.state_mut().doc;
        doc.apply(Box::new(define)).expect("定義");
        let outer = doc.definitions().by_name("SOTO").expect("定義");
        let mut placed = Vec::new();
        if polyline {
            let shape = Polyline::rectangle(Point2::new(150.0, 10.0), Point2::new(190.0, 40.0));
            placed.push(Entity::new(Geometry::Polyline(shape), shown));
        }
        for y in parts {
            let part = Instance::new(outer, Placement::at(Point2::new(100.0, *y)));
            placed.push(Entity::new(Geometry::Instance(part), shown));
        }
        doc.apply(Box::new(AddEntities::many("INSERT", placed)))
            .expect("配置");
        set_visible(&mut h, "0", false);
        set_visible(&mut h, "壁", false);
        h
    };
    // 分解は入れ子の中まで開くので、「壁」と一緒に隠れていた「柱」の線は見えるようになる。
    let said = |count: usize| {
        vec![format!(
            "中身の {count} 個は、非表示のレイヤ「0」にあるので見えません。{HOW}"
        )]
    };
    for (parts, polyline, command, expected) in [
        (&[100.0][..], false, "X", said(1)),
        (&[100.0], true, "X", said(1)),
        (&[100.0, 200.0], true, "X", said(2)),
        (&[100.0, 200.0], true, "E", vec![]),
        (&[100.0], false, "BE", said(1)),
    ] {
        let mut h = drawing(parts, polyline);
        run(&mut h, command);
        if command == "BE" {
            click_model(&mut h, Point2::new(130.0, 120.0));
        } else {
            run(&mut h, "ALL");
            run(&mut h, "");
        }
        assert_eq!(warnings(&h), expected, "{command} {parts:?} {polyline}");
    }
}

/// 現在のレイヤが非表示のまま描いたら、描いた図形が見えないことと出し方を言う。続けて描いても 1 行だけで、
/// いつも最後に出る。描くのをやめて残した分も同じ。
#[test]
fn drawing_on_a_hidden_current_layer_says_so() {
    let said =
        format!("描いた図形は、非表示のレイヤ「壁」（現在のレイヤ）にあるので見えません。{HOW}");
    for (typed, count) in [
        (&["L", "100,100", "200,100", "200,200"][..], 2),
        (&["C", "100,100", "20"], 1),
        (&["REC", "100,100", "200,200"], 1),
        (&["PL", "100,100", "200,100", "200,200", ""], 1),
        (&["PL", "100,100", "200,100", "<Esc>"], 1),
    ] {
        for visible in [true, false] {
            let mut h = drawing_with(&["0"]);
            set_current(&mut h, "壁");
            set_visible(&mut h, "壁", visible);
            for typed in typed {
                match *typed {
                    "<Esc>" => press(&mut h, egui::Key::Escape),
                    typed => run(&mut h, typed),
                }
            }
            assert_eq!(h.state().doc.entities().len(), count, "{typed:?}");
            let expected = if visible { vec![] } else { vec![said.clone()] };
            assert_eq!(warnings(&h), expected, "{typed:?}");
        }
    }
}

/// 編集を終えて戻した部品が見えなければ言う（編集の間に、置いたレイヤを隠したとき）。
#[test]
fn a_part_that_vanishes_when_the_editing_ends_is_mentioned() {
    let mut h = drawing_with(&["0"]);
    place(&mut h, "家具");
    run(&mut h, "BE");
    click_model(&mut h, Point2::new(130.0, 100.0));
    set_visible(&mut h, "家具", false);
    assert_eq!(warnings(&h), Vec::<String>::new());
    run(&mut h, "BC");
    let why = "「MARU」を図面に戻しましたが、置いたレイヤ「家具」が非表示なので見えません。";
    assert_eq!(warnings(&h), [format!("{why}{HOW}")]);
}

/// レイヤの散った図形を部品にしても、消えない。現在レイヤが非表示・ロック中でも、見えて選べる所に置く。
#[test]
fn a_component_is_made_where_it_can_be_seen_and_picked() {
    for (visible, locked, expected) in [
        (true, false, "床"),
        (false, false, "壁"),
        (true, true, "壁"),
    ] {
        let mut h = drawing_with(&["0"]);
        let shapes = ["壁", "柱"].map(|name| line(Point2::new(100.0, 100.0), layer(&h, name)));
        let doc = &mut h.state_mut().doc;
        doc.apply(Box::new(AddEntities::many("LINE", shapes.to_vec())))
            .expect("線");
        set_current(&mut h, "床");
        let current = SetLayerProperties::new(layer(&h, "床"));
        let current = current.visible(visible).locked(locked);
        h.state_mut().doc.apply(Box::new(current)).expect("レイヤ");

        for typed in ["B", "ALL", "", "100,100", "枠"] {
            run(&mut h, typed);
        }
        let doc = &h.state().doc;
        let parts: Vec<_> = doc.entities().iter().map(|(_, part)| part).collect();
        let [part] = parts[..] else {
            panic!("1 つの部品になる: {parts:?}");
        };
        let shown = shown_parts(part, doc.definitions(), doc.layers(), &doc.frame_limit());
        assert_eq!(shown.count(), 2);
        assert_eq!(part.layer, layer(&h, expected));
        assert_eq!(warnings(&h), Vec::<String>::new());

        click_model(&mut h, Point2::new(130.0, 100.0));
        assert_eq!(h.state().session.selection.len(), 1, "選べる");
    }
}

/// 部品を選んでいるときだけ、プロパティの「レイヤ」に、色が変わらない中身があることを出す。
#[test]
fn the_layer_of_a_part_explains_which_contents_follow_it() {
    use egui_kittest::kittest::Queryable as _;

    const NOTE: &str = "レイヤ 0 で描いた中身だけが、このレイヤの色と線種になります。\
                        ほかの中身は、自分のレイヤのままです";
    let mut h = drawing_with(&["0"]);
    place(&mut h, "家具");
    let alone = line(Point2::new(100.0, 160.0), layer(&h, "壁"));
    let add = AddEntities::one("LINE", alone);
    h.state_mut().doc.apply(Box::new(add)).expect("線");
    run(&mut h, "PR");
    for (y, is_part) in [(100.0, true), (160.0, false)] {
        press(&mut h, egui::Key::Escape);
        click_model(&mut h, Point2::new(130.0, y));
        assert_eq!(h.state().session.selection.len(), 1);
        let list = h.get_by_role(egui::accesskit::Role::ComboBox);
        let list = list.rect().center();
        let name = egui::pos2(h.get_by_label("レイヤ").rect().center().x, list.y);
        for at in [list, name] {
            assert_eq!(explains(&mut h, at, NOTE), is_part);
        }
    }
}

/// 作図領域で違う明るさで描く色だけ、色見本にそのことを出す。
#[test]
fn swatches_tell_which_colors_are_drawn_brighter() {
    let mut h = app();
    for (name, color) in [("暗い", 250), ("ふつう", 3)] {
        let add = AddLayer::new(name, AciColor(color));
        h.state_mut().doc.apply(Box::new(add)).expect("レイヤ");
    }
    run(&mut h, "LA");
    let drawn_brighter = "。作図領域では、見えるように明るく描きます";
    for (row, number, note) in [(1, 250, drawn_brighter), (2, 3, "")] {
        let (_, at) = button(&h, "", row);
        let expected = format!("色 {number} 番（クリックで変更）{note}");
        assert!(explains(&mut h, at, &expected), "{expected}");
    }
}
