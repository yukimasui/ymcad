//! 実物の DXF にある揺れ（文字コード・バイナリ形式・乱れた並び・途中切れ）を読む（Issue #110、ADR-0070）。
//!
//! 1 つの見本（[`SAMPLE`]）を、書き方だけ変えたファイルにして読み、**同じ図面になる**ことを確かめる。
//! 比べるのは `.ymc` のバイト列なので、レイヤ・コンポーネント・図形のどこが違っても落ちる。

use cad_core::dxf::read::{read_from_bytes, read_from_file, read_from_str, ReadReport};
use cad_core::native::write::write_to_bytes;
use cad_core::{CadError, Document};

/// 見本。1 行に「グループコード 値」を 1 組ずつ書く。図面の図形は 8 つ（`HATCH` は読まない）。
const SAMPLE: &str = "\
0 SECTION
2 HEADER
9 $ACADVER
1 AC1009
9 $DWGCODEPAGE
3 ANSI_932
0 ENDSEC
0 SECTION
2 TABLES
0 TABLE
2 LTYPE
0 LTYPE
2 DASHED
0 ENDTAB
0 TABLE
2 LAYER
70 2
0 LAYER
2 壁
70 0
62 1
6 CONTINUOUS
0 LAYER
2 ソファ
70 4
62 -3
6 DASHED
0 ENDTAB
0 ENDSEC
0 SECTION
2 BLOCKS
0 BLOCK
8 0
2 ドア
70 0
10 0.5
20 0.0
0 LINE
8 壁
10 0.0
20 0.0
11 0.75
21 0.0
0 ARC
8 0
10 0.0
20 0.0
40 0.75
50 0.0
51 90.0
0 ENDBLK
8 0
0 BLOCK
8 0
2 WINDOW
70 0
10 0.0
20 0.0
0 LINE
8 壁
10 0.0
20 0.0
11 1.5
21 0.0
0 ENDBLK
8 0
0 ENDSEC
0 SECTION
2 ENTITIES
0 LINE
8 壁
10 1.5
20 2.0
11 3.25
21 4.5
0 CIRCLE
8 ソファ
62 5
10 5.0
20 6.0
40 2.5
0 ARC
8 壁
10 0.0
20 0.0
40 12.5
50 30.0
51 120.0
0 POLYLINE
8 壁
66 1
70 1
0 VERTEX
8 壁
10 0.0
20 0.0
0 VERTEX
8 壁
10 1.5
20 0.0
0 VERTEX
8 壁
10 1.5
20 1.0
0 SEQEND
8 壁
0 HATCH
8 壁
0 TEXT
8 壁
10 0.0
20 0.0
40 2.5
1 文字
0 LWPOLYLINE
8 ソファ
90 2
70 0
10 7.0
20 7.5
10 8.0
20 9.0
0 INSERT
8 壁
2 ドア
10 20.0
20 10.0
50 90.0
0 LINE
8 0
10 0.0
20 0.0
11 -1.0
21 -2.5
0 ENDSEC
0 EOF
";

/// 見本の値の置き換え（元の値, 書くバイト列）。
type Names = [(&'static str, &'static [u8])];

/// 見本に出てくる日本語の、シフト JIS のバイト列。
const SHIFT_JIS: &Names = &[
    ("壁", b"\x95\xC7"),
    ("ソファ", b"\x83\x5C\x83\x74\x83\x40"),
    ("ドア", b"\x83\x68\x83\x41"),
    ("文字", b"\x95\xB6\x8E\x9A"),
];

/// 見本の組。`names` にある値は、そのバイト列に置き換える。
fn sample(names: &Names) -> Vec<(u16, &'static str, &'static [u8])> {
    SAMPLE
        .lines()
        .map(|line| {
            let (code, value) = line.split_once(' ').unwrap();
            let named = names.iter().find(|(from, _)| *from == value);
            let bytes = named.map_or(value.as_bytes(), |(_, to)| *to);
            (code.parse().unwrap(), value, bytes)
        })
        .collect()
}

/// テキスト形式。
fn text(names: &Names) -> Vec<u8> {
    let mut out = Vec::new();
    for (code, _, bytes) in sample(names) {
        out.extend(format!("{code:3}\r\n").bytes());
        out.extend(bytes);
        out.extend(b"\r\n");
    }
    out
}

/// UTF-8 のテキスト形式。
fn utf8() -> String {
    String::from_utf8(text(&[])).unwrap()
}

