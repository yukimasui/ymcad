//! コマンドの途中の空の `Enter`（右クリックも同じ。ADR-0052）が、描きかけを黙って捨てないこと（Issue #140）。
//! 同じ段階を全部通して、`Esc` で残るものも見る。
//!
//! 終えるか続けるかは `Session` が 1 か所で決める（`steps::finish_by_enter`）。全部のコマンドの全部の段階で
//! 確かめるので、ツールを足したときに台本（`step_back_tests::scripts`）を足せば、ここにも入る。

use super::hint_tests::{replay, stages};
use super::step_back_tests::{act, state, Act};
use super::steps::CANCELLED;
use super::*;
use crate::tools::component::InsertTool;

use Act::{C, E, T, X};

/// 仮の形を見るカーソルの位置。どの図形からも離れた所。
const CURSOR: Point2 = Point2 { x: 70.0, y: -90.0 };

fn empty_enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn last_line(s: &Session) -> (LineKind, String) {
    let line = s.cmdline.history().last().expect("履歴がある");
    (line.kind, line.text.clone())
}

fn cancelled() -> (LineKind, String) {
    (LineKind::Info, CANCELLED.to_owned())
}

/// DIST の答え。測った後は取り消すものが無いので、終えても「取り消し」とは言わず、答えが最後の行に残る。
fn is_answer((kind, _): &(LineKind, String)) -> bool {
    *kind == LineKind::Answer
}

/// `script` を進めた所と、いまのコマンドが始まる前の図面の版。
fn replay_command(script: &[Act]) -> (Session, Document, u64) {
    let (mut s, mut doc) = replay(&[]);
    let mut started = doc.revision();
    for a in script {
        if !s.has_active_tool() {
            started = doc.revision();
        }
        act(&mut s, &mut doc, *a);
    }
    (s, doc, started)
}

/// **どのコマンドのどの段階でも、空の `Enter` は黙って何かを捨てない。** 続けるなら要るものを伝え、
/// 何も描かずに終えるなら終えたと伝える。仮の形が出ていて `Enter` の役目が無い段階では終えない。
#[test]
fn an_empty_enter_never_drops_anything_silently() {
    for ((name, prompt), places) in stages() {
        let offers_enter = crate::cmdline::prompt::parse(&prompt).offers_enter();
        for script in places {
            let what = format!("{name} {prompt:?} {script:?}");
            let (mut s, mut doc, started) = replay_command(&script);
            let before = state(&s, &doc);
            let lines = s.cmdline.history().count();
            let previewed = !s.preview(Some(CURSOR), &doc).is_empty();
            let drawn = doc.revision() != started;

            empty_enter(&mut s, &mut doc);
            // 測り終えた DIST は、答えがもう履歴にある。
            let told = s.cmdline.history().count() > lines || is_answer(&last_line(&s));
            if s.has_active_tool() {
                let stayed = state(&s, &doc) == before;
                assert!(!stayed || told, "続いているが何も言わない: {what}");
                continue;
            }
            assert!(
                doc.revision() != started || told,
                "何も描かずに黙って終わった: {what}"
            );
            assert!(
                !previewed || offers_enter || drawn,
                "仮の形が消えた: {what}"
            );
        }
    }
}

