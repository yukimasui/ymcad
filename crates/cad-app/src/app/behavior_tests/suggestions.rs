//! コマンド候補とエラーを、入力欄とは別の `Area`（付属の表示）に出す（Issue #93、ADR-0053）。
//!
//! 作図領域の下端・右端・隅で 1 文字目を打っても、候補が増減しても、エラーが出て消えても
//! **入力欄の矩形が 1px も変わらない**こと、付属の表示は**出たフレームから**作図領域の内側に
//! 全部見え、入力欄の枠にもカーソルの周りにも重ならないことを、アプリ全体を動かして確かめる。
//! 置き場所の規則そのものは `cmdline/dynamic.rs` の `place_attached` の単体テスト。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::hint::assert_hint_is_clear;
use super::redo_ids::run;
use super::{
    app_with_dynamic, app_with_width, click, frame, hover, input_rect, key, key_with, model,
    preedit, press, settle, type_text, CadApp, P1, SETTLE,
};
use crate::cmdline::dynamic::CURSOR_OFFSET_PX;
use crate::cmdline::ShownAttached;

/// このフレームで描いた付属の表示。
fn attached<'h>(h: &'h Harness<'_, CadApp>) -> Option<&'h ShownAttached> {
    h.state().session.cmdline.attached_shown()
}

fn suggestions_visible(h: &Harness<'_, CadApp>) -> bool {
    h.state().session.cmdline.suggestions_visible()
}

fn canvas(h: &Harness<'_, CadApp>) -> egui::Rect {
    h.state().viewport.rect()
}

fn text(s: &str) -> Vec<egui::Event> {
    vec![egui::Event::Text(s.to_owned())]
}

/// 入力欄が跳ねていた場所: 右端・右下の隅と、下端寄りの帯（下端から 250〜5px）。
///
/// 帯が要るのは、跳ねるかどうかが「枠は下に入るが候補までは入らない」高さかどうかで決まり、
/// その高さが候補の行数しだいで動くため。
fn edge_cursors(canvas: egui::Rect) -> Vec<(String, egui::Pos2)> {
    let inset = 15.0;
    let center = canvas.center().round();
    let mut places = vec![
        (
            "右端".to_owned(),
            egui::pos2(canvas.right() - inset, center.y),
        ),
        (
            "右下の隅".to_owned(),
            egui::pos2(canvas.right() - inset, canvas.bottom() - inset),
        ),
    ];
    let mut from_bottom = 250.0;
    while from_bottom >= 10.0 {
        places.push((
            format!("下端から {from_bottom}px"),
            egui::pos2(center.x, canvas.bottom() - from_bottom),
        ));
        from_bottom -= 10.0;
    }
    places.push((
        "下端から 5px".to_owned(),
        egui::pos2(center.x, canvas.bottom() - 5.0),
    ));
    places
}

/// 履歴を 10 行に広げて作図領域を低くし、その下端を整数の px からずらす。
fn tall_history(h: &mut Harness<'_, CadApp>) {
    h.state_mut().session.cmdline.set_history_rows(10);
    h.set_size(super::SCREEN - egui::vec2(0.0, 0.25));
    h.run_steps(SETTLE);
}

/// `a` と `b` が重ならない（辺が接するだけなら重ならない）。
fn apart(a: egui::Rect, b: egui::Rect) -> bool {
    !a.intersects(b) || a.intersect(b).area() == 0.0
}

