//! コマンドの途中の「1 手戻る」（Issue #116、ADR-0052）の `Session` 単体の振る舞い。
//!
//! 全コマンドに共通の約束（戻すたびに 1 手前とまったく同じ状態になる）は
//! [`every_command_steps_back_through_the_same_states`] が、コマンドの表と突き合わせて確かめる。
//! 実際のキー・ボタン・クリックは `app/behavior_tests/step_back.rs`。

use super::steps::{REDO_UNAVAILABLE, STEP_BACK_BLOCKED, STEP_BACK_FORGOTTEN};
use super::*;
use cad_core::command::{AddEntities, AddLayer, SetLayerProperties};
use cad_core::geom::{Circle, Line};
use cad_core::{AciColor, LayerId, Text};

/// クリックの拾い半径（モデル空間）。
const PICK: f64 = 0.5;
/// 台本で打つ値（角丸の半径・FILLET の半径・CHAMFER の 2 つの距離）。プロンプトにいまの値が出るので、
/// 図面の用意（[`stage`]）でも同じ値にしておく（設定は戻さないので、違う値だと打ち直したときの
/// プロンプトが 1 回目と変わる）。
const RADIUS: &str = "2";
const SIDES: &str = "8";
const FILLET_RADIUS: &str = "1";
const CHAMFER_DISTANCES: [&str; 2] = ["1", "2"];
const OFFSET_DISTANCE: &str = "3";
const TEXT_HEIGHT: &str = "3";
const JOIN_GAP: &str = "5";
/// LENGTHEN で足す長さと、全体の長さ。
const LENGTHS: [&str; 2] = ["3", "7"];
/// 戻したときに履歴へ残る行。
const STEPPED: &str = "1 つ戻しました";

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 段階の始めに入っている文字（寸法の文字のひな形）があれば、打ち直す。
fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.cmdline.clear_input();
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn feed_all(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for t in texts {
        feed(s, doc, t);
    }
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn esc(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Cancel, doc);
}

/// `U` と打つ。
fn u(s: &mut Session, doc: &mut Document) {
    feed(s, doc, "U");
}

fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), false, PICK, doc, &mut selection::ScanAll);
}

fn shift_click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), true, PICK, doc, &mut selection::ScanAll);
}

fn crossing(s: &mut Session, doc: &mut Document, a: Point2, b: Point2) {
    s.handle_rect_select(Aabb::new(a, b), WindowMode::Crossing, false, doc);
}

fn add_line(doc: &mut Document, a: Point2, b: Point2) -> EntityId {
    doc.apply(Box::new(AddEntities::one(
        "LINE",
        Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO),
    )))
    .expect("足せる");
    doc.entities().ids().last().expect("足した図形")
}

/// 図面にある線分（作った順）。
fn lines(doc: &Document) -> Vec<Line> {
    doc.entities()
        .iter()
        .filter_map(|(_, e)| match &e.geom {
            Geometry::Line(l) => Some(*l),
            _ => None,
        })
        .collect()
}

/// 線分の端点の列（始点・終点）。
fn ends(doc: &Document) -> Vec<((f64, f64), (f64, f64))> {
    lines(doc)
        .iter()
        .map(|l| ((l.a.x, l.a.y), (l.b.x, l.b.y)))
        .collect()
}

fn infos(s: &Session) -> Vec<String> {
    s.cmdline
        .history()
        .filter(|l| l.kind == LineKind::Info)
        .map(|l| l.text.clone())
        .collect()
}

fn count(s: &Session, text: &str) -> usize {
    s.cmdline.history().filter(|l| l.text == text).count()
}

fn errors(s: &Session) -> Vec<String> {
    s.cmdline
        .history()
        .filter(|l| l.kind == LineKind::Error)
        .map(|l| l.text.clone())
        .collect()
}

/// パネルの操作（コマンドを中断せずに図面を変える）。レイヤ 0 の色を変える。
fn panel_change(s: &mut Session, doc: &mut Document) {
    s.apply_external(
        Box::new(SetLayerProperties::new(LayerId::ZERO).color(AciColor::RED)),
        doc,
    );
}

fn layer_color(doc: &Document) -> AciColor {
    doc.layers().get(LayerId::ZERO).expect("レイヤ 0").color
}

// ---- 全コマンド共通の約束 ------------------------------------------------------