/// `Esc` は、どのコマンドのどの段階でも図面を変えずに終える（オプションの値を聞いている間は、先に 1 段ずつ戻る）。**POLYLINE だけは、引いた区間を `Enter` で
/// 終えたときと同じ形で残す**（LINE は引くたびに図面に入っているので、もともと残る）。
#[test]
fn esc_changes_nothing_but_keeps_the_segments_of_a_polyline() {
    let shapes = |doc: &Document| -> Vec<Geometry> {
        let entities = doc.entities().iter();
        entities.map(|(_, e)| e.geom.clone()).collect()
    };
    let mut kept = 0;
    for ((name, prompt), places) in stages() {
        for script in places {
            let what = format!("{name} {prompt:?} {script:?}");
            let (mut s, mut doc) = replay(&script);
            let before = shapes(&doc);
            if s.text_entry().is_some() {
                // 文字の入力欄の `Esc` は、打った文字だけを捨てる（`text_editor.rs`）。
                s.discard_typing(&doc);
                assert_eq!(shapes(&doc), before, "{what}");
                assert!(s.text_entry().is_none(), "{what}");
                continue;
            }
            // オプションの値を聞いている間（DIM の `T`・`S`）は、1 段ずつ戻る（Issue #153）。
            while s.tool.as_deref().is_some_and(|t| t.asks_option()) {
                let asked = s.prompt();
                s.handle_submission(Submission::Cancel, &mut doc);
                assert_ne!(s.prompt(), asked, "{what}");
                assert!(s.has_active_tool(), "{what}");
                assert_eq!(shapes(&doc), before, "{what}");
            }
            s.handle_submission(Submission::Cancel, &mut doc);
            assert_eq!(s.active_command(), None, "{what}");
            if name != "POLYLINE" {
                assert_eq!(shapes(&doc), before, "{what}");
                if matches!(name, "DIST" | "AREA") && is_answer(&last_line(&s)) {
                    continue;
                }
                assert_eq!(last_line(&s), cancelled(), "{what}");
                continue;
            }
            let (mut finished, mut expected) = replay(&script);
            empty_enter(&mut finished, &mut expected);
            assert_eq!(shapes(&doc), shapes(&expected), "{what}");
            if shapes(&doc) == before {
                assert_eq!(last_line(&s), cancelled(), "{what}");
            } else {
                assert!(last_line(&s)
                    .1
                    .ends_with("区間を残しました（Ctrl+Z で消せます）"));
                kept += 1;
            }
        }
    }
    assert!(kept > 3, "前提: 区間を引いた段階がある（{kept}）");
}

/// 描きかけの途中では、終えずに要るものを頼む。状態は変わらず、続きを指せる。`Esc` では終わる。
/// 何度押しても、同じ行は並ばない。
#[test]
fn midway_it_asks_for_what_is_missing() {
    let picked = |rest: &[Act]| [&[C(2.0, 0.0), E], rest].concat();
    let cases: Vec<(&'static str, Vec<Act>, &str)> = vec![
        ("CIRCLE", vec![T("0,50")], "円の半径を指定"),
        ("CIRCLE", vec![T("2P")], "円の直径の 1 点目を指定"),
        ("RECTANGLE", vec![T("0,70")], "矩形のもう一方の角を指定"),
        ("ARC", vec![T("0,60")], "円弧の通過点を指定"),
        ("ARC", vec![T("0,60"), T("3,63")], "円弧の終点を指定"),
        ("XLINE", vec![T("0,90")], "通過点を指定"),
        ("MOVE", picked(&[T("0,0")]), "目的点を指定"),
        ("COPY", picked(&[T("0,0")]), "目的点を指定"),
        (
            "STRETCH",
            vec![X((-1.0, -1.0), (1.0, 1.0)), E, T("0,0")],
            "目的点を指定",
        ),
        ("ROTATE", picked(&[T("0,0")]), "回転角度を指定"),
        ("SCALE", picked(&[T("0,0")]), "尺度を指定"),
        ("MIRROR", picked(&[T("0,0")]), "対称軸の 2 点目を指定"),
        ("INSERT", vec![T("BOX")], "挿入位置を指定"),
        ("FILLET", vec![C(2.0, 0.0)], "2 本目の線をクリック"),
        ("OFFSET", vec![C(2.0, 0.0)], "置く側を指定"),
        // 1 つ仕上げた後でも、次の 1 つの途中なら同じ。
        (
            "FILLET",
            vec![C(2.0, 0.0), C(5.0, 3.0), C(31.0, 0.0)],
            "2 本目の線をクリック",
        ),
        (
            "REDEFINE",
            picked(&[T("0,0")]),
            "差し替えるコンポーネント名を入力",
        ),
    ];
    for (name, script, missing) in cases {
        let (mut s, mut doc) = replay(&[&[T(name)], &script[..]].concat());
        let before = state(&s, &doc);
        let lines = s.cmdline.history().count();
        for _ in 0..2 {
            empty_enter(&mut s, &mut doc);
            let asked = format!("{missing}してください（やめるときは Esc）");
            assert_eq!(last_line(&s), (LineKind::Error, asked), "{name}");
            assert_eq!(state(&s, &doc), before, "{name}: 何も変わらない");
            assert_eq!(s.cmdline.history().count(), lines + 1, "{name}");
        }
        s.handle_submission(Submission::Cancel, &mut doc);
        assert_eq!(s.active_command(), None, "{name}");
        assert_eq!(last_line(&s), cancelled(), "{name}");
    }

    // オプションから選ぶだけの段階（編集中の BIND の軸）と、パネルの「配置」（1 手目がもう位置）。
    let bind = [T("BE"), C(105.0, 0.0), T("BIND"), C(100.0, 0.0)];
    let (mut s, mut doc) = replay(&bind);
    empty_enter(&mut s, &mut doc);
    assert_eq!(
        last_line(&s).1,
        "X / Y のどれかを選んでください（やめるときは Esc）"
    );
    let def = doc.definitions().by_name("BOX").expect("前提: 定義がある");
    s.start_tool_directly(Box::new(InsertTool::for_definition(def)), &mut doc);
    empty_enter(&mut s, &mut doc);
    assert_eq!(s.active_command(), Some("INSERT"));
    assert_eq!(
        last_line(&s).1,
        "挿入位置を指定してください（やめるときは Esc）"
    );
}

