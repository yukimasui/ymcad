//! DXF のレイヤと図形の見た目（表示・色・線種・線の太さ）の読み込み（ADR-0070）。

use cad_core::component::shown_parts;
use cad_core::dxf::read::{self, ReadReport};
use cad_core::dxf::write;
use cad_core::layer::LineType;
use cad_core::native;
use cad_core::{AciColor, ColorSpec, Document, Layer};

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// `LAYER` テーブルの 1 レコード。`extra` に 62・70 などを足す。
fn layer(name: &str, extra: &str) -> String {
    g(0, "LAYER") + &g(2, name) + extra
}

/// `LTYPE` テーブルの 1 レコード。`pattern` は刻み（49）。
fn ltype(name: &str, pattern: &[f64]) -> String {
    let dashes: String = pattern.iter().map(|dash| g(49, dash)).collect();
    g(0, "LTYPE") + &g(2, name) + &g(73, pattern.len()) + &dashes
}

/// レイヤ `on` の線分。`extra` に 6・62・370 などを足す。
fn line(on: &str, extra: &str) -> String {
    g(0, "LINE") + &g(8, on) + extra + &g(11, 1.0)
}

fn section(name: &str, body: &str) -> String {
    g(0, "SECTION") + &g(2, name) + body + &g(0, "ENDSEC")
}

fn dxf(tables: &str, entities: &str) -> String {
    section("TABLES", tables) + &section("ENTITIES", entities) + &g(0, "EOF")
}

fn read_ok(text: &str) -> ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

/// 上書きすると消えるものの、名前と数。
fn lost(report: &ReadReport) -> Vec<(&str, usize)> {
    let lost = report.lost.iter().map(|l| (l.name.as_str(), l.count));
    lost.collect()
}

/// 図形の色を、ファイルの順に。
fn colors(doc: &Document) -> Vec<ColorSpec> {
    doc.entities().iter().map(|(_, e)| e.color).collect()
}

fn layer_of<'a>(report: &'a ReadReport, name: &str) -> &'a Layer {
    let layers = report.document.layers();
    let id = layers.by_name(name).expect("レイヤがあるはず");
    layers.get(id).expect("ID から引けるはず")
}

/// 凍結したレイヤ（70 の 1）は、消したレイヤ（62 が負）と同じ非表示にする。レイヤ 0 も。
#[test]
fn frozen_layers_are_hidden() {
    let frozen = [
        ("0", 1, 7, false),
        ("FROZEN", 1, 3, false),
        ("OFF", 0, -3, false),
        ("BOTH", 1, -3, false),
        // 2 は、これから作るビューポートで凍結するという印。いまは見えている。
        ("LATER", 2, 3, true),
        ("LOCKED", 4, 3, true),
        ("LOCKED_AND_FROZEN", 5, 3, false),
        ("SHOWN", 0, 3, true),
    ];
    let tables: String = frozen
        .iter()
        .map(|(name, flags, color, _)| layer(name, &(g(70, flags) + &g(62, color))))
        .collect();
    let report = read_ok(&dxf(&tables, ""));
    for (name, flags, _, visible) in frozen {
        let layer = layer_of(&report, name);
        assert_eq!(layer.visible, visible, "{name}");
        assert_eq!(layer.locked, flags & 4 != 0, "{name}");
    }
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// 色や状態が数値でないレイヤ 1 つのために、ファイルを断らない。既定の色で見えるレイヤにして、知らせる。
#[test]
fn a_layer_with_a_broken_color_or_state_is_read_with_the_defaults() {
    let tables = layer("RED", &g(62, "red"))
        + &layer("STATE", &(g(70, "?") + &g(62, 3)))
        + &layer("OK", &g(62, 5));
    let report = read_ok(&dxf(&tables, &(line("RED", "") + &line("STATE", ""))));
    assert_eq!(report.document.entities().len(), 2);
    for (name, color) in [("RED", 7), ("STATE", 3), ("OK", 5)] {
        let layer = layer_of(&report, name);
        assert_eq!(layer.color, AciColor(color), "{name}");
        assert!(layer.visible && !layer.locked, "{name}");
    }
    let told = report.warnings.join("\n");
    assert!(told.contains("読めないレイヤの色か状態 2 件"), "{told}");
}

/// 1677 万色の値（420）。
fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r << 16 | g << 8 | b
}