/// 付属の表示が見えていて、作図領域の内側にあり、カーソルの周りにも入力欄の枠にも重ならないこと。
fn assert_attached_is_clear(h: &Harness<'_, CadApp>, cursor: egui::Pos2, what: &str) {
    let shown = attached(h).unwrap_or_else(|| panic!("{what}: 付属の表示が描かれている"));
    let rect = shown.area.rect;
    assert!(shown.area.visible, "{what}: 見えている");
    assert!(
        canvas(h).contains_rect(rect),
        "{what}: 作図領域の内側に全部ある {rect:?} / {:?}",
        canvas(h)
    );
    let zone = egui::Rect::from_center_size(cursor, egui::Vec2::splat(2.0 * CURSOR_OFFSET_PX));
    assert!(
        apart(rect, zone),
        "{what}: カーソルの周りに重ならない {rect:?} / {cursor:?}"
    );
    let floating = h.state().session.cmdline.floating_rect().expect("枠");
    assert!(
        apart(rect, floating),
        "{what}: 入力欄の枠に重ならない {rect:?} / {floating:?}"
    );
}

// ---- 入力欄が動かない --------------------------------------------------------

/// **下端・右端・隅・下端寄りの帯で 1 文字目を打っても、候補が増減・選び直し・閉じても、
/// どのフレームでも入力欄の矩形が 1px も変わらない。**
///
/// 候補を入力欄と同じ `Area` に入れていると、候補の高さと幅のぶん `Area` が大きくなり、
/// 次のフレームで置き直されて入力欄が上・左へ跳ねる（直す前の実測で最大 212px。
/// 日本語フォントがあると一覧の幅が広く、画面の中央で `S` を打っても左へ 660px 跳ねた）。
#[test]
fn input_box_never_moves_while_candidates_come_and_go() {
    let mut h = app_with_dynamic(true);
    let area = canvas(&h);
    for (what, cursor) in edge_cursors(area) {
        hover(&mut h, cursor);
        assert_eq!(
            h.state().session.cmdline.input(),
            "",
            "前提: 何も打っていない"
        );
        let before = input_rect(&h);
        // (操作, 操作の後に候補が出ているか)
        let steps = [
            ("L", text("L"), true),
            ("I", text("I"), true),
            ("↓", key(egui::Key::ArrowDown).to_vec(), true),
            ("Esc", key(egui::Key::Escape).to_vec(), false),
            ("Z", text("Z"), false),
        ];
        for (op, events, open) in steps {
            frame(&mut h, events);
            for i in 0..=SETTLE {
                assert_eq!(
                    input_rect(&h),
                    before,
                    "{what}: {op} の {i} フレーム後に入力欄が動いた"
                );
                h.step();
            }
            assert_eq!(
                suggestions_visible(&h),
                open,
                "前提: {what}: {op} の後の候補"
            );
        }
        // 次の位置のために入力を捨てる。
        press(&mut h, egui::Key::Escape);
    }
    assert_eq!(canvas(&h), area, "前提: 作図領域の大きさは変わっていない");
}

/// **エラーが出ても、3 秒後に消えても、入力欄の矩形が 1px も変わらない。** エラーの行も
/// 候補と同じ理由（入力欄の `Area` の大きさが変わる）で跳ねていた。
#[test]
fn input_box_never_moves_while_an_error_comes_and_goes() {
    let mut h = app_with_dynamic(true);
    tall_history(&mut h);
    let area = canvas(&h);
    for (what, cursor) in edge_cursors(area) {
        hover(&mut h, cursor);
        assert!(attached(&h).is_none(), "前提: 前のエラーは消えている");
        let before = input_rect(&h);
        type_text(&mut h, "QQQ");
        assert_eq!(input_rect(&h), before, "{what}: 打っている間");
        frame(&mut h, key(egui::Key::Enter));
        let mut frames_with_error = 0;
        // 消えるまで（1 フレーム 0.25 秒）と、消えた後。
        for i in 0..20 {
            assert_eq!(
                input_rect(&h),
                before,
                "{what}: 確定の {i} フレーム後に入力欄が動いた"
            );
            if attached(&h).is_some_and(|a| a.error) {
                frames_with_error += 1;
            }
            h.step();
        }
        assert!(frames_with_error > 3, "前提: {what}: エラーが出ていた");
        assert!(attached(&h).is_none(), "前提: {what}: エラーが消えた");
    }
    assert_eq!(canvas(&h), area, "前提: 作図領域の大きさは変わっていない");
}

