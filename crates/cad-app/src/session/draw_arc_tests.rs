//! 円弧の区間を引く POLYLINE と、角を丸める RECTANGLE（Issue #120、ADR-0056）。
//!
//! 弧の計算そのものは `cad-core` の `geom` が確かめている。ここで固定するのは、どの入力で
//! どの形になるか・どの段階で何を聞くか・断るときに理由が分かること。

use super::*;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Polyline, Segment};
use std::f64::consts::PI;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn feed(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for t in texts {
        s.handle_submission(Submission::Text((*t).to_owned()), doc);
    }
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

/// 打った結果。最後まで打って、できたポリライン 1 本を返す。
fn draw(texts: &[&str]) -> Polyline {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, texts);
    assert!(errors(&s).is_empty(), "{texts:?}: {:?}", errors(&s));
    if s.has_active_tool() {
        enter(&mut s, &mut doc);
    }
    only_polyline(&doc)
}

fn only_polyline(doc: &Document) -> Polyline {
    let all: Vec<&Entity> = doc.entities().iter().map(|(_, e)| e).collect();
    match all.as_slice() {
        [Entity {
            geom: Geometry::Polyline(poly),
            ..
        }] => poly.clone(),
        other => panic!("ポリラインが 1 本のはず: {other:?}"),
    }
}

fn errors(s: &Session) -> Vec<String> {
    s.cmdline
        .history()
        .filter(|l| l.kind == LineKind::Error)
        .map(|l| l.text.clone())
        .collect()
}

/// 最後に出た案内（赤い行）。
fn last_error(s: &Session) -> String {
    errors(s).pop().unwrap_or_default()
}

/// 頂点のふくらみ。
fn bulges(poly: &Polyline) -> Vec<f64> {
    poly.vertices.iter().map(|v| v.bulge).collect()
}

fn assert_bulges(poly: &Polyline, want: &[f64]) {
    let got = bulges(poly);
    assert!(
        got.len() == want.len() && got.iter().zip(want).all(|(a, b)| eq_len(*a, *b)),
        "ふくらみ {got:?}（{want:?} のはず）"
    );
}

/// ラバーバンド。
fn band(s: &Session, doc: &Document, cursor: Point2) -> Polyline {
    match s.preview(Some(cursor), doc).as_slice() {
        [Geometry::Polyline(poly)] => poly.clone(),
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

// ---- POLYLINE ----------------------------------------------------------------

/// 長穴: 線分 → `A` → 円弧 → `L` → 線分 → `A` → `C`。円弧は直前の線になめらかにつながる。
#[test]
fn a_slot_is_drawn_by_switching_between_lines_and_arcs() {
    let slot = draw(&["PL", "0,0", "10,0", "A", "10,6", "L", "0,6", "A", "C"]);
    assert!(slot.closed);
    assert_eq!(
        slot.points().collect::<Vec<_>>(),
        [p(0.0, 0.0), p(10.0, 0.0), p(10.0, 6.0), p(0.0, 6.0)]
    );
    // 真横へつなぐと半円。どちらも外側（進む向きの右）へふくらむ。
    assert_eq!(bulges(&slot), [0.0, 1.0, 0.0, 1.0]);
    assert!(eq_len(slot.area(), 60.0 + 9.0 * PI));
    assert!(slot.bbox().min.eq_tol(p(-3.0, 0.0)) && slot.bbox().max.eq_tol(p(13.0, 6.0)));
}

/// 最初の区間には直前の向きが無いので、途中の点を聞いて 3 点で決める。次からはなめらかにつなぐ。
#[test]
fn the_first_arc_is_drawn_through_a_point() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["PL", "0,0", "A"]);
    assert!(
        s.prompt().starts_with("円弧の途中の点を指定"),
        "{}",
        s.prompt()
    );
    feed(&mut s, &mut doc, &["5,5"]);
    assert!(s.prompt().starts_with("円弧の終点を指定"), "{}", s.prompt());
    assert_eq!(
        s.last_point(),
        Some(p(5.0, 5.0)),
        "相対座標は直前の点（途中の点）から"
    );
    // 上を通る半円は時計回り。終わりの向き（真下）から、右へ半円でつながって S 字になる。
    feed(&mut s, &mut doc, &["@5,-5", "20,0"]);
    enter(&mut s, &mut doc);
    let wave = only_polyline(&doc);
    assert!(!wave.closed);
    assert_bulges(&wave, &[-1.0, 1.0, 0.0]);
    assert!(wave.bbox().max.eq_tol(p(20.0, 5.0)) && wave.bbox().min.eq_tol(p(0.0, -5.0)));
}