/// 1677 万色の指定（420）は、番号の色（62）より優先し、いちばん近い番号の色にする。
#[test]
fn true_colors_become_the_nearest_number() {
    let orange = g(62, 7) + &g(420, rgb(255, 128, 0));
    // 番号の色とちょうど同じ色。上の 8 bit を立てて、負の値で書く CAD がある。
    let green = g(420, i64::from(rgb(0, 255, 0)) - (1 << 32) + (0xC2 << 24)) + &g(62, 1);
    let tables = layer("ORANGE", &(g(70, 0) + &orange))
        + &layer("GREEN", &green)
        // 非表示の印は、62 の符号のまま。
        + &layer("OFF", &(g(62, -7) + &g(420, rgb(255, 128, 0))));
    let shapes = line("ORANGE", "")
        + &line("0", &orange)
        + &line("0", &green)
        // 数値として読めない値は、書いていないのと同じ。
        + &line("0", &(g(62, 5) + &g(420, "green")));
    let report = read_ok(&dxf(&tables, &shapes));
    let aci = |n| ColorSpec::Aci(AciColor(n));
    assert_eq!(layer_of(&report, "ORANGE").color, AciColor(30));
    assert_eq!(layer_of(&report, "GREEN").color, AciColor(3));
    let off = layer_of(&report, "OFF");
    assert_eq!((off.color, off.visible), (AciColor(30), false));
    assert_eq!(
        colors(&report.document),
        [ColorSpec::ByLayer, aci(30), aci(3), aci(5)]
    );
    // ちょうど同じ色は、何も変わらないので数えない。
    assert_eq!(
        report.warnings,
        ["見た目の一部は表せません: 1677 万色 3 件（255 色のうち近い色にしました）"]
    );
    assert_eq!(lost(&report), []);
}

/// 黒は 7 番にする（画面では白、紙では黒）。いちばん暗い灰色（250 番）にすると、黒で描いた壁や図枠が、
/// 暗い画面に沈んで見えない。
#[test]
fn true_color_blacks_become_the_color_that_flips_with_the_background() {
    let cases = [
        (rgb(0, 0, 0), 7),
        (rgb(20, 20, 20), 7),
        (rgb(25, 25, 25), 7),
        (rgb(50, 50, 50), 7),
        // 青みのある黒。いちばん近い番号は、250 番ではなく 169 番（暗い青）。
        (rgb(17, 24, 39), 7),
        // 250 番ちょうどと、それより明るい灰色。
        (rgb(51, 51, 51), 250),
        (rgb(68, 68, 68), 250),
        // 濃い紺や濃い赤は、どれだけ暗くても色が分かる。
        (rgb(0, 0, 76), 178),
        (rgb(0, 0, 51), 168),
        (rgb(76, 0, 0), 18),
        (rgb(51, 0, 0), 248),
    ];
    let name = |color| format!("L{color:06X}");
    let layers = cases.map(|(color, _)| layer(&name(color), &g(420, color)));
    // 添えてある番号の色は見ない。
    let shapes = cases.map(|(color, _)| line("0", &(g(62, 18) + &g(420, color))));
    let report = read_ok(&dxf(&layers.concat(), &shapes.concat()));
    for ((color, n), shape) in cases.into_iter().zip(colors(&report.document)) {
        let name = name(color);
        assert_eq!(layer_of(&report, &name).color, AciColor(n), "{name}");
        assert_eq!(shape, ColorSpec::Aci(AciColor(n)), "{name}");
    }
}

/// ymcad に無い線種は、`LTYPE` の刻みを見て、近い線種にする。
#[test]
fn unknown_layer_linetypes_become_the_closest_one() {
    let cases = [
        ("BORDER", "Dash dot", LineType::Center),
        ("AXIS", "CENTER", LineType::Center),
        ("BACK", "HIDDEN2", LineType::Hidden),
        ("CUT", "ACAD_ISO02W100", LineType::Dashed),
        ("WALL", "Durchgehend", LineType::Continuous),
        ("EDGE", "Continuous", LineType::Continuous),
        ("XREF", "PLAN$0$DASHED2", LineType::Dashed),
    ];
    let layers = cases.map(|(name, linetype, _)| layer(name, &g(6, linetype)));
    // 線種の表が、レイヤより後ろにあっても引ける。
    let tables = layers.concat()
        + &ltype("DASH DOT", &[0.5, -0.25, 0.0, -0.25])
        + &ltype("Hidden2", &[0.125, -0.0625])
        + &ltype("ACAD_ISO02W100", &[12.0, -3.0])
        + &ltype("DURCHGEHEND", &[]);
    let report = read_ok(&dxf(&tables, ""));
    for (name, linetype, expected) in cases {
        assert_eq!(layer_of(&report, name).linetype, expected, "{linetype}");
    }
    // 実線を別の名前で書いただけのものは、見た目が変わらないので数えない。
    assert_eq!(
        report.warnings,
        ["見た目の一部は表せません: レイヤの線種 4 件（近い線種にしました）"]
    );
    assert_eq!(lost(&report), []);
}

