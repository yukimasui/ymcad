//! 作図の描き方（Issue #129、ADR-0086）を、画面と同じ入力で。
//!
//! RECTANGLE の幅と高さの 2 欄（`Tab`・固定・計算・日本語入力）と、マウスだけで最後まで描けること。

use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Point2, Polyline};
use cad_core::Geometry;
use egui::Key;
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::{
    app_with_dynamic, click, frame, hover, model, preedit, press, settle, type_text, CadApp, P1, P2,
};
use crate::cmdline::dimension::{DimValues, Field};

fn shapes(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let entities = h.state().doc.entities().iter();
    entities.map(|(_, e)| e.geom.clone()).collect()
}

fn polyline(h: &Harness<'_, CadApp>) -> Polyline {
    match shapes(h).pop() {
        Some(Geometry::Polyline(poly)) => poly,
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

fn start(h: &mut Harness<'_, CadApp>, command: &str) {
    hover(h, P1);
    type_text(h, command);
    press(h, Key::Enter);
}

/// 矩形の 1 つ目の角を P1 に置き、カーソルを P2（右下）へ動かした状態。
fn rectangle_from_p1() -> (Harness<'static, CadApp>, Point2) {
    let mut h = app_with_dynamic(true);
    start(&mut h, "REC");
    click(&mut h, P1);
    hover(&mut h, P2);
    let base = model(&h, P1);
    (h, base)
}

/// 大きさと、`base` から見て右下に伸びていること。
fn assert_box(poly: &Polyline, base: Point2, width: f64, height: f64) {
    let far = poly.vertices[2].point;
    let is_there = eq_len(far.x, base.x + width) && eq_len(far.y, base.y - height);
    assert!(
        is_there,
        "{base:?} から {far:?}（{width} × {height} のはず）"
    );
}

fn locks(h: &Harness<'_, CadApp>) -> Option<DimValues> {
    h.state().session.cmdline.dimension_locks()
}

fn field(h: &Harness<'_, CadApp>) -> Field {
    h.state().session.cmdline.dimension_field()
}

/// 幅 → `Tab` → 高さ → `Enter`。式も使える。伸びる側は、カーソルのある側。
#[test]
fn width_tab_height_draws_the_rectangle() {
    let (mut h, base) = rectangle_from_p1();
    assert_eq!(field(&h), Field::Width);
    type_text(&mut h, "30*2");
    press(&mut h, Key::Tab);
    assert_eq!(field(&h), Field::Height);
    let width = Some(60.0);
    let only_width = DimValues {
        width,
        ..DimValues::default()
    };
    assert_eq!(locks(&h), Some(only_width));
    type_text(&mut h, "25");
    press(&mut h, Key::Enter);
    assert_box(&polyline(&h), base, 60.0, 25.0);
    assert_eq!(h.state().session.active_command(), None);
}

/// 幅だけを固定してクリックすると、高さはカーソルの所まで。見えている形のとおりになる。
/// `Esc` は、まず固定だけを外す。
#[test]
fn a_locked_width_holds_while_the_mouse_sets_the_height() {
    let (mut h, base) = rectangle_from_p1();
    for _ in 0..2 {
        type_text(&mut h, "60");
        press(&mut h, Key::Tab);
        assert!(locks(&h).is_some());
        press(&mut h, Key::Tab);
        assert_eq!(field(&h), Field::Width, "2 欄を行き来する");
        press(&mut h, Key::Escape);
        assert_eq!((locks(&h), field(&h)), (None, Field::Width));
    }
    type_text(&mut h, "60");
    press(&mut h, Key::Tab);
    let height = base.y - model(&h, P2).y;
    let cursor = h.state().cursor_model;
    let shown = h.state().session.preview(cursor, &h.state().doc);
    click(&mut h, P2);
    assert_box(&polyline(&h), base, 60.0, height);
    assert_eq!(shown, shapes(&h), "見えていた形");
}

/// 値にならない幅は、固定も確定もしない。
#[test]
fn a_width_of_zero_is_refused() {
    let (mut h, _) = rectangle_from_p1();
    type_text(&mut h, "0");
    press(&mut h, Key::Tab);
    assert_eq!((locks(&h), field(&h)), (None, Field::Width));
    press(&mut h, Key::Enter);
    assert!(shapes(&h).is_empty());
}

/// 変換中の文字は、幅として読まない。確定した全角の数字は読む（ADR-0002）。
#[test]
fn composing_does_not_become_a_width() {
    let (mut h, base) = rectangle_from_p1();
    frame(&mut h, [preedit("６０")]);
    settle(&mut h);
    press(&mut h, Key::Tab);
    press(&mut h, Key::Enter);
    assert_eq!((locks(&h), shapes(&h).len()), (None, 0), "変換中");
    let commit = egui::ImeEvent::Commit("６０".to_owned());
    frame(&mut h, [preedit(""), egui::Event::Ime(commit)]);
    settle(&mut h);
    press(&mut h, Key::Tab);
    type_text(&mut h, "25");
    press(&mut h, Key::Enter);
    assert_box(&polyline(&h), base, 60.0, 25.0);
}

/// 直交が入っていても、矩形は面積 0 にならない。
#[test]
fn ortho_does_not_flatten_the_rectangle() {
    let mut h = app_with_dynamic(true);
    press(&mut h, Key::F8);
    start(&mut h, "REC");
    click(&mut h, P1);
    click(&mut h, P2);
    let (a, b) = (model(&h, P1), model(&h, P2));
    assert_box(&polyline(&h), a, b.x - a.x, a.y - b.y);
}

/// 多角形は、覚えている辺の数のまま、2 回のクリックで描ける。右クリックで先へ進んでもよい。
#[test]
fn a_polygon_needs_only_the_mouse() {
    for by_right_click in [false, true] {
        let mut h = app_with_dynamic(true);
        start(&mut h, "POLYGON");
        if by_right_click {
            right_click(&mut h, P1);
        }
        click(&mut h, P1);
        click(&mut h, P2);
        let made = polyline(&h);
        assert_eq!((made.vertex_count(), made.closed), (6, true));
        let (a, b) = (model(&h, P1), model(&h, P2));
        assert!(made.vertices[0].point.eq_tol(b), "指した点が角");
        assert!(eq_len(made.vertices[3].point.dist(a), a.dist(b)));
    }
}

/// 打ちかけの半径は、形に映る。クリックは、その形に決める（指した所の大きさにしない）。
#[test]
fn a_click_confirms_the_typed_radius() {
    let mut h = app_with_dynamic(true);
    start(&mut h, "POL");
    type_text(&mut h, "8");
    click(&mut h, P2);
    assert!(shapes(&h).is_empty());
    let prompt = h.state().session.prompt();
    assert!(prompt.contains("8 角形の中心点"), "{prompt}");
    click(&mut h, P1);
    type_text(&mut h, "40");
    click(&mut h, P2);
    let made = polyline(&h);
    let center = model(&h, P1);
    assert_eq!(made.vertex_count(), 8);
    assert!(made.points().all(|q| eq_len(q.dist(center), 40.0)));
}

// ---- 打ちかけの値とクリック --------------------------------------------------------

fn input<'a>(h: &'a Harness<'_, CadApp>) -> &'a str {
    h.state().session.cmdline.input()
}

fn errors(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    let errors = lines.filter(|l| l.kind == crate::cmdline::LineKind::Error);
    errors.map(|l| l.text.clone()).collect()
}

/// いま見えている仮の形。
fn shown(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let app = h.state();
    app.session.preview(app.cursor_model, &app.doc)
}

/// 途中まで進めて値を打ち、`Enter` の代わりに P2 をクリックする。見えていた形になり、打った数字が次の
/// 段階や次のコマンドに残らないこと。できた形と、クリックの前に見えていた形を返す。
fn typed_then_clicked(on: bool, commands: &[&str], clicks: &[egui::Pos2], value: &str) -> Geometry {
    let mut h = app_with_dynamic(on);
    hover(&mut h, P1);
    for command in commands {
        type_text(&mut h, command);
        press(&mut h, Key::Enter);
    }
    for at in clicks {
        click(&mut h, *at);
    }
    hover(&mut h, P2);
    type_text(&mut h, value);
    let expected = shown(&h);
    click(&mut h, P2);
    assert_eq!(errors(&h), Vec::<String>::new(), "{commands:?} {value}");
    assert_eq!(input(&h), "", "{commands:?} {value}: 残らない");
    let made = shapes(&h);
    assert_eq!(expected, made, "{commands:?} {value}: 見えていた形");
    made[0].clone()
}

/// 打ちかけの値は、`Tab` で固定したのと同じに、仮の形にもクリックにも効く。動的入力がオフでも、
/// 直接距離入力と同じ値になる。
#[test]
fn a_click_uses_the_value_being_typed() {
    for on in [true, false] {
        let line = typed_then_clicked(on, &["L"], &[P1], "100");
        assert!(matches!(line, Geometry::Line(l) if eq_len(l.length(), 100.0)));
        let line = typed_then_clicked(on, &["L"], &[P1], "300/4");
        assert!(matches!(line, Geometry::Line(l) if eq_len(l.length(), 75.0)));
        let circle = typed_then_clicked(on, &["C"], &[P1], "100");
        assert!(matches!(circle, Geometry::Circle(c) if eq_len(c.radius, 100.0)));

        let Geometry::Polyline(boxed) = typed_then_clicked(on, &["REC"], &[P1], "100") else {
            panic!("矩形のはず");
        };
        let sides = boxed.vertices[2].point - boxed.vertices[0].point;
        assert!(eq_len(sides.x.abs(), 100.0), "幅 {sides:?}");

        let edge = [P1, P1 + egui::vec2(100.0, 0.0)];
        let Geometry::Polyline(tilted) = typed_then_clicked(on, &["REC", "R"], &edge, "40") else {
            panic!("矩形のはず");
        };
        let height = tilted.vertices[1].point.dist(tilted.vertices[2].point);
        assert!(eq_len(height, 40.0), "高さ {height}");
    }
}

/// 円の直径も。
#[test]
fn a_click_uses_the_diameter_being_typed() {
    let mut h = app_with_dynamic(true);
    start(&mut h, "C");
    click(&mut h, P1);
    type_text(&mut h, "D");
    press(&mut h, Key::Enter);
    type_text(&mut h, "100");
    let expected = shown(&h);
    click(&mut h, P2);
    assert_eq!(expected, shapes(&h));
    assert!(matches!(shapes(&h)[0], Geometry::Circle(c) if eq_len(c.radius, 50.0)));
    assert_eq!(input(&h), "");
}

/// 続きのある段階では、打った値が次の値に回らない。
#[test]
fn a_typed_value_does_not_leak_into_the_next_stage() {
    // 中心から始点までの 50 が、中心角にならない。両端の間の 100 が、半径にならない。辺の長さが、高さに
    // ならない。
    for (command, option, value) in [("A", "C", 50.0), ("A", "E", 100.0), ("REC", "R", 60.0)] {
        let mut h = app_with_dynamic(true);
        start(&mut h, command);
        type_text(&mut h, option);
        press(&mut h, Key::Enter);
        click(&mut h, P1);
        type_text(&mut h, &value.to_string());
        click(&mut h, P2);
        assert_eq!(input(&h), "", "{command} {option}");
        assert_eq!(errors(&h), Vec::<String>::new(), "{command} {option}");
        assert!(h.state().session.has_active_tool(), "{command} {option}");
        let last = h.state().session.last_point().expect("点が決まった");
        let far = last.dist(model(&h, P1));
        assert!(eq_len(far, value), "{command} {option}: {far}");
    }
}

/// 固定した欄と、打ちかけの欄は重なる。幅を固定して高さを打ち、クリックで決める。
#[test]
fn a_click_uses_the_locked_and_the_typed_value() {
    let (mut h, base) = rectangle_from_p1();
    type_text(&mut h, "60");
    press(&mut h, Key::Tab);
    type_text(&mut h, "25");
    assert_eq!(shown(&h).len(), 1);
    click(&mut h, P2);
    assert_box(&polyline(&h), base, 60.0, 25.0);
    assert_eq!(input(&h), "");
}

/// 値として読めない文字では、クリックを断って理由を言う。文字は残り、`Esc` 1 回で消える。
#[test]
fn a_click_with_unreadable_text_is_refused() {
    for on in [true, false] {
        for text in ["100/", "-", "100,50", "@30,40", "100,", "0", "-100", "X"] {
            let mut h = app_with_dynamic(on);
            start(&mut h, "L");
            click(&mut h, P1);
            type_text(&mut h, text);
            click(&mut h, P2);
            assert_eq!(errors(&h).len(), 1, "{on} {text}: {:?}", errors(&h));
            assert!(shapes(&h).is_empty(), "{on} {text}");
            assert_eq!(input(&h), text, "残す");
            press(&mut h, Key::Escape);
            assert_eq!(input(&h), "", "{on} {text}");
            assert!(
                h.state().session.has_active_tool(),
                "{on} {text}: 続いている"
            );
            click(&mut h, P2);
            assert_eq!(shapes(&h).len(), 1, "{on} {text}: 消せばクリックで決まる");
        }
    }
}

/// 1 点目を待つ間に打った数字も、クリックで長さの欄へ漏れない。
#[test]
fn a_number_typed_before_the_first_point_does_not_leak() {
    let mut h = app_with_dynamic(true);
    start(&mut h, "L");
    type_text(&mut h, "100");
    click(&mut h, P1);
    assert_eq!(h.state().session.last_point(), None);
    assert!(errors(&h)[0].contains("打ちかけ"), "{:?}", errors(&h));
}

/// 変換中の文字は、値として読まない（ADR-0002）。
#[test]
fn a_click_while_composing_does_not_read_the_length() {
    let mut h = app_with_dynamic(true);
    start(&mut h, "L");
    click(&mut h, P1);
    frame(&mut h, [preedit("５")]);
    settle(&mut h);
    let before = input(&h).to_owned();
    hover(&mut h, P2);
    let to = h.state().cursor_model.expect("カーソル");
    assert!(to.eq_tol(model(&h, P2)), "仮の形にも効かない");
    click(&mut h, P2);
    assert!(matches!(shapes(&h)[0], Geometry::Line(l) if l.b.eq_tol(to)));
    assert_eq!(input(&h), before);
}

/// 半径を打ちかけて `Esc`: 1 回目は入力だけを消し、2 回目でやめる。
#[test]
fn escape_clears_the_typed_radius_first() {
    for command in ["C", "POL"] {
        let mut h = app_with_dynamic(true);
        start(&mut h, command);
        click(&mut h, P1);
        type_text(&mut h, "40");
        press(&mut h, Key::Escape);
        assert_eq!(input(&h), "");
        assert!(h.state().session.has_active_tool(), "{command}");
        press(&mut h, Key::Escape);
        assert!(!h.state().session.has_active_tool(), "{command}");
    }
}

/// グリッドの同じ目の中でも、長さを打っていれば、クリックは `Enter` と同じ向きに決める。
#[test]
fn a_typed_length_and_a_click_near_the_base_keep_the_direction() {
    let mut made = Vec::new();
    for by_click in [false, true] {
        let mut h = app_with_dynamic(true);
        hover(&mut h, P1);
        press(&mut h, Key::F9);
        start(&mut h, "L");
        click(&mut h, P1);
        let near = P1 + egui::vec2(2.0, 0.0);
        hover(&mut h, near);
        type_text(&mut h, "50");
        if by_click {
            click(&mut h, near);
        } else {
            press(&mut h, Key::Enter);
        }
        assert_eq!(errors(&h), Vec::<String>::new(), "クリック {by_click}");
        made.push(shapes(&h));
    }
    assert_eq!(made[0].len(), 1);
    assert_eq!(made[0], made[1]);
}

/// グリッドの同じ目の中で幅と高さを打ったとき、`Enter` もクリックも、見えている側にできる。
#[test]
fn a_typed_box_near_the_base_goes_to_the_side_on_the_screen() {
    for by_click in [false, true] {
        let mut h = app_with_dynamic(true);
        hover(&mut h, P1);
        press(&mut h, Key::F9);
        start(&mut h, "REC");
        // 左下へ少しずれた所で角を決めて、動かさない。
        let origin = h.state().viewport.model_to_screen(Point2::ORIGIN);
        let near = origin + egui::vec2(-2.0, 2.0);
        click(&mut h, near);
        type_text(&mut h, "60");
        press(&mut h, Key::Tab);
        type_text(&mut h, "25");
        let expected = shown(&h);
        if by_click {
            click(&mut h, near);
        } else {
            press(&mut h, Key::Enter);
        }
        assert_eq!(shapes(&h), expected, "見えていた形（クリック {by_click}）");
        let far = polyline(&h).vertices[2].point;
        assert!(far.eq_tol(Point2::new(-60.0, -25.0)), "{far:?}");
    }
}