/// 台本の 1 手。
#[derive(Clone, Copy, Debug)]
pub(super) enum Act {
    /// 打って Enter。
    T(&'static str),
    /// 空の Enter。
    E,
    /// クリック。
    C(f64, f64),
    /// Shift + クリック。
    S(f64, f64),
    /// 交差窓（右→左のドラッグ）。
    X((f64, f64), (f64, f64)),
    /// 覚えた設定（半径や距離）を、はじめの値に戻す。
    Forget,
    /// 図面の最初の図形をコピーした文字列を貼る（クリップボードを通さない）。
    Paste,
    /// 印刷の窓の「窓で選ぶ」。
    PrintArea,
}

pub(super) fn act(s: &mut Session, doc: &mut Document, a: Act) {
    match a {
        Act::T(t) => feed(s, doc, t),
        Act::E => enter(s, doc),
        Act::C(x, y) => click(s, doc, x, y),
        Act::S(x, y) => shift_click(s, doc, x, y),
        Act::X(a, b) => crossing(s, doc, p(a.0, a.1), p(b.0, b.1)),
        Act::Forget => s.set_tool_settings(crate::tools::ToolSettings::default()),
        Act::Paste => {
            let first: Vec<_> = doc.entities().ids().take(1).collect();
            let text = crate::clipboard::encode(doc, &first, None).expect("写せる");
            s.paste(&text, crate::session::Place::Cursor, doc);
        }
        Act::PrintArea => {
            let tool = crate::tools::view::PrintAreaTool::default();
            s.start_tool_directly(Box::new(tool), doc);
        }
    }
}

/// 比べる状態のすべて。ツールの中身は `Debug` で丸ごと比べる。
pub(super) fn state(s: &Session, doc: &Document) -> Vec<String> {
    vec![
        format!("プロンプト {}", s.prompt()),
        format!("ツール {:?}", s.tool),
        format!("選択待ち {}", s.awaiting_selection),
        format!("選択 {:?}", s.selection.to_vec()),
        format!("交差窓 {:?}", s.crossing_rects),
        format!("交差窓で選んだもの {:?}", s.crossed.to_vec()),
        format!("直前の点 {:?}", s.last_point()),
        format!("寸法の基点 {:?}", s.dimension_base()),
        format!("直交の基点 {:?}", s.tracking_base()),
        format!("クリック {:?}", s.pick_stage()),
        format!(
            "図形 {:?}",
            doc.entities().iter().collect::<Vec<(EntityId, &Entity)>>()
        ),
        format!("定義 {:?}", doc.definitions()),
        format!("グループ {:?}", doc.groups()),
        format!("レイヤ {:?}", doc.layers()),
    ]
}

/// 台本を通せる図面。横線と縦線（交わる）、離れた線、閉じた四角のコンポーネントが 1 つ。
pub(super) fn stage() -> (Session, Document) {
    let mut doc = Document::new();
    let mut s = Session::new();
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(5.0, -5.0), p(5.0, 5.0));
    add_line(&mut doc, p(30.0, 0.0), p(40.0, 0.0));
    add_line(&mut doc, p(30.0, 9.0), p(40.0, 9.0));
    let part = add_line(&mut doc, p(100.0, 0.0), p(110.0, 0.0));
    s.selection.insert(part);
    feed_all(&mut s, &mut doc, &["B", "100,0", "BOX"]);
    feed_all(&mut s, &mut doc, &["PA", "BOX", "幅", "900"]);
    let [d1, d2] = CHAMFER_DISTANCES;
    for values in [
        &["REC", "F", RADIUS][..],
        &["POL", SIDES, "0,0", "C"],
        &["FILLET", "R", FILLET_RADIUS],
        &["CHAMFER", "D", d1, d2],
        &["OFFSET", OFFSET_DISTANCE],
        &["TEXT", "H", TEXT_HEIGHT, "J", "MC"],
    ] {
        feed_all(&mut s, &mut doc, values);
        esc(&mut s, &mut doc);
    }
    let [by, total] = LENGTHS;
    feed_all(&mut s, &mut doc, &["LENGTHEN", "D", by, "T", total]);
    esc(&mut s, &mut doc);
    feed_all(&mut s, &mut doc, &["JOIN", "ALL"]);
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, JOIN_GAP);
    esc(&mut s, &mut doc);
    s.selection.clear();
    let circle = Geometry::Circle(Circle::new(p(200.0, -100.0), 10.0));
    let circle = Entity::new(circle, LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("CIRCLE", circle)))
        .expect("足せる");
    let text = Text::new(p(200.0, 0.0), 3.0, "ABC");
    let text = Entity::new(Geometry::Text(text), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("TEXT", text)))
        .expect("足せる");
    assert_eq!(doc.definitions().iter().count(), 1, "前提: 定義が 1 つ");
    // 現在レイヤでないレイヤの線と、ロックしたレイヤの線（レイヤを切り替えるコマンド）。
    for (name, y, locked) in [("壁", 300.0, false), ("下敷き", 320.0, true)] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .expect("足せる");
        let layer = doc.layers().by_name(name).expect("足した");
        let line = Geometry::Line(Line::new(p(200.0, y), p(210.0, y)));
        let line = AddEntities::one("LINE", Entity::new(line, layer));
        doc.apply(Box::new(line)).expect("足せる");
        doc.apply(Box::new(SetLayerProperties::new(layer).locked(locked)))
            .expect("切り替えられる");
    }
    (s, doc)
}