/// シフト JIS のバイナリ形式。`wide` は R13 以降（グループコードが 2 バイト）。
fn binary(wide: bool) -> Vec<u8> {
    let mut out = b"AutoCAD Binary DXF\r\n\x1a\0".to_vec();
    for (code, value, bytes) in sample(SHIFT_JIS) {
        out.extend(&code.to_le_bytes()[..if wide { 2 } else { 1 }]);
        match code {
            0..=9 => out.extend([bytes, b"\0"].concat()),
            10..=59 => out.extend(value.parse::<f64>().unwrap().to_le_bytes()),
            60..=79 => out.extend(value.parse::<i16>().unwrap().to_le_bytes()),
            90 => out.extend(value.parse::<i32>().unwrap().to_le_bytes()),
            _ => unreachable!("見本に無いグループコード {code}"),
        }
    }
    out
}

fn open(bytes: &[u8]) -> (ReadReport, &'static str) {
    read_from_bytes(bytes).unwrap_or_else(|e| panic!("開けるはず: {e}"))
}

/// 図面の中身の全部。
fn contents(doc: &Document) -> Vec<u8> {
    write_to_bytes(doc)
}

/// 図面に無いものの、名前と数。
fn lost(report: &ReadReport) -> Vec<(&str, usize)> {
    let lost = report.lost.iter();
    lost.map(|l| (l.name.as_str(), l.count)).collect()
}

/// 乱れの無い見本を読んだもの。
fn expected() -> ReadReport {
    let report = read_from_str(&utf8()).unwrap();
    assert_eq!(report.document.entities().len(), 8);
    let layers = report.document.layers();
    let names: Vec<&str> = layers.iter().map(|(_, l)| l.name.as_str()).collect();
    assert_eq!(names, ["0", "壁", "ソファ"]);
    let blocks = report.document.definitions().iter();
    let blocks: Vec<_> = blocks
        .map(|(_, d)| (d.name.as_str(), d.entities.len()))
        .collect();
    assert_eq!(blocks, [("ドア", 2), ("WINDOW", 1)]);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("ハッチング 1 件"));
    assert_eq!(lost(&report), [("ハッチング", 1)]);
    report
}

// ---- 文字コード -----------------------------------------------------------------

/// シフト JIS のレイヤ名・コンポーネント名が正しく読め、UTF-8 のものと同じ図面になる。
#[test]
fn shift_jis_file_is_the_same_drawing_as_utf8() {
    let expected = expected();
    for (bytes, name) in [
        (text(SHIFT_JIS), "シフト JIS（cp932）"),
        (utf8().into_bytes(), "UTF-8"),
        ([b"\xEF\xBB\xBF", utf8().as_bytes()].concat(), "UTF-8"),
    ] {
        let (report, encoding) = open(&bytes);
        assert_eq!(encoding, name);
        assert_eq!(report.warnings, expected.warnings);
        assert_eq!(contents(&report.document), contents(&expected.document));
    }
}

/// ファイルから開いても同じ（アプリの経路）。
#[test]
fn shift_jis_file_opens_by_path() {
    let path = std::env::temp_dir().join(format!("ymcad_dxf_open_{}.dxf", std::process::id()));
    std::fs::write(&path, text(SHIFT_JIS)).unwrap();
    let report = read_from_file(&path);
    std::fs::remove_file(&path).unwrap();
    let document = report.unwrap().document;
    assert_eq!(document.path(), Some(path.as_path()));
    assert!(document.layers().by_name("ソファ").is_some());
    assert!(document.definitions().by_name("ドア").is_some());
}

/// 文字コードの指定が無ければ推測し、そのことを警告の先頭で伝える。
#[test]
fn guessing_the_encoding_is_reported() {
    let undeclared: Vec<u8> = text(SHIFT_JIS)
        .split_inclusive(|&b| b == b'\n')
        .filter(|line| !matches!(line.trim_ascii(), b"$DWGCODEPAGE" | b"ANSI_932"))
        .flatten()
        .copied()
        .collect();
    // グループコードの 2 行が組になるので、`9 / 3` の 1 組が残る。
    let (report, _) = open(&undeclared);
    assert_eq!(
        contents(&report.document),
        contents(&expected().document),
        "推測でも同じ図面"
    );
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("シフト JIS（cp932）として読み込みました"));
}

