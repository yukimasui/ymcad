//! 測る（DIST・ID。Issue #126 の段階 1）。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::redo_ids::{errors, run};
use super::view_moves::draw_line;
use super::{app, click, hover, press, CadApp, LineKind};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

fn click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    click(h, at);
}

fn hover_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    hover(h, at);
}

/// カーソルのそばの値。
fn readout(h: &Harness<'_, CadApp>) -> Option<String> {
    let app = h.state();
    app.session.readout(app.cursor_model, &app.doc)
}

/// 履歴に残った答え。
fn answers(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    lines
        .filter(|l| l.kind == LineKind::Info)
        .map(|l| l.text.clone())
        .filter(|t| t.starts_with("長さ ") || t.starts_with("座標 "))
        .collect()
}

fn last_line(h: &Harness<'_, CadApp>) -> String {
    let lines = h.state().session.cmdline.history();
    lines.last().expect("履歴がある").text.clone()
}

/// 端点が (50,50)・(350,250) の線。
fn with_a_line() -> Harness<'static, CadApp> {
    let mut h = app();
    draw_line(&mut h, ["50,50", "350,250"]);
    h
}

/// 線の両端を 2 回クリックするだけで、長さ・横と縦の差・角度が分かる。続けて指すと合計も。動かしている
/// 間に見えていた値が、そのまま履歴に残る。
#[test]
fn two_clicks_measure_and_more_clicks_add_up() {
    let mut h = with_a_line();
    run(&mut h, "DI");
    assert_eq!(readout(&h), None, "1 点目の前は、測るものが無い");
    click_at(&mut h, p(50.0, 50.0));
    hover_at(&mut h, p(350.0, 250.0));
    let first = "長さ 360.5551 横 300 縦 200 角度 33.69°";
    assert_eq!(readout(&h).as_deref(), Some(first));
    click_at(&mut h, p(350.0, 250.0));
    assert_eq!(answers(&h), [first]);

    // 続きは、左下へ戻る向き。差は正の数で、向きは角度で分かる。
    run(&mut h, "@-300,-200");
    let second = "長さ 360.5551 横 300 縦 200 角度 213.69° 合計 721.1103";
    assert_eq!(answers(&h), [first, second]);

    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(last_line(&h), second, "終えても、答えが最後の行に残る");
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 測っても図面は変わらない。「変更あり」にならず、直前の操作の取り消しも、やり直しもそのまま。
#[test]
fn measuring_leaves_the_drawing_alone() {
    let mut h = with_a_line();
    draw_line(&mut h, ["50,200", "100,200"]);
    run(&mut h, "U");
    h.state_mut().doc.mark_saved(None);
    let before = h.state().doc.revision();
    for script in [&["DI", "0,0", "30,40", "30,0", "U", ""][..], &["ID", "7,8"]] {
        for text in script {
            run(&mut h, text);
        }
        assert!(!h.state().session.has_active_tool(), "{script:?}");
        assert_eq!(h.state().doc.revision(), before, "{script:?}");
        assert!(!h.state().doc.is_dirty(), "{script:?}");
    }
    assert_eq!(h.state().doc.entities().len(), 1);
    run(&mut h, "REDO");
    assert_eq!(h.state().doc.entities().len(), 2, "やり直しが残っている");
}

/// `U` で 1 点戻ると、合計もその分だけ減る。戻り切った後にやめれば、測っていないので「取り消し」。
#[test]
fn undo_takes_back_one_point() {
    let mut h = app();
    for text in ["DIST", "0,0", "100,0", "100,900", "U", "100,50"] {
        run(&mut h, text);
    }
    assert_eq!(
        answers(&h).last().map(String::as_str),
        Some("長さ 50 横 0 縦 50 角度 90.00° 合計 150")
    );
    run(&mut h, "U");
    run(&mut h, "U");
    press(&mut h, egui::Key::Escape);
    assert_eq!(last_line(&h), "*取り消し*");
}

/// 同じ点は断って、続きを待つ。長さは答えなので、数だけを打っても点にはならない。
#[test]
fn it_refuses_what_it_cannot_measure() {
    let mut h = app();
    for text in ["DIST", "10,10", "10,10", "50"] {
        run(&mut h, text);
    }
    assert_eq!(
        errors(&h),
        ["同じ点が指定されました", "測る点を指定してください"]
    );
    run(&mut h, "10,30");
    assert_eq!(answers(&h), ["長さ 20 横 0 縦 20 角度 90.00°"]);
}

/// 右向きの線がごくわずかに下がっていても、角度は 360 ではなく 0 と出る。
#[test]
fn a_line_that_barely_drops_is_at_zero_degrees() {
    let mut h = app();
    for text in ["DIST", "0,0", "300,-0.001"] {
        run(&mut h, text);
    }
    assert_eq!(answers(&h), ["長さ 300 横 300 縦 0.001 角度 0.00°"]);
}

/// 原点から遠い座標では計算の丸めのずれも大きい。水平な線の縦の差に、そのずれを出さない。
#[test]
fn rounding_far_from_the_origin_is_not_a_difference() {
    let mut h = app();
    let y = 1_000_000_000.0_f64;
    let off = y.next_up();
    assert!(off - y > 0.0, "前提: ずれている");
    run(&mut h, "DIST");
    run(&mut h, &format!("1000000000,{y}"));
    run(&mut h, &format!("1000000300,{off}"));
    assert_eq!(answers(&h), ["長さ 300 横 300 縦 0 角度 0.00°"]);
}

/// 直交（F8）は LINE と同じに効く。
#[test]
fn ortho_works_as_it_does_for_a_line() {
    let mut h = app();
    press(&mut h, egui::Key::F8);
    run(&mut h, "DIST");
    run(&mut h, "100,100");
    click_at(&mut h, p(300.0, 130.0));
    let answers = answers(&h);
    assert!(answers[0].contains(" 縦 0 角度 0.00°"), "{answers:?}");
}

/// ID は、吸い付いた点の座標を入力欄へ写せる形で出して終わる。
#[test]
fn id_tells_the_position_of_a_point() {
    let mut h = with_a_line();
    run(&mut h, "ID");
    let near = screen(&h, p(350.0, 250.0)) + egui::vec2(4.0, 3.0);
    hover(&mut h, near);
    assert_eq!(readout(&h).as_deref(), Some("座標 350,250"));
    click(&mut h, near);
    assert_eq!(answers(&h), ["座標 350,250"]);
    assert!(!h.state().session.has_active_tool());
}
