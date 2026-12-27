//! 寸法を付ける `DIM` の操作（Issue #9 段階 2）。

use cad_core::command::{
    AddEntities, DefineComponent, InsertInstance, ReplaceGeometries, SetBinding,
    SetDefinitionParams, SetLayerProperties,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::expr::parse;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Arc, Circle, Line, Point2, Polyline};
use cad_core::text::Text;
use cad_core::{Command, Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::drag;
use super::redo_ids::{click_model, drawing, enter_edit, errors, run};
use super::text_entry::{command, commit, double_click};
use super::{app, frame, hover, key, preedit, press, settle, type_text, CadApp, P1};

pub(super) fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

pub(super) fn add(h: &mut Harness<'_, CadApp>, shapes: Vec<Geometry>) {
    let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let cmd: Box<dyn Command> = Box::new(AddEntities::many("TEST", entities.collect()));
    let app = h.state_mut();
    app.session.apply_external(cmd, &mut app.doc);
    settle(h);
}

pub(super) fn with(shapes: Vec<Geometry>) -> Harness<'static, CadApp> {
    let mut h = app();
    h.set_size(egui::vec2(2000.0, 1300.0));
    settle(&mut h);
    // 原点を左下に寄せて、下の点が全部入るようにする。
    let view = &mut h.state_mut().viewport;
    let corner = view.visible_model_rect().min;
    let shift = view.model_to_screen_vec(corner - p(-100.0, -100.0));
    view.pan_px(shift);
    settle(&mut h);
    hover(&mut h, P1);
    let shown = h.state().viewport.visible_model_rect();
    assert!(shown.min.x < 0.0 && shown.min.y < 50.0, "{shown:?}");
    assert!(shown.max.x > 600.0 && shown.max.y > 420.0, "{shown:?}");
    add(&mut h, shapes);
    h
}

pub(super) fn line(a: (f64, f64), b: (f64, f64)) -> Geometry {
    Geometry::Line(Line::new(p(a.0, a.1), p(b.0, b.1)))
}

pub(super) fn hover_model(h: &mut Harness<'_, CadApp>, at: Point2) {
    let pos = h.state().viewport.model_to_screen(at);
    hover(h, pos);
}

/// 図面にある寸法（置いた順）。
pub(super) fn dims(h: &Harness<'_, CadApp>) -> Vec<Dimension> {
    let shapes = drawing(h).into_iter().map(|(_, e)| e.geom);
    shapes
        .filter_map(|g| match g {
            Geometry::Dimension(d) => Some(*d),
            _ => None,
        })
        .collect()
}

pub(super) fn labels(h: &Harness<'_, CadApp>) -> Vec<String> {
    dims(h).iter().map(Dimension::label).collect()
}

pub(super) fn preview(h: &Harness<'_, CadApp>) -> Vec<Geometry> {
    let app = h.state();
    app.session.preview(app.cursor_model, &app.doc)
}

fn sample(h: &Harness<'_, CadApp>) -> Dimension {
    match &preview(h)[..] {
        [Geometry::Dimension(d)] => (**d).clone(),
        other => panic!(
            "見本は寸法 1 つのはず: {other:?} {:?} {:?}",
            h.state().session.prompt(),
            errors(h)
        ),
    }
}

pub(super) fn shows(h: &Harness<'_, CadApp>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn level(d: &Dimension) -> f64 {
    d.line_ends()[0].y
}

/// 受け入れ基準: `D` → 図形 → 位置の 3 手。乗せた時点で値が見え、見えている形がそのまま入る。
#[test]
fn a_shape_is_dimensioned_in_three_steps() {
    let circle = Geometry::Circle(Circle::new(p(300.0, 250.0), 80.0));
    let half = Geometry::Arc(Arc::new(p(300.0, 250.0), 80.0, 0.0, std::f64::consts::PI));
    let wall = line((100.0, 100.0), (500.0, 100.0));
    let room = Geometry::Polyline(Polyline::rectangle(p(100.0, 100.0), p(500.0, 400.0)));
    for (shape, on, at, label) in [
        (wall.clone(), p(250.0, 100.0), p(260.0, 160.0), "400"),
        // 真ん中・四半円点に吸い付いていても、図形を指したことになる。
        (wall, p(300.0, 100.0), p(260.0, 160.0), "400"),
        (room, p(500.0, 200.0), p(550.0, 230.0), "300"),
        (circle.clone(), p(380.0, 250.0), p(420.0, 300.0), "φ160"),
        (circle, p(300.0, 170.0), p(300.0, 260.0), "φ160"),
        (half, p(300.0, 330.0), p(320.0, 360.0), "R80"),
    ] {
        let mut h = with(vec![shape]);
        run(&mut h, "D");
        hover_model(&mut h, on);
        assert_eq!(sample(&h).label(), label, "乗せただけで値が見える");
        click_model(&mut h, on);
        hover_model(&mut h, at);
        let seen = sample(&h);
        click_model(&mut h, at);
        assert_eq!(dims(&h), vec![seen]);
        assert_eq!(labels(&h), vec![label]);
        assert_eq!(errors(&h), Vec::<String>::new());
        run(&mut h, "U");
        assert!(dims(&h).is_empty(), "1 回で消える");
        assert_eq!(h.state().doc.settings().dim_style, None, "大きさも戻る");
    }
}