/// コマンドごとの台本。**最後の手の後もコマンドが続いている**ところまで（終わると戻る相手が無い）。
/// 断られる手は入れない。案内と動きを比べるテスト（`hint_tests.rs`）も、ここから全部の段階を回す。
pub(super) fn scripts() -> Vec<(&'static str, Vec<Act>)> {
    use Act::{C, E, S, T, X};
    /// 横線と離れた線を選んで確定する（選択待ちの 3 手）。
    const PICKED: [Act; 3] = [C(2.0, 0.0), C(33.0, 0.0), E];
    let picked = |rest: &[Act]| [&PICKED[..], rest].concat();
    vec![
        ("LINE", vec![T("0,20"), T("@10,0"), T("@0,5"), T("@3<45")]),
        ("CIRCLE", vec![T("0,50"), T("D")]),
        ("CIRCLE", vec![T("2P"), T("0,50")]),
        ("CIRCLE", vec![T("3P"), T("0,50"), T("4,54")]),
        // 接する相手: 横線と縦線 → 半径を聞く。3 つ目を待つ所まで。
        ("CIRCLE", vec![T("TTR"), C(2.0, 0.0), C(5.0, 3.0)]),
        ("CIRCLE", vec![T("TTT"), C(2.0, 0.0), C(5.0, 3.0)]),
        ("ARC", vec![T("0,60"), T("3,63")]),
        ("ARC", vec![T("C"), T("0,60"), T("5,60"), T("R")]),
        ("ARC", vec![T("E"), T("0,60"), T("6,60"), T("A"), T("R")]),
        // 直前の線（横線の右）から続ける。
        ("ARC", vec![E]),
        ("RECTANGLE", vec![T("0,70")]),
        ("RECTANGLE", vec![T("C"), T("0,70")]),
        ("RECTANGLE", vec![T("R"), T("0,70"), T("8,76")]),
        ("POLYGON", vec![T(SIDES), T("0,500"), T("C")]),
        ("POLYGON", vec![E, T("E"), T("0,500")]),
        // 角丸の半径。1 つ目の角の前と後の両方で。
        (
            "RECTANGLE",
            vec![T("F"), T(RADIUS), T("0,70"), T("F"), T(RADIUS), T("F"), E],
        ),
        (
            "POLYLINE",
            vec![T("0,80"), T("5,80"), T("5,85"), T("5,85"), T("0,85")],
        ),
        // 円弧: 最初の区間（途中の点 → 終点）→ なめらかにつなぐ → `S` の途中の点 → 終点 → 線分に戻す。
        (
            "POLYLINE",
            vec![
                T("0,80"),
                T("A"),
                T("3,83"),
                T("6,80"),
                T("12,80"),
                T("S"),
                T("15,83"),
                T("18,80"),
                T("L"),
                T("20,80"),
                T("A"),
            ],
        ),
        ("XLINE", vec![T("0,90")]),
        // 文字: 設定を順に決めて、打っている所まで（置くと 2 手が 1 手にまとまるので、別に確かめる）。
        (
            "TEXT",
            vec![
                T("H"),
                T(TEXT_HEIGHT),
                T("R"),
                T("0"),
                T("J"),
                T("MC"),
                T("W"),
                T("0"),
                T("0,95"),
            ],
        ),
        ("TEXT", vec![T("H"), T("0,95")]),
        ("TEXT", vec![T("R"), T("0,95")]),
        ("TEXT", vec![T("W"), T("0,95")]),
        ("TEXTEDIT", vec![C(201.0, 1.0)]),
        ("XLINE", vec![T("A"), T("30")]),
        ("XLINE", vec![T("H")]),
        ("XLINE", vec![T("O"), T("2"), C(2.0, 0.0)]),
        // 選択待ち: 足す・外す・交差窓・全選択。確定すると終わるコマンドは、その手前まで。
        (
            "ERASE",
            vec![
                C(2.0, 0.0),
                C(33.0, 0.0),
                S(2.0, 0.0),
                X((1.0, -1.0), (3.0, 10.0)),
                T("ALL"),
            ],
        ),
        ("SELECTSIMILAR", vec![C(2.0, 0.0), C(33.0, 0.0)]),
        ("LAYISO", vec![C(2.0, 0.0), C(205.0, 300.0)]),
        ("LAYOFF", vec![C(205.0, 300.0)]),
        ("LAYLCK", vec![C(205.0, 300.0), C(2.0, 0.0)]),
        ("LAYULK", vec![C(205.0, 320.0)]),
        ("LAYMCUR", vec![]),
        ("MOVE", picked(&[T("0,0")])),
        ("COPYBASE", picked(&[])),
        ("COPY", picked(&[T("0,0"), T("0,100"), T("0,200")])),
        (
            "COPY",
            picked(&[T("0,0"), T("A"), T("F"), T("0,100"), T("F")]),
        ),
        (
            "STRETCH",
            vec![
                X((-1.0, -1.0), (1.0, 1.0)),
                X((39.0, -1.0), (41.0, 1.0)),
                // 選び済みの図形に重ねた交差窓。選択は変わらないが、動かす点が増える。
                X((9.0, -1.0), (11.0, 1.0)),
                E,
                T("0,0"),
            ],
        ),
        ("ROTATE", picked(&[T("0,0"), T("C")])),
        ("SCALE", picked(&[T("0,0"), T("C")])),
        (
            "ROTATE",
            picked(&[T("0,0"), T("C"), T("R"), T("0,0"), T("9,9")]),
        ),
        ("SCALE", picked(&[T("0,0"), T("R"), T("0,0"), T("9,9")])),
        ("MIRROR", picked(&[T("0,0"), T("0,10")])),
        ("TRIM", vec![C(8.0, 0.0), C(5.0, 3.0)]),
        // 延長: 離れた線を、縦線まで伸ばす。
        ("EXTEND", vec![C(31.0, 0.0)]),
        (
            "FILLET",
            vec![
                T("R"),
                T(FILLET_RADIUS),
                C(2.0, 0.0),
                C(5.0, 3.0),
                T("R"),
                E,
                C(31.0, 0.0),
                T("P"),
            ],
        ),
        (
            "CHAMFER",
            vec![
                T("D"),
                T(CHAMFER_DISTANCES[0]),
                T(CHAMFER_DISTANCES[1]),
                C(2.0, 0.0),
                C(5.0, 3.0),
                C(31.0, 0.0),
                T("P"),
            ],
        ),
        // 置く → 角の切り替え → 続けて置く → 通過点。
        (
            "OFFSET",
            vec![
                T(OFFSET_DISTANCE),
                C(2.0, 0.0),
                T("2,30"),
                T("M"),
                C(31.0, 0.0),
                C(31.0, -20.0),
                E,
                T("T"),
                C(31.0, -35.0),
            ],
        ),
        // 線 → 位置 → 続ける → 段を重ねる → 最初へ → 2 点 → 位置の前に、ひな形と尺度。
        (
            "DIM",
            vec![
                C(2.0, 0.0),
                T("H"),
                T("2,-30"),
                T("60,-5"),
                T("B"),
                T("80,-5"),
                E,
                T("P"),
                T("0,-60"),
                T("40,-50"),
                T("T"),
                T("4-<>"),
                T("S"),
                E,
                T("S"),
                T("3"),
            ],
        ),
        ("DIM", vec![C(2.0, 0.0), C(5.0, 3.0)]),
        ("DIMLINEAR", vec![T("0,-60"), T("40,-50"), T("V")]),
        ("DIMALIGNED", vec![T("0,-60"), T("40,-50")]),
        // 大きさを決めた後で変えると、今あるものを合わせるか聞く。
        ("DIM", vec![C(2.0, 0.0), T("2,-30"), T("S"), T("1:7")]),
        ("DIM", vec![C(210.0, -100.0), T("R")]),
        ("DIMRADIUS", vec![T("T"), T("4-<>"), C(210.0, -100.0)]),
        ("DIMDIAMETER", vec![C(210.0, -100.0), T("T")]),
        ("DIMANGULAR", vec![C(2.0, 0.0), C(5.0, 3.0)]),
        // 円の中 → 図形を指して、もう 1 つ。
        ("HATCH", vec![C(203.0, -104.0), T("S")]),
        ("HATCH", vec![T("S"), C(210.0, -100.0), T("S")]),
        ("ARRAY", picked(&[T("0,0"), T("@20,10"), T("3")])),
        (
            "ARRAY",
            picked(&[T("P"), T("0,0"), T("T"), T("A"), T("180"), T("A")]),
        ),
        (
            "ALIGN",
            picked(&[T("0,0"), T("0,100"), T("10,0"), T("S"), T("S")]),
        ),
        // 壁のレイヤの線から写す。
        (
            "MATCHPROP",
            vec![C(205.0, 300.0), C(2.0, 0.0), C(31.0, 0.0)],
        ),
        ("JOIN", picked(&[T(JOIN_GAP)])),
        // 2 点の間 → 長さで → 1 点で → 円の反対側。
        (
            "BREAK",
            vec![
                C(2.0, 0.0),
                T("4,0"),
                C(31.0, 0.0),
                T("1"),
                T("S"),
                C(37.0, 0.0),
                T("S"),
                C(210.0, -100.0),
                T("R"),
            ],
        ),
        ("BREAK", vec![C(2.0, 0.0), T("S")]),
        // カーソルで → 長さで → 足す長さ → 全体の長さ → カーソルに戻す。
        (
            "LENGTHEN",
            vec![
                C(2.0, 0.0),
                T("-3,0"),
                C(2.0, 0.0),
                T("5"),
                T("D"),
                T(LENGTHS[0]),
                C(2.0, 0.0),
                T("T"),
                T(LENGTHS[1]),
                C(33.0, 0.0),
                T("C"),
                C(38.0, 0.0),
            ],
        ),
        ("GROUP", picked(&[])),
        ("UNGROUP", vec![C(2.0, 0.0), C(33.0, 0.0)]),
        ("EXPLODE", vec![C(2.0, 0.0)]),
        ("COMPONENT", picked(&[T("0,0")])),
        ("INSERT", vec![T("BOX"), T("200,0"), E]),
        ("INSERT", vec![T("BOX"), T("200,0"), T("30")]),
        ("REDEFINE", picked(&[T("0,0")])),
        ("EDITCOMP", vec![]),
        ("PARAM", vec![T("BOX"), T("高さ")]),
        ("BIND", vec![T("BOX"), T("0"), T("終点X")]),
        ("PSET", vec![C(105.0, 0.0), T("幅")]),
        ("DIST", vec![T("0,-60"), T("40,-50"), T("@0,20")]),
        (
            "AREA",
            vec![C(203.0, -104.0), T("S"), C(210.0, -100.0), T("A"), T("P")],
        ),
        ("AREA", vec![T("P"), T("0,-60"), T("40,-50"), T("@0,20"), E]),
        ("ID", vec![]),
        ("LIST", vec![C(2.0, 0.0), C(33.0, 0.0)]),
        ("ZOOM", vec![T("0,-60")]),
        ("ZOOM", vec![T("O")]),
        ("PAN", vec![T("0,-60")]),
    ]
}

