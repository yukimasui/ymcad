//! DXF の文字（`TEXT`・`MTEXT`・`ATTRIB`・`ATTDEF`）と、寸法や引き出し線の中の文字を読むこと（Issue #10、ADR-0080）。

use cad_core::component::resolve;
use cad_core::dxf::read::{self, ReadReport};
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::Point2;
use cad_core::text::{HAlign, VAlign};
use cad_core::{AciColor, ColorSpec, Geometry, Text};
use std::f64::consts::{FRAC_PI_2, PI};

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// 点 1 つ。`code` は x のグループコード。
fn at(code: i32, x: f64, y: f64) -> String {
    g(code, x) + &g(code + 10, y)
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn section(name: &str, body: &str) -> String {
    g(0, "SECTION") + &g(2, name) + body + &g(0, "ENDSEC")
}

fn read_ok(text: &str) -> ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

fn drawing(tables: &str, blocks: &str, entities: &str) -> ReadReport {
    let tables = section("TABLES", tables);
    read_ok(&(tables + &section("BLOCKS", blocks) + &section("ENTITIES", entities) + &g(0, "EOF")))
}

fn entities(body: &str) -> ReadReport {
    drawing("", "", body)
}

/// 図面の文字を、コンポーネントの中のものも、ファイルの順に。
fn texts(report: &ReadReport) -> Vec<Text> {
    let doc = &report.document;
    let shown = doc.entities().iter().flat_map(|(_, e)| match &e.geom {
        Geometry::Instance(i) => resolve(i, doc.definitions()),
        geom => vec![geom.clone()],
    });
    let text = |geom| match geom {
        Geometry::Text(text) => Some(text),
        _ => None,
    };
    shown.filter_map(text).collect()
}

fn only(report: &ReadReport) -> Text {
    let [text] = &texts(report)[..] else {
        panic!("文字 1 つのはず: {:?}", texts(report))
    };
    text.clone()
}

/// 1 行の文字。高さ 2、`(10, 20)`。
fn text(content: &str, extra: &str) -> String {
    g(0, "TEXT") + &g(8, "0") + &at(10, 10.0, 20.0) + &g(40, 2) + &g(1, content) + extra
}

/// 複数行の文字。高さ 2、`(10, 20)`。
fn mtext(content: &str, extra: &str) -> String {
    g(0, "MTEXT") + &g(8, "0") + &at(10, 10.0, 20.0) + &g(40, 2) + &g(1, content) + extra
}

fn block(name: &str, contents: &str) -> String {
    g(0, "BLOCK") + &g(2, name) + &g(70, 0) + &at(10, 0.0, 0.0) + contents + &g(0, "ENDBLK")
}

fn insert(block: &str, extra: &str) -> String {
    g(0, "INSERT") + &g(8, "0") + &g(2, block) + extra
}

fn line() -> String {
    g(0, "LINE") + &g(8, "0") + &at(10, 0.0, 0.0) + &at(11, 5.0, 0.0)
}

/// 上書きすると消えるものの、名前と数。
fn lost(report: &ReadReport) -> Vec<(&str, usize)> {
    let lost = report.lost.iter().map(|l| (l.name.as_str(), l.count));
    lost.collect()
}

/// 字の枠（1 行目の大文字の上端から最後の行のベースラインまで）の、対角の 2 点。
fn cap_box(text: &Text) -> (Point2, Point2) {
    let lines = text.layout().lines;
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    let left = lines.iter().map(|l| l.origin.x).fold(f64::MAX, f64::min);
    let right = lines.iter().map(|l| l.origin.x + l.width);
    let right = right.fold(f64::MIN, f64::max);
    let low = text.to_model(p(left, last.origin.y));
    let high = text.to_model(p(right, first.origin.y + text.height));
    (
        p(low.x.min(high.x), low.y.min(high.y)),
        p(low.x.max(high.x), low.y.max(high.y)),
    )
}

/// 中身・位置・高さ・向き・幅の倍率がそのまま入り、何も失わないものは知らせも出ない。
#[test]
fn a_plain_text_is_read_as_it_is() {
    let extra = g(41, 0.8) + &g(50, 90) + &g(62, 1) + &g(7, "Arial");
    let report = entities(&text(" 縮尺 1%%c", &extra));
    let read = only(&report);
    assert_eq!(read.content, " 縮尺 1⌀", "前の空白も残る");
    assert_eq!((read.position, read.height), (p(10.0, 20.0), 2.0));
    assert!(eq_angle(read.rotation, FRAC_PI_2));
    assert!(eq_len(read.width_factor, 0.8));
    let (_, entity) = report.document.entities().iter().next().expect("ある");
    assert_eq!(entity.color, ColorSpec::Aci(AciColor(1)));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.lost.is_empty() && report.unread.is_empty());
}