/// 角度と、平行な線の間も、2 本目をクリックするだけ。
#[test]
fn a_second_line_measures_the_angle_or_the_gap() {
    let base = line((100.0, 100.0), (400.0, 100.0));
    let slope = line((100.0, 100.0), (300.0, 300.0));
    let mut h = with(vec![base.clone(), slope]);
    run(&mut h, "D");
    click_model(&mut h, p(330.0, 100.0));
    click_model(&mut h, p(220.0, 220.0));
    click_model(&mut h, p(260.0, 160.0));
    assert_eq!(labels(&h), vec!["45°"]);
    // 反対側の角は 135 度。
    click_model(&mut h, p(330.0, 100.0));
    click_model(&mut h, p(180.0, 180.0));
    click_model(&mut h, p(60.0, 160.0));
    assert_eq!(labels(&h), vec!["45°", "135°"]);

    let mut h = with(vec![base, line((150.0, 220.0), (450.0, 220.0))]);
    run(&mut h, "D");
    click_model(&mut h, p(210.0, 100.0));
    click_model(&mut h, p(210.0, 220.0));
    click_model(&mut h, p(270.0, 160.0));
    assert_eq!(labels(&h), vec!["120"]);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 2 点からは、カーソルのある側で水平・垂直・平行が切り替わる。`H`・`V`・`A` で固定できる。
#[test]
fn two_points_turn_with_the_cursor() {
    let mut h = with(vec![line((200.0, 150.0), (400.0, 300.0))]);
    run(&mut h, "D");
    click_model(&mut h, p(200.0, 150.0));
    assert!(shows(&h, "2 点目"));
    click_model(&mut h, p(400.0, 300.0));
    let above = p(300.0, 360.0);
    for (at, label) in [
        (above, "200"),
        (p(460.0, 220.0), "150"),
        (p(460.0, 100.0), "250"),
    ] {
        hover_model(&mut h, at);
        assert_eq!(sample(&h).label(), label);
    }
    hover_model(&mut h, above);
    for (key, label) in [("V", "150"), ("A", "250"), ("H", "200"), ("H", "200")] {
        run(&mut h, key);
        assert_eq!(sample(&h).label(), label, "{key}");
    }
    click_model(&mut h, above);
    assert_eq!(labels(&h), vec!["200"]);
}

/// 斜めの線を選んだら、線の真横にいる間は線の長さ。水平の長さに黙って変わらない。
#[test]
fn a_slanted_line_keeps_its_own_length() {
    let mut h = with(vec![line((100.0, 150.0), (400.0, 190.0))]);
    run(&mut h, "D");
    click_model(&mut h, p(175.0, 160.0));
    hover_model(&mut h, p(250.0, 260.0));
    assert_eq!(sample(&h).label(), "302.65");
    run(&mut h, "H");
    assert_eq!(sample(&h).label(), "300");
}

/// 数字で、測る線からの離れを決める。クリックでも確定する。
#[test]
fn a_typed_distance_places_the_line() {
    let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
    for clicks in [false, true] {
        run(&mut h, "D");
        click_model(&mut h, p(250.0, 100.0));
        hover_model(&mut h, p(260.0, 130.0));
        type_text(&mut h, "70");
        assert!(eq_len(level(&sample(&h)), 170.0));
        if clicks {
            click_model(&mut h, p(260.0, 130.0));
        } else {
            press(&mut h, egui::Key::Enter);
        }
        assert!(eq_len(level(dims(&h).last().expect("置いた")), 170.0));
        press(&mut h, egui::Key::Escape);
    }
    // 下側なら、下へ。
    run(&mut h, "D");
    click_model(&mut h, p(250.0, 100.0));
    hover_model(&mut h, p(260.0, 60.0));
    type_text(&mut h, "70");
    press(&mut h, egui::Key::Enter);
    assert!(eq_len(level(dims(&h).last().expect("置いた")), 30.0));
}

/// 3 つ並んだ部屋。
fn rooms() -> Vec<Geometry> {
    vec![
        Geometry::Polyline(Polyline::rectangle(p(100.0, 100.0), p(500.0, 300.0))),
        line((230.0, 100.0), (230.0, 300.0)),
        line((380.0, 100.0), (380.0, 300.0)),
    ]
}

/// 受け入れ基準: 部屋 3 つの連続寸法と全体の寸法が、`D` のほかはキーを打たずに入る。
#[test]
fn rooms_are_dimensioned_without_typing() {
    let mut h = with(rooms());
    run(&mut h, "D");
    for x in [100.0, 230.0] {
        click_model(&mut h, p(x, 300.0));
    }
    click_model(&mut h, p(165.0, 330.0));
    for x in [380.0, 500.0] {
        hover_model(&mut h, p(x, 300.0));
        assert_eq!(preview(&h).len(), 1, "続きが見える");
        click_model(&mut h, p(x, 300.0));
    }
    assert_eq!(labels(&h), vec!["130", "150", "120"]);
    let first = level(&dims(&h)[0]);
    assert!(dims(&h).iter().all(|d| eq_len(level(d), first)));

    // 全体は、両端から測り直す。1 段外の所にそろう。
    for x in [100.0, 500.0] {
        click_model(&mut h, p(x, 300.0));
    }
    let scale = dims(&h)[0].style.scale;
    let row = 7.0 * scale;
    let near = p(300.0, first + row + h.state().viewport.px_to_model_len(3.0));
    click_model(&mut h, near);
    assert_eq!(labels(&h).last().map(String::as_str), Some("400"));
    assert!(eq_len(level(&dims(&h)[3]), first + row));
    assert_eq!(errors(&h), Vec::<String>::new());
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.has_active_tool(), "最初へ戻る");
    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool());
    for left in [3, 2, 1, 0] {
        run(&mut h, "U");
        assert_eq!(dims(&h).len(), left);
    }
}