// ---- 出たフレームから全部見える ------------------------------------------------

/// **候補は、出たフレームから全部が作図領域の内側に見え、カーソルの周りにも入力欄の枠にも
/// 重ならない。**
///
/// 直す前は、出たフレームだけ置き場所を決めた大きさ（前フレームの実寸）が足りず、下へはみ出して
/// 作図領域の下端で切れていた。1 か所ごとにアプリを作り直すのは、起動してから初めて出す
/// フレーム（egui は初めての `Area` を 1 フレーム見せずに測る）も見るため。
#[test]
fn candidates_are_fully_visible_from_the_frame_they_appear() {
    let area = canvas(&app_with_dynamic(true));
    let mut places = edge_cursors(area);
    places.push(("中央".to_owned(), P1));
    places.push((
        "左下の隅".to_owned(),
        egui::pos2(area.left() + 15.0, area.bottom() - 15.0),
    ));
    for (what, cursor) in places {
        let mut h = app_with_dynamic(true);
        hover(&mut h, cursor);
        assert!(attached(&h).is_none(), "何もしていないときは出さない");
        frame(&mut h, text("S"));
        let mut frames = 0;
        for i in 0..=SETTLE {
            if suggestions_visible(&h) {
                frames += 1;
                assert_attached_is_clear(&h, cursor, &format!("{what}: S の {i} フレーム後"));
                assert!(attached(&h).is_some_and(|a| a.suggestions), "{what}");
            }
            h.step();
        }
        assert!(frames >= SETTLE, "前提: {what}: 候補が出ている");
    }
}

/// 作図領域のどこにカーソルがあっても、候補・エラー・ヒントは入力欄の枠にもカーソルの周りにも、
/// 互いにも重ならず、作図領域の内側にある。
///
/// 作図領域が低く、下端が端数になる（整数の px にそろわない）状態で見る。
#[test]
fn candidates_errors_and_hints_are_clear_everywhere() {
    let mut h = app_with_dynamic(true);
    tall_history(&mut h);
    let area = canvas(&h);
    assert!(
        area.bottom().fract() > 0.0,
        "前提: 下端が端数になっている {area:?}"
    );
    let inner = area.shrink(5.0);
    let (mut hints, mut both) = (0, 0);
    // 作図領域の高さ・幅に対する割合。下のほうは側が入れ替わる高さなので細かく見る。
    for down in [0.0, 0.2, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0] {
        for across in [0.0, 0.15, 0.35, 0.5, 0.65, 0.85, 1.0] {
            let cursor = inner.lerp_inside(egui::vec2(across, down)).round();
            hover(&mut h, cursor);
            // エラーだけ → 両方。打ち始めると前のエラーは消えるので、打ちかけの間に断られたことにする
            // （パネルの操作など）。
            type_text(&mut h, "QQQ");
            for events in [key(egui::Key::Enter).to_vec(), text("S")] {
                let is_typing = events.len() == 1;
                frame(&mut h, events);
                if is_typing {
                    h.state_mut().session.cmdline.error("断りの文");
                }
                for _ in 0..3 {
                    h.step();
                    let what = format!("カーソル {cursor:?}");
                    assert_attached_is_clear(&h, cursor, &what);
                    assert_hint_is_clear(&h, cursor, &what);
                    let shown = attached(&h).expect("出ている");
                    both += usize::from(shown.suggestions && shown.error);
                    hints += usize::from(h.state().session.cmdline.hint_rect().is_some());
                }
            }
            // 候補を閉じ、入力を捨てる。
            press(&mut h, egui::Key::Escape);
            press(&mut h, egui::Key::Escape);
        }
    }
    assert!(both > 0, "前提: 候補とエラーが同時に出ている");
    assert!(hints > 0, "前提: ヒントも出ている");
    assert_eq!(canvas(&h), area, "前提: 作図領域の大きさは変わっていない");
}

