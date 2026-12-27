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
        .filter(|l| l.kind == LineKind::Answer)
        .map(|l| l.text.clone())
        .collect()
}

pub(super) fn last_line(h: &Harness<'_, CadApp>) -> String {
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

/// 調べた点は、次のコマンドの 1 点目で `@` の基点になる。どこから測ったかも言う。
#[test]
fn a_point_looked_up_is_the_base_of_the_next_command() {
    let mut h = with_a_line();
    run(&mut h, "ID");
    let corner = p(50.0, 50.0);
    click_at(&mut h, corner);
    run(&mut h, "L");
    run(&mut h, "@100,30");
    assert!(
        last_line(&h).contains("前の点 50,50 から"),
        "{}",
        last_line(&h)
    );
    let last = h.state().session.last_point();
    assert_eq!(last, Some(p(150.0, 80.0)));
    // コマンドの中では、いままでどおり直前の点から。
    run(&mut h, "@10,0");
    assert_eq!(h.state().session.last_point(), Some(p(160.0, 80.0)));
    assert!(!last_line(&h).contains("前の点"));
    press(&mut h, egui::Key::Escape);
    // 打った点も同じ。
    run(&mut h, "C");
    run(&mut h, "@0,20");
    assert_eq!(h.state().session.last_point(), Some(p(160.0, 100.0)));
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 取り消した点と、面積を測るときに指した所は、基点にならない。
#[test]
fn a_point_taken_back_is_not_a_base() {
    let mut h = with_a_line();
    for text in ["L", "10,10", "500,10", "U", "", "AA"] {
        run(&mut h, text);
    }
    click_at(&mut h, p(300.0, 100.0));
    press(&mut h, egui::Key::Escape);
    run(&mut h, "L");
    run(&mut h, "@1,2");
    assert_eq!(h.state().session.last_point(), Some(p(11.0, 12.0)));
    // 1 点目を取り消すと、その前のコマンドの点に戻る。
    for text in ["U", "7,7", "U", "@1,2"] {
        run(&mut h, text);
    }
    assert_eq!(h.state().session.last_point(), Some(p(11.0, 12.0)));
}

/// 履歴の答えの数を押すと、その数だけが写る。画面下でも、`F2` の全部の履歴でも。
#[test]
fn clicking_a_number_in_an_answer_copies_it() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = app();
    for text in ["DIST", "0,0", "300,200", ""] {
        run(&mut h, text);
    }
    let answer = answers(&h).remove(0);
    let count = h.state().session.cmdline.history().count();
    for is_full in [false, true] {
        if is_full {
            press(&mut h, egui::Key::F2);
        }
        let rects: Vec<_> = h.get_all_by_label(&answer).map(|n| n.rect()).collect();
        assert_eq!(rects.len(), 1 + usize::from(is_full));
        let top = rects.into_iter().min_by(|a, b| a.top().total_cmp(&b.top()));
        let row = top.expect("答えの行");
        // 「長さ 」は 5 桁分の幅。
        for (at, expected) in [(0.0_f32, None), (0.25, Some("360.5551"))] {
            let pos = egui::pos2(row.left() + 2.0 + at * row.width(), row.center().y);
            hover(&mut h, pos);
            let copied = clicked_copy(&mut h, pos);
            assert_eq!(copied.as_deref(), expected, "{is_full} {at}");
            let told = expected.map(|number| format!("{number} をコピーしました"));
            assert_eq!(told_beside_answer(&h), told, "{is_full} {at}");
        }
    }
    let now = h.state().session.cmdline.history().count();
    assert_eq!(now, count, "答えの行を押し流さない");
}

/// 答えの行の右に出た知らせ。
fn told_beside_answer(h: &Harness<'_, CadApp>) -> Option<String> {
    h.output().shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text().ends_with("しました") => {
            Some(t.galley.text().to_owned())
        }
        _ => None,
    })
}

/// `pos` を押して離したときに、クリップボードへ渡した文字。
fn clicked_copy(h: &mut Harness<'_, CadApp>, pos: egui::Pos2) -> Option<String> {
    let mut copied = None;
    for pressed in [true, false] {
        super::frame(
            h,
            [egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let commands = &h.output().platform_output.commands;
        copied = copied.or(commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        }));
    }
    copied
}