/// **どのコマンドでも、1 手戻すたびに 1 手前とまったく同じ状態になる。** 戻し切ったら、次で
/// コマンドが終わる。戻した後に同じ手を打ち直せば、同じ状態へ進める。
#[test]
fn every_command_steps_back_through_the_same_states() {
    for (name, script) in scripts() {
        let (mut s, mut doc) = stage();
        let idle = state(&s, &doc);
        feed(&mut s, &mut doc, name);
        assert_eq!(s.active_command(), Some(name), "前提: 始まった");

        let walk = |s: &mut Session, doc: &mut Document| {
            let mut states = vec![state(s, doc)];
            for (i, a) in script.iter().enumerate() {
                act(s, doc, *a);
                assert_eq!(s.active_command(), Some(name), "{name} {a:?}: 続いている");
                assert_eq!(s.steps.len(), i + 1, "{name} {a:?}: 1 手に数える");
                states.push(state(s, doc));
            }
            states
        };
        let states = walk(&mut s, &mut doc);
        for (i, want) in states.iter().enumerate().rev().skip(1) {
            s.step_back(&mut doc);
            assert_eq!(&state(&s, &doc), want, "{name}: {i} 手目の後へ戻った");
        }

        // 打ち直しても同じ（戻したことで控えや図面がずれていない）。FILLET の半径などの設定は
        // 戻さないので、設定を含まない状態だけを比べている。
        let again = walk(&mut s, &mut doc);
        assert_eq!(again.len(), states.len(), "{name}");
        for (i, (a, b)) in again.iter().zip(&states).enumerate() {
            assert_eq!(
                without_ids(a),
                without_ids(b),
                "{name}: 打ち直した {i} 手目"
            );
        }
        for _ in &script {
            s.step_back(&mut doc);
        }
        assert!(s.has_active_tool(), "{name}: 始めた直後");
        assert!(!s.can_step_back(), "{name}: 戻る手はもう無い");

        s.step_back(&mut doc);
        assert_eq!(s.active_command(), None, "{name}: 終わった");
        assert_eq!(state(&s, &doc), idle, "{name}: 始める前と同じ");
    }
}

/// 打ち直した図形は新しい ID になるので、ID を伏せて比べる（`EntityId(..)` の中の数字）。
fn without_ids(state: &[String]) -> Vec<String> {
    state
        .iter()
        .map(|line| {
            let mut out = String::new();
            let mut rest = line.as_str();
            while let Some(at) = rest.find("EntityId") {
                out.push_str(&rest[..at]);
                out.push_str("ID");
                let tail = &rest[at..];
                let end = tail.find(['}', ')']).map_or(tail.len(), |e| e + 1);
                rest = &tail[end..];
            }
            out.push_str(rest);
            out
        })
        .collect()
}

/// 台本に、対話するコマンドがすべて入っている（足したコマンドを確かめ忘れない）。
#[test]
fn scripts_cover_every_tool() {
    let covered: Vec<&str> = scripts().iter().map(|(name, _)| *name).collect();
    for spec in tools::COMMANDS {
        if matches!(spec.kind, tools::CommandKind::Tool(_)) {
            assert!(
                covered.contains(&spec.name),
                "{} の台本が無い（`scripts` に足す）",
                spec.name
            );
        }
    }
}

/// どのツールも `U` を自分のオプションに使っていない（`Session` が先に「1 手戻る」にするので届かない）。
#[test]
fn no_tool_uses_u_for_something_else() {
    for (name, script) in scripts() {
        let (mut s, mut doc) = stage();
        feed(&mut s, &mut doc, name);
        for a in script {
            act(&mut s, &mut doc, a);
            let options = crate::cmdline::prompt::parse(&s.prompt()).options;
            for o in options.iter().filter(|o| o.key == "U") {
                assert_eq!(o.label, "元に戻す", "{name}: {}", s.prompt());
            }
        }
    }
}

// ---- 点を続けて打つコマンド ------------------------------------------------------

/// 名前を打つ段階の `U` / `UNDO` は名前。1 手戻らない（長い名前だけが通るのでは使えない）。
#[test]
fn u_can_be_a_name() {
    for name in ["U", "u", "UNDO"] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
        s.select_all(&doc);
        feed_all(&mut s, &mut doc, &["COMPONENT", "0,0", name]);
        assert!(
            doc.definitions().by_name(name).is_some(),
            "COMPONENT {name}"
        );
        assert_eq!(s.active_command(), None, "COMPONENT {name}");

        // INSERT は名前の次（位置）へ進む。
        feed_all(&mut s, &mut doc, &["INSERT", name]);
        assert_eq!(s.prompt(), "挿入位置を指定:", "INSERT {name}");
        esc(&mut s, &mut doc);

        // 自分の配置は中身にできないので、別の線だけを選ぶ。
        add_line(&mut doc, p(0.0, 5.0), p(10.0, 5.0));
        click(&mut s, &mut doc, 5.0, 5.0);
        feed_all(&mut s, &mut doc, &["REDEFINE", "0,0", name]);
        assert_eq!(s.active_command(), None, "REDEFINE {name}");

        s.select_all(&doc);
        feed_all(&mut s, &mut doc, &["GROUP", name]);
        assert!(doc.groups().by_name(name).is_some(), "GROUP {name}");
        assert_eq!(count(&s, STEPPED), 0, "{name}");
    }
}