/// 図形ごとの線種・線の太さ・厚みと、レイヤの線の太さは持てない。レイヤと違うものだけを数え、1 行で知らせる。
#[test]
fn looks_that_shapes_cannot_keep_are_counted_in_one_line() {
    let tables = layer("DASHED", &(g(6, "DASHED") + &g(370, 50)))
        // 太さを決めていないレイヤ。0（いちばん細い）と 25（既定）は、書かないのと同じに扱う。
        + &layer("PLAIN", &(g(6, "CONTINUOUS") + &g(370, -3)))
        + &layer("THIN", &g(370, 0))
        + &layer("USUAL", &g(370, 25))
        + &ltype("DASHED2", &[6.0, -3.0]);
    // どれも、レイヤのままと同じ見た目になる。
    let same = line("DASHED", &(g(6, "ByLayer") + &g(370, -1) + &g(39, 0.0)))
        + &line("DASHED", &(g(6, "BYBLOCK") + &g(370, -2)))
        + &line("DASHED", &(g(6, "Dashed2") + &g(370, 50)))
        + &line("PLAIN", &(g(6, "Continuous") + &g(370, 25)))
        + &line("THIN", &g(370, 25))
        + &line("USUAL", &g(370, 0))
        + &line("PLAIN", &(g(6, "") + &g(370, "thin") + &g(39, "NaN")));
    let layer_only = "見た目の一部は表せません: レイヤの線の太さ 1 件";
    let report = read_ok(&dxf(&tables, &same));
    assert_eq!(report.warnings, [layer_only]);
    assert_eq!(lost(&report), [("レイヤの線の太さ", 1)]);

    let different = line("DASHED", &g(6, "CENTER"))
        + &line("PLAIN", &(g(6, "DASHED") + &g(370, 50))).repeat(2)
        + &line("NOT IN THE TABLE", &(g(6, "HIDDEN") + &g(370, 13)))
        + &line("PLAIN", &g(39, 2.5));
    // 使われない匿名ブロックの中は数えない。
    let block = |name: &str| {
        g(0, "BLOCK") + &g(2, name) + &line("PLAIN", &g(6, "HIDDEN")) + &g(0, "ENDBLK")
    };
    let text = section("TABLES", &tables)
        + &section("BLOCKS", &(block("PART") + &block("*D1")))
        + &section("ENTITIES", &(different + &g(0, "HATCH")))
        + &g(0, "EOF");
    let report = read_ok(&text);
    assert_eq!(
        report.warnings,
        [
            "読み込めない種類の図形は飛ばしました: ハッチング 1 件",
            "見た目の一部は表せません: 図形ごとの線種 5 件、図形ごとの線の太さ 3 件、\
             レイヤの線の太さ 1 件、厚み 1 件",
        ]
    );
    // 形の無いものを先に。見た目だけのものは、数が多くても後ろ。
    assert_eq!(
        lost(&report),
        [
            ("ハッチング", 1),
            ("図形ごとの線種", 5),
            ("図形ごとの線の太さ", 3),
            ("レイヤの線の太さ", 1),
            ("厚み", 1),
        ]
    );
    // 上書きの前に、図形は残ると言えるように、見た目だけのものには印を付ける。
    let looks: Vec<bool> = report.lost.iter().map(|l| l.is_look).collect();
    assert_eq!(looks, [false, true, true, true, true]);
}