/// `\U+XXXX` で書いた名前は、その文字で書いた名前と同じレイヤ・ブロックを指す。名前を書く所
/// （定義する所と使う所）のどれか 1 つだけが、この書き方でも同じ。
#[test]
fn escaped_names_match_plain_names() {
    let plain = utf8();
    let expected = contents(&expected().document);
    for (name, escaped) in [
        ("壁", "\\U+58C1"),
        ("ソファ", "\\U+30bd\\U+30D5\\U+30A1"),
        ("ドア", "\\U+30C9\\U+30a2"),
    ] {
        for (at, _) in plain.match_indices(name) {
            let mut text = plain.clone();
            text.replace_range(at..at + name.len(), escaped);
            let (report, _) = open(text.as_bytes());
            assert_eq!(contents(&report.document), expected, "{name} {at}");
        }
    }
}

/// 読めない字だけが違う 2 つのレイヤを、1 つにまとめない。
#[test]
fn layers_with_unreadable_names_stay_separate() {
    let bytes = text(&[
        ("ANSI_932", b"ANSI_1252"),
        ("壁", b"\x81"),
        ("ソファ", b"\x8D"),
        ("ドア", b"D"),
        ("文字", b""),
    ]);
    let (report, encoding) = open(&bytes);
    assert_eq!(encoding, "Windows-1252（西ヨーロッパ）");
    let layers = report.document.layers();
    let names: Vec<&str> = layers.iter().map(|(_, l)| l.name.as_str()).collect();
    assert_eq!(names, ["0", "�81", "�8D"]);
    let unreadable = bytes.iter().filter(|b| !b.is_ascii()).count();
    let needle = format!("読めない文字が {unreadable} 個");
    assert!(
        report.warnings[0].contains(&needle),
        "{:?}",
        report.warnings
    );
}

// ---- バイナリ形式 ---------------------------------------------------------------

#[test]
fn binary_file_is_the_same_drawing_as_text() {
    let expected = expected();
    for wide in [false, true] {
        let (report, encoding) = open(&binary(wide));
        assert_eq!(encoding, "シフト JIS（cp932）");
        assert_eq!(report.warnings, expected.warnings);
        assert_eq!(contents(&report.document), contents(&expected.document));
    }
}

// ---- 乱れた並び -----------------------------------------------------------------

/// 意味が 1 通りに決まる乱れと、注釈（999）。どれも、無いファイルと同じ図面になり、警告も増えない。
#[test]
fn harmless_disorder_is_read_as_if_it_were_clean() {
    let clean = utf8();
    let lf = clean.replace("\r\n", "\n");
    let comment = "999\r\nSECTION\r\n";
    let pairs: Vec<&str> = clean.split_inclusive('\n').collect();
    let pairs = pairs.chunks(2).map(<[&str]>::concat);
    let cases = [
        ("EOF の後ろに Ctrl-Z", format!("{clean}\u{1a}")),
        ("EOF の後ろに空行と 0", format!("{clean}\r\n\r\n  0\r\n")),
        (
            "EOF の後ろに文章",
            format!("{clean}-- \r\nsent from my phone\r\n"),
        ),
        ("最後の改行が無い", clean.trim_end().to_owned()),
        ("改行が \\n", lf.clone()),
        ("改行が \\r", lf.replace('\n', "\r")),
        ("改行が \\r\\r\\n", lf.replace('\n', "\r\r\n")),
        (
            // 文字の中身だけは、空白も中身なので、そのまま。
            "値の前後に空白",
            lf.replace('\n', " \t\n  ").replace("  文字 \t", "文字"),
        ),
        (
            "ENDSEC が余分",
            clean.replace("  0\r\nENDSEC\r\n", &"  0\r\nENDSEC\r\n".repeat(2)),
        ),
        ("小数点がカンマ", clean.replace('.', ",")),
        (
            "指数が D",
            clean.replace("\r\n12.5\r\n", "\r\n1.25D+01\r\n"),
        ),
        (
            "指数が d",
            clean.replace("\r\n12.5\r\n", "\r\n125.0d-1\r\n"),
        ),
        (
            "どの組の前にも注釈",
            pairs.map(|pair| comment.to_owned() + &pair).collect(),
        ),
        (
            "セクションの名前の前に、長い注釈",
            clean.replace("  2\r\nENT", &(comment.repeat(100_000) + "  2\r\nENT")),
        ),
    ];
    let expected = expected();
    for (what, text) in cases {
        assert_ne!(text, clean, "{what}: 見本が変わっていない");
        let (report, _) = open(text.as_bytes());
        assert_eq!(report.warnings, expected.warnings, "{what}");
        assert_eq!(report.lost, expected.lost, "{what}");
        assert_eq!(
            contents(&report.document),
            contents(&expected.document),
            "{what}"
        );
    }
}