/// 揃えは、2 つ目の点を基準にする。「下」は、字の下端が基準点に来るように上げる。
#[test]
fn alignment_uses_the_second_point() {
    let read = |h: i32, v: i32| {
        only(&entities(&text(
            "Ab",
            &(g(72, h) + &g(73, v) + &at(11, 50.0, 60.0)),
        )))
    };
    for (h, v, across, up) in [
        (1, 0, HAlign::Center, VAlign::Baseline),
        (2, 3, HAlign::Right, VAlign::Top),
        (0, 2, HAlign::Left, VAlign::Middle),
        (4, 0, HAlign::Center, VAlign::Middle),
    ] {
        let text = read(h, v);
        assert_eq!((text.align.h, text.align.v), (across, up), "{h} {v}");
        assert_eq!(text.position, p(50.0, 60.0));
    }
    let bottom = read(1, 1);
    assert_eq!(bottom.align.v, VAlign::Baseline);
    assert!(eq_len(bottom.position.x, 50.0) && eq_len(bottom.position.y, 60.6));
    // 左・ベースラインなら、2 つ目の点は使わない。
    assert_eq!(read(0, 0).position, p(10.0, 20.0));
}

/// 2 点の間に収める揃えは、ちょうど 2 点の間に収まる。高さはファイルのまま。
#[test]
fn fitted_text_spans_the_two_points() {
    for h in [3, 5] {
        let read = |extra: &str| {
            let fit = g(72, h) + &at(11, 40.0, 20.0);
            only(&entities(&text("Fitted", &(fit + extra))))
        };
        let (low, high) = cap_box(&read(""));
        assert!(low.eq_tol(p(10.0, 20.0)) && high.eq_tol(p(40.0, 22.0)));
        // 上下に裏返すと線の下、両方なら 180 度回って線の下。
        for flags in [4, 6] {
            let (low, high) = cap_box(&read(&g(71, flags)));
            assert!(
                low.eq_tol(p(10.0, 18.0)) && high.eq_tol(p(40.0, 20.0)),
                "{flags}"
            );
        }
    }
    // 2 点が同じなら、普通の文字。
    let same = only(&entities(&text("a", &(g(72, 5) + &at(11, 10.0, 20.0)))));
    assert!(eq_len(same.width_factor, 1.0));
}

/// 裏返した字は、同じ場所に、読める字で出す。
#[test]
fn flipped_text_stays_readable_in_the_same_place() {
    let plain = cap_box(&only(&entities(&text("Ab", ""))));
    let width = plain.1.x - plain.0.x;
    let back = g(210, 0) + &g(220, 0) + &g(230, -1);
    for (extra, low) in [
        (g(71, 2), p(10.0 - width, 20.0)),
        (g(71, 4), p(10.0, 18.0)),
        (g(71, 4) + &g(50, 180), p(10.0 - width, 20.0)),
        // 押し出し方向が Z<0。X が反転した座標で書いてある。
        (back.clone(), p(-10.0 - width, 20.0)),
        (back.clone() + &g(50, 180), p(-10.0, 18.0)),
    ] {
        let report = entities(&text("Ab", &extra));
        let read = only(&report);
        assert!(read.is_upright(), "{extra}");
        let (found, _) = cap_box(&read);
        assert!(found.eq_tol(low), "{extra}: {found:?}");
        assert_eq!(lost(&report), [("文字の裏返し", 1)]);
    }
    // 両方の裏返しは、180 度の回転。字は裏返っていない。
    let report = entities(&text("Ab", &g(71, 6)));
    let read = only(&report);
    assert!(eq_angle(read.rotation, PI) && report.lost.is_empty());
    assert!(cap_box(&read).0.eq_tol(p(10.0 - width, 18.0)));
}