/// 同じ高さの寸法線にそろう。そろえた相手まで点線が出て、そろえた所に入る。
#[test]
fn dimension_lines_line_up() {
    let walls = [
        line((100.0, 100.0), (250.0, 100.0)),
        line((350.0, 120.0), (500.0, 120.0)),
    ];
    let mut h = with(walls.to_vec());
    run(&mut h, "D");
    click_model(&mut h, p(150.0, 100.0));
    click_model(&mut h, p(160.0, 170.0));
    press(&mut h, egui::Key::Enter);
    click_model(&mut h, p(390.0, 120.0));
    let to = level(&dims(&h)[0]);
    let guides = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        app.session.guides(app.cursor_model, &app.doc).len()
    };
    hover_model(&mut h, p(400.0, to + 40.0));
    assert_eq!(guides(&h), 0, "離れていれば、そろえない");
    hover_model(&mut h, p(400.0, to + 3.0));
    assert_eq!(guides(&h), 1);
    click_model(&mut h, p(400.0, to + 3.0));
    assert!(eq_len(level(&dims(&h)[1]), to));
}

/// 狭い寸法の先に続けると、前の数字は隣の上に残らず、自分の範囲の外側へ上がる。取り消しは 1 回で両方戻る。
#[test]
fn numbers_of_narrow_dimensions_stay_over_their_own_span() {
    let xs = [100.0, 200.0, 206.25, 212.5, 218.75, 400.0, 500.0];
    let marks = xs.map(|x| line((x, 100.0), (x, 200.0)));
    // 寸法線が、測る点の上でも下でも同じ。
    for (y, line_at) in [(200.0, 260.0), (100.0, 40.0)] {
        let mut h = with(marks.to_vec());
        run(&mut h, "D");
        for at in [p(xs[0], y), p(xs[1], y), p(150.0, line_at)] {
            click_model(&mut h, at);
        }
        for x in &xs[2..] {
            click_model(&mut h, p(*x, y));
        }
        assert_eq!(labels(&h), ["100", "6.25", "6.25", "6.25", "181.25", "100"]);
        let made = dims(&h);
        let texts: Vec<Point2> = made.iter().map(|d| d.parts().text.position).collect();
        for k in [1, 2] {
            let middle = f64::midpoint(xs[k], xs[k + 1]);
            assert!(eq_len(texts[k].x, middle), "{k}: {:?}", texts[k]);
            let out = (line_at - y).signum();
            assert!(
                (texts[k].y - level(&made[k])) * out > 0.0,
                "{y} {:?} {}",
                texts[k],
                level(&made[k])
            );
        }
        // 先が広ければ、今までどおり、寸法線の続きの上。
        for k in [0, 3, 4, 5] {
            assert_eq!(made[k].text_at, None, "{k}");
        }
        let boxes: Vec<_> = made.iter().map(|d| d.parts().text.bbox()).collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[..i] {
                assert!(!a.intersects(b), "数字が重ならない: {boxes:?}");
            }
        }
        for left in (0..5).rev() {
            run(&mut h, "U");
            assert_eq!(dims(&h).len(), left + 1);
        }
        assert_eq!(errors(&h), Vec::<String>::new());
    }
}

/// 狭い寸法の先が少し広く、数字が真ん中に収まるとき、2 つの数字は続けて読めない。同じ高さなら字 1 つ分は離れ、
/// 離れないなら前の数字が上がる。
#[test]
fn a_narrow_number_does_not_run_into_the_next_one() {
    let mut raised = Vec::new();
    for width in (20..=80).step_by(6).map(f64::from) {
        let xs = [100.0, 200.0, 203.0, 203.0 + width];
        let mut h = with(xs.map(|x| line((x, 100.0), (x, 200.0))).to_vec());
        run(&mut h, "D");
        for at in [p(xs[0], 200.0), p(xs[1], 200.0), p(150.0, 260.0)] {
            click_model(&mut h, at);
        }
        for x in &xs[2..] {
            click_model(&mut h, p(*x, 200.0));
        }
        assert_eq!(labels(&h), ["100", "3", format!("{width}").as_str()]);
        let made = dims(&h);
        let [narrow, next] = [1, 2].map(|k| made[k].parts().text.bbox());
        assert!(!narrow.intersects(&next), "{width}: 重ならない");
        let letter = made[1].style.text_height * made[1].style.scale;
        let gap = next.min.x - narrow.max.x;
        let is_raised = made[1].text_at.is_some();
        // 範囲（bbox）には字の周りの余白が入っているので、測った間は、字の間より少し狭い。
        assert!(is_raised || gap > 0.5 * letter, "{width}: {gap} {letter}");
        raised.push(is_raised);
    }
    assert!(raised[0], "狭いうちは上がる");
    assert!(!raised[raised.len() - 1], "十分に広ければ、そのまま");
}