/// 欠けた所があることを伝える警告。`holes` は、何が欠けているか。
fn broken(holes: &str) -> String {
    format!("{holes}。ファイルが壊れていて、図形が足りないかもしれません")
}

/// 終わりの行（`ENDSEC` など）が欠けていても、ほかに欠けた所が無ければ同じ図面になる。ただし、穴のあいた
/// ファイルかもしれないので、欠けている数を警告の先頭で伝え、図面に無いものにも数える。
#[test]
fn missing_end_lines_are_read_with_a_warning() {
    let clean = utf8();
    let expected = expected();
    for (end, count) in [
        ("  0\r\nENDSEC\r\n", 4),
        ("  0\r\nENDTAB\r\n", 2),
        ("  0\r\nENDBLK\r\n  8\r\n0\r\n", 2),
        ("  0\r\nSEQEND\r\n  8\r\n壁\r\n", 1),
    ] {
        let all = (clean.replace(end, ""), count);
        let one_by_one = clean
            .match_indices(end)
            .map(|(at, _)| ([&clean[..at], &clean[at + end.len()..]].concat(), 1));
        for (text, missing) in one_by_one.chain([all]) {
            let (report, _) = open(text.as_bytes());
            assert_eq!(
                contents(&report.document),
                contents(&expected.document),
                "{end:?}"
            );
            let hole = format!("区切りの行（ENDSEC など）が {missing} か所で欠けています");
            assert_eq!(report.warnings[0], broken(&hole), "{end:?}");
            assert_eq!(report.warnings[1..], expected.warnings, "{end:?}");
            let missing = ("壊れている所", missing);
            assert_eq!(lost(&report), [missing, ("ハッチング", 1)], "{end:?}");
        }
    }
}

/// 図形の部分ごと抜けたファイルを、何も言わずに空の図面にしない。
#[test]
fn a_file_without_an_entities_section_opens_with_a_warning() {
    let text = utf8();
    let shapes = text.find("ENTITIES\r\n").unwrap() + "ENTITIES\r\n".len();
    let in_table = text.rfind("  0\r\nENDTAB").unwrap();
    let after_blocks = text[..shapes].rfind("  0\r\nENDSEC").unwrap();
    let no_entities = "図形のセクション（ENTITIES）がありません";
    for (from, holes) in [
        (
            in_table,
            format!("区切りの行（ENDSEC など）が 1 か所で欠けています。{no_entities}"),
        ),
        // 区切りの行の対応は合っている。
        (after_blocks, no_entities.to_owned()),
    ] {
        let (report, _) = open([&text[..from], &text[shapes..]].concat().as_bytes());
        assert_eq!(report.warnings[0], broken(&holes));
        assert_eq!(lost(&report), [("壊れている所", 1)]);
    }
}

/// 区切り・セクション・図形の名前が 1 文字壊れても、始まりの組が抜けても、図形やコンポーネントを黙って
/// 失わない。元と同じ図面になるか、図面に無いものがあると言う。
#[test]
fn broken_names_never_lose_shapes_silently() {
    let clean = expected();
    let text = utf8();
    let lines: Vec<&str> = text.lines().collect();
    let mut said = 0;
    let mut check = |broken: &[&str], what: &str| {
        let (report, _) = open(broken.join("\n").as_bytes());
        if report.lost == clean.lost {
            let (read, all) = (contents(&report.document), contents(&clean.document));
            assert_eq!(read, all, "{what}");
        } else {
            said += 1;
        }
    };
    for (at, line) in lines.iter().enumerate().skip(1).step_by(2) {
        let names_section = at > 2 && lines[at - 2] == "SECTION";
        // レイヤ 1 枚の色などが既定に戻ることは、言わない。
        if *line == "LAYER" || (lines[at - 1].trim() != "0" && !names_section) {
            continue;
        }
        let what = format!("{} 行目の {line}", at + 1);
        for i in 0..line.len() {
            let name = [&line[..i], "?", &line[i + 1..]].concat();
            let mut broken = lines.clone();
            broken[at] = &name;
            check(&broken, &format!("{what} が {name}"));
        }
        // ほかの図形の見出しが抜けると、前の図形の続きと見分けられない。
        if names_section || matches!(*line, "SECTION" | "BLOCK" | "POLYLINE") {
            let broken = [&lines[..at - 1], &lines[at + 1..]].concat();
            check(&broken, &format!("{what} が無い"));
        }
    }
    assert!(said > 100, "{said}");
}