/// 高さが無ければ、文字スタイル、ヘッダの順に探す。どこにも無ければ、値の壊れた図形に数える。
#[test]
fn missing_height_comes_from_the_style_and_the_header() {
    let of = |style: &str| g(0, "TEXT") + &at(10, 0.0, 0.0) + &g(40, 0) + &g(1, "a") + &g(7, style);
    let style = |name: &str, height| g(0, "STYLE") + &g(2, name) + &g(40, height);
    let table =
        g(0, "TABLE") + &g(2, "STYLE") + &style("Big", 7) + &style("ANY", 0) + &g(0, "ENDTAB");
    let table = section("TABLES", &table);
    let body = section("ENTITIES", &(of("BIG") + &of("ANY"))) + &g(0, "EOF");
    let header = section("HEADER", &(g(9, "$TEXTSIZE") + &g(40, 3)));
    let heights = |report: &ReadReport| texts(report).iter().map(|t| t.height).collect::<Vec<_>>();
    let report = read_ok(&(header + &table + &body));
    assert_eq!(heights(&report), [7.0, 3.0]);
    let report = read_ok(&(table + &body));
    assert_eq!(heights(&report), [7.0]);
    assert_eq!(lost(&report), [("値の壊れた文字", 1)]);
}

/// 見えない文字は黙って捨て、壊れた値の文字は数える。どちらも、ほかの図形は読める。
#[test]
fn blank_and_broken_texts_do_not_stop_the_file() {
    let blank = text("  ", "") + &mtext(r"\H3; \P{\fArial;}", "") + &g(0, "TEXT");
    let report = entities(&(blank + &line()));
    assert_eq!(report.document.entities().len(), 1);
    assert!(report.warnings.is_empty() && report.lost.is_empty());

    let broken = [
        text("a", &g(41, "nan")),
        text("a", &g(50, "x")),
        text("a", "").replace("40\n2\n", "40\n1e300\n"),
        text("a", "").replace("10\n10\n", "10\n1e13\n"),
        mtext("a", &g(11, "nan")),
        mtext("a", "").replace("40\n2\n", "40\n-1\n"),
        mtext(&"a".repeat(Text::MAX_CHARS + 1), &g(41, 9)),
    ];
    let report = entities(&(broken.concat() + &line()));
    assert_eq!(report.document.entities().len(), 1);
    assert_eq!(lost(&report), [("値の壊れた文字", broken.len())]);
    // 何が無いかを言う。線や円は、まとめて「図形」。
    let circle = g(0, "CIRCLE") + &at(10, 0.0, 0.0) + &g(40, 0);
    let report = entities(&(broken[0].repeat(2) + &circle));
    let expected =
        "座標や大きさの値が壊れている図形 3 件は読み込みませんでした（文字 2 件、図形 1 件）";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(
        lost(&report),
        [("値の壊れた文字", 2), ("値の壊れた図形", 1)]
    );
}

/// 縦横の倍率が違う参照の中の文字は、行の長さと字の高さが合い、小さくなりすぎた文字でファイルが開けなくならない。
#[test]
fn text_in_a_stretched_block_keeps_its_place() {
    let label = g(0, "TEXT") + &at(10, 1.0, 1.0) + &g(40, 1) + &g(1, "Ab");
    let blocks = block("B", &(line() + &label));
    let read = |sx: &str, sy: &str, turn: i32| {
        drawing(
            "",
            &blocks,
            &insert("B", &(g(41, sx) + &g(42, sy) + &g(50, turn))),
        )
    };
    let (low, high) = cap_box(&only(&read("1", "1", 0)));
    let width = high.x - low.x;
    for (sx, sy, turn, expected) in [
        ("3", "2", 0, [3.0, 2.0, 3.0 + 3.0 * width, 4.0]),
        ("-3", "2", 0, [-3.0 - 3.0 * width, 2.0, -3.0, 4.0]),
        ("3", "-2", 0, [3.0, -4.0, 3.0 + 3.0 * width, -2.0]),
        ("3", "2", 90, [-4.0, 3.0, -2.0, 3.0 + 3.0 * width]),
    ] {
        let read = only(&read(sx, sy, turn));
        let (low, high) = cap_box(&read);
        let [x0, y0, x1, y1] = expected;
        assert!(
            low.eq_tol(p(x0, y0)) && high.eq_tol(p(x1, y1)),
            "{sx} {sy}: {low:?}"
        );
        assert!(read.is_upright(), "{sx} {sy} {turn}");
    }
    // 折り返しの幅も合う。
    let wrapped =
        g(0, "MTEXT") + &at(10, 0.0, 0.0) + &g(40, 1) + &g(41, 6) + &g(1, "aaaa bbbb cccc");
    let report = drawing("", &block("B", &wrapped), &insert("B", &g(41, 4)));
    assert!(only(&report).layout().lines.len() > 1);

    let report = read("0.00000000001", "1", 0);
    assert_eq!(texts(&report), []);
    let report = drawing(
        "",
        &blocks,
        &(insert("B", &(g(41, "0.0000000001") + &g(42, "0.00000001"))) + &line()),
    );
    assert!(!report.document.entities().is_empty());
}