/// `B` で、同じ端から測る寸法を段にして重ねる。
#[test]
fn rows_are_stacked_from_the_same_end() {
    let mut h = with(rooms());
    run(&mut h, "D");
    for x in [100.0, 230.0] {
        click_model(&mut h, p(x, 300.0));
    }
    click_model(&mut h, p(165.0, 320.0));
    run(&mut h, "B");
    for x in [380.0, 500.0] {
        click_model(&mut h, p(x, 300.0));
    }
    assert_eq!(labels(&h), vec!["130", "280", "400"]);
    let row = 7.0 * dims(&h)[0].style.scale;
    let levels: Vec<f64> = dims(&h).iter().map(level).collect();
    assert!(eq_len(levels[1] - levels[0], row) && eq_len(levels[2] - levels[1], row));
}

/// 大きさは最初の 1 つで決まって知らせ、2 つ目からは変わらない。`S` で変えると、今ある寸法もそろう。
#[test]
fn the_scale_is_decided_once_and_can_be_changed_for_all() {
    let mut h = with(rooms());
    run(&mut h, "D");
    click_model(&mut h, p(165.0, 100.0));
    click_model(&mut h, p(165.0, 60.0));
    let first = dims(&h)[0].style;
    let px = first.text_height * first.scale / h.state().viewport.px_to_model_len(1.0);
    // 1・2・5 の並びに丸めるので、14px から √2.5 倍までずれる。
    assert!((8.8..=22.2).contains(&px), "{px}px");
    assert!(shows(&h, "寸法の大きさ: "), "決めた尺度を知らせる");
    assert_eq!(h.state().doc.settings().dim_style, Some(first));

    press(&mut h, egui::Key::Enter);
    for text in ["S", "1:20", "Y"] {
        run(&mut h, text);
    }
    assert!(eq_len(dims(&h)[0].style.scale, 20.0));
    assert!(shows(&h, "寸法の大きさ: 1:20"));
    run(&mut h, "U");
    assert_eq!(dims(&h)[0].style, first, "1 回で寸法も設定も戻る");
    assert_eq!(h.state().doc.settings().dim_style, Some(first));

    press(&mut h, egui::Key::Escape);
    for text in ["D", "S", "2:1", "N"] {
        run(&mut h, text);
    }
    assert_eq!(dims(&h)[0].style, first, "今あるものは変えない");
    click_model(&mut h, p(165.0, 300.0));
    click_model(&mut h, p(165.0, 340.0));
    assert!(eq_len(dims(&h)[1].style.scale, 0.5));
    for bad in ["0", "-3", "1:0", "abc"] {
        run(&mut h, "S");
        run(&mut h, bad);
        assert!(
            errors(&h).last().is_some_and(|e| e.contains("尺度")),
            "{bad}"
        );
        press(&mut h, egui::Key::Enter);
    }
}

/// 文字・尺度を聞いている間の `Esc` は、1 段だけ戻す。指した所も、付けた寸法も残る（Issue #153）。
#[test]
fn escape_leaves_only_the_question_of_an_option() {
    let mut h = with(rooms());
    run(&mut h, "D");
    click_model(&mut h, p(165.0, 100.0));
    for option in ["T", "S"] {
        run(&mut h, option);
        type_text(&mut h, "5");
        // 1 回目は、打ちかけの文字だけを消す。
        press(&mut h, egui::Key::Escape);
        assert!(!shows(&h, "別の線か位置を指定"), "{option}");
        press(&mut h, egui::Key::Escape);
        assert!(shows(&h, "別の線か位置を指定"), "{option}");
    }
    click_model(&mut h, p(165.0, 60.0));
    assert_eq!(labels(&h), vec!["400"]);

    // 合わせるかを聞く所からは、尺度の問いへ。
    let before = dims(&h);
    run(&mut h, "S");
    run(&mut h, "1:20");
    assert!(shows(&h, "大きさに合わせますか"));
    press(&mut h, egui::Key::Escape);
    assert!(shows(&h, "寸法の尺度を指定"));
    press(&mut h, egui::Key::Escape);
    assert!(h.state().session.has_active_tool());
    assert_eq!(dims(&h), before);
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().session.has_active_tool());
}

/// ひな形 `T` は次の 1 つだけ。置いた後は、ダブルクリックで直せる。
#[test]
fn the_words_of_a_dimension() {
    let mut h = with(rooms());
    run(&mut h, "D");
    run(&mut h, "T");
    assert_eq!(h.state().session.cmdline.input(), "<>");
    command(&mut h, egui::Key::A);
    run(&mut h, "4-%%c<>H7");
    click_model(&mut h, p(165.0, 100.0));
    click_model(&mut h, p(165.0, 60.0));
    assert_eq!(labels(&h), vec!["4-φ400H7"]);
    click_model(&mut h, p(500.0, 160.0));
    click_model(&mut h, p(540.0, 170.0));
    assert_eq!(labels(&h)[1], "200");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    let double_click = |h: &mut Harness<'_, CadApp>, d: &Dimension| {
        let ends = d.line_ends();
        let at = Line::new(ends[0], ends[1]).point_at(0.25);
        let pos = h.state().viewport.model_to_screen(at);
        double_click(h, pos);
    };
    let second = dims(&h)[1].clone();
    double_click(&mut h, &second);
    assert_eq!(h.state().session.active_command(), Some("DIMTEXT"));
    assert_eq!(h.state().session.cmdline.input(), "<>");
    type_text(&mut h, " 以上");
    press(&mut h, egui::Key::Enter);
    assert_eq!(labels(&h)[1], "200 以上");
    assert!(!h.state().session.has_active_tool());
    run(&mut h, "U");
    assert_eq!(labels(&h)[1], "200");
}