/// `S`: 向きがつながらなくてよい円弧を、途中の点と終点で決める。1 本引いたら、なめらかにつなぐ円弧に戻る。
#[test]
fn s_draws_one_arc_through_a_point() {
    let poly = draw(&["PL", "0,0", "10,0", "A", "S", "15,-5", "20,0", "30,0"]);
    // (10, 0) → (20, 0) を下から回る半円（反時計回り）。最後は真上を向くので、次は上へ出る半円。
    assert_bulges(&poly, &[0.0, 1.0, -1.0, 0.0]);
    assert!(poly.bbox().max.eq_tol(p(30.0, 5.0)) && poly.bbox().min.eq_tol(p(0.0, -5.0)));
}

/// `L` は円弧のどの段階からでも線分に戻す（指しかけた途中の点は捨てる）。
#[test]
fn l_goes_back_to_lines_from_any_arc_stage() {
    for arc_part in [
        &["A"][..],
        &["A", "S"],
        &["A", "S", "12,9"],
        &["A", "10,6", "S"],
    ] {
        let mut texts = vec!["PL", "0,0", "10,0"];
        texts.extend(arc_part);
        texts.extend(["L", "10,20"]);
        let poly = draw(&texts);
        assert_eq!(poly.vertices[poly.vertex_count() - 1].point, p(10.0, 20.0));
        assert!(
            matches!(poly.segments().last(), Some(Segment::Line(_))),
            "{arc_part:?}: {poly:?}"
        );
        assert!(
            poly.points().all(|q| q != p(12.0, 9.0)),
            "途中の点は頂点にならない"
        );
    }
}

/// `C` は円弧でも閉じる。始点と終点だけの円弧なら円になり、3 点の円弧の途中なら指した点を通って閉じる。
#[test]
fn c_closes_with_an_arc() {
    // 上を回って右へ、下を回って戻る。
    let circle = draw(&["PL", "0,0", "A", "5,5", "10,0", "C"]);
    assert!(circle.closed);
    assert_bulges(&circle, &[-1.0, -1.0]);
    assert!(eq_len(circle.area(), -25.0 * PI));

    // 線分に戻して閉じれば半円の板（頂点 2 つで閉じられる）。
    let half = draw(&["PL", "0,0", "A", "5,5", "10,0", "L", "C"]);
    assert_bulges(&half, &[-1.0, 0.0]);
    assert!(half.closed);

    let through = draw(&["PL", "0,0", "10,0", "A", "S", "5,5", "C"]);
    assert_bulges(&through, &[0.0, 1.0]);
    assert!(through.closed);
}

/// 始点まで戻ってから `C` を打っても、重なった頂点と長さ 0 の区間を残さない。
#[test]
fn closing_at_the_start_leaves_no_empty_segment() {
    let circle = draw(&["PL", "0,0", "A", "5,5", "10,0", "0,0", "C"]);
    assert!(circle.closed);
    assert_bulges(&circle, &[-1.0, -1.0]);
    let triangle = draw(&["PL", "0,0", "10,0", "10,10", "0,0", "0,0", "C"]);
    assert_eq!(triangle.vertex_count(), 3);
    assert!(triangle.closed && triangle.segments().all(|s| !s.is_degenerate()));
}

/// 閉じられないときは断って、続きを引ける。プロンプトの `閉じる(C)` は、閉じられるときだけ出る。
#[test]
fn the_prompt_offers_c_only_when_it_can_close() {
    let too_few = "頂点が 3 つ以上必要です（円弧があれば 2 つ）";
    for (texts, can_close, why) in [
        (&["0,0"][..], false, too_few),
        (&["0,0", "10,0"], false, too_few),
        (&["0,0", "10,0", "10,5"], true, ""),
        (&["0,0", "A"], false, too_few),
        (&["0,0", "A", "5,5"], false, too_few),
        (&["0,0", "A", "5,5", "10,0"], true, ""),
        (&["0,0", "A", "5,5", "10,0", "L"], true, ""),
        // 始点は、まっすぐ引いた線の真後ろにある。
        (&["0,0", "10,0", "A"], false, "真後ろ"),
        (&["0,0", "10,0", "A", "S"], false, "先に円弧の途中の点"),
        (&["0,0", "10,0", "A", "S", "5,5"], true, ""),
        (&["0,0", "10,0", "A", "S", "15,0"], false, "同一直線上"),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["PL"]);
        feed(&mut s, &mut doc, texts);
        let prompt = s.prompt();
        assert_eq!(
            prompt.contains("閉じる(C)"),
            can_close,
            "{texts:?}: {prompt}"
        );
        feed(&mut s, &mut doc, &["C"]);
        assert_eq!(s.has_active_tool(), !can_close, "{texts:?}");
        assert_eq!(doc.entities().len(), usize::from(can_close), "{texts:?}");
        if !can_close {
            assert!(
                last_error(&s).contains(why),
                "{texts:?}: {}",
                last_error(&s)
            );
            assert_eq!(s.prompt(), prompt, "{texts:?}: 段階は変わらない");
        }
    }
}

