//! 実物の DXF にある揺れ（文字コード・バイナリ形式）を読む（Issue #110、ADR-0070）。
//!
//! 1 つの見本（[`SAMPLE`]）を、書き方だけ変えたファイルにして読み、**同じ図面になる**ことを確かめる。
//! 比べるのは `.ymc` のバイト列なので、レイヤ・コンポーネント・図形のどこが違っても落ちる。

use cad_core::dxf::read::{read_from_bytes, read_from_file, read_from_str, ReadReport};
use cad_core::native::write::write_to_bytes;
use cad_core::Document;

/// 見本。1 行に「グループコード 値」を 1 組ずつ書く。図面の図形は 7 つ（`TEXT` は読まない）。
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

/// 乱れの無い見本を読んだもの。
fn expected() -> ReadReport {
    let report = read_from_str(&utf8()).unwrap();
    assert_eq!(report.document.entities().len(), 7);
    let layers = report.document.layers();
    let names: Vec<&str> = layers.iter().map(|(_, l)| l.name.as_str()).collect();
    assert_eq!(names, ["0", "壁", "ソファ"]);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("TEXT"));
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

/// `\U+XXXX` で書いた名前は、その文字で書いた名前と同じレイヤ・ブロックを指す。
#[test]
fn escaped_names_match_plain_names() {
    let escaped = utf8()
        .replacen("壁", "\\U+58C1", 1)
        .replacen("ドア", "\\U+30C9\\U+30a2", 1);
    let (report, _) = open(escaped.as_bytes());
    assert_eq!(contents(&report.document), contents(&expected().document));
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