/// 256 色の見本。どの番号も、灰色に化けず、`.ymc` と `.dxf` のどちらに保存して開いても変わらない。
#[test]
fn every_color_and_layer_survives_saving() {
    let linetypes = ["CONTINUOUS", "DASHED", "CENTER", "HIDDEN"];
    let number = |n: u8| usize::from(n);
    let tables: String = (1..=u8::MAX)
        .map(|n| {
            // 3 枚に 1 枚を消し、5 枚に 1 枚を凍結する。
            let color = i32::from(n) * if n % 3 == 0 { -1 } else { 1 };
            let props =
                g(62, color) + &g(70, i32::from(n % 5 == 0)) + &g(6, linetypes[number(n) % 4]);
            layer(&format!("L{n}"), &props)
        })
        .collect();
    let shapes: String = (1..=u8::MAX)
        .map(|n| line(&format!("L{n}"), &g(62, n)))
        .collect();
    let read = read_ok(&dxf(&tables, &shapes));
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);

    let looks =
        |doc: &Document| -> Vec<Layer> { doc.layers().iter().map(|(_, l)| l.clone()).collect() };
    let ymc = native::write::write_to_bytes(&read.document);
    let ymc = native::read::read_from_bytes(&ymc).expect("開ける");
    let dxf = read_ok(&write::write_to_string(&read.document).text).document;
    for doc in [&read.document, &ymc, &dxf] {
        assert_eq!(looks(doc), looks(&read.document));
        assert_eq!(colors(doc).len(), 255);
        for (n, color) in (1..=u8::MAX).zip(colors(doc)) {
            let aci = AciColor(n);
            assert_eq!(color, ColorSpec::Aci(aci));
            let id = doc
                .layers()
                .by_name(&format!("L{n}"))
                .expect("レイヤがある");
            let layer = doc.layers().get(id).expect("引ける");
            assert_eq!(layer.color, aci);
            assert_eq!(layer.visible, n % 3 != 0 && n % 5 != 0, "{n}");
            let (r, g, b) = aci.rgb();
            let is_gray = r == g && g == b;
            assert_eq!(is_gray, matches!(n, 7..=9 | 250..), "{n}: {r},{g},{b}");
        }
    }
}

/// 透過と、図形ごとの線種の尺度も持てない。見た目が変わらない指定は数えない。
#[test]
fn transparency_and_linetype_scale_are_counted() {
    let tables = ltype("DASHED", &[1.0, -0.5]) + &layer("0", "") + &layer("D", &g(6, "DASHED"));
    let half = 0x0200_0080;
    let entities = [
        line("0", &g(440, half)),
        // 全く透けない・レイヤに従う・ブロックに従う・読めない値。
        line("0", &g(440, 0x0200_00ff)),
        line("0", &g(440, 0)),
        line("0", &g(440, 0x0100_0000)),
        line("0", &g(440, "x")),
        line("D", &g(48, 2.0)),
        line("0", &(g(6, "DASHED") + &g(48, 0.5))),
        // 元のままの尺度・実線・壊れた値。
        line("D", &g(48, 1.0)),
        line("0", &g(48, 3.0)),
        line("D", &g(48, "NaN")),
    ];
    let report = read_ok(&dxf(&tables, &entities.concat()));
    let expected = [
        ("図形ごとの線種の尺度", 2),
        ("図形ごとの線種", 1),
        ("透過", 1),
    ];
    assert_eq!(lost(&report), expected);
    assert!(report.lost.iter().all(|l| l.is_look), "図形は残る");
    let expected =
        "見た目の一部は表せません: 図形ごとの線種の尺度 2 件、図形ごとの線種 1 件、透過 1 件";
    assert_eq!(report.warnings, [expected]);
}

/// 開いた直後の現在レイヤは、ファイルに書いてあるもの。描いた線が見えないなら、レイヤ 0、見えるレイヤの順。
#[test]
fn the_current_layer_on_open_is_one_that_shows_what_is_drawn() {
    let frozen = g(70, 1);
    let off = g(62, -7);
    let locked = g(70, 4);
    let current = |zero: &str, wall: &str, setting: &str| {
        let tables = layer("0", zero) + &layer("WALL", wall) + &layer("DOOR", "");
        let header = section("HEADER", &(g(9, "$INSUNITS") + &g(70, 4) + setting));
        let mut report = read_ok(&(header + &dxf(&tables, "")));
        assert!(!report.document.is_dirty() && report.document.undo().expect("戻せる").is_none());
        let layers = report.document.layers();
        layers.get(layers.current()).expect("ある").name.clone()
    };
    let wall = g(9, "$CLAYER") + &g(8, "WALL");
    assert_eq!(current("", "", &wall), "WALL");
    let other_case = g(9, "$CLAYER") + &g(8, "Wall");
    assert_eq!(current("", "", &other_case), "WALL", "大文字と小文字の違い");
    assert_eq!(current("", "", ""), "0");
    assert_eq!(current("", "", &(g(9, "$CLAYER") + &g(8, "NOWHERE"))), "0");
    for hidden in [&frozen, &off, &locked] {
        assert_eq!(current("", hidden, &wall), "0");
        assert_eq!(current(hidden, "", &wall), "WALL");
        assert_eq!(current(hidden, hidden, &wall), "DOOR");
    }
    // どのレイヤも見えない。
    let hidden = layer("0", &frozen) + &layer("WALL", &off);
    let report = read_ok(&dxf(&hidden, ""));
    assert_eq!(report.document.layers().current(), cad_core::LayerId::ZERO);
}