/// 円弧にできない点は、理由を出して断る。段階も頂点もそのまま。
#[test]
fn points_that_make_no_arc_are_refused_with_the_reason() {
    for (texts, point, why) in [
        (&["0,0", "10,0", "A"][..], "3,0", "真後ろ"),
        (&["0,0", "10,0", "A"], "10,0", "同じ点"),
        (&["0,0", "A"], "0,0", "同じ点"),
        (&["0,0", "A", "5,5"], "0,0", "同じ点"),
        (&["0,0", "A", "5,5"], "3,3", "同一直線上"),
        (&["0,0", "A", "5,5"], "5,5", "同一直線上"),
        // 3 点の円弧では、数値だけでは点が決まらない（どこから測るのかが紛らわしい）。
        (&["0,0", "A"], "7", "点を指定してください"),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["PL"]);
        feed(&mut s, &mut doc, texts);
        let (prompt, last) = (s.prompt(), s.last_point());
        feed(&mut s, &mut doc, &[point]);
        assert!(
            last_error(&s).contains(why),
            "{texts:?} の次に {point}: {}",
            last_error(&s)
        );
        assert_eq!((s.prompt(), s.last_point()), (prompt, last), "{texts:?}");
        assert!(s.has_active_tool());
    }
}

/// いまの引き方で使えないオプションは、どうすればよいかを添えて断る。
#[test]
fn options_that_do_not_apply_say_what_to_do() {
    for (texts, option, why) in [
        (&[][..], "A", "先に始点"),
        (&["0,0", "10,0"], "L", "もう線分"),
        (&["0,0", "10,0"], "S", "先に A"),
        (&["0,0", "10,0", "A"], "A", "もう円弧"),
        (&["0,0", "A"], "S", "もう途中の点"),
        (&["0,0", "10,0"], "Q", "不明なオプションです: Q"),
    ] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["PL"]);
        feed(&mut s, &mut doc, texts);
        let prompt = s.prompt();
        feed(&mut s, &mut doc, &[option]);
        assert!(
            last_error(&s).contains(why),
            "{texts:?} の次に {option}: {}",
            last_error(&s)
        );
        assert_eq!(s.prompt(), prompt, "{texts:?} の次に {option}");
    }
}

/// 真正面へ引いた円弧はまっすぐになる。丸めで残ったふくらみを持たせない
/// （持たせると、直線なのに、保存したファイルや MCP の出力に円弧の区間として残る）。
#[test]
fn an_arc_straight_ahead_is_a_plain_line() {
    let (a, b) = (p(0.1, 0.7), p(7.3, 4.9));
    for t in [1.5, 2.7, 10.1] {
        let ahead = a.lerp(b, t);
        let ahead = format!("{},{}", ahead.x, ahead.y);
        let poly = draw(&["PL", "0.1,0.7", "7.3,4.9", "A", &ahead]);
        assert_eq!(bulges(&poly), [0.0, 0.0, 0.0], "{t}");
    }
}

/// ラバーバンドは、クリックで決まる形と同じ。円弧にならない位置では直線の補助線になる。
#[test]
fn the_rubber_band_is_the_shape_a_click_would_make() {
    let cursors = [
        p(10.0, 6.0),
        p(25.0, -3.0),
        p(-4.0, 2.0),
        p(3.0, 0.0),
        p(10.0, 0.0),
        p(15.0, 5.0),
    ];
    for texts in [
        &["0,0", "10,0"][..],
        &["0,0", "10,0", "A"],
        &["0,0", "10,0", "A", "S"],
        &["0,0", "10,0", "A", "S", "15,5"],
        &["0,0", "A", "5,5"],
        &["0,0", "A", "5,5", "10,0"],
    ] {
        for cursor in cursors {
            let (mut s, mut doc) = (Session::new(), Document::new());
            feed(&mut s, &mut doc, &["PL"]);
            feed(&mut s, &mut doc, texts);
            let what = format!("{texts:?}、カーソル {cursor:?}");
            let shown = band(&s, &doc, cursor);
            let last = shown.segments().last().expect("区間がある");
            assert_eq!(last.end(), cursor, "{what}: カーソルまで届く");

            let before = s.steps.len();
            s.handle_click(cursor, false, 0.5, &mut doc, &mut selection::ScanAll);
            if s.steps.len() == before {
                assert!(matches!(last, Segment::Line(_)), "{what}: 断られる位置");
            } else if s.prompt().contains("(S)") || !s.prompt().starts_with("円弧の終点") {
                enter(&mut s, &mut doc);
                assert_eq!(only_polyline(&doc), shown, "{what}");
            } else {
                assert!(matches!(last, Segment::Line(_)), "{what}: 途中の点の目安");
            }
        }
    }
}