/// `P` か、次の点の決め方を選んでいる間は、図形の途中でも点を指せる。
#[test]
fn the_middle_of_a_shape_can_be_a_point() {
    let middle = p(300.0, 100.0);
    let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
    for how in ["P", "MID"] {
        run(&mut h, "D");
        run(&mut h, how);
        click_model(&mut h, middle);
        assert!(shows(&h, "2 点目"), "{how}");
        click_model(&mut h, p(500.0, 100.0));
        click_model(&mut h, p(400.0, 180.0));
        assert_eq!(labels(&h).last().map(String::as_str), Some("200"), "{how}");
        press(&mut h, egui::Key::Escape);
    }
}

/// 図形を選ぶクリックがダブルクリックになっても、線の上に寸法線を置かない。
#[test]
fn a_double_click_does_not_place_the_line_on_the_wall() {
    let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
    run(&mut h, "D");
    click_model(&mut h, p(250.0, 100.0));
    click_model(&mut h, p(250.0, 100.0));
    assert!(dims(&h).is_empty());
    assert!(errors(&h).last().is_some_and(|e| e.contains("近すぎます")));
    click_model(&mut h, p(250.0, 150.0));
    assert_eq!(labels(&h), vec!["400"]);
}

/// 種類を決めて始めるコマンド。合わない図形は断る。
#[test]
fn the_commands_for_one_kind() {
    let circle = Geometry::Circle(Circle::new(p(300.0, 250.0), 80.0));
    let slope = line((100.0, 100.0), (500.0, 130.0));
    let mut h = with(vec![circle, slope]);
    let (on, out, wall) = (p(380.0, 250.0), p(430.0, 300.0), p(180.0, 106.0));
    for (name, on, at, label) in [
        ("DRA", on, out, "R80"),
        ("DDI", on, out, "φ160"),
        ("DLI", wall, p(300.0, 60.0), "400"),
        ("DAL", wall, p(560.0, 60.0), "401.12"),
    ] {
        run(&mut h, name);
        click_model(&mut h, on);
        click_model(&mut h, at);
        assert_eq!(labels(&h).last().map(String::as_str), Some(label), "{name}");
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);
    }
    run(&mut h, "DRA");
    click_model(&mut h, wall);
    assert!(errors(&h).last().is_some_and(|e| e.contains("円か円弧")));
    assert_eq!(dims(&h).len(), 4);
}

/// ロックしたレイヤの線は図形として拾わない。クリックした所は点になるので、2 点で測れる。
#[test]
fn a_locked_wall_is_measured_by_its_points() {
    let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    let app = h.state_mut();
    app.session.apply_external(Box::new(lock), &mut app.doc);
    settle(&mut h);
    run(&mut h, "D");
    click_model(&mut h, p(100.0, 100.0));
    click_model(&mut h, p(500.0, 100.0));
    click_model(&mut h, p(300.0, 150.0));
    let made = dims(&h);
    assert!(matches!(made[0].shape, DimShape::Linear { .. }), "{made:?}");
}

/// 受け入れ基準: 線を伸ばすと寸法の値も変わり、`Ctrl+Z` 1 回で両方戻る。グリップ・STRETCH・MOVE で。
#[test]
fn a_dimension_follows_the_shape_it_measures() {
    for (how, after) in [("グリップ", "500"), ("STRETCH", "500"), ("MOVE", "400")] {
        let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
        run(&mut h, "D");
        click_model(&mut h, p(250.0, 100.0));
        click_model(&mut h, p(260.0, 160.0));
        press(&mut h, egui::Key::Escape);
        let before = drawing(&h);
        match how {
            "グリップ" => {
                click_model(&mut h, p(200.0, 100.0));
                click_model(&mut h, p(500.0, 100.0));
                run(&mut h, "@100,0");
            }
            "STRETCH" => {
                // 線の右端だけを囲む。寸法は選ばない。
                let pos = |x, y| h.state().viewport.model_to_screen(p(x, y));
                let (from, to) = (pos(530.0, 80.0), pos(470.0, 104.0));
                drag(&mut h, egui::PointerButton::Primary, from, to);
                for text in ["S", "0,0", "100,0"] {
                    run(&mut h, text);
                }
            }
            _ => {
                click_model(&mut h, p(200.0, 100.0));
                for text in ["MOVE", "0,0", "0,30"] {
                    run(&mut h, text);
                }
            }
        }
        assert_eq!(labels(&h), vec![after], "{how}");
        let is_told = shows(&h, "寸法 1 つの値が変わりました");
        assert_eq!(is_told, how != "MOVE", "{how}");
        let Geometry::Line(wall) = drawing(&h)[0].1.geom.clone() else {
            panic!("線のはず");
        };
        let points = dims(&h)[0].shape.measured_points();
        assert_eq!(points, vec![wall.a, wall.b], "{how}");
        press(&mut h, egui::Key::Escape);
        run(&mut h, "U");
        assert_eq!(drawing(&h), before, "{how}: 1 回で両方戻る");
    }
}

/// 設定で切れる。
#[test]
fn following_can_be_turned_off() {
    let mut h = with(vec![line((100.0, 100.0), (500.0, 100.0))]);
    let app = h.state_mut();
    let settings = crate::tools::ToolSettings {
        dimensions_follow: false,
        ..app.session.tool_settings()
    };
    app.session.set_tool_settings(settings);
    run(&mut h, "D");
    click_model(&mut h, p(250.0, 100.0));
    click_model(&mut h, p(260.0, 160.0));
    press(&mut h, egui::Key::Escape);
    let before = dims(&h);
    click_model(&mut h, p(200.0, 100.0));
    for text in ["MOVE", "0,0", "0,30"] {
        run(&mut h, text);
    }
    assert_eq!(dims(&h), before);
}