/// 捨てる描きかけが無ければ、今までどおり終わる。**何も描いていないときだけ**「取り消し」と伝える。
#[test]
fn with_nothing_in_progress_it_ends() {
    let picked = |rest: &[Act]| [&[C(2.0, 0.0), E], rest].concat();
    let cases: Vec<(&'static str, Vec<Act>, bool)> = vec![
        // まだ何も指していない（図形を選んだだけのときも）。
        ("CIRCLE", vec![], false),
        ("RECTANGLE", vec![], false),
        ("MOVE", picked(&[]), false),
        ("COMPONENT", picked(&[]), false),
        ("PARAM", vec![], false),
        ("TRIM", vec![], false),
        ("OFFSET", vec![T("5"), T("G"), T("G")], false),
        // 値を決めただけで、はじめの段階に戻っている。
        ("RECTANGLE", vec![T("F"), T("3")], false),
        ("FILLET", vec![T("R"), T("3")], false),
        // `<Enter で終了>` の段階。始点だけでは何も描いていない。
        ("LINE", vec![T("0,20")], false),
        ("POLYLINE", vec![T("0,20")], false),
        ("LINE", vec![T("0,20"), T("5,20")], true),
        ("LINE", vec![T("0,20"), T("5,20"), T("U")], false),
        // 1 つ以上描いて、次を待っている。
        ("COPY", picked(&[T("0,0"), T("0,100")]), true),
        ("TRIM", vec![C(8.0, 0.0)], true),
        ("OFFSET", vec![C(2.0, 0.0), T("2,30")], true),
        ("HATCH", vec![C(203.0, -104.0)], true),
        ("HATCH", vec![T("S")], false),
        ("FILLET", vec![C(2.0, 0.0), C(5.0, 3.0)], true),
        (
            "FILLET",
            vec![C(2.0, 0.0), C(5.0, 3.0), T("R"), T("3")],
            true,
        ),
    ];
    for (name, script, drawn) in cases {
        let (mut s, mut doc) = replay(&[&[T(name)], &script[..]].concat());
        let selection = s.selection.to_vec();
        empty_enter(&mut s, &mut doc);
        let what = format!("{name} {script:?}");
        assert_eq!(s.active_command(), None, "{what}: 終わる");
        assert_eq!(last_line(&s) == cancelled(), !drawn, "{what}");
        assert_eq!(s.selection.to_vec(), selection, "{what}: 選択は残る");
    }
}