/// 複数行の文字。長い中身は、続きの空白も落とさずにつなぐ。
#[test]
fn a_multiline_text_is_read_with_its_format() {
    let extra = g(71, 5) + &g(44, 1.5) + &at(11, 0.0, 3.0) + &g(50, 45);
    let first = g(3, r"\C1;\H4;長い ");
    let report = entities(&mtext(r"中身\P2 行目", &extra).replacen("1\n中", &(first + "1\n中"), 1));
    let read = only(&report);
    assert_eq!(read.content, "長い 中身\n2 行目");
    assert_eq!((read.height, read.line_spacing), (4.0, 1.5));
    assert_eq!(
        (read.align.h, read.align.v),
        (HAlign::Center, VAlign::Middle)
    );
    assert!(
        eq_angle(read.rotation, FRAC_PI_2),
        "向き（11）が、角度（50）より優先"
    );
    let (_, entity) = report.document.entities().iter().next().expect("ある");
    assert_eq!(entity.color, ColorSpec::Aci(AciColor(1)));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    // 行送りを一定にする設定では、書式で変えた高さでなく、元の高さで決まる。
    let exact = only(&entities(&mtext(r"\H4;a\Pb", &g(73, 2))));
    assert!(eq_len(exact.line_pitch(), 2.0 * Text::LINE_PITCH));
}

/// 段落の揃えは、折り返しの幅の中で効く。
#[test]
fn paragraphs_are_aligned_inside_the_width() {
    let read =
        |align: &str, extra: &str| only(&entities(&mtext(&format!(r"\px{align};ab"), extra)));
    let wide = g(71, 1) + &g(41, 100);
    assert!(read("qc", &wide).position.eq_tol(p(60.0, 20.0)));
    let right = read("i0,qr", &wide);
    assert!(right.position.eq_tol(p(110.0, 20.0)) && right.align.h == HAlign::Right);
    // 幅が無ければ、いちばん長い行の幅。1 行なら、どの揃えでも同じ場所。
    let (low, _) = cap_box(&read("qr", &g(71, 1)));
    assert!(low.eq_tol(p(10.0, 20.0 - 2.0)));
}

/// 「中」と「下」の揃えで、文字の枠の下端が、最後の行の「p」の下端か、ベースラインか。書いたソフトで違う。
///
/// 値は、AutoCAD の図面にあった、字の上端と下端をなぞった線（手で引いてあり、0.03 ほどずれている）と、LibreCAD 2.2 が
/// 描いた絵を測ったもの。基準点からベースラインまでを、高さに対する割合で表す。
#[test]
fn the_bottom_of_a_multiline_text_depends_on_the_writer() {
    let baseline = |comment: &str, attachment: i32, content: &str| {
        let ents = section("ENTITIES", &mtext(content, &g(71, attachment)));
        let read = only(&read_ok(&(comment.to_owned() + &ents + &g(0, "EOF"))));
        (cap_box(&read).0.y - 20.0) / read.height
    };
    let three = r"a\Pab\PXpc";
    let (old, new) = (g(999, "dxflib 2.0.4.8"), g(999, "dxfrw 0.6.3"));
    for (comment, attachment, content, measured) in [
        ("", 5, three, -2.01),
        ("", 8, three, 0.32),
        (&old, 5, "Xpg", -0.5),
        (&old, 8, "Xpg", 0.0),
        (&new, 5, "Xpg", -0.5),
        (&new, 8, "Xpg", 0.34),
    ] {
        let found = baseline(comment, attachment, content);
        let is_close = (found - measured).abs() < 0.03;
        assert!(is_close, "{comment} {attachment}: {found}");
    }
    // QCAD 3 は、測った値が無い。図枠の見本では、AutoCAD と同じにすると見出しがそろう。
    let qcad = g(999, "dxflib 3.12.2.0");
    assert!(eq_len(baseline(&qcad, 8, "Xpg"), baseline("", 8, "Xpg")));
    // 下に出る字が最後の行に無ければ、上げない。
    for content in ["1200", r"p\Pab"] {
        assert!(eq_len(baseline("", 8, content), 0.0), "{content}");
    }
}