/// 切断面の図形（`SECTION`）を、次のセクションの始まりと取り違えない。後ろの図形が消えてしまう。
#[test]
fn a_section_plane_entity_does_not_end_the_section() {
    let text = utf8().replace(
        "  0\r\nTEXT\r\n",
        "  0\r\nSECTION\r\n  5\r\n1F\r\n  2\r\nA-A\r\n  0\r\nTEXT\r\n",
    );
    let (report, _) = open(text.as_bytes());
    assert_eq!(report.document.entities().len(), 8);
    assert!(report.warnings[0].contains("SECTION"));
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
}

/// 行の組がずれているものは直さず、場所を言ってエラーにする。
#[test]
fn misaligned_or_foreign_files_are_errors_with_the_line() {
    let clean = utf8();
    let html = format!("<!DOCTYPE html>{}\n<html>\n", "x".repeat(1000));
    let cases = [
        // 1 行余分・1 行不足。
        (
            clean.replacen("ENTITIES\r\n", "ENTITIES\r\n余分\r\n", 1),
            0,
            "余分",
        ),
        (clean.replacen("AC1009\r\n", "", 1), 0, "$DWGCODEPAGE"),
        (
            clean.replacen("AC1009\r\n", "AC1009\r\n\r\n", 1),
            9,
            "空の行",
        ),
        // DXF ではないもの。長い行は途中まで。
        (html, 1, "x…"),
        ("PK\u{3}\u{4}\n\n".to_owned(), 1, "「PK\\u{3}\\u{4}」"),
        ("PK".to_owned(), 1, "「PK」"),
    ];
    for (text, at, needle) in cases {
        let err = read_from_bytes(text.as_bytes()).unwrap_err();
        let CadError::Parse { line, message } = &err else {
            panic!("{err}");
        };
        let at = if at > 0 {
            at
        } else {
            1 + text.lines().position(|l| l == needle).unwrap()
        };
        assert_eq!(*line, at, "{err}");
        assert!(message.contains(needle), "{err}");
        assert!(message.chars().count() < 150, "{err}");
    }
}

#[test]
fn a_value_that_is_not_a_number_is_an_error_with_the_line() {
    // 2 つ目は、桁の 1 つが `D` に化けて、とてつもない大きさになるもの。
    for value in ["1,234.5", "12D5000"] {
        let text = utf8().replacen("\r\n12.5\r\n", &format!("\r\n{value}\r\n"), 1);
        let err = read_from_bytes(text.as_bytes()).unwrap_err().to_string();
        let line = 1 + text.lines().position(|l| l == value).unwrap();
        assert_eq!(
            err,
            format!("{line} 行目: グループコード 40 の値を数値として読めません: 「{value}」")
        );
    }
}

#[test]
fn an_empty_file_is_an_error() {
    for bytes in [&b""[..], b" \r\n\r\n"] {
        let err = read_from_bytes(bytes).unwrap_err().to_string();
        assert_eq!(err, "1 行目: ファイルが空です");
    }
}

/// DWG は、名前を `.dxf` や `.ymc` に変えたものでも、開き方を伝える。
#[test]
fn a_dwg_says_how_to_open_it() {
    let dwg = b"AC1032\0\0\0\0\0\x03";
    let as_dxf = read_from_bytes(dwg).unwrap_err();
    let as_ymc = cad_core::native::read::read_from_bytes(dwg).unwrap_err();
    for err in [as_dxf, as_ymc] {
        assert_eq!(
            err.to_string(),
            "DWG は読めません。元の CAD で DXF に書き出してから開いてください"
        );
    }
}

// ---- 途中で切れたファイル -----------------------------------------------------------

/// 図形を 1 つずつ文字にしたもの。
fn entities(doc: &Document) -> Vec<String> {
    let layer = |id| &doc.layers().get(id).unwrap().name;
    doc.entities()
        .iter()
        .map(|(_, e)| format!("{} {:?} {:?}", layer(e.layer), e.color, e.geom))
        .collect()
}