/// 端が変わる編集（TRIM・EXTEND・FILLET・CHAMFER）では、測る点は元の角に残る（ADR-0069）。
#[test]
fn cutting_and_rounding_leave_the_measured_points() {
    let floor = line((100.0, 100.0), (500.0, 100.0));
    let post = line((400.0, 60.0), (400.0, 300.0));
    let wall = line((500.0, 100.0), (500.0, 300.0));
    let far = line((560.0, 60.0), (560.0, 300.0));
    for (how, other, clicks) in [
        ("TRIM", post, vec![p(450.0, 100.0)]),
        ("EXTEND", far, vec![p(450.0, 100.0)]),
        (
            "FILLET",
            wall.clone(),
            vec![p(300.0, 100.0), p(500.0, 200.0)],
        ),
        ("CHAMFER", wall, vec![p(300.0, 100.0), p(500.0, 200.0)]),
    ] {
        let mut h = with(vec![floor.clone(), other]);
        run(&mut h, "D");
        click_model(&mut h, p(250.0, 100.0));
        click_model(&mut h, p(260.0, 40.0));
        press(&mut h, egui::Key::Escape);
        let (before, placed) = (drawing(&h), dims(&h));
        assert_eq!(placed.len(), 1);
        run(&mut h, how);
        for at in clicks {
            click_model(&mut h, at);
        }
        press(&mut h, egui::Key::Escape);
        assert_eq!(errors(&h), Vec::<String>::new(), "{how}");
        assert_ne!(drawing(&h)[0], before[0], "{how}: 線の端は変わった");
        assert_eq!(dims(&h), placed, "{how}");
    }
}

/// 寸法の線は、TRIM・EXTEND の相手にならない。寸法そのものも切れない。
#[test]
fn a_dimension_is_not_a_cutting_edge() {
    // 縦の寸法の寸法線（x = 300 あたり）が、横の線をまたぐ。
    let wall = line((200.0, 50.0), (200.0, 300.0));
    let crossed = line((250.0, 150.0), (500.0, 150.0));
    let mut h = with(vec![wall, crossed]);
    run(&mut h, "D");
    click_model(&mut h, p(200.0, 220.0));
    click_model(&mut h, p(300.0, 220.0));
    press(&mut h, egui::Key::Escape);
    assert_eq!(labels(&h), vec!["250"]);
    let before = drawing(&h);
    for how in ["TRIM", "EXTEND"] {
        run(&mut h, how);
        click_model(&mut h, p(450.0, 150.0));
        click_model(&mut h, p(300.0, 250.0));
        press(&mut h, egui::Key::Escape);
        assert_eq!(drawing(&h), before, "{how}");
    }
}

fn note(x: f64, y: f64) -> Text {
    Text {
        wrap_width: Some(80.0),
        ..Text::new(p(x, y), 10.0, "居間")
    }
}

/// 高さ・折り返しの幅が `ratio` 倍になった文字。
fn scaled(text: &Text, ratio: f64) -> Text {
    Text {
        height: text.height * ratio,
        wrap_width: text.wrap_width.map(|w| w * ratio),
        ..text.clone()
    }
}

