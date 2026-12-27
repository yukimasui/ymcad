//! 全ツールの全段階のプロンプトから「今できること」を組み立てられること（Issue #27 段階 2）。
//!
//! 2 通りで確かめる。
//!
//! 1. **ソースの走査。** `tools/*.rs` の `fn prompt`・`fn prompt_with` の本体にある文字列をすべて
//!    取り出し、1 行目を `cmdline/prompt.rs` で読む。どれも「何を求めているか」が読め、括弧が残らず、
//!    「今できること」が空にならないこと。プロンプトを足して書式を崩すと落ちる
//! 2. **実際に動かす。** `Session` で各コマンドを段階ごとに進め、出てきたプロンプトから組み立てる。
//!    出てきたプロンプトがすべて 1 の走査で見つかったもの（の雛形）に当てはまること
//!    （走査の取りこぼしが無いこと）も確かめる
//!
//! 読めるだけでは足りない（「挿入位置を指定」を「数字」、「回転角を指定」を「点」と読んでいた。
//! Issue #140）ので、**案内のとおりに操作できるか**も確かめる
//! （[`the_guidance_matches_what_each_prompt_accepts`]）。

use std::collections::BTreeMap;

use super::step_back_tests::{act, scripts, stage, Act};
use super::*;
use crate::cmdline::actions::{self, Assists, DimHint, DimTab, Tracking};
use crate::cmdline::prompt::{self, Ask};
use crate::snap::SnapStatus;
use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::Line;
use cad_core::{Entity, LayerId};

/// クリックの拾い半径（モデル空間）。
const PICK: f64 = 0.5;
/// 雛形の中の置き換え（`{name}` など）を表す文字。プロンプトに出てこない制御文字を使う。
const HOLE: char = '\u{1}';

// ---- ソースの走査 ------------------------------------------------------------

/// プロンプトを持つツールのソース。
const TOOL_SOURCES: [&str; 28] = [
    include_str!("../tools/draw.rs"),
    include_str!("../tools/circle.rs"),
    include_str!("../tools/arc.rs"),
    include_str!("../tools/rectangle.rs"),
    include_str!("../tools/polygon.rs"),
    include_str!("../tools/edit.rs"),
    include_str!("../tools/component.rs"),
    include_str!("../tools/dimension.rs"),
    include_str!("../tools/dimension/edit.rs"),
    include_str!("../tools/param.rs"),
    include_str!("../tools/grip.rs"),
    include_str!("../tools/hatch.rs"),
    include_str!("../tools/offset.rs"),
    include_str!("../tools/align.rs"),
    include_str!("../tools/array.rs"),
    include_str!("../tools/reference.rs"),
    include_str!("../tools/row.rs"),
    include_str!("../tools/join.rs"),
    include_str!("../tools/break_at.rs"),
    include_str!("../tools/lengthen.rs"),
    include_str!("../tools/layer.rs"),
    include_str!("../tools/match_props.rs"),
    include_str!("../tools/paste.rs"),
    include_str!("../tools/text.rs"),
    include_str!("../tools/similar.rs"),
    include_str!("../tools/list.rs"),
    include_str!("../tools/view.rs"),
    include_str!("../tools/area.rs"),
];

/// 次の 1 点の決め方の言葉（`END`・`M2P` など）は、コマンドの名前・別名とも、ツールのオプションとも
/// 重ならない。重なると、オプションのつもりの言葉がスナップの絞り込みになる。
#[test]
fn the_words_for_the_next_point_are_not_used_by_any_tool() {
    let groups = AimChoice::GROUPS.into_iter().flatten();
    let words: Vec<_> = groups.map(|c| c.word()).chain(["MTP"]).collect();
    assert_eq!(words.len(), 13);
    for word in words {
        assert!(tools::lookup(word).is_none(), "{word} はコマンドの名前");
        for src in TOOL_SOURCES {
            for used in [format!("\"{word}\""), format!("({word})")] {
                assert!(!src.contains(&used), "{used} がツールで使われている");
            }
        }
    }
}

/// プロンプトを組み立てる関数の頭。
const PROMPT_HEADS: [&str; 2] = [
    "fn prompt(&self) -> String {",
    "fn prompt_with(&self, settings: &ToolSettings) -> String {",
];

/// [`PROMPT_HEADS`] の本体にある文字列リテラル（エスケープを戻し、`{..}` を [`HOLE`] にしたもの）。
fn prompt_literals(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for head in PROMPT_HEADS {
        let mut rest = src;
        while let Some(at) = rest.find(head) {
            let body = &rest[at + head.len()..];
            let (literals, consumed) = literals_in_block(body);
            out.extend(literals);
            rest = &body[consumed..];
        }
    }
    out
}