/// パネルを開いて作図領域が狭くなっても、赤い文・候補・プロンプトは作図領域の幅に収まり、右端が
/// パネルの下に隠れない（Issue #140）。
#[test]
fn nothing_beside_the_cursor_hides_under_a_panel() {
    const REFUSED: &str =
        "編集を終えられません: コンポーネント「扉」の中に「扉」自身は入れられません\n  \
        編集中に置いた（複写した）「扉」を消すか、U で戻してから ENDCOMP してください";
    for width in [800.0, 640.0] {
        let mut h = app_with_width(width);
        h.set_size(egui::vec2(width, 600.0));
        run(&mut h, "COMPONENTS");
        // 右のパネルを、いちばん広げておく。
        h.state_mut()
            .side
            .set_layout(crate::side_column::SideLayout {
                width: *crate::side_column::WIDTHS.end(),
                ..Default::default()
            });
        settle(&mut h);
        let area = canvas(&h);
        assert!(
            area.width() < 480.0,
            "前提: 赤い文の最大幅より狭い {area:?}"
        );
        for across in [0.05, 0.5, 0.95] {
            let cursor = area.lerp_inside(egui::vec2(across, 0.4)).round();
            let what = format!("幅 {width}・カーソル {cursor:?}");
            hover(&mut h, cursor);
            h.state_mut().session.cmdline.error(REFUSED);
            h.run_steps(2);
            assert_attached_is_clear(&h, cursor, &format!("{what}: 赤い文"));
            // `S` は、説明のいちばん長い候補が並ぶ。
            type_text(&mut h, "S");
            h.state_mut().session.cmdline.error(REFUSED);
            h.run_steps(2);
            let both = attached(&h).expect("出ている");
            assert!(both.suggestions && both.error, "前提: 候補と赤い文");
            let (inside, shown) = (canvas(&h).x_range(), both.area.rect.x_range());
            assert!(
                inside.contains(shown.min) && inside.contains(shown.max),
                "{what}: 候補 {shown:?} / {inside:?}"
            );
            press(&mut h, egui::Key::Escape);
            press(&mut h, egui::Key::Escape);
        }

        // いちばん長いプロンプトの段階。
        for text in ["PL", "0,0", "50,0", "50,50", "A"] {
            run(&mut h, text);
        }
        let prompt = h.state().session.prompt();
        let bare = |text: &str| text.split_whitespace().collect::<String>();
        let right = canvas(&h).right();
        let beside = h
            .query_all_by(|n| {
                // 選択肢の後で折ってある。
                let label = n.value().or_else(|| n.label());
                label.is_some_and(|l| bare(&l) == bare(&prompt))
            })
            .map(|n| n.rect())
            .find(|r| r.top() < canvas(&h).bottom())
            .expect("カーソルの横に出ている");
        assert!(beside.right() <= right, "{prompt}: {beside:?} / {right}");
    }

    // 広ければ、候補の説明は切らない（赤い文の最大幅 480px より長くてもよい）。
    let mut h = app_with_width(1280.0);
    hover(&mut h, P1);
    type_text(&mut h, "S");
    let row = attached(&h).expect("出ている").area.rect.width();
    assert!((481.0..1000.0).contains(&row), "{row}");
}

// ---- 測ってから置く ------------------------------------------------------------