fn texts(h: &Harness<'_, CadApp>) -> Vec<Text> {
    let shapes = drawing(h).into_iter().map(|(_, e)| e.geom);
    shapes
        .filter_map(|g| match g {
            Geometry::Text(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// 尺度に合わせると、文字の高さと折り返しの幅も同じ割合で変わり、1 回で戻る。ロックしたレイヤは変わらない。
#[test]
fn texts_are_resized_with_the_scale() {
    let first = note(100.0, 200.0);
    let mut h = with(vec![Geometry::Text(first.clone())]);
    for text in ["D", "S", "10"] {
        run(&mut h, text);
    }
    assert_eq!(
        texts(&h),
        vec![first.clone()],
        "前の尺度が無いので、変えない"
    );
    for text in ["S", "20", "Y"] {
        run(&mut h, text);
    }
    assert_eq!(texts(&h), vec![scaled(&first, 2.0)]);
    run(&mut h, "U");
    assert_eq!(texts(&h), vec![first.clone()]);

    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    let app = h.state_mut();
    app.doc.apply(Box::new(lock)).expect("ロック");
    settle(&mut h);
    press(&mut h, egui::Key::Escape);
    for text in ["D", "S", "20"] {
        run(&mut h, text);
    }
    assert_eq!(texts(&h), vec![first], "ロックしたレイヤ");
}

/// コンポーネントの編集中は、高さが式で決まる文字だけを変えない。
#[test]
fn a_text_with_a_bound_height_keeps_it() {
    let mut h = with(Vec::new());
    let contents =
        [note(0.0, 0.0), note(0.0, 60.0)].map(|t| Entity::new(Geometry::Text(t), LayerId::ZERO));
    let define = DefineComponent::new("TEST", "札", Point2::ORIGIN, contents.into());
    let doc = &mut h.state_mut().doc;
    doc.apply(Box::new(define)).expect("定義");
    let def = doc.definitions().by_name("札").expect("札");
    let params = vec![ParamDecl::number("高さ", 10.0)];
    let bound = Binding::new(0, Slot::TextHeight, parse("高さ").expect("解析"));
    let at = Placement::at(p(200.0, 200.0));
    for cmd in [
        Box::new(SetDefinitionParams::new("TEST", def, params)) as Box<dyn Command>,
        Box::new(SetBinding::new("TEST", def, bound)),
        Box::new(InsertInstance::new("TEST", def, at, LayerId::ZERO)),
    ] {
        doc.apply(cmd).expect("下ごしらえ");
    }
    settle(&mut h);
    for text in ["D", "S", "10"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Escape);
    // 1 つ目の字の足もと。
    enter_edit(&mut h, p(205.0, 203.0));
    let before = texts(&h);
    assert_eq!(before.len(), 2);
    for text in ["D", "S", "20", "Y"] {
        run(&mut h, text);
    }
    assert_eq!(texts(&h), vec![before[0].clone(), scaled(&before[1], 2.0)]);
}

/// 変換を決めた `Enter` は、確定と同じフレームに届いても、文字の入力を終わらせない。
#[test]
fn the_enter_of_a_conversion_does_not_end_the_words() {
    let mut h = with(rooms());
    let convert = |h: &mut Harness<'_, CadApp>| {
        frame(h, [preedit("いじょう")]);
        settle(h);
        let mut events = vec![preedit(""), commit("以上")];
        events.extend(key(egui::Key::Enter));
        frame(h, events);
        settle(h);
        assert_eq!(h.state().session.cmdline.input(), "<>以上");
    };
    run(&mut h, "D");
    run(&mut h, "T");
    convert(&mut h);
    type_text(&mut h, "!");
    press(&mut h, egui::Key::Enter);
    click_model(&mut h, p(165.0, 100.0));
    click_model(&mut h, p(165.0, 60.0));
    assert_eq!(labels(&h), vec!["400以上!"]);
    press(&mut h, egui::Key::Escape);

    let dim = dims(&h)[0].clone();
    let restore = Dimension {
        text: None,
        ..dim.clone()
    };
    let id = drawing(&h)
        .into_iter()
        .find(|(_, e)| matches!(e.geom, Geometry::Dimension(_)));
    let id = id.expect("寸法").0;
    let cmd = ReplaceGeometries::one("TEST", id, Geometry::Dimension(Box::new(restore)));
    h.state_mut()
        .doc
        .apply(Box::new(cmd))
        .expect("ひな形を外す");
    settle(&mut h);
    let ends = dim.line_ends();
    let at = Line::new(ends[0], ends[1]).point_at(0.25);
    let pos = h.state().viewport.model_to_screen(at);
    double_click(&mut h, pos);
    convert(&mut h);
    assert_eq!(h.state().session.active_command(), Some("DIMTEXT"));
    press(&mut h, egui::Key::Enter);
    assert_eq!(labels(&h), vec!["400以上"]);
    assert!(
        !h.state().session.has_active_tool(),
        "次の Enter まで取らない"
    );
}

/// 2 本目の線に乗せている間は、カーソルが線のどちら側にずれても、小さいほうの角を見せる。
#[test]
fn hovering_the_second_line_shows_the_small_angle() {
    let lines = [
        ((100.0, 100.0), (400.0, 100.0)),
        ((100.0, 100.0), (300.0, 300.0)),
    ];
    for (first, second) in [
        (p(330.0, 100.0), p(220.0, 220.0)),
        (p(220.0, 220.0), p(330.0, 100.0)),
    ] {
        let mut h = with(lines.map(|(a, b)| line(a, b)).into());
        run(&mut h, "D");
        click_model(&mut h, first);
        for off in [-3.0, 0.0, 3.0] {
            hover_model(&mut h, p(second.x, second.y + off));
            assert_eq!(sample(&h).label(), "45°", "{off}");
        }
    }
}

/// 図形を変えて値が変わった寸法と、付いてこなかった寸法の数を知らせる。
#[test]
fn what_happened_to_the_dimensions_is_told() {
    let (a, b) = (p(100.0, 100.0), p(400.0, 100.0));
    let shape = DimShape::Linear {
        a,
        b,
        angle: None,
        line_at: p(100.0, 60.0),
    };
    let dim = Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())));
    let changed = "寸法 1 つの値が変わりました";
    let left = "寸法 1 つは付いてきていません";
    for (command, words, told) in [
        ("MOVE", &["0,0", "50,0"][..], None),
        ("ROTATE", &["0,0", "90"][..], Some(left)),
        ("SCALE", &["0,0", "2"][..], Some(left)),
    ] {
        let mut h = with(vec![Geometry::Line(Line::new(a, b)), dim.clone()]);
        let id = drawing(&h)[0].0;
        h.state_mut().session.selection.insert(id);
        run(&mut h, command);
        for word in words {
            run(&mut h, word);
        }
        for text in [changed, left] {
            assert_eq!(shows(&h, text), told == Some(text), "{command}: {text}");
        }
    }
}