/// 開き括弧の直後から、対応する `}` までの文字列リテラルを集める。戻り値の 2 つ目は読んだバイト数。
fn literals_in_block(body: &str) -> (Vec<String>, usize) {
    let mut depth = 1;
    let mut literals = Vec::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (literals, i + 1);
                }
            }
            '"' => {
                let mut lit = String::new();
                while let Some((_, c)) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next().map(|(_, c)| c) {
                            Some('n') => lit.push('\n'),
                            Some('"') => lit.push('"'),
                            Some('\\') => lit.push('\\'),
                            Some('u') => {
                                // \u{3000}
                                let mut hex = String::new();
                                for (_, c) in chars.by_ref() {
                                    if c == '}' {
                                        break;
                                    }
                                    if c != '{' {
                                        hex.push(c);
                                    }
                                }
                                let code = u32::from_str_radix(&hex, 16).unwrap_or(0);
                                lit.push(char::from_u32(code).unwrap_or(HOLE));
                            }
                            // 行の継続（`\` + 改行 + 先頭の空白）。
                            Some('\n') => {
                                while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
                                    chars.next();
                                }
                            }
                            _ => {}
                        },
                        _ => lit.push(c),
                    }
                }
                literals.push(fill_holes(&lit));
            }
            _ => {}
        }
    }
    (literals, body.len())
}

/// `format!` の置き換え `{..}` を [`HOLE`] 1 文字にする（`{{` `}}` は括弧に戻す）。
fn fill_holes(lit: &str) -> String {
    let mut out = String::new();
    let mut chars = lit.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
                out.push(HOLE);
            }
            _ => out.push(c),
        }
    }
    out
}

/// プロンプトの雛形（1 行目）。ツールのソースと、`Session` の選択待ちと囲みの途中のプロンプト。
fn prompt_templates() -> Vec<String> {
    let mut templates: Vec<String> = TOOL_SOURCES
        .iter()
        .flat_map(|src| prompt_literals(src))
        .filter_map(|lit| lit.lines().next().map(str::trim).map(str::to_owned))
        .filter(|first| first.ends_with(':'))
        .collect();
    templates.extend([SELECT_PROMPT, CORNER_PROMPT].map(str::to_owned));
    templates.sort();
    templates.dedup();
    templates
}

/// 雛形に当てはまるか（[`HOLE`] は空でない任意の文字列）。
fn matches_template(template: &str, actual: &str) -> bool {
    let parts: Vec<&str> = template.split(HOLE).collect();
    let mut rest = actual;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else {
                return false;
            };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.len() > part.len() && rest.ends_with(part);
        } else {
            // 置き換えの後ろは空でない文字列のあとに `part` が続く。
            let first = rest.chars().next().map_or(0, char::len_utf8);
            let Some(at) = rest[first..].find(part) else {
                return false;
            };
            rest = &rest[first + at + part.len()..];
        }
    }
    rest.is_empty()
}

/// 点の段階らしい、どこにでもある作図補助。
const ASSISTS: Assists = Assists {
    osnap: Some(SnapStatus::On),
    grid: false,
    beside_line: false,
    tracking: Some(Tracking {
        ortho: false,
        polar: false,
        shift: false,
    }),
};

/// 組み立てた「今できること」が意味を持つこと: 空でなく、最後は `Esc`（または Esc を含む取り消し）。
fn assert_buildable(prompt_text: &str, built: &actions::Actions) {
    assert!(!built.items.is_empty(), "空: {prompt_text:?}");
    let last = built
        .items
        .last()
        .map(|a| a.key.as_str())
        .unwrap_or_default();
    assert!(
        last.contains("Esc"),
        "最後が Esc でない: {prompt_text:?} {built:?}"
    );
}

/// 動かしても届かないプロンプト。ツールが自分で持つ選択のプロンプトで、選択待ちの間は `Session` の
/// [`SELECT_PROMPT`] が出るので、画面には出ない（走査では読めることを確かめている）。
const UNREACHED: [&str; 5] = [
    "オブジェクトを選択 (Enter で削除):",
    "オブジェクトを選択 (Enter で確定):",
    "分解するオブジェクトを選択 (Enter で確定):",
    "新しい中身を選択 (Enter で確定):",
    "解除するグループの要素を選択 (Enter で確定):",
];