/// どこで切れても落ちず、読めた図形はどれも切れていないファイルの図形と同じ（値の足りない
/// 図形を、違う形で見せない）。長く残っているほど、読める図形は減らない。
#[test]
fn a_file_cut_anywhere_gives_only_whole_shapes() {
    let whole = entities(&expected().document);
    for bytes in [text(SHIFT_JIS), binary(false), binary(true)] {
        let mut most = 0;
        for end in 0..bytes.len() {
            let Ok((report, _)) = read_from_bytes(&bytes[..end]) else {
                assert_eq!(most, 0, "{end} バイトで切ると開けない");
                continue;
            };
            let read = entities(&report.document);
            assert_eq!(read, whole[..read.len()], "{end} バイトで切った");
            assert!(read.len() >= most, "{end} バイトで切ると減る");
            most = read.len();
            let cut = report.warnings.iter().any(|w| w.contains("途中で終わって"));
            let has_eof = bytes[..end].windows(3).any(|w| w == b"EOF");
            assert_eq!(cut, !has_eof, "{end}: {:?}", report.warnings);
        }
        assert_eq!(most, whole.len());
    }
}

/// 図形は、次の見出しまで（ポリラインは `SEQEND` まで）書かれていれば読む。
#[test]
fn a_shape_is_read_once_its_end_is_written() {
    let text = utf8();
    for (last, count) in [
        ("SEQEND", 4),
        ("TEXT", 4),
        ("LWPOLYLINE", 5),
        ("INSERT", 6),
        ("ENDSEC", 8),
    ] {
        let end = text.rfind(&format!("{last}\r\n")).unwrap() + last.len();
        let (report, _) = open(&text.as_bytes()[..end]);
        assert_eq!(report.document.entities().len(), count, "{last}");
    }
}

/// 終わりの印が無いだけなら全部読み、読めた数を警告の先頭で伝える。
#[test]
fn a_file_without_eof_opens_with_a_warning() {
    let text = utf8().replace("  0\r\nEOF\r\n", "");
    for end in ["", "\u{1a}", "\r\n\r\n", "\0\0\0"] {
        let (report, _) = open(format!("{text}{end}").as_bytes());
        assert_eq!(contents(&report.document), contents(&expected().document));
        assert_eq!(
            report.warnings[0],
            "ファイルが途中で終わっています（終わりの印の EOF がありません）。書きかけの図形は捨て、\
             その前までの図形 8 個を読み込みました。元のファイルをもらい直してください",
            "{end:?}"
        );
        let missing = [("書きかけの図形", 1), ("ハッチング", 1)];
        assert_eq!(lost(&report), missing, "{end:?}");
    }
}

/// 図形まで届かずに切れているものは、空の図面を開かずエラーにする。バイナリ形式に行は無いので、
/// バイトの位置で言う。
#[test]
fn a_file_cut_before_any_shape_is_an_error() {
    let text = utf8();
    let cut = &text[..text.find("ENTITIES").unwrap() + 10];
    let err = read_from_bytes(cut.as_bytes()).unwrap_err();
    assert!(matches!(err, CadError::Parse { .. }), "{err}");
    assert!(err.to_string().contains("途中で終わっていて"), "{err}");

    let cut = &binary(true)[..400];
    let err = read_from_bytes(cut).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("400 バイト目: ファイルが途中で終わっていて"),
        "{err}"
    );
}

// ---- でたらめに壊したファイル --------------------------------------------------------

/// 再現できる疑似乱数（xorshift64）。
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

/// でたらめに壊しても、落ちず・固まらずに、開くかエラーになる。
#[test]
fn randomly_broken_files_never_panic() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut opened = 0;
    for original in [
        text(SHIFT_JIS),
        utf8().into_bytes(),
        binary(false),
        binary(true),
    ] {
        for _ in 0..2000 {
            let mut bytes = original.clone();
            for _ in 0..=rng.below(4) {
                let at = rng.below(bytes.len());
                let end = (at + rng.below(30)).min(bytes.len());
                match rng.below(4) {
                    0 => bytes[at] = u8::try_from(rng.below(256)).unwrap(),
                    1 => bytes[at] = b"0123456789 \r\n.-e"[rng.below(16)],
                    2 => drop(bytes.drain(at..end)),
                    _ => {
                        let piece = bytes[at..end].to_vec();
                        let to = rng.below(bytes.len());
                        bytes.splice(to..to, piece);
                    }
                }
            }
            opened += usize::from(read_from_bytes(&bytes).is_ok());
        }
    }
    // 全部エラーになるような壊し方では、読む所まで届かず試験にならない。
    assert!(opened > 500, "開けたのは {opened} 本");
}