/// 折り返しの行の数は、元の CAD が組んだ高さが書いてあれば、それに合わせる。
#[test]
fn wrapping_follows_the_height_the_cad_recorded() {
    let words = "aaaa bbbb cccc dddd eeee ffff";
    let lines = |extent: f64| {
        let recorded = g(101, "Embedded Object") + &g(70, 1) + &g(41, 0) + &g(43, extent);
        let read = only(&entities(&mtext(words, &(g(41, 20) + &recorded))));
        read.layout().lines.len()
    };
    for wanted in [2_u32, 3, 4] {
        let extent = 2.0 + f64::from(wanted - 1) * 2.0 * Text::LINE_PITCH;
        assert_eq!(u32::try_from(lines(extent)), Ok(wanted));
        assert_eq!(
            u32::try_from(lines(extent + 0.6)),
            Ok(wanted),
            "字の下に出る部分"
        );
    }
}

/// 折り返しの幅に入らない単語は、途中で分けない。
#[test]
fn a_word_wider_than_the_width_is_not_broken() {
    let read = only(&entities(&mtext("MULTILEADER ab cd", &g(41, 3))));
    let layout = read.layout();
    let lines: Vec<&str> = layout.lines.iter().map(|line| line.text).collect();
    assert_eq!(lines, ["MULTILEADER", "ab cd"]);
}

/// 書式をそろえたこと・出せない見た目は、1 行で分かり、上書きすると失う見た目に数える。
#[test]
fn what_text_cannot_show_is_said_in_one_line() {
    let columns = g(101, "Embedded Object") + &g(71, 1) + &g(72, 2) + &g(44, 30) + &g(43, 5);
    let report = entities(
        &(mtext(r"{\H4;大}小さい", "")
            + &text("傾き", &g(51, 15))
            + &text("%%u下線", "")
            + &mtext("背景", &g(90, 1))
            + &mtext("段組み", &columns)
            // 線種と線の太さは、文字には効かない。
            + &text("線種", &(g(6, "DASHED") + &g(370, 50)))),
    );
    let expected = "見た目の一部は表せません: 文字の途中で変わる書式 1 件、文字の傾き 1 件、\
                    文字の下線など 1 件、文字の背景や枠 1 件、文字の段組み 1 件";
    assert_eq!(report.warnings, [expected]);
    assert!(report.lost.iter().all(|l| l.is_look), "図形は、残っている");
    assert_eq!(texts(&report).len(), 6);
}

/// 書くと行ごとに分かれる文字は、上書きの前に聞けるように数える。書いた後は、もう無い。
#[test]
fn a_text_that_is_split_when_written_is_counted() {
    let split = mtext(r"上\P下", "") + &mtext("one two three", &g(41, 8));
    // 1 行に収まるもの・字のある行が 1 つだけのもの・もとから 1 行のもの。
    let whole = mtext("one two", &g(41, 80)) + &mtext(r"上\P", "") + &text("a", "");
    let attrib = g(0, "ATTRIB") + &mtext(r"上\P下", "").replacen("0\nMTEXT\n", "", 1);
    let blocks = block("B", &split) + &block("*D1", &split);
    let placed = insert("B", "") + &insert("B", "") + &attrib;
    let dimension = g(0, "DIMENSION") + &g(2, "*D1");
    let report = drawing("", &blocks, &(split + &whole + &placed + &dimension));
    let each = report.lost.iter();
    let each: Vec<_> = each.map(|l| (&*l.name, l.count, l.is_drawn)).collect();
    let expected = [
        ("何行もある文字", 4, true),
        ("寸法", 1, true),
        ("属性", 1, true),
    ];
    assert_eq!(
        each, expected,
        "ファイルにある数。寸法と属性は、二重に数えない"
    );
    let said = |line: &&String| line.contains("何行も");
    assert_eq!(report.warnings.iter().find(said), None);

    let written = cad_core::dxf::write::write_to_string(&report.document);
    assert_eq!(lost(&read_ok(&written.text)), []);
}