/// ソースにある全プロンプトの 1 行目が読め、「今できること」を組み立てられる。
#[test]
fn every_prompt_in_the_source_can_be_read() {
    let templates = prompt_templates();
    assert!(
        templates.len() >= 50,
        "前提: 走査でプロンプトが見つかっている（{} 件）: {templates:#?}",
        templates.len()
    );
    for t in &templates {
        let sample = t.replace(HOLE, "幅");
        let p = prompt::parse(&sample);
        assert_ne!(p.ask, Ask::Unknown, "何を求めているか読めない: {t:?}");
        assert_ne!(p.ask, Ask::Command, "{t:?}");
        for open in ['[', '<', '(', '（'] {
            assert!(
                !p.head.contains(open),
                "括弧が本文に残った: {t:?} → {:?}",
                p.head
            );
        }
        assert!(
            p.options.iter().all(|o| !o.key.is_empty()),
            "キーの読めないオプション: {t:?} {:?}",
            p.options
        );
        assert_buildable(
            &sample,
            &actions::build(&sample, actions::Stage::default(), None, false, ASSISTS),
        );
    }
}

#[test]
fn template_matching() {
    let t = format!("目的点を指定 <Enter で終了> (複写 {HOLE} 個):");
    assert!(matches_template(
        &t,
        "目的点を指定 <Enter で終了> (複写 12 個):"
    ));
    assert!(!matches_template(
        &t,
        "目的点を指定 <Enter で終了> (複写  個)X"
    ));
    assert!(matches_template(
        &format!("「{HOLE}」の値を入力:"),
        "「幅」の値を入力:"
    ));
    assert!(!matches_template("基点を指定:", "目的点を指定:"));
    assert!(matches_template("基点を指定:", "基点を指定:"));
}

// ---- 実際に動かす --------------------------------------------------------------

/// 今の段階の「今できること」（何も打っていないとき）。何も実行していなければ `None`。
fn guidance(s: &Session) -> Option<actions::Actions> {
    let dim = (s.dimension_base().is_some() || s.takes_distance()).then(|| DimHint {
        kind: s.dimension_kind(),
        field: Some(s.dimension_kind().fields()[0]),
        tab: s
            .dimension_kind()
            .fields()
            .get(1)
            .map(|to| DimTab::Move(*to)),
        enter_confirms: false,
        esc: None,
    });
    let assists = Assists {
        osnap: Some(SnapStatus::On),
        grid: false,
        beside_line: false,
        tracking: s.tracking_base().map(|_| Tracking::default()),
    };
    Some(actions::build(
        &s.prompt(),
        s.hint_stage()?,
        dim,
        false,
        assists,
    ))
}

/// 今のプロンプトの 1 行目。
fn first_line(s: &Session) -> String {
    let text = s.prompt();
    text.lines().next().unwrap_or_default().trim().to_owned()
}

/// 段階ごとのプロンプトを集めながら、コマンドを進める。
struct Walk {
    s: Session,
    doc: Document,
    seen: Vec<String>,
}

impl Walk {
    fn new() -> Self {
        let mut doc = Document::new();
        let line = |a: (f64, f64), b: (f64, f64)| {
            Entity::new(
                Geometry::Line(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1))),
                LayerId::ZERO,
            )
        };
        // 横線と、それに交わる縦線（TRIM / FILLET が効く形）。離れたところに 1 本。
        for e in [
            line((0.0, 0.0), (10.0, 0.0)),
            line((5.0, -5.0), (5.0, 5.0)),
            line((30.0, 0.0), (40.0, 0.0)),
        ] {
            doc.apply(Box::new(AddEntities::one("LINE", e)))
                .expect("足せる");
        }
        Self {
            s: Session::new(),
            doc,
            seen: Vec::new(),
        }
    }

    /// 今のプロンプトから組み立てて確かめ、覚える。
    fn look(&mut self) {
        let Some(built) = guidance(&self.s) else {
            return;
        };
        assert_buildable(&self.s.prompt(), &built);
        let first = first_line(&self.s);
        if !self.seen.contains(&first) {
            self.seen.push(first);
        }
    }

    /// 段階の始めに入っている文字（寸法の文字のひな形）があれば、打ち直す。
    fn text(&mut self, t: &str) -> &mut Self {
        self.s.cmdline.clear_input();
        self.s
            .handle_submission(Submission::Text(t.to_owned()), &mut self.doc);
        self.look();
        self
    }

    fn enter(&mut self) -> &mut Self {
        self.s.handle_submission(Submission::Empty, &mut self.doc);
        self.look();
        self
    }

    fn esc(&mut self) -> &mut Self {
        self.s.handle_submission(Submission::Cancel, &mut self.doc);
        self.s.handle_submission(Submission::Cancel, &mut self.doc);
        self
    }

    fn click(&mut self, x: f64, y: f64) -> &mut Self {
        self.s.handle_click(
            Point2::new(x, y),
            false,
            PICK,
            &mut self.doc,
            &mut selection::ScanAll,
        );
        self.look();
        self
    }
}