/// **中身が変わったフレームで、その中身の大きさを測ってから置く**（ヒントと同じ。ADR-0048 決定 3）。
///
/// 見せる `Area` の大きさは前フレームの実寸なので、それで置くと、候補が増えたフレームに
/// 作図領域からはみ出したり、カーソルに重なったりする。測るのは見えない別の `Area`。
#[test]
fn attached_is_placed_with_the_size_of_its_new_content_in_the_same_frame() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    const REFUSED: &str = "打ちかけの間に断られた";
    // (操作, イベント, 候補があるか, エラーがあるか)
    let steps = [
        ("S", text("S"), true, false),
        ("SA", text("A"), true, false),
        ("S へ戻す", key(egui::Key::Backspace).to_vec(), true, false),
        ("SCA", text("CA"), true, false),
        ("SCAQ", text("Q"), false, false),
        ("SCAQ を確定", key(egui::Key::Enter).to_vec(), false, true),
        ("打ち直すとエラーは消える", text("C"), true, false),
        (REFUSED, Vec::new(), true, true),
    ];
    let mut previous: Option<egui::Vec2> = None;
    for (what, events, suggestions, error) in steps {
        if what == REFUSED {
            h.state_mut().session.cmdline.error("断りの文");
        }
        frame(&mut h, events);
        // 候補もエラーも、打った次のフレームの頭で変わる。
        h.step();
        if !suggestions && !error {
            assert!(attached(&h).is_none(), "{what}: 出すものが無ければ出さない");
            previous = None;
            continue;
        }
        assert_attached_is_clear(&h, P1, what);
        let shown = attached(&h).expect("出ている");
        assert_eq!(
            (shown.suggestions, shown.error),
            (suggestions, error),
            "{what}: 中身"
        );
        let area = shown.area;
        assert_eq!(
            (area.placed_size.w, area.placed_size.h),
            (area.rect.width(), area.rect.height()),
            "{what}: 置いた大きさと描いた大きさが一致する"
        );
        assert!(!area.measure_visible, "{what}: 測る Area は見えない");
        assert_ne!(
            previous,
            Some(area.rect.size()),
            "前提: {what}: 前の中身と大きさが違う"
        );
        previous = Some(area.rect.size());
    }
}

// ---- クリックの素通し ----------------------------------------------------------

/// 候補の上のクリックは作図領域へ届く（下にある図形が選ばれる）。
///
/// egui の当たり判定は前フレームの矩形を使う。`Area` が `interactable` だと、候補があった場所の
/// クリックを `Area` が奪う（入力欄の枠と同じ。ADR-0034 決定 2）。カーソルを動かすと候補も
/// ついて動くので、[`click`] で、動かしたのと同じフレームに押す。
#[test]
fn click_on_the_candidates_reaches_the_canvas() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    type_text(&mut h, "S");
    let target = attached(&h).expect("出ている").area.rect.center().round();
    assert!(canvas(&h).contains(target), "前提: 作図領域の上");

    let p = model(&h, target);
    let line = Line::new(Point2::new(p.x - 5.0, p.y), Point2::new(p.x + 5.0, p.y));
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(AddEntities::many(
            "TEST",
            vec![Entity::new(Geometry::Line(line), LayerId::ZERO)],
        )),
        &mut app.doc,
    );
    settle(&mut h);
    let id = h
        .state()
        .doc
        .entities()
        .ids()
        .next()
        .expect("線が 1 本ある");
    assert!(h.state().session.selection.is_empty(), "前提");
    let rect = attached(&h).expect("出ている").area.rect;
    assert!(rect.contains(target), "前提: まだ候補の下にある {rect:?}");
    assert!(
        h.ctx
            .layer_id_at(target)
            .is_none_or(|l| l.order == egui::Order::Background),
        "候補の上は作図領域（背景）が受け取る"
    );

    click(&mut h, target);
    assert_eq!(
        h.state().session.selection.to_vec(),
        vec![id],
        "候補の下の線が選ばれる"
    );
}

/// エラーの上のクリックも作図領域へ届く（コマンドの点になる）。
#[test]
fn click_on_the_error_reaches_the_canvas() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    type_text(&mut h, "QQQ");
    press(&mut h, egui::Key::Enter);
    let shown = attached(&h).expect("エラーが出ている");
    assert!(shown.error && !shown.suggestions, "前提: エラーだけ");
    let target = shown.area.rect.center().round();
    assert_eq!(h.state().session.last_point(), None, "前提: 始点はまだ無い");

    click(&mut h, target);
    assert_eq!(
        h.state().session.last_point(),
        Some(model(&h, target)),
        "クリックした位置が始点になる"
    );
}