/// 属性は、部品と 1 つのグループになる。見えない属性と、属性のひな形は出さない。
#[test]
fn attributes_are_grouped_with_their_block() {
    let attdef = |tag: &str, flags: i32| {
        g(0, "ATTDEF")
            + &g(8, "0")
            + &at(10, 0.0, 0.0)
            + &g(40, 1)
            + &g(1, "既定")
            + &g(3, "問い")
            + &g(2, tag)
            + &g(70, flags)
    };
    let attrib = |value: &str, flags: i32| {
        g(0, "ATTRIB")
            + &g(8, "0")
            + &at(10, 7.0, 8.0)
            + &g(40, 1)
            + &g(1, value)
            + &g(2, "NAME")
            + &g(70, flags)
    };
    let blocks = block(
        "DOOR",
        &(line() + &attdef("NAME", 0) + &attdef("FIX", 2) + &attdef("NO", 3)),
    );
    let ents = insert("DOOR", &g(66, 1)) + &attrib("D-1", 0) + &attrib("隠し", 1) + &attrib("", 0)
        + &g(0, "SEQEND")
        + &insert("DOOR", "")
        // 参照が読めなくても、前の部品には付かない。
        + &insert("無い", "") + &attrib("孤児", 0) + &g(0, "SEQEND")
        // 図面に直に置いたひな形は、名前が見える。
        + &attdef("TAG", 0);
    let report = drawing("", &blocks, &ents);
    let content: Vec<String> = texts(&report).into_iter().map(|t| t.content).collect();
    assert_eq!(content, ["既定", "D-1", "既定", "孤児", "TAG"]);

    let doc = &report.document;
    let groups: Vec<_> = doc
        .groups()
        .iter()
        .map(|(id, g)| (id, g.name.clone()))
        .collect();
    let [(id, name)] = &groups[..] else {
        panic!("グループは 1 つ: {groups:?}")
    };
    assert_eq!(name, "部品1");
    let members = doc.entities().iter().filter(|(_, e)| e.group == Some(*id));
    let kinds: Vec<bool> = members
        .map(|(_, e)| matches!(e.geom, Geometry::Text(_)))
        .collect();
    assert_eq!(kinds, [false, true]);

    assert!(
        report
            .warnings
            .contains(&"属性 4 件は、文字として読み込みました".to_owned()),
        "{:?}",
        report.warnings
    );
    let lost = lost(&report);
    for expected in [("属性", 4), ("非表示の図形", 2), ("属性のひな形", 1)] {
        assert!(lost.contains(&expected), "{expected:?}: {lost:?}");
    }
    assert!(
        !report.unread.contains_key("ATTDEF") || report.unread["ATTDEF"] == 1,
        "ひな形は、欠けたものではない"
    );
}

/// レイヤ 0 の属性は、ブロックの中身と同じに、置いた側のレイヤと色に従う。
#[test]
fn attributes_on_layer_zero_follow_their_block() {
    let layers = g(0, "LAYER") + &g(2, "TAGS") + &g(70, 0) + &g(62, -3);
    let attrib = |layer: &str, color: i32| {
        g(0, "ATTRIB") + &g(8, layer) + &g(62, color) + &at(10, 0.0, 0.0) + &g(40, 1) + &g(1, "A")
    };
    let ents = g(0, "INSERT")
        + &g(8, "TAGS")
        + &g(62, 5)
        + &g(2, "B")
        + &attrib("0", 256)
        + &attrib("0", 0)
        + &attrib("0", 2)
        + &attrib("WALL", 256)
        + &attrib("WALL", 0)
        + &g(0, "SEQEND")
        + &line()
        + &g(62, 0);
    let report = drawing(&layers, &block("B", &line()), &ents);
    let doc = &report.document;
    let read: Vec<_> = doc
        .entities()
        .iter()
        .skip(1)
        .map(|(_, e)| (doc.layers().get(e.layer).unwrap().name.as_str(), e.color))
        .collect();
    let blue = ColorSpec::Aci(AciColor(5));
    let expected = [
        ("TAGS", blue),
        ("TAGS", blue),
        ("TAGS", ColorSpec::Aci(AciColor(2))),
        ("WALL", ColorSpec::ByLayer),
        ("WALL", blue),
        ("0", ColorSpec::ByLayer),
    ];
    assert_eq!(read, expected);
    // 属性の BYBLOCK は、そのとおりの色になる。残るのは、ブロックの外の線だけ。
    let warned = |w: &String| w.contains("ブロックに従う色 1 件");
    assert!(report.warnings.iter().any(warned), "{:?}", report.warnings);
}