/// 各コマンドを段階ごとに進めて、出てきたプロンプトから組み立てる。
/// 出てきたプロンプトは、どれもソースの走査で見つかった雛形に当てはまる。
#[test]
fn every_stage_reached_by_running_the_tools_can_be_built() {
    let mut w = Walk::new();
    // グリップ（何も実行していないときに選んで、端点を掴む）
    w.s.handle_click(
        Point2::new(37.0, 0.0),
        false,
        PICK,
        &mut w.doc,
        &mut selection::ScanAll,
    );
    w.click(40.0, 0.0);
    assert!(w.s.is_gripping(), "前提: グリップを掴んだ");
    w.esc().esc();
    // 作図
    w.text("L")
        .click(0.0, 20.0)
        .click(10.0, 20.0)
        .click(10.0, 30.0)
        .enter();
    w.text("C").click(0.0, 50.0).text("D").text("5");
    w.text("C").text("2P").click(0.0, 60.0).click(4.0, 60.0);
    w.text("C").text("3P").click(0.0, 60.0);
    w.click(4.0, 60.0).click(2.0, 63.0);
    // 横線と縦線（と離れた線）に接する円。
    w.text("C").text("TTR").click(2.0, 0.0).click(5.0, 3.0);
    w.esc().text("C").text("TTT").click(2.0, 0.0);
    w.click(5.0, 3.0).esc();
    w.text("A")
        .click(0.0, 70.0)
        .click(3.0, 73.0)
        .click(6.0, 70.0);
    w.text("A").text("C").click(0.0, 70.0).click(3.0, 70.0);
    w.text("R").text("90");
    w.text("A").text("E").click(0.0, 70.0).click(6.0, 70.0);
    w.text("A").text("R").text("5").text("A").enter().esc();
    for way in ["C", "R"] {
        w.text("REC").text(way).click(0.0, 70.0);
        w.click(6.0, 74.0).click(3.0, 76.0).esc();
    }
    w.text("POL").text("5").text("E").click(0.0, 70.0).esc();
    w.text("POL").enter().click(0.0, 70.0).text("C").esc();
    // 角丸の半径を決める前と後（後では、いまの値がプロンプトに入る）。
    w.text("REC").click(-10.0, 80.0).click(-6.0, 84.0);
    w.text("REC")
        .text("F")
        .text("1")
        .click(0.0, 80.0)
        .click(4.0, 84.0);
    for way in ["C", "R"] {
        w.text("REC").text(way).click(0.0, 70.0);
        w.click(6.0, 74.0).click(3.0, 80.0).esc();
    }
    w.text("PL")
        .click(0.0, 90.0)
        .click(5.0, 90.0)
        .click(5.0, 95.0)
        .enter();
    // 円弧: 最初の区間（途中の点 → 終点）、なめらかな円弧、`S`、閉じられる段階とそうでない段階。
    w.text("PL")
        .click(0.0, 90.0)
        .text("A")
        .click(3.0, 93.0)
        .click(6.0, 90.0)
        .text("S")
        .click(9.0, 93.0)
        .enter();
    w.text("PL")
        .click(0.0, 90.0)
        .click(5.0, 90.0)
        .text("A")
        .enter();
    w.text("XL").click(0.0, 100.0).click(1.0, 101.0).esc();
    w.text("XL").text("H").esc();
    w.text("XL").text("V").esc();
    w.text("XL").text("A").text("30").esc();
    w.text("XL")
        .text("O")
        .text("2")
        .click(2.0, 0.0)
        .click(2.0, 3.0)
        .esc();
    // 文字: 打ち終えて次の位置まで。高さ・角度・揃え・折り返しの、それぞれ 2 点目まで。
    w.text("T").click(0.0, 110.0).text("居間").enter();
    for option in ["H", "R", "W"] {
        w.text(option).click(0.0, 110.0).esc().text("T");
    }
    w.text("J").text("MC").esc();
    // 位置を決める前に打った文字。
    w.text("T").text("台所").esc();
    // 字の線の上（高さは、1px が図面の 1 のときの最初の値）。
    let mut strokes = cad_core::text::font::glyph('居').strokes();
    let ink = strokes.next().and_then(|s| s.points().next()).expect("線");
    let height = crate::tools::text::first_height(1.0);
    w.text("ED")
        .click(height * ink.x, 110.0 + height * ink.y)
        .enter();
    // 寸法: 続けて付ける・ひな形・尺度と、種類を決めて始めるもの。
    w.esc()
        .text("D")
        .click(33.0, 0.0)
        .click(33.0, -20.0)
        .text("S")
        .text("7")
        .enter();
    w.enter().text("T").text("4-<>").text("P");
    w.click(30.0, 0.0).click(40.0, 9.0).esc();
    w.esc().text("DLI").click(30.0, 0.0).click(40.0, 9.0).esc();
    w.esc().text("DAL").click(33.0, 0.0).esc();
    w.esc().text("DAN").click(33.0, 0.0).click(5.0, 3.0).esc();
    for name in ["D", "DRA", "DDI"] {
        w.esc().text(name).click(2.5, 50.0).esc();
    }
    // 図形を指す（線の位置が変わる前に）
    w.esc().text("TR").enter();
    w.esc().text("EX").enter();
    w.esc().text("F").text("R").text("2").click(2.0, 0.0);
    w.text("P").esc();
    w.esc()
        .text("CHA")
        .text("D")
        .text("1")
        .text("1")
        .click(2.0, 0.0)
        .text("P")
        .esc();
    // ポリラインを 1 つ選んでから始めたとき。
    w.text("PL")
        .text("300,0")
        .text("320,0")
        .text("320,20")
        .enter();
    w.click(310.0, 0.0).text("F").esc();
    w.esc().click(310.0, 0.0).text("CHA").esc();
    // 修正（選択 → Enter → …）。選択は `ALL`（選択待ちで打つと全選択）。各コマンドの前に選択を外す
    // まだ距離を決めていないうちと、決めた後。
    w.esc().text("O").click(33.0, 0.0);
    w.text("M").text("T").text("M").text("T").click(33.0, 14.0);
    w.click(33.0, 0.0).text("M");
    w.esc().text("H").text("S").esc();
    w.esc()
        .text("M")
        .text("ALL")
        .enter()
        .click(30.0, 0.0)
        .click(30.0, 1.0);
    w.esc()
        .text("CO")
        .text("ALL")
        .enter()
        .click(30.0, 1.0)
        .click(30.0, 2.0)
        .enter();
    for _ in 0..2 {
        w.esc().text("CO").text("ALL").enter().click(30.0, 1.0);
        w.text("A").text("F").text("40,1").text("F").text("3");
        // 図形を増やしたままにすると、後の「多すぎます」に届いてしまう。
        w.text("UNDO").esc();
    }
    w.esc()
        .text("S")
        .text("ALL")
        .enter()
        .click(30.0, 1.0)
        .click(30.0, 2.0);
    w.esc()
        .text("RO")
        .text("ALL")
        .enter()
        .click(30.0, 1.0)
        .text("C")
        .text("10");
    w.esc()
        .text("SC")
        .text("ALL")
        .enter()
        .click(30.0, 1.0)
        .text("C")
        .text("2");
    w.esc()
        .text("MI")
        .text("ALL")
        .enter()
        .click(30.0, 1.0)
        .click(30.0, 5.0)
        .enter();
    w.esc().text("E").esc();
    w.esc().text("J").text("ALL").enter().text("F").esc();
    w.esc().text("L").text("400,0").text("420,0").enter();
    // もともと離れている 2 本。許す幅を 0 にする。
    w.esc().text("L").text("470,0").text("490,0").enter();
    w.text("J").click(415.0, 0.0).click(480.0, 0.0).enter();
    w.text("0").esc();
    w.esc().text("BR").text("S").text("S").click(410.0, 0.0);
    w.esc().text("BR").click(0.0, 55.0).esc();
    w.esc().text("LEN").text("D").text("3").text("T").text("30");
    w.text("C").click(418.0, 0.0).esc();
    // 値を覚える前と後。
    for _ in 0..2 {
        for spacing in ["@0,500", "@500,500"] {
            w.esc().text("AR").text("ALL").enter();
            w.text("0,0").text(spacing).text("2").text("2");
        }
        w.esc().text("AR").text("ALL").enter().text("P");
        w.text("0,0").text("A").text("90").text("2");
        w.esc()
            .text("AR")
            .text("ALL")
            .enter()
            .text("P")
            .text("R")
            .esc();
    }
    for name in ["RO", "SC"] {
        w.esc().text(name).text("ALL").enter().text("0,0");
        w.text("R").text("0,0").text("9,0").esc();
        w.esc().text(name).text("ALL").enter().text("0,0");
        w.text("R").text("C").text("0,0").text("9,0").esc().esc();
    }
    w.esc()
        .text("AL")
        .text("ALL")
        .enter()
        .text("0,0")
        .text("0,9");
    w.text("9,0").text("S").esc();
    w.esc().text("MA").click(33.0, 0.0).esc();
    w.esc().text("G").text("ALL").enter().enter();
    w.esc().text("UNG").esc();
    w.esc().text("X").esc();
    w.esc().text("Z").text("E");
    w.esc().text("Z").click(30.0, 1.0).esc();
    w.esc().text("Z").text("O").esc();
    w.esc().text("P").click(30.0, 1.0).esc();
    w.esc().text("SS").esc();
    w.esc().text("LI").esc();
    w.esc()
        .text("AA")
        .text("P")
        .click(0.0, 0.0)
        .click(9.0, 0.0)
        .click(9.0, 9.0)
        .enter()
        .text("S")
        .esc();
    // レイヤ
    w.esc().text("LAYISO").esc();
    w.esc().text("LO").esc();
    w.esc().text("LMC").esc();
    w.esc().text("LAYLCK").esc();
    // ロックしたレイヤがあるときだけ始まる。
    for locked in [true, false] {
        let lock = SetLayerProperties::new(LayerId::ZERO).locked(locked);
        w.doc.apply(Box::new(lock)).expect("切り替えられる");
        w.esc().text("LAYULK").esc();
    }
    // コンポーネント
    w.esc()
        .text("B")
        .text("ALL")
        .enter()
        .click(0.0, 0.0)
        .text("BOX");
    let def_name = "BOX";
    assert!(
        w.doc.definitions().by_name(def_name).is_some(),
        "前提: 定義ができている"
    );
    w.esc()
        .text("I")
        .text(def_name)
        .click(500.0, 0.0)
        .enter()
        .enter();
    w.esc().text("RD").text("ALL").enter().click(0.0, 0.0).esc();
    w.esc().text("BE").esc();
    w.esc().text("PA").text(def_name).text("幅").text("900");
    w.esc()
        .text("BI")
        .text(def_name)
        .text("0")
        .text("終点X")
        .esc();
    w.esc().text("PS").click(505.0, 2.0).text("幅").esc();

    w.esc().text("COPYBASE").text("ALL").enter().esc();
    act(&mut w.s, &mut w.doc, Act::Paste);
    w.look();
    w.esc();
    act(&mut w.s, &mut w.doc, Act::PrintArea);
    w.look();
    w.click(0.0, 0.0).esc();

    let templates = prompt_templates();
    for seen in &w.seen {
        assert!(
            templates.iter().any(|t| matches_template(t, seen)),
            "走査で見つからないプロンプト（走査の取りこぼし）: {seen:?}"
        );
    }
    // 動かしても届かない段階（雛形）。届かない理由がはっきりしているものだけをここに置き、
    // それ以外はすべて動かして確かめる。ここに無い段階に届かなくなったら落ちる。
    let unreached: Vec<String> = templates
        .iter()
        .filter(|t| !w.seen.iter().any(|s| matches_template(t, s)))
        .map(|t| t.replace(HOLE, "#"))
        .collect();
    // BIND の軸の選択は、インプレース編集中に点をクリックしたときだけ出る。
    let expected = [&["「#」のどちらを動かすか [X / Y]:"], &UNREACHED[..]].concat();
    assert_eq!(unreached, expected, "動かして届いた段階: {:#?}", w.seen);
}