/// LINE で 3 点打って戻ると最後の線が消え、2 点目から続けられる（Issue #116 の受け入れ基準）。
/// 戻してから描いた後の Undo は、描いた線と 1 対 1 で戻る。
#[test]
fn line_goes_back_one_segment_and_continues_from_there() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0", "10,10"]);
    assert_eq!(doc.entities().len(), 2, "前提: 線が 2 本");

    u(&mut s, &mut doc);
    assert_eq!(ends(&doc), vec![((0.0, 0.0), (10.0, 0.0))]);
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)), "2 点目から続く");
    assert_eq!(count(&s, STEPPED), 1);

    feed(&mut s, &mut doc, "@0,-5");
    enter(&mut s, &mut doc);
    assert_eq!(
        ends(&doc),
        vec![((0.0, 0.0), (10.0, 0.0)), ((10.0, 0.0), (10.0, -5.0))]
    );
    assert_eq!(doc.history().len(), 2, "取り消した線は履歴に残らない");

    // 図面の Undo は、残った線を 1 本ずつ戻す。
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1);
    u(&mut s, &mut doc);
    assert!(doc.entities().is_empty());
    assert!(!doc.history().can_undo());
    // やり直しも食い違わない。
    feed_all(&mut s, &mut doc, &["REDO", "REDO"]);
    assert_eq!(doc.entities().len(), 2);
}

/// 戻し切ると始点の入力待ちになり、もう 1 回でコマンドが終わる。前に描いた図形が消えるのはその次から。
#[test]
fn stepping_back_past_the_start_ends_the_command_before_touching_the_drawing() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 50.0), p(10.0, 50.0));
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    u(&mut s, &mut doc);
    u(&mut s, &mut doc);
    assert_eq!(s.prompt(), "線分の始点を指定:");
    assert_eq!(doc.entities().len(), 1, "前に描いた図形だけ");
    let revision = doc.revision();

    u(&mut s, &mut doc);
    assert!(!s.has_active_tool(), "コマンドが終わる");
    assert_eq!(
        s.cmdline.history().last().map(|l| l.text.as_str()),
        Some("*取り消し*")
    );
    assert_eq!(
        doc.revision(),
        revision,
        "終わらせた手では図面に触らない（前の図形が消えると何が起きたか分からない）"
    );

    u(&mut s, &mut doc);
    assert!(doc.entities().is_empty(), "次からは図面の取り消し");
}

/// `U` で始めた手・終えたコマンドは、空の Enter での再実行を変えない。
#[test]
fn stepping_back_does_not_change_the_command_to_repeat() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0", "U", "U", "U"]);
    assert!(!s.has_active_tool());
    assert_eq!(s.cmdline.last_command(), Some("LINE"));
    enter(&mut s, &mut doc);
    assert_eq!(s.active_command(), Some("LINE"));
}

/// 小文字・正式名・全角でも同じ。
#[test]
fn the_word_can_be_typed_in_any_form() {
    for word in ["u", "UNDO", "undo", "Ｕ", "ｕｎｄｏ"] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed_all(&mut s, &mut doc, &["PL", "0,0", "10,0"]);
        feed(&mut s, &mut doc, word);
        assert_eq!(s.last_point(), Some(p(0.0, 0.0)), "{word}");
        assert!(errors(&s).is_empty(), "{word}: {:?}", errors(&s));
    }
}

/// 点を続けて打つコマンドは、戻る手があるときだけプロンプトに `元に戻す(U)` を出す。
#[test]
fn prompts_offer_u_only_when_there_is_a_point_to_take_back() {
    for name in ["LINE", "POLYLINE", "ARC"] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, name);
        assert!(!s.prompt().contains("(U)"), "{name}: {}", s.prompt());
        feed(&mut s, &mut doc, "0,0");
        assert!(s.prompt().contains("元に戻す(U)"), "{name}: {}", s.prompt());
        feed(&mut s, &mut doc, "10,0");
        assert!(s.prompt().contains("元に戻す(U)"), "{name}: {}", s.prompt());
        u(&mut s, &mut doc);
        u(&mut s, &mut doc);
        assert!(!s.prompt().contains("(U)"), "{name}: {}", s.prompt());
    }
}

/// 戻した点は、できあがる図形に残らない（POLYLINE は確定するまで図面に入らない）。
#[test]
fn polyline_and_arc_are_built_from_the_remaining_points() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(
        &mut s,
        &mut doc,
        &["PL", "0,0", "10,0", "99,99", "U", "10,10"],
    );
    enter(&mut s, &mut doc);
    let Some((_, e)) = doc.entities().iter().next() else {
        panic!("ポリラインがある");
    };
    let Geometry::Polyline(poly) = &e.geom else {
        panic!("ポリラインのはず: {:?}", e.geom);
    };
    assert_eq!(
        poly.points().collect::<Vec<_>>(),
        vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)]
    );

    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["A", "0,0", "99,50", "U", "5,5", "10,0"]);
    let Some((_, e)) = doc.entities().iter().next() else {
        panic!("円弧がある: {:?}", errors(&s));
    };
    let Geometry::Arc(arc) = &e.geom else {
        panic!("円弧のはず: {:?}", e.geom);
    };
    assert!(cad_core::geom::tolerance::eq_len(arc.center.x, 5.0));
    assert!(cad_core::geom::tolerance::eq_len(arc.center.y, 0.0));
}

// ---- 選択を使うコマンド ----------------------------------------------------------

/// MOVE の基点待ちで戻ると選択待ちに戻り、選択は残っている。さらに戻ると選んだ順に外れる。
#[test]
fn move_goes_back_to_selecting_with_the_selection_kept() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let a = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    let b = add_line(&mut doc, p(0.0, 5.0), p(10.0, 5.0));
    feed(&mut s, &mut doc, "M");
    click(&mut s, &mut doc, 2.0, 0.0);
    click(&mut s, &mut doc, 2.0, 5.0);
    enter(&mut s, &mut doc);
    assert_eq!(s.prompt(), "基点を指定:");

    u(&mut s, &mut doc);
    assert_eq!(s.prompt(), SELECT_PROMPT);
    assert_eq!(s.selection.to_vec(), vec![a, b], "選択は残る");
    // 選び足して確定し直せる。
    shift_click(&mut s, &mut doc, 2.0, 0.0);
    enter(&mut s, &mut doc);
    feed_all(&mut s, &mut doc, &["0,0", "0,100"]);
    assert_eq!(
        ends(&doc),
        vec![((0.0, 0.0), (10.0, 0.0)), ((0.0, 105.0), (10.0, 105.0))],
        "外した線は動かない"
    );
}