/// 図面に見えている図形の、色の番号と線種。ブロックの中の図形も 1 つずつ。
fn shown_looks(doc: &Document) -> Vec<(u8, LineType)> {
    let shapes = doc.entities().iter();
    let parts = shapes
        .flat_map(|(_, e)| shown_parts(e, doc.definitions(), doc.layers(), &doc.frame_limit()));
    let looks = parts.map(|part| (part.look.color.0, part.look.linetype));
    looks.collect()
}

/// ブロックの中の図形は、ほかの CAD と同じ色・線種で見える。縦横の倍率が違って、普通の図形に展開しても同じ。
#[test]
fn contents_of_blocks_look_the_same_when_they_are_expanded() {
    const BYBLOCK: i32 = 0;
    const BYLAYER: i32 = 256;
    let tables = layer("WALL", &(g(62, 1) + &g(6, "DASHED")))
        + &layer("DOOR", &(g(62, 3) + &g(6, "CENTER")))
        + &layer("OFF", &g(62, -4));
    let block = |name: &str, body: &str| g(0, "BLOCK") + &g(2, name) + body + &g(0, "ENDBLK");
    let insert = |name: &str, on: &str, color: i32, scale: &str| {
        g(0, "INSERT") + &g(8, on) + &g(2, name) + &g(62, color) + scale
    };
    let part = line("0", &g(62, BYLAYER))
        + &line("0", &g(62, BYBLOCK))
        + &line("0", &g(62, 6))
        + &line("WALL", &g(62, BYLAYER))
        + &line("WALL", &g(62, 6))
        + &line("OFF", &g(62, 6));
    // 内側と外側を置いたレイヤと色。後ろは、レイヤ 0 の中身のうち、自分の色の無いものの色と線種。
    let cases = [
        (("0", BYLAYER), ("DOOR", BYLAYER), (3, LineType::Center)),
        (("0", BYBLOCK), ("DOOR", BYLAYER), (3, LineType::Center)),
        (("0", BYLAYER), ("DOOR", 5), (5, LineType::Center)),
        (("0", 2), ("DOOR", 5), (2, LineType::Center)),
        (("WALL", BYLAYER), ("DOOR", 5), (1, LineType::Dashed)),
        (("WALL", 2), ("0", BYLAYER), (2, LineType::Dashed)),
    ];
    let stretched = g(41, 2.0);
    for (inner, outer, (color, linetype)) in cases {
        for (scale, outer_scale) in [("", ""), (&*stretched, ""), ("", &*stretched)] {
            let blocks =
                block("PART", &part) + &block("UNIT", &insert("PART", inner.0, inner.1, scale));
            let text = section("TABLES", &tables)
                + &section("BLOCKS", &blocks)
                + &section("ENTITIES", &insert("UNIT", outer.0, outer.1, outer_scale))
                + &g(0, "EOF");
            let report = read_ok(&text);
            let expected = [
                (color, linetype),
                (color, linetype),
                (6, linetype),
                (1, LineType::Dashed),
                (6, LineType::Dashed),
            ];
            let shown = shown_looks(&report.document);
            assert_eq!(
                shown, expected,
                "{inner:?} {outer:?} {scale:?} {outer_scale:?}"
            );
            // どれも正しい色なので、「ブロックに従う色」は知らせない。
            let of_looks = |w: &&String| w.contains("見た目");
            assert_eq!(report.warnings.iter().find(of_looks), None);
        }
    }
}

/// 「ブロックに従う」色を持てないと知らせるのは、違う色になるものだけ。
#[test]
fn only_block_colors_that_come_out_wrong_are_reported() {
    let from_block = g(62, 0);
    let part = line("0", &from_block).repeat(3) + &line("WALL", &from_block);
    let text = section("TABLES", &layer("WALL", &g(62, 1)))
        + &section(
            "BLOCKS",
            &(g(0, "BLOCK") + &g(2, "PART") + &part + &g(0, "ENDBLK")),
        )
        // 図面に直接置いたものは、レイヤ 0 でも、従う相手が無い。
        + &section("ENTITIES", &line("0", &from_block))
        + &g(0, "EOF");
    assert_eq!(
        read_ok(&text).warnings,
        ["見た目の一部は表せません: ブロックに従う色 2 件（レイヤの色にしました）"]
    );
}