/// 続けて並べた寸法の 1 つを、つまみで上げ下げすると、付けるときと同じように隣の高さへそろう。打った値はそのまま。
#[test]
fn a_dimension_line_grip_lines_up_with_its_neighbor() {
    let mut h = with(rooms());
    run(&mut h, "D");
    for x in [100.0, 230.0] {
        click_model(&mut h, p(x, 300.0));
    }
    click_model(&mut h, p(165.0, 320.0));
    click_model(&mut h, p(380.0, 300.0));
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Enter);
    let row = level(&dims(&h)[0]);
    let (id, _) = drawing(&h).pop().unwrap();
    let guides = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        app.session.guides(app.cursor_model, &app.doc).len()
    };
    let grab = |h: &mut Harness<'_, CadApp>, y: f64| {
        press(h, egui::Key::Escape);
        h.state_mut().session.selection.insert(id);
        settle(h);
        click_model(h, p(380.0, y));
        assert!(h.state().session.is_gripping());
    };

    grab(&mut h, row);
    hover_model(&mut h, p(385.0, row + 40.0));
    assert_eq!(guides(&h), 0, "離れていれば、そろえない");
    click_model(&mut h, p(385.0, row + 40.0));
    let raised = level(&dims(&h)[1]);
    assert!((raised - row - 40.0).abs() < 1.0, "{raised}");

    grab(&mut h, raised);
    hover_model(&mut h, p(385.0, row + 3.0));
    assert_eq!(guides(&h), 1, "相手まで点線が出る");
    let shown = preview(&h);
    click_model(&mut h, p(385.0, row + 3.0));
    assert!(eq_len(level(&dims(&h)[1]), row), "隣と同じ高さ");
    assert_eq!(shown, [Geometry::Dimension(Box::new(dims(&h)[1].clone()))]);
    assert!(eq_len(level(&dims(&h)[0]), row), "隣は動かない");

    // 打った座標は、近くてもそのまま入る。
    grab(&mut h, row);
    run(&mut h, "@0,3");
    assert!(eq_len(level(&dims(&h)[1]), row + 3.0));
}

/// 続けて並べる間も、`T` と `S` が使えることがヒントに出る。プロンプトは長くしない。
#[test]
fn the_hint_offers_text_and_scale_between_dimensions() {
    let mut h = with(rooms());
    run(&mut h, "D");
    for x in [100.0, 230.0] {
        click_model(&mut h, p(x, 300.0));
    }
    click_model(&mut h, p(165.0, 320.0));
    let shown = super::hint::hint_actions(&h).expect("ヒントが出ている");
    for key in ["T", "S", "B", "P"] {
        let count = shown.items.iter().filter(|a| a.key == key).count();
        assert_eq!(count, 1, "{key}: {shown:?}");
    }
    assert!(!h.state().session.prompt().contains("文字(T)"));
    for (key, asks) in [("T", "寸法の文字"), ("S", "寸法の尺度")] {
        run(&mut h, key);
        assert!(h.state().session.prompt().starts_with(asks));
        press(&mut h, egui::Key::Enter);
    }
}

/// `L` で、これから置く寸法の文字の位置を切り替える。図面と一緒に覚え、今ある寸法は変えない。1 回ずつ戻せる。
#[test]
fn the_text_of_new_dimensions_can_go_between_the_line() {
    use cad_core::dimension::TextPlace;
    let mut h = with(rooms());
    run(&mut h, "D");
    click_model(&mut h, p(165.0, 100.0));
    click_model(&mut h, p(165.0, 60.0));
    let first = dims(&h).remove(0);
    assert_eq!(first.style.text_place, TextPlace::Above);
    press(&mut h, egui::Key::Enter);
    let place = |h: &Harness<'_, CadApp>| h.state().doc.settings().dim_style.map(|s| s.text_place);
    let prompt = |h: &Harness<'_, CadApp>| h.state().session.prompt();
    assert!(prompt(&h).contains("文字の位置(L)=線の上]"));
    for (want, name) in [
        (TextPlace::Between, "線の間"),
        (TextPlace::Level, "線の間（水平）"),
        (TextPlace::Above, "線の上"),
        (TextPlace::Between, "線の間"),
    ] {
        run(&mut h, "L");
        assert_eq!(place(&h), Some(want));
        let now = format!("文字の位置(L)={name}]");
        assert!(prompt(&h).contains(&now), "{}", prompt(&h));
        assert!(shows(&h, &format!("文字の位置(L)={name}")), "{name}");
        assert!(shows(&h, &format!("寸法の文字の位置: {name}（L で変更）")));
    }
    // 位置を決める前の見本にも、すぐ出る。
    click_model(&mut h, p(165.0, 300.0));
    hover_model(&mut h, p(165.0, 340.0));
    assert_eq!(sample(&h).style.text_place, TextPlace::Between);
    run(&mut h, "L");
    assert_eq!(sample(&h).style.text_place, TextPlace::Level);
    click_model(&mut h, p(165.0, 340.0));
    assert_eq!(dims(&h)[0], first);
    let level = DimStyle {
        text_place: TextPlace::Level,
        ..first.style
    };
    assert_eq!(dims(&h)[1].style, level);
    let shown = super::hint::hint_actions(&h).expect("ヒントが出ている");
    assert_eq!(shown.items.iter().filter(|a| a.key == "L").count(), 1);

    // 尺度を決める前でも切り替えられる。文字や尺度を聞いている間の L は、その答え。
    let mut h = with(rooms());
    for text in ["D", "L", "T", "L"] {
        run(&mut h, text);
    }
    assert_eq!(place(&h), Some(TextPlace::Between));
    click_model(&mut h, p(165.0, 100.0));
    click_model(&mut h, p(165.0, 60.0));
    let dim = dims(&h).remove(0);
    assert_eq!(
        (dim.label().as_str(), dim.style.text_place),
        ("400L", TextPlace::Between)
    );
}