/// 選んでから始めたとき、戻し切ってコマンドが終わっても**選択は残る**（始める前の状態に戻る）。
#[test]
fn the_selection_made_before_the_command_survives() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let a = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    click(&mut s, &mut doc, 2.0, 0.0);
    feed_all(&mut s, &mut doc, &["M", "0,0"]);
    u(&mut s, &mut doc);
    assert_eq!(
        s.prompt(),
        "基点を指定:",
        "選択は前からあったので、手に数えない"
    );
    assert!(!s.can_step_back());
    u(&mut s, &mut doc);
    assert!(!s.has_active_tool());
    assert_eq!(s.selection.to_vec(), vec![a]);
    // `Esc` は今までどおり選択も外す。
    feed(&mut s, &mut doc, "M");
    esc(&mut s, &mut doc);
    assert!(s.selection.is_empty());
}

/// 何も変わらなかったクリックは手に数えない（同じ図形をもう一度・何も無い所・当たりの無い矩形）。
#[test]
fn selecting_nothing_new_is_not_a_step() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let a = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    let b = add_line(&mut doc, p(0.0, 5.0), p(10.0, 5.0));
    feed(&mut s, &mut doc, "E");
    click(&mut s, &mut doc, 2.0, 0.0);
    click(&mut s, &mut doc, 2.0, 5.0);
    click(&mut s, &mut doc, 2.0, 5.0);
    click(&mut s, &mut doc, 50.0, 50.0);
    shift_click(&mut s, &mut doc, 50.0, 50.0);
    crossing(&mut s, &mut doc, p(50.0, 50.0), p(60.0, 60.0));
    u(&mut s, &mut doc);
    assert_eq!(s.selection.to_vec(), vec![a], "最後に増えた 1 本が外れる");
    assert!(!s.selection.contains(b));
}

/// STRETCH: 戻した交差窓は、動かす範囲からも外れる。
#[test]
fn stretch_forgets_the_window_taken_back() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(100.0, 0.0));
    feed(&mut s, &mut doc, "S");
    crossing(&mut s, &mut doc, p(-1.0, -1.0), p(1.0, 1.0));
    crossing(&mut s, &mut doc, p(99.0, -1.0), p(101.0, 1.0));
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, "0,0");
    u(&mut s, &mut doc); // 基点
    u(&mut s, &mut doc); // 確定
    u(&mut s, &mut doc); // 2 つ目の交差窓（終点）
    assert_eq!(s.selection.len(), 1, "1 つ目の窓で選んだぶんは残る");
    enter(&mut s, &mut doc);
    feed_all(&mut s, &mut doc, &["0,0", "0,10"]);
    assert_eq!(
        ends(&doc),
        vec![((0.0, 10.0), (100.0, 0.0))],
        "始点だけ動く"
    );
}

/// 選択を確定して断られた UNGROUP からは、選択待ちへ戻って選び直せる。
#[test]
fn a_refused_selection_can_be_taken_back() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    feed(&mut s, &mut doc, "UNG");
    click(&mut s, &mut doc, 2.0, 0.0);
    enter(&mut s, &mut doc);
    assert!(errors(&s).iter().any(|e| e.contains("属していません")));
    assert!(s.wants_point(), "前提: 選択待ちは終わっている");
    u(&mut s, &mut doc);
    assert_eq!(s.prompt(), SELECT_PROMPT);
}

// ---- 図面を変えながら続くコマンド ------------------------------------------------

/// COPY: 1 個ずつ消え、個数の表示も戻る。基点はそのまま。
#[test]
fn copy_takes_back_one_copy_at_a_time() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    s.select_all(&doc);
    feed_all(&mut s, &mut doc, &["CO", "0,0", "0,10", "0,20"]);
    assert_eq!(doc.entities().len(), 3);
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 2);
    assert!(s.prompt().contains("(複写 1 個)"), "{}", s.prompt());
    feed(&mut s, &mut doc, "0,30");
    enter(&mut s, &mut doc);
    let ys: Vec<f64> = lines(&doc).iter().map(|l| l.a.y).collect();
    assert_eq!(ys, vec![0.0, 10.0, 30.0]);
    assert_eq!(doc.history().len(), 3);
}

/// TRIM: 切った線が 1 本ずつ戻る。切れなかったクリックは手に数えない。
/// 切ったために選択から外れた線も、戻せば選択に戻る。
#[test]
fn trim_takes_back_one_cut_and_ignores_refused_clicks() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let h = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(5.0, -5.0), p(5.0, 5.0));
    add_line(&mut doc, p(50.0, 50.0), p(60.0, 50.0));
    s.selection.insert(h);
    feed(&mut s, &mut doc, "TR");
    let before = ends(&doc);
    click(&mut s, &mut doc, 8.0, 0.0);
    let cut = ends(&doc);
    assert_ne!(cut, before, "前提: 切れた");
    click(&mut s, &mut doc, 55.0, 50.0);
    assert_eq!(ends(&doc), cut, "前提: 交点の無い線は切れない");
    assert_eq!(errors(&s).len(), 1);

    u(&mut s, &mut doc);
    assert_eq!(ends(&doc), before, "1 回で切った線が戻る");
    assert_eq!(s.selection.to_vec(), vec![h], "選択も戻る");
    assert_eq!(s.active_command(), Some("TRIM"), "続けて切れる");
}

/// FILLET: 角を丸めた手を戻すと 2 本目待ち（1 本目は覚えたまま）、もう 1 回で 1 本目待ち。
/// 半径の設定は戻さない。
#[test]
fn fillet_goes_back_to_the_second_pick_and_keeps_the_radius() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(0.0, 0.0), p(0.0, 10.0));
    feed_all(&mut s, &mut doc, &["F", "R", "3"]);
    click(&mut s, &mut doc, 8.0, 0.0);
    click(&mut s, &mut doc, 0.0, 8.0);
    assert_eq!(doc.entities().len(), 3, "前提: 円弧が入った");

    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 2);
    assert_eq!(s.prompt(), "2 本目の線をクリック [半径(R)=3]:");
    click(&mut s, &mut doc, 0.0, 8.0);
    assert_eq!(doc.entities().len(), 3, "2 本目から打ち直せる");
    u(&mut s, &mut doc);
    u(&mut s, &mut doc);
    assert_eq!(
        s.prompt(),
        "1 本目の線をクリック [半径(R)=3/ポリライン全体(P)] <Enter で終了>:"
    );
    u(&mut s, &mut doc);
    assert_eq!(
        s.prompt(),
        "半径を指定（0 で角をつなぐ） <Enter で 3 のまま>:"
    );
    assert!(
        cad_core::geom::tolerance::eq_len(s.settings.fillet_radius, 3.0),
        "覚えた半径は戻さない"
    );
}

