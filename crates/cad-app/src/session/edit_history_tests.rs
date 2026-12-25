//! コンポーネントの編集の出入りと、取り消し・やり直し（Issue #116）。
//!
//! 出入り（EDITCOMP / ENDCOMP）は図面のコマンドなので取り消せる。編集中かどうかも一緒に戻らないと、
//! 図形がもう無いのに編集中のままになり、そこで描いて終えると定義が壊れる。

use super::*;

const PICK: f64 = 0.5;

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn feed_all(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for t in texts {
        feed(s, doc, t);
    }
}

/// 線分を 1 本引いて終える。
fn draw(s: &mut Session, doc: &mut Document, a: &str, b: &str) {
    feed_all(s, doc, &["L", a, b]);
    s.handle_submission(Submission::Empty, doc);
}

/// 線分 2 本のコンポーネント「窓」を作り、その編集に入った状態。外に線分が 1 本ある。
fn editing_window() -> (Session, Document) {
    let (mut s, mut doc) = (Session::new(), Document::new());
    draw(&mut s, &mut doc, "0,0", "10,0");
    draw(&mut s, &mut doc, "0,5", "10,5");
    s.select_all(&doc);
    feed_all(&mut s, &mut doc, &["B", "0,0", "窓"]);
    draw(&mut s, &mut doc, "0,50", "10,50");
    enter_edit(&mut s, &mut doc);
    (s, doc)
}

fn enter_edit(s: &mut Session, doc: &mut Document) {
    feed(s, doc, "BE");
    s.handle_click(
        Point2::new(5.0, 0.0),
        false,
        PICK,
        doc,
        &mut selection::ScanAll,
    );
    assert!(s.editing().is_some(), "前提: 編集中");
}

/// 「窓」の中身の数。
fn definition_len(doc: &Document) -> usize {
    let id = doc.definitions().by_name("窓").expect("ある");
    doc.definitions().get(id).expect("引ける").entities.len()
}

fn members(s: &Session, doc: &Document) -> Vec<EntityId> {
    s.editing().expect("編集中").members(doc).0
}

fn last(s: &Session) -> String {
    s.cmdline.history().last().expect("1 行").text.clone()
}

/// 編集に入るのを取り消したら、編集も終わる。その後に描いた線が定義に入らない。
#[test]
fn undoing_the_start_of_an_edit_leaves_the_edit() {
    let (mut s, mut doc) = editing_window();
    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "U");
    assert!(s.editing().is_some(), "中で描いた線を取り消しただけ");
    feed(&mut s, &mut doc, "U");
    assert!(s.editing().is_none());
    assert_eq!(doc.entities().len(), 2, "インスタンスと外の線");
    assert_eq!(last(&s), "コンポーネントの編集を始める前に戻りました");

    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "BC");
    assert_eq!(definition_len(&doc), 2, "定義は変わらない");
    assert_eq!(doc.entities().len(), 3, "描いた線も図面に残る");
}

/// 編集を終えたのを取り消したら、編集の続きに戻る。もう一度終えれば書き戻る。
#[test]
fn undoing_the_end_of_an_edit_resumes_it() {
    let (mut s, mut doc) = editing_window();
    draw(&mut s, &mut doc, "0,8", "10,8");
    let inside = members(&s, &doc);
    feed(&mut s, &mut doc, "BC");
    assert_eq!(definition_len(&doc), 3, "前提: 1 本足した");
    assert!(s.editing().is_none());

    feed(&mut s, &mut doc, "U");
    assert_eq!(members(&s, &doc), inside, "同じ図形の編集に戻る");
    assert_eq!(definition_len(&doc), 2, "定義も戻る");
    assert_eq!(last(&s), EDITING_NOTE);

    draw(&mut s, &mut doc, "0,9", "10,9");
    feed(&mut s, &mut doc, "BC");
    assert_eq!(definition_len(&doc), 4);
    assert_eq!(doc.entities().len(), 2, "中身は図面に残らない");
}