/// 凍結したレイヤに置いた部品の属性は、見えるレイヤのものでも、部品と一緒に隠れる。色は元のまま。
/// 表示を切っただけのレイヤと、凍結していない部品の属性は、今までどおり。
#[test]
fn attributes_hide_with_a_block_on_a_frozen_layer() {
    let layer = |name: &str, flags: i32, color: i32| {
        g(0, "LAYER") + &g(2, name) + &g(70, flags) + &g(62, color)
    };
    let layers = layer("FROZEN", 1, 3) + &layer("OFF", 0, -3) + &layer("TAGS", 0, 5);
    let attrib = |layer: &str, color: i32| {
        g(0, "ATTRIB") + &g(8, layer) + &g(62, color) + &at(10, 0.0, 0.0) + &g(40, 1) + &g(1, "A")
    };
    let placed = |layer: &str, sy: f64| {
        g(0, "INSERT")
            + &g(8, layer)
            + &g(2, "B")
            + &g(42, sy)
            + &attrib("TAGS", 256)
            + &attrib("TAGS", 0)
            + &attrib("TAGS", 1)
            + &attrib("0", 256)
            + &g(0, "SEQEND")
    };
    let read = |layer: &str, sy: f64| {
        let blocks = block("B", &(line() + &g(8, "TAGS")));
        let report = drawing(&layers, &blocks, &placed(layer, sy));
        let doc = &report.document;
        let look = |(_, e): (_, &cad_core::Entity)| {
            (doc.layers().get(e.layer).unwrap().name.clone(), e.color)
        };
        doc.entities().iter().map(look).collect::<Vec<_>>()
    };
    let by_layer = ColorSpec::ByLayer;
    let [red, green, blue] = [1, 3, 5].map(|c| ColorSpec::Aci(AciColor(c)));
    let own = |layer: &str, color| (layer.to_owned(), color);

    let hidden = [by_layer, blue, by_layer, red, by_layer].map(|color| own("FROZEN", color));
    assert_eq!(read("FROZEN", 1.0), hidden);
    // 縦横の倍率が違うので、線に展開する部品。
    let mut stretched = hidden;
    stretched[0].1 = blue;
    assert_eq!(read("FROZEN", 2.0), stretched);

    for shown in ["OFF", "TAGS"] {
        let byblock = if shown == "OFF" { green } else { by_layer };
        let expected = [
            own(shown, by_layer),
            own("TAGS", by_layer),
            own("TAGS", byblock),
            own("TAGS", red),
            own(shown, by_layer),
        ];
        assert_eq!(read(shown, 1.0), expected, "{shown}");
    }
}

/// 並べた参照（MINSERT）の属性は、どのマスにも出る。
#[test]
fn attributes_of_an_array_appear_in_every_cell() {
    let attrib = g(0, "ATTRIB") + &at(10, 7.0, 8.0) + &g(40, 1) + &g(1, "A") + &g(2, "T");
    let turned = g(50, 90) + &g(70, 3) + &g(44, 10) + &g(71, 2) + &g(45, 100);
    let ents = insert("B", &turned) + &attrib + &g(0, "SEQEND");
    let report = drawing("", &block("B", &line()), &ents);
    let read: Vec<Point2> = texts(&report).iter().map(|t| t.position).collect();
    // 90 度回して並べるので、列は上へ、行は左へ進む。
    let expected = [
        (0.0, 0.0),
        (0.0, 10.0),
        (0.0, 20.0),
        (-100.0, 0.0),
        (-100.0, 10.0),
        (-100.0, 20.0),
    ];
    assert_eq!(read.len(), expected.len());
    for (x, y) in expected {
        let at = p(7.0 + x, 8.0 + y);
        assert!(read.iter().any(|r| r.eq_tol(at)), "{at:?}: {read:?}");
    }
    assert_eq!(report.document.entities().len(), 12);
    assert_eq!(report.document.groups().iter().count(), 1);
}

/// 複数行の属性は、後ろに埋め込まれた文字を読む。
#[test]
fn a_multiline_attribute_is_read_from_its_embedded_text() {
    let embedded = g(101, "Embedded Object")
        + &at(10, 30.0, 40.0)
        + &g(40, 3)
        + &g(71, 1)
        + &g(1, r"上\P下")
        + &at(11, 1.0, 0.0);
    let attrib = g(0, "ATTRIB")
        + &at(10, 0.0, 0.0)
        + &g(40, 1)
        + &g(1, "上")
        + &g(100, "AcDbAttribute")
        + &g(2, "T")
        + &g(70, 0)
        + &g(71, 2);
    let blocks = block("B", &line());
    let report = drawing("", &blocks, &(insert("B", "") + &attrib + &embedded));
    let read = only(&report);
    assert_eq!(
        (&*read.content, read.position, read.height),
        ("上\n下", p(30.0, 40.0), 3.0)
    );
    // 後ろの部分の 71 は、裏返しの印ではない。
    let report = drawing("", &blocks, &(insert("B", "") + &attrib));
    assert_eq!(only(&report).align.h, HAlign::Left);
    assert!(!lost(&report).iter().any(|l| l.0 == "文字の裏返し"));
}