/// 円弧の終点も、直前の頂点からの長さで指定できる（直接距離入力。向きはカーソル）。
#[test]
fn a_length_can_be_typed_for_the_end_of_an_arc() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["PL", "0,0", "10,0", "A"]);
    s.set_cursor(Some(p(10.0, 50.0)));
    feed(&mut s, &mut doc, &["6"]);
    enter(&mut s, &mut doc);
    let poly = only_polyline(&doc);
    assert!(poly.vertices[2].point.eq_tol(p(10.0, 6.0)));
    assert_bulges(&poly, &[0.0, 1.0, 0.0]);
}

/// 円弧の途中で終えたら、置いた頂点までが残る（指しかけた途中の点は捨てる）。
#[test]
fn enter_keeps_what_was_placed_so_far() {
    for texts in [&["A"][..], &["A", "S"], &["A", "S", "12,3"]] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["PL", "0,0", "10,0"]);
        feed(&mut s, &mut doc, texts);
        enter(&mut s, &mut doc);
        assert_eq!(
            only_polyline(&doc),
            Polyline::new(vec![p(0.0, 0.0), p(10.0, 0.0)], false),
            "{texts:?}"
        );
    }
    // 始点しか無ければ何も描かずに終わる。
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["PL", "0,0", "A", "5,5"]);
    enter(&mut s, &mut doc);
    assert!(doc.entities().is_empty() && !s.has_active_tool());
}

/// 「1 手戻る」は、引き方の切り替えも 1 手として戻す。頂点は減らない（ADR-0056 決定 10）。
#[test]
fn switching_to_arcs_is_a_step_of_its_own() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["PL", "0,0", "10,0"]);
    let line = s.prompt();
    feed(&mut s, &mut doc, &["A"]);
    let arc = s.prompt();
    feed(&mut s, &mut doc, &["10,6", "U"]);
    assert_eq!(s.prompt(), arc, "円弧を 1 本戻しても、円弧のまま引き直せる");
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)));
    feed(&mut s, &mut doc, &["U"]);
    assert_eq!(s.prompt(), line, "次に切り替えが戻る");
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)), "頂点はそのまま");
}

// ---- RECTANGLE ---------------------------------------------------------------

/// `F` で半径を決めると角が丸くなり、次の RECTANGLE でも使われる。0 で元の矩形に戻る。
#[test]
fn f_rounds_the_corners_and_is_remembered() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "F"]);
    assert_eq!(
        s.prompt(),
        "角丸の半径を指定 (0 で角丸なし) <Enter で 0 のまま>:"
    );
    feed(&mut s, &mut doc, &["2", "0,0", "10,6"]);
    let rounded = Polyline::rounded_rectangle(p(0.0, 0.0), p(10.0, 6.0), 2.0);
    assert_eq!(Some(only_polyline(&doc)), rounded);

    feed(&mut s, &mut doc, &["U", "REC", "0,0", "10,6"]);
    assert_eq!(Some(only_polyline(&doc)), rounded, "次の回も同じ半径");

    feed(&mut s, &mut doc, &["U", "REC", "F", "0", "0,0", "10,6"]);
    assert_eq!(
        only_polyline(&doc),
        Polyline::rectangle(p(0.0, 0.0), p(10.0, 6.0))
    );
    assert!(errors(&s).is_empty(), "{:?}", errors(&s));
}