/// 断られた FILLET は 1 本目を覚えたままなので、手に数えない。すぐ別の線を指せて、戻すと 1 本目待ち。
#[test]
fn a_refused_corner_can_be_retried_from_the_second_pick() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(20.0, 0.0), p(30.0, 0.0)); // 一直線
    add_line(&mut doc, p(0.0, 0.0), p(0.0, 40.0));
    feed_all(&mut s, &mut doc, &["F", "R", "1"]);
    click(&mut s, &mut doc, 8.0, 0.0);
    click(&mut s, &mut doc, 28.0, 0.0);
    assert_eq!(errors(&s).len(), 1, "前提: 一直線で断られた");
    assert_eq!(doc.entities().len(), 3);
    assert!(s.prompt().starts_with("2 本目の線"), "{}", s.prompt());

    u(&mut s, &mut doc);
    assert!(s.prompt().starts_with("1 本目の線"), "{}", s.prompt());
    click(&mut s, &mut doc, 8.0, 0.0);
    click(&mut s, &mut doc, 0.0, 30.0);
    assert_eq!(doc.entities().len(), 4, "丸められた: {:?}", errors(&s));
}

// ---- 途中で図面が変わったとき ------------------------------------------------------

/// 線を引いた後にパネルで図面が変わったら、その線は戻さない。パネルの変更も取り消さない。
#[test]
fn a_change_from_a_panel_blocks_going_back() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    panel_change(&mut s, &mut doc);
    let (revision, color) = (doc.revision(), layer_color(&doc));

    s.step_back(&mut doc);
    s.step_back(&mut doc);
    assert_eq!(doc.revision(), revision, "図面には触らない");
    assert_eq!(layer_color(&doc), color, "パネルの変更は残る");
    assert_eq!(doc.entities().len(), 1);
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)), "ツールもそのまま");
    assert_eq!(count(&s, STEP_BACK_BLOCKED), 1, "続けて押しても 1 行だけ");
    assert_eq!(count(&s, STEPPED), 0);

    // 案内のとおり、終えれば新しい変更から順に取り消せる。
    esc(&mut s, &mut doc);
    u(&mut s, &mut doc);
    assert_ne!(layer_color(&doc), color, "まずパネルの変更");
    assert_eq!(doc.entities().len(), 1);
    u(&mut s, &mut doc);
    assert!(doc.entities().is_empty(), "次に線");
}

/// 線 A → パネルの変更 → 線 B と進んだら、戻せるのは線 B まで。線 A の代わりにパネルの変更を
/// 取り消してしまわないこと（版番号を最後の 1 つだけ覚えていると、ここで取り違える）。
#[test]
fn going_back_stops_at_a_change_between_two_steps() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    panel_change(&mut s, &mut doc);
    let color = layer_color(&doc);
    feed_all(&mut s, &mut doc, &["10,10", "20,10"]);
    assert_eq!(doc.entities().len(), 3);

    u(&mut s, &mut doc);
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1, "変更の後に引いた 2 本は戻る");
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)));

    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1, "線 A は残る");
    assert_eq!(layer_color(&doc), color, "パネルの変更も残る");
    assert_eq!(count(&s, STEP_BACK_BLOCKED), 1);
    // 続けて描ける。
    feed(&mut s, &mut doc, "10,-10");
    assert_eq!(doc.entities().len(), 2);
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1, "新しく描いたぶんは戻せる");
}

/// 現在レイヤの切り替えは、図面の変更に数えない。間に何度挟まっても、線を 1 本ずつ戻せる。
#[test]
fn switching_the_current_layer_does_not_block_going_back() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
        .expect("レイヤ");
    let wall = doc.layers().by_name("壁").expect("ある");
    let switch = |s: &mut Session, doc: &mut Document, to| {
        s.set_current_layer(to, doc);
        assert_eq!(doc.layers().current(), to);
    };
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    switch(&mut s, &mut doc, wall);
    u(&mut s, &mut doc);
    assert!(doc.entities().is_empty(), "切り替えの前の線");

    feed(&mut s, &mut doc, "10,0");
    switch(&mut s, &mut doc, LayerId::ZERO);
    switch(&mut s, &mut doc, wall);
    feed(&mut s, &mut doc, "10,10");
    switch(&mut s, &mut doc, LayerId::ZERO);
    u(&mut s, &mut doc);
    assert_eq!(ends(&doc), vec![((0.0, 0.0), (10.0, 0.0))]);
    u(&mut s, &mut doc);
    assert!(doc.entities().is_empty(), "2 手");
    assert_eq!(s.last_point(), Some(p(0.0, 0.0)));
    assert_eq!(count(&s, STEP_BACK_BLOCKED), 0);

    // ほかの変更が挟まっていれば、その後で切り替えても、今までどおり止まる。
    feed(&mut s, &mut doc, "10,0");
    panel_change(&mut s, &mut doc);
    let color = layer_color(&doc);
    switch(&mut s, &mut doc, wall);
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1);
    assert_eq!(layer_color(&doc), color);
    assert_eq!(count(&s, STEP_BACK_BLOCKED), 1);
}

/// 図面に入れていない手（POLYLINE の点・FILLET の 1 本目）は、間に変更が挟まっても戻せる。
/// その前の、図面を変えた手は戻さない。
#[test]
fn steps_that_did_not_touch_the_drawing_can_always_go_back() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["PL", "0,0", "10,0", "10,10"]);
    panel_change(&mut s, &mut doc);
    let revision = doc.revision();
    u(&mut s, &mut doc);
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)));
    assert_eq!(doc.revision(), revision);
    esc(&mut s, &mut doc);

    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(0.0, 0.0), p(0.0, 10.0));
    add_line(&mut doc, p(50.0, 0.0), p(60.0, 0.0));
    feed_all(&mut s, &mut doc, &["F", "R", "3"]);
    click(&mut s, &mut doc, 8.0, 0.0);
    click(&mut s, &mut doc, 0.0, 8.0);
    click(&mut s, &mut doc, 55.0, 0.0);
    panel_change(&mut s, &mut doc);
    u(&mut s, &mut doc);
    assert_eq!(
        s.prompt(),
        "1 本目の線をクリック [半径(R)=3/ポリライン全体(P)] <Enter で終了>:"
    );
    u(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 4, "丸めた手は戻さない");
    assert_eq!(count(&s, STEP_BACK_BLOCKED), 1);
}