/// 寸法の絵の中の文字は、線と同じグループに入る。
#[test]
fn the_text_of_a_dimension_belongs_to_its_group() {
    let picture = line() + &mtext(r"\A1;1200", &g(71, 5));
    let dimension = g(0, "DIMENSION") + &g(8, "0") + &g(2, "*D1") + &at(10, 0.0, 0.0);
    let report = drawing("", &block("*D1", &picture), &dimension);
    assert_eq!(only(&report).content, "1200");
    let doc = &report.document;
    let groups: Vec<_> = doc.entities().iter().map(|(_, e)| e.group).collect();
    assert!(groups.len() == 2 && groups[0].is_some() && groups[0] == groups[1]);
    let expected = "寸法 1 件は、線と文字のまとまりにしました";
    assert_eq!(report.warnings, [expected]);
}

/// マルチ引き出し線の文字は、線と同じグループに入る。文字だけのものも読む。
#[test]
fn the_text_of_a_multileader_is_drawn_with_its_line() {
    let whole = |leader: &str, height: f64| {
        let text = g(41, height)
            + &g(290, 1)
            + &g(304, r"注記\P2 行目")
            + &at(11, 0.0, 0.0)
            + &at(12, 60.0, 20.0)
            + &at(13, 0.0, 1.0)
            + &g(43, 0)
            + &g(45, 1.5)
            + &g(171, 3)
            + &g(340, "2a");
        let head =
            g(0, "MULTILEADER") + &g(100, "AcDbEntity") + &g(8, "0") + &g(100, "AcDbMLeader");
        head + &g(300, "CONTEXT_DATA{") + &g(40, 9) + &text + leader + &g(301, "}") + &g(170, 1)
    };
    let points = g(304, "LEADER_LINE{") + &at(10, 0.0, 0.0) + &g(305, "}");
    let leader = g(302, "LEADER{") + &at(10, 50.0, 20.0) + &points + &g(303, "}");
    let style = g(0, "STYLE") + &g(5, "2A") + &g(2, "NARROW") + &g(41, 0.8);
    let report = drawing(&style, "", &whole(&leader, 2.5));
    let read = only(&report);
    assert_eq!((&*read.content, read.height), ("注記\n2 行目", 2.5));
    assert_eq!((read.position, read.line_spacing), (p(60.0, 20.0), 1.5));
    assert!(eq_angle(read.rotation, FRAC_PI_2) && eq_len(read.width_factor, 0.8));
    assert_eq!((read.align.h, read.align.v), (HAlign::Right, VAlign::Top));
    let groups: Vec<_> = report
        .document
        .entities()
        .iter()
        .map(|(_, e)| e.group)
        .collect();
    assert!(groups.len() == 2 && groups[0].is_some() && groups[0] == groups[1]);

    let report = entities(&whole("", 2.5));
    assert_eq!(texts(&report).len(), 1);
    assert_eq!(lost(&report), [("引き出し線", 1)]);
    assert!(report.unread.is_empty());
    // 高さの分からない文字は出せない。
    assert_eq!(entities(&whole("", 0.0)).unread["MULTILEADER"], 1);

    // 中身の色の指定は、線と矢印の色を変えない。
    let blue = |content: &str| {
        let ents = whole(&(g(140, 1) + &leader), 2.5).replace(r"注記\P2 行目", content);
        let report = entities(&ents.replacen("AcDbEntity\n", "AcDbEntity\n62\n5\n", 1));
        let colors = report.document.entities().iter().map(|(_, e)| e.color);
        let colors: Vec<ColorSpec> = colors.collect();
        assert!(colors.len() > 2, "線・矢印・文字: {colors:?}");
        let blue = ColorSpec::Aci(AciColor(5));
        assert!(colors.iter().all(|c| *c == blue), "{content}: {colors:?}");
        report.warnings
    };
    let plain = blue("注記");
    for content in [r"{\C1;注記}", r"\C0;注記", r"\c1234567;注記"] {
        assert_eq!(blue(content), plain, "{content}");
    }
    // 組の始まりの印の後ろに、空白があってもよい。
    let spaced = leader.replace("LEADER_LINE{", " LEADER_LINE{ ");
    assert_eq!(entities(&whole(&spaced, 2.5)).document.entities().len(), 2);
}