/// 決めてある半径は、始めたときからどちらの角のプロンプトにも出る。0 なら出ない。
///
/// 出るのは**次に描く角の半径**。`F` で変えた直後も、1 手戻った後（設定は戻らない）も合っている。
#[test]
fn the_prompt_shows_the_radius_that_will_be_used() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC"]);
    assert_eq!(
        s.prompt(),
        "矩形の 1 つ目の角を指定 [中心から(C)/傾ける(R)/角丸の半径(F)]:"
    );
    feed(&mut s, &mut doc, &["0,0"]);
    assert_eq!(s.prompt(), "矩形のもう一方の角を指定 [角丸の半径(F)]:");
    feed(&mut s, &mut doc, &["F", "2.5"]);
    let second = "矩形のもう一方の角を指定 [角丸の半径(F)=2.5]:";
    assert_eq!(s.prompt(), second);
    feed(&mut s, &mut doc, &["U", "U"]);
    assert_eq!(s.prompt(), second, "`F` の前へ戻っても、設定は戻らない");
    feed(&mut s, &mut doc, &["10,6"]);
    assert_eq!(
        Some(only_polyline(&doc)),
        Polyline::rounded_rectangle(p(0.0, 0.0), p(10.0, 6.0), 2.5)
    );

    // 次の起動。
    let settings = s.tool_settings();
    let mut s = Session::new();
    s.set_tool_settings(settings);
    feed(&mut s, &mut doc, &["REC"]);
    assert_eq!(
        s.prompt(),
        "矩形の 1 つ目の角を指定 [中心から(C)/傾ける(R)/角丸の半径(F)=2.5]:"
    );
    feed(&mut s, &mut doc, &["F", "0"]);
    assert_eq!(
        s.prompt(),
        "矩形の 1 つ目の角を指定 [中心から(C)/傾ける(R)/角丸の半径(F)]:"
    );
}

/// 半径が大きすぎるときは、縮めずに断って待つ。その場で `F` を打って変えられる。
#[test]
fn a_radius_that_does_not_fit_is_refused_and_can_be_changed_on_the_spot() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "F", "10", "0,0", "50,15"]);
    let why = last_error(&s);
    assert!(
        why.contains("角丸の半径 10 が大きすぎます") && why.contains("20 以上"),
        "{why}"
    );
    assert!(doc.entities().is_empty());
    assert_eq!(
        s.last_point(),
        Some(p(0.0, 0.0)),
        "もう一方の角を待っている"
    );

    feed(&mut s, &mut doc, &["F"]);
    assert_eq!(
        s.prompt(),
        "角丸の半径を指定 (0 で角丸なし) <Enter で 10 のまま>:"
    );
    feed(&mut s, &mut doc, &["-1"]);
    assert!(last_error(&s).contains("0 以上"), "{}", last_error(&s));
    feed(&mut s, &mut doc, &["7.5", "50,15"]);
    let slot = only_polyline(&doc);
    assert_eq!(slot.vertex_count(), 6, "短い辺のちょうど半分なら半円になる");
}

/// 半径を聞かれて空の Enter を打てば、出ている値のまま（1 手戻った後でも、出ている値になる）。
#[test]
fn enter_keeps_the_radius_shown_in_the_prompt() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "F", "3", "F"]);
    enter(&mut s, &mut doc);
    assert!(eq_len(s.tool_settings().rectangle_radius, 3.0));
    // 5 にしてから戻ると、プロンプトは「3 のまま」。覚えた値（5）でなく、見えている値にする。
    feed(&mut s, &mut doc, &["F", "5", "U"]);
    assert!(s.prompt().contains("Enter で 3 のまま"), "{}", s.prompt());
    enter(&mut s, &mut doc);
    assert!(eq_len(s.tool_settings().rectangle_radius, 3.0));
}

/// ラバーバンドも角丸。丸めきれない大きさの間は、丸めない矩形を出す。
#[test]
fn the_rectangle_rubber_band_is_rounded_when_it_fits() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "F", "2", "0,0"]);
    let big = p(-10.0, 6.0);
    assert_eq!(
        Some(band(&s, &doc, big)),
        Polyline::rounded_rectangle(p(0.0, 0.0), big, 2.0)
    );
    let small = p(3.0, 9.0);
    assert_eq!(
        band(&s, &doc, small),
        Polyline::rectangle(p(0.0, 0.0), small)
    );
    // 半径を聞いている間は、クリックが角にならないので何も出さない。
    feed(&mut s, &mut doc, &["F"]);
    assert!(s.preview(Some(big), &doc).is_empty());
}

/// 片方の辺だけが 0 の矩形も断る。角丸のときも「大きすぎる」ではなく、面積が 0 だと伝える。
#[test]
fn a_flat_rectangle_is_refused() {
    for radius in ["0", "2"] {
        for corner in ["10,0", "0,10", "0,0"] {
            let (mut s, mut doc) = (Session::new(), Document::new());
            feed(&mut s, &mut doc, &["REC", "F", radius, "0,0", corner]);
            assert_eq!(
                last_error(&s),
                "面積が 0 の矩形です",
                "半径 {radius}、{corner}"
            );
            assert!(doc.entities().is_empty() && s.has_active_tool());
        }
    }
}