// ---- 案内のとおりに操作できる ------------------------------------------------------

/// 試しにクリックする所。横線・縦線・離れた線・コンポーネント・文字・円の上と、何も無い所と、円の中。
const CLICKS: [(f64, f64); 13] = [
    (2.0, 0.0),
    (5.0, 3.0),
    (31.0, 0.0),
    (105.0, 0.0),
    (201.0, 1.0),
    (210.0, -100.0),
    (123.0, 457.0),
    (-31.0, 17.0),
    (64.0, -209.0),
    (310.0, 0.0),
    (205.0, 300.0),
    (205.0, 320.0),
    (203.0, -104.0),
];
/// 名前や式を打つ段階で試す文字（コンポーネント名・新しい名前・パラメータ名・番号・座標の名前）。
const WORDS: [&str; 5] = ["BOX", "新しい名前", "幅", "0", "終点X"];

/// `script` を進めた所。カーソルは、どの図形からも離れた所に置く（数値 1 つで長さを決めるのに要る）。
pub(crate) fn replay(script: &[Act]) -> (Session, Document) {
    let (mut s, mut doc) = stage();
    s.set_cursor(Some(Point2::new(70.0, -90.0)));
    for a in script {
        act(&mut s, &mut doc, *a);
    }
    (s, doc)
}