/// 控えを取った後にロックされた図形は、選択に戻らない。
#[test]
fn locked_entities_do_not_come_back_into_the_selection() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    doc.apply(Box::new(AddLayer::new("L1", AciColor::WHITE)))
        .expect("レイヤ");
    let l1 = doc.layers().by_name("L1").expect("ある");
    let a = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    doc.set_current_layer(l1).expect("切替");
    doc.apply(Box::new(AddEntities::one(
        "LINE",
        Entity::new(Geometry::Line(Line::new(p(0.0, 5.0), p(10.0, 5.0))), l1),
    )))
    .expect("足せる");

    feed(&mut s, &mut doc, "M");
    s.select_all(&doc);
    enter(&mut s, &mut doc);
    assert_eq!(s.selection.len(), 2);
    s.apply_external(Box::new(SetLayerProperties::new(l1).locked(true)), &mut doc);
    assert_eq!(s.selection.to_vec(), vec![a], "前提: ロックで外れた");

    u(&mut s, &mut doc);
    assert_eq!(s.prompt(), SELECT_PROMPT);
    assert_eq!(s.selection.to_vec(), vec![a], "ロックした図形は戻らない");
    let notices = infos(&s)
        .iter()
        .filter(|t| t.contains("外しました"))
        .count();
    assert_eq!(notices, 1, "外れたことの案内は繰り返さない");
}

/// 戻した先のツールが覚えている図形がロックされていたら、続けずに中断する（ADR-0039）。
#[test]
fn a_restored_tool_does_not_keep_a_locked_entity() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    add_line(&mut doc, p(0.0, 5.0), p(10.0, 5.0));
    feed(&mut s, &mut doc, "F");
    click(&mut s, &mut doc, 8.0, 0.0);
    feed(&mut s, &mut doc, "P"); // 1 本目を忘れて、ポリライン全体を待つ
    s.apply_external(
        Box::new(SetLayerProperties::new(LayerId::ZERO).locked(true)),
        &mut doc,
    );
    assert!(s.has_active_tool(), "前提: 何も覚えていないので続く");
    u(&mut s, &mut doc);
    assert!(
        !s.has_active_tool(),
        "ロックした線を 1 本目にしたまま続けない"
    );
    assert!(errors(&s).iter().any(|e| e.contains("中断しました")));
}

/// 取り消しの履歴の上限（古いものから捨てられる）を超えて戻ろうとしたら、案内してそこで止まる。
#[test]
fn going_back_stops_where_the_undo_history_ends() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0"]);
    let drawn = 300;
    for i in 1..=drawn {
        feed(&mut s, &mut doc, &format!("{i},{}", i % 2));
    }
    let kept = doc.history().len();
    assert!(kept < drawn, "前提: 上限で古い履歴が捨てられている");
    for _ in 0..(kept + 3) {
        s.step_back(&mut doc);
    }
    assert_eq!(doc.entities().len(), drawn - kept);
    assert_eq!(count(&s, STEP_BACK_FORGOTTEN), 1);
    assert_eq!(s.active_command(), Some("LINE"), "コマンドは続く");
    let at = lines(&doc).last().expect("残った線").b;
    assert_eq!(s.last_point(), Some(at), "図面とツールがそろっている");
}

// ---- ほかの入口・段階 --------------------------------------------------------------

/// 名前や式を打つ段階では、`U` は打った文字（名前・式）。1 手戻るのは Ctrl+Z だけ。
#[test]
fn raw_text_stages_take_u_as_text() {
    let (mut s, mut doc) = stage();
    feed_all(&mut s, &mut doc, &["PA", "BOX", "U"]);
    assert!(
        s.prompt().starts_with("「U」の既定値を入力:"),
        "{}",
        s.prompt()
    );
    s.step_back(&mut doc);
    assert_eq!(s.prompt(), "パラメータ名を入力:");
}

/// グリップを掴んでいる間は、`Esc` と同じグリップの取り消し（選択は残り、図面は変えない）。
#[test]
fn going_back_while_gripping_releases_the_grip() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let a = add_line(&mut doc, p(0.0, 0.0), p(10.0, 0.0));
    s.selection.insert(a);
    click(&mut s, &mut doc, 10.0, 0.0);
    assert!(s.is_gripping(), "前提");
    let revision = doc.revision();
    s.step_back(&mut doc);
    assert!(!s.has_active_tool());
    assert_eq!(s.selection.to_vec(), vec![a]);
    assert_eq!(doc.revision(), revision);
}

/// UNDO のボタンも `U` と同じ（中断してから図面を取り消さない）。REDO は途中では使えないと案内するだけ。
#[test]
fn buttons_do_the_same_as_the_words() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    add_line(&mut doc, p(0.0, 50.0), p(10.0, 50.0));
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0", "10,10"]);
    s.cmdline.set_input_for_test("C");
    s.start_command_from_ui("UNDO", &mut doc);
    assert_eq!(s.active_command(), Some("LINE"), "中断しない");
    assert_eq!(s.cmdline.input(), "", "次の入力の打ちかけは残さない");
    assert_eq!(s.last_point(), Some(p(10.0, 0.0)));
    assert_eq!(doc.entities().len(), 2);
    assert_eq!(s.cmdline.last_command(), Some("LINE"), "再実行の対象は同じ");

    let revision = doc.revision();
    s.start_command_from_ui("REDO", &mut doc);
    feed(&mut s, &mut doc, "REDO");
    assert_eq!(doc.revision(), revision, "やり直さない");
    assert_eq!(s.active_command(), Some("LINE"));
    assert_eq!(count(&s, REDO_UNAVAILABLE), 2);
    assert!(errors(&s).is_empty(), "{:?}", errors(&s));

    // 終えれば、戻した線をやり直せる。
    enter(&mut s, &mut doc);
    s.start_command_from_ui("REDO", &mut doc);
    assert_eq!(doc.entities().len(), 3);
}

/// 戻る手があるかをヒントへ渡す。
#[test]
fn the_hint_stage_tells_whether_there_is_a_step() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let can = |s: &Session| s.hint_stage().map(|st| st.can_step_back);
    assert_eq!(can(&s), None, "何も実行していない");
    feed(&mut s, &mut doc, "REC");
    assert_eq!(can(&s), Some(false));
    feed(&mut s, &mut doc, "0,0");
    assert_eq!(can(&s), Some(true));
}

/// 図面を入れ替えたら控えも捨てる（前の図面の ID と版番号を持っている）。
#[test]
fn replacing_the_document_drops_the_steps() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed_all(&mut s, &mut doc, &["L", "0,0", "10,0"]);
    s.document_replaced();
    assert!(!s.can_step_back());
    assert!(!s.has_active_tool());
}