/// やり直しでも出入りする。やり直した編集の中で描いて終えても、定義に正しく入る。
#[test]
fn redoing_enters_and_leaves_the_edit_again() {
    let (mut s, mut doc) = editing_window();
    draw(&mut s, &mut doc, "0,7", "10,7");
    feed(&mut s, &mut doc, "BC");
    feed(&mut s, &mut doc, "U");
    assert!(s.editing().is_some());
    feed(&mut s, &mut doc, "REDO");
    assert!(s.editing().is_none(), "終えたのをやり直した");
    assert_eq!(last(&s), EDIT_ENDED);
    assert_eq!(doc.entities().len(), 2);

    feed_all(&mut s, &mut doc, &["U", "U", "U"]);
    assert!(s.editing().is_none());
    feed(&mut s, &mut doc, "REDO");
    assert_eq!(members(&s, &doc).len(), 2, "入るのをやり直した");
    assert_eq!(last(&s), EDITING_NOTE);
    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "BC");
    assert_eq!(definition_len(&doc), 3);
    assert_eq!(doc.entities().len(), 2);
}

/// 編集を 2 回した後に全部取り消し、全部やり直しても、編集中かどうかが図面とずれない。
///
/// やり直しで図形の ID が変わると（Issue #92）、2 回目の編集に入り直せず、案内だけが先へ進んだ。
#[test]
fn two_edits_stay_in_step_all_the_way_back_and_forth() {
    let (mut s, mut doc) = editing_window();
    draw(&mut s, &mut doc, "0,7", "10,7");
    feed(&mut s, &mut doc, "BC");
    enter_edit(&mut s, &mut doc);
    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "BC");
    assert_eq!(definition_len(&doc), 4, "前提: 1 本ずつ足した");

    // 2 回目を終える → 足した線 → 2 回目に入る → 1 回目を終える → 足した線 → 1 回目に入る。
    for want in [true, true, false, true, true, false] {
        feed(&mut s, &mut doc, "U");
        assert_eq!(s.editing().is_some(), want, "{}", last(&s));
    }
    assert_eq!(definition_len(&doc), 2);
    for want in [true, true, false, true, true, false] {
        feed(&mut s, &mut doc, "REDO");
        assert_eq!(s.editing().is_some(), want, "{}", last(&s));
    }
    assert_eq!(definition_len(&doc), 4);
    assert_eq!(doc.entities().len(), 2, "中身は図面に残らない");
    assert!(s.cmdline.history().all(|l| l.kind != LineKind::Error));
}

/// 取り消した編集の後に別の操作をしても、次の編集の取り消しと取り違えない。
#[test]
fn an_abandoned_edit_does_not_come_back() {
    let (mut s, mut doc) = editing_window();
    feed(&mut s, &mut doc, "U");
    draw(&mut s, &mut doc, "0,70", "10,70");
    enter_edit(&mut s, &mut doc);
    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "BC");
    let undo = |s: &mut Session, doc: &mut Document| {
        feed(s, doc, "U");
        s.editing().is_some()
    };
    assert!(undo(&mut s, &mut doc), "終えたのを取り消す");
    assert!(undo(&mut s, &mut doc), "中の線を取り消す");
    assert!(!undo(&mut s, &mut doc), "入るのを取り消す");
    assert!(!undo(&mut s, &mut doc), "線を取り消す");
    assert_eq!(doc.entities().len(), 2);
}

/// 編集に入った手が履歴の上限で捨てられても、編集は続き、終えたのを取り消せば編集に戻る。
#[test]
fn an_edit_outlives_its_start_in_the_history() {
    let (mut s, mut doc) = editing_window();
    let limit = doc.history().limit();
    for _ in 0..limit {
        draw(&mut s, &mut doc, "0,8", "10,8");
    }
    feed(&mut s, &mut doc, "BC");
    assert!(s.editing().is_none(), "{}", last(&s));
    for _ in 0..limit {
        feed(&mut s, &mut doc, "U");
        assert!(s.editing().is_some(), "{}", last(&s));
    }
    assert!(!doc.history().can_undo(), "前提: 入った手はもう戻せない");

    // 取り消せるのは `limit` 手まで。終えた手と、最初の 1 本を除いた線が戻っている。
    feed(&mut s, &mut doc, "BC");
    assert!(s.editing().is_none(), "{}", last(&s));
    assert_eq!(definition_len(&doc), 3);
}

/// 図面を入れ替えたら、前の図面の編集は戻ってこない。
#[test]
fn replacing_the_document_forgets_the_edits() {
    let (mut s, mut doc) = editing_window();
    draw(&mut s, &mut doc, "0,8", "10,8");
    feed(&mut s, &mut doc, "BC");
    s.document_replaced();
    assert!(s.edit_history.undo().is_none());
}