// ---- いつ出るか ----------------------------------------------------------------

/// 変換中は候補を隠す（入力欄のすぐ下に出る変換候補のウィンドウと重なるため）。取り消すとまた出る。
/// 隠れても戻っても、下端寄りで入力欄は動かない。
#[test]
fn candidates_are_hidden_while_composing() {
    let area = canvas(&app_with_dynamic(true));
    let low = egui::pos2(area.center().x.round(), area.bottom() - 100.0);
    for cursor in [P1, low] {
        let mut h = app_with_dynamic(true);
        hover(&mut h, cursor);
        let before = input_rect(&h);
        type_text(&mut h, "L");
        assert!(attached(&h).is_some_and(|a| a.suggestions), "前提");

        frame(&mut h, [preedit("に")]);
        for _ in 0..=SETTLE {
            assert!(attached(&h).is_none(), "変換が始まったフレームから隠れる");
            assert_eq!(input_rect(&h), before, "{cursor:?}: 変換中");
            h.step();
        }

        frame(&mut h, [preedit("")]);
        for _ in 0..=SETTLE {
            assert_eq!(input_rect(&h), before, "{cursor:?}: 取り消した後");
            h.step();
        }
        assert!(
            attached(&h).is_some_and(|a| a.suggestions),
            "変換を取り消すと戻る"
        );
    }
}

/// エラーは変換中も残す（読み終わる前に消えないように。変換を始めただけでは次の操作に移っていない）。
#[test]
fn the_error_stays_while_composing() {
    let mut h = app_with_dynamic(true);
    hover(&mut h, P1);
    type_text(&mut h, "QQQ");
    press(&mut h, egui::Key::Enter);
    assert!(attached(&h).is_some_and(|a| a.error), "前提");
    frame(&mut h, [preedit("に")]);
    h.step();
    assert!(h.state().session.cmdline.is_composing(), "前提: 変換中");
    let shown = attached(&h).expect("エラーは残る");
    assert!(shown.error && !shown.suggestions);
}

/// モーダルが出ている間は、入力欄の枠と一緒に隠れる。閉じると戻る。
#[test]
fn nothing_is_attached_while_a_modal_is_open() {
    let mut h = app_with_dynamic(true);
    let line = Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0));
    let app = h.state_mut();
    app.session.apply_external(
        Box::new(AddEntities::many(
            "TEST",
            vec![Entity::new(Geometry::Line(line), LayerId::ZERO)],
        )),
        &mut app.doc,
    );
    hover(&mut h, P1);
    type_text(&mut h, "S");
    assert!(attached(&h).is_some(), "前提");

    frame(&mut h, key_with(egui::Key::N, egui::Modifiers::CTRL));
    settle(&mut h);
    assert!(h.state().files.is_confirming(), "前提: 未保存の確認が出た");
    assert!(attached(&h).is_none(), "モーダルの間は出さない");

    press(&mut h, egui::Key::Escape);
    assert!(!h.state().files.is_confirming(), "前提: 閉じた");
    assert!(attached(&h).is_some_and(|a| a.suggestions), "閉じると戻る");
}

/// 動的入力がオフのときは今までどおり: 候補は画面下のコマンドラインに 1 つだけ出て、
/// カーソル横には何も出ない。
#[test]
fn candidates_stay_at_the_bottom_while_dynamic_input_is_off() {
    let mut h = app_with_dynamic(false);
    hover(&mut h, P1);
    type_text(&mut h, "S");
    assert!(suggestions_visible(&h), "前提");
    assert!(attached(&h).is_none(), "カーソル横には出ない");
    let footer = h.get_by_label_contains("⏎ の行を実行").rect();
    assert!(
        footer.top() >= canvas(&h).bottom(),
        "作図領域の下にある {footer:?}"
    );

    type_text(&mut h, "QQQ");
    press(&mut h, egui::Key::Enter);
    assert!(attached(&h).is_none(), "エラーもカーソル横には出ない");
}