/// `script` を進めた所で `probe` をして、エラーが出ずに受け付けられるか。
fn accepts(script: &[Act], probe: impl FnOnce(&mut Session, &mut Document)) -> bool {
    let (mut s, mut doc) = replay(script);
    let errors = |s: &Session| {
        let lines = s.cmdline.history();
        lines.filter(|l| l.kind == LineKind::Error).count()
    };
    let before = errors(&s);
    probe(&mut s, &mut doc);
    errors(&s) == before
}

/// 全部の段階。コマンドとプロンプト（1 行目）ごとに、そこまでの手順を集める。
pub(crate) fn stages() -> BTreeMap<(&'static str, String), Vec<Vec<Act>>> {
    use Act::{C, E, S, T};
    let scripted = scripts()
        .into_iter()
        .map(|(name, script)| [&[T(name)], &script[..]].concat());
    let corner = [T("PL"), T("300,0"), T("320,0"), T("320,20"), E];
    let picked = [T("AR"), C(2.0, 0.0), E];
    let array = |rest: &[Act]| [&picked[..], rest].concat();
    let copied = [T("CO"), C(2.0, 0.0), E, T("0,0"), T("A")];
    let copies = |rest: &[Act]| [&copied[..], rest].concat();
    let grid = array(&[T("0,0"), T("@20,3"), T("2"), T("2")]);
    let ring = array(&[T("P"), T("0,0"), T("2")]);
    let measured = |name: &'static str, keep: &[Act]| {
        let begun = [T(name), C(2.0, 0.0), E, T("0,0"), T("R")];
        [&begun[..], keep, &[T("0,0"), T("9,9")]].concat()
    };
    let dashes = [
        [T("L"), T("500,0"), T("600,0"), E],
        [T("L"), T("607,0"), T("700,0"), E],
    ]
    .concat();
    let far = [
        [T("L"), T("500,0"), T("600,0"), E],
        [T("L"), T("700,0"), T("800,0"), E],
    ]
    .concat();
    // コマンドごとの台本に無い段階。
    let more = [
        // グリップ（線を選んで、端点を掴む）。
        vec![C(2.0, 0.0), C(0.0, 0.0)],
        // 角丸の半径が 0 のとき（`stage` では決めてある）。
        vec![T("REC"), T("F"), T("0"), T("0,70")],
        vec![T("REC"), T("F"), T("0"), T("C"), T("0,70")],
        vec![T("REC"), T("F"), T("0"), T("R"), T("0,70"), T("8,76")],
        // コンポーネントの編集中に、動かしたい点をクリックで指す。
        vec![T("BE"), C(105.0, 0.0), T("BIND"), C(100.0, 0.0), T("X")],
        // 選んだ図形しだいで確定を断るコマンド。分解できる図形と、グループ（作って選択を外す）を選ぶ。
        vec![T("X"), C(105.0, 0.0)],
        vec![
            T("G"),
            C(2.0, 0.0),
            E,
            E,
            S(2.0, 0.0),
            T("UNG"),
            C(2.0, 0.0),
        ],
        vec![T("XL"), T("V")],
        // 多角形を円の内側に描くとき（`stage` では外側にしてある）。
        vec![T("POL"), T("0,500"), T("I")],
        // オフセットの距離をまだ決めていないとき（`stage` では決めてある）と、通過点。
        vec![Act::Forget, T("O"), C(2.0, 0.0), T("M")],
        vec![T("O"), T("T"), C(2.0, 0.0)],
        // ポリラインの角をまとめて（`CLICKS` の最後が、その上）。
        [&corner[..], &[T("F"), T("P")]].concat(),
        [&corner[..], &[T("CHA"), T("P")]].concat(),
        // 並べた後の 2 回目（前の値がある。図形は選んだまま）と、片方の向きだけ。
        [&grid[..], &[T("AR"), T("0,0"), T("@20,3")]].concat(),
        [&grid[..], &[T("AR"), T("0,0"), T("@0,3")]].concat(),
        array(&[T("0,0"), T("@0,3")]),
        // COPY の等間隔。前の個数が無いときと、あるとき。
        copies(&[T("F"), T("@20,3")]),
        copies(&[T("@20,3"), T("3"), T("A"), T("F"), T("@20,3")]),
        copies(&[T("@20,3"), T("3"), T("A"), T("@20,3")]),
        [&ring[..], &[T("AR"), T("P"), T("0,0")]].concat(),
        // 今の向き・長さから決める途中で、元を残す前と後（`scripts` には、片方だけある）。
        measured("RO", &[]),
        measured("SC", &[T("C")]),
        // 選んでから始めたとき。
        [&corner[..], &[C(310.0, 0.0), T("F")]].concat(),
        [&corner[..], &[C(310.0, 0.0), T("CHA")]].concat(),
        // わずかに離れた端（`stage` で決めたすき間より広い）と、それを許してつないだ形。
        [&dashes[..], &[C(550.0, 0.0), C(650.0, 0.0), T("J"), T("F")]].concat(),
        // もともと離れている 2 本で、許す幅を 0 にしたところ。
        [&far[..], &[C(550.0, 0.0), C(750.0, 0.0), T("J"), T("0")]].concat(),
        // 文字を 1 つ置いた後。
        vec![T("T"), T("0,95"), T("居間"), E],
        // 位置を決める前に、文字を打った後。
        vec![T("T"), T("台所")],
        // 中身が要るので、名前だけでは始まらない。
        vec![Act::Paste],
        // 印刷の窓から始まる。
        vec![Act::PrintArea, C(-31.0, 17.0)],
    ];
    let mut out: BTreeMap<_, Vec<Vec<Act>>> = BTreeMap::new();
    for script in scripted.chain(more) {
        for n in 1..=script.len() {
            let (s, _) = replay(&script[..n]);
            if let Some(name) = s.active_command() {
                let places = out.entry((name, first_line(&s))).or_default();
                places.push(script[..n].to_vec());
            }
        }
    }
    out
}

/// スナップの印と、次の 1 点の決め方（`END`・`Shift`+右クリック）は、クリックで点を受け取る段階だけで
/// 効く。名前・式・数値を打つ段階と、図形を指す段階、側だけを決める段階（OFFSET）、見る範囲を決める段階
/// （ZOOM・PAN）では効かない。
#[test]
fn snapping_works_exactly_where_a_click_gives_a_point() {
    let mut wrong = Vec::new();
    for ((name, prompt_text), places) in &stages() {
        let (s, _) = replay(&places[0]);
        let built = guidance(&s).expect("実行中");
        let asks_point = built.items.iter().any(|a| a.key == "クリック")
            && s.wants_point()
            && !s.wants_entity()
            && !s.takes_side()
            && !s.aims_at_region()
            && !matches!(*name, "ZOOM" | "PAN");
        if s.wants_snap() != asks_point {
            wrong.push(format!("{name} {prompt_text:?}: {}", s.wants_snap()));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// 囲まれた所を指す始めの段階では、スナップしない。壁ぎわで壁の点に吸い付くと、線の上を指したことになる。
#[test]
fn pointing_at_an_enclosed_place_never_snaps() {
    for command in ["HATCH", "AREA"] {
        let (s, _) = replay(&[Act::T(command)]);
        assert!(s.wants_point(), "{command}");
        assert!(!s.wants_snap(), "{command}");
    }
}

/// **案内にある操作は受け付けられ、案内に無いクリックと数字は受け付けられない。** 全部のコマンドの
/// 全部のプロンプトで、本物の `Session` に渡して確かめる（Issue #140）。
///
/// 図形や値しだいで断られることはある（もう交点の無い線の TRIM など）ので、同じコマンドの同じ
/// プロンプトのどこかで受け付ければよいことにする。
#[test]
fn the_guidance_matches_what_each_prompt_accepts() {
    let stages = stages();
    let mut wrong = Vec::new();
    for ((name, prompt_text), places) in &stages {
        let built = guidance(&replay(&places[0]).0).expect("実行中");
        let offers = |key: &str| built.items.iter().any(|a| a.key == key);
        let clicked = |(x, y)| {
            let click = |s: &mut Session, doc: &mut Document| act(s, doc, Act::C(x, y));
            places.iter().any(|at| accepts(at, click))
        };
        let submitted = |what: Submission| {
            places
                .iter()
                .any(|at| accepts(at, |s, doc| s.handle_submission(what.clone(), doc)))
        };
        let typed = |text: &str| submitted(Submission::Text(text.to_owned()));
        let mut check = |what: &str, offered: bool, accepted: bool| {
            if offered != accepted {
                wrong.push(format!(
                    "{name} {prompt_text:?}: {what} は案内に{}が、{}",
                    if offered { "ある" } else { "無い" },
                    if accepted {
                        "受け付ける"
                    } else {
                        "断られる"
                    },
                ));
            }
        };

        // 文字を打っている間のクリックは、打った文字の確定。案内は入力欄の下に出し、ここには出さない。
        if replay(&places[0]).0.text_entry().is_none() {
            check(
                "クリック",
                offers("クリック"),
                CLICKS.into_iter().any(clicked),
            );
        }
        let p = prompt::parse(prompt_text);
        if matches!(p.ask, Ask::Text(_)) {
            check("文字", true, WORDS.into_iter().any(typed));
        } else {
            check("数字", offers("数字"), typed("5"));
        }
        if offers("x,y") {
            check("x,y", true, typed("123,457"));
            check("@x,y", offers("@x,y"), typed("@30,4"));
        }
        for o in &p.options {
            check(&o.key, true, typed(&o.key));
        }
        for k in p.keys.iter().filter(|k| !k.key.contains("Enter")) {
            check(&k.key, true, typed(&k.key));
        }
        if p.offers_enter() {
            check("空の Enter", true, submitted(Submission::Empty));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // どのプロンプトも確かめている（届かないものは、動かして組み立てるテストと同じ理由）。囲みの途中は台本に無い。
    // その案内は `behavior_tests::two_clicks::an_idle_window_says_what_to_do` が見る。
    let missed: Vec<String> = prompt_templates()
        .into_iter()
        .filter(|t| t != CORNER_PROMPT)
        .filter(|t| !stages.keys().any(|(_, seen)| matches_template(t, seen)))
        .map(|t| t.replace(HOLE, "#"))
        .collect();
    assert_eq!(missed, UNREACHED);
}
