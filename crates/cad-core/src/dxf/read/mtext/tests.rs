use super::*;

const BASE: Format = Format {
    height: 2.0,
    width: 1.0,
    slant: 0.0,
    paint: None,
    align: None,
};

fn parse(raw: &str) -> Plain {
    Plain::parse(raw, BASE)
}

/// 書式の記号は外れ、字を表す記号は字になる。
#[test]
fn codes_are_removed_and_symbols_become_characters() {
    for (raw, expected) in [
        (r"1行目\P2行目\N3行目", "1行目\n2行目\n3行目"),
        (r"{\fArial|b0|i0|c0|p34;太字}と{\H3x;大}", "太字と大"),
        (r"\A1;\C1;\c255;\W0.8;\Q15;\T1.1;\pxqc;字", "字"),
        (r"\L下線\l \O上線\o \K線\k", "下線 上線 線"),
        (r"C:\\dir \{a\}", r"C:\dir {a}"),
        (r"a\~b", "a\u{A0}b"),
        (r"%%c20%%p0.1 45%%d 100%%%", "⌀20±0.1 45° 100%"),
        (r"\U+90E8\U+54C1 \\U+0041", r"部品 \U+0041"),
        ("1.^I項目^Jx^ 2", "1. 項目\nx^2"),
    ] {
        assert_eq!(parse(raw).content, expected, "{raw}");
    }
}

/// 上下に重ねた字は、1 行で読める形にする。
#[test]
fn stacked_text_is_put_on_one_line() {
    for (raw, expected) in [
        (r"\S1/2;", "1/2"),
        (r"3\S1/2;in", "3 1/2in"),
        (r"3 \S1#2;", "3 1/2"),
        (r"10\S+0.1^-0.2;", "10+0.1/-0.2"),
        (r"10\S0^ -0.2;", "10 0/-0.2"),
        (r"m\S2^ ;", "m2"),
        (r"H\S^ 2;O", "H2O"),
        (r"\Sa\/b/c\;d;", "a/b/c;d"),
        (r"\S%%p0.1/\U+90E8;", "±0.1/部"),
        // `;` が無ければ、最後まで。
        (r"\S1/2", "1/2"),
    ] {
        let plain = parse(raw);
        assert_eq!(plain.content, expected, "{raw}");
        assert!(plain.is_mixed);
    }
}

/// 形の崩れた記号でも、読める所まで読む。
#[test]
fn broken_codes_do_not_stop_the_rest() {
    for (raw, expected) in [
        (r"{\H3;閉じない", "閉じない"),
        ("余分}な括弧", "余分な括弧"),
        (r"\H3x字", "字"),
        (r"\Habc", "abc"),
        (r"\fArial 字", "Arial 字"),
        (r"\pxqc 字", "xqc 字"),
        (r"最後\", "最後"),
        (r"\?不明", r"\?不明"),
        (r"\H-1;\H0;\W0;\H1e999;字", "e999;字"),
        (r"\S", ""),
    ] {
        assert_eq!(parse(raw).content, expected, "{raw}");
    }
    let deep = "{".repeat(100_000) + r"\H9;深" + &"}".repeat(100_000) + "後";
    let plain = parse(&deep);
    assert_eq!((&*plain.content, plain.is_mixed), ("深後", true));
}

/// `;` の無い記号が続いても、記号のたびに最後まで探さない。探すと、長さの 2 乗（この文字で 4 兆バイト）になって、
/// このテストが終わらない。
#[test]
fn codes_without_an_end_are_not_searched_again_and_again() {
    let raw = r"\f\p".repeat(1_000_000) + "字";
    assert_eq!(parse(&raw).content, "字");
    // 手前に `;` があっても同じ。
    let raw = r"\fA;\pqc;".to_owned() + &raw;
    let plain = parse(&raw);
    assert_eq!(
        (&*plain.content, plain.format.align),
        ("字", Some(HAlign::Center))
    );
}

/// 書式が変わるたびに、効いている字を数え分ける。区別する上限より後の書式は、数えない。
#[test]
fn letters_are_counted_for_the_format_in_effect() {
    let height = |raw: &str| parse(raw).format.height;
    assert_eq!(height(r"a{\H3;bb}cccc"), 2.0);
    assert_eq!(height(r"a{\H3;bb}c{\H3;dd}"), 3.0);
    assert_eq!(height(r"a{\H9;{\H3;b}cc}d"), 9.0);

    let many: String = (0..MAX_FORMATS + 50)
        .map(|i| format!(r"\W{i}.5;a"))
        .collect();
    let plain = parse(&(many + &"b".repeat(1000) + r"\W0.5;cc"));
    assert_eq!((plain.format.width, plain.is_mixed), (0.5, true));
}

/// 全体で同じ書式ならそれを使い、途中で変わるなら、いちばん広く使われているものにそろえる。
#[test]
fn the_most_used_format_is_kept() {
    let red = ColorSpec::Aci(AciColor(1));
    let color = |plain: &Plain| plain.format.paint.map(|p| p.color);

    let whole = parse(r"\H3.5;\W0.8;\C1;全部");
    assert_eq!((whole.format.height, whole.format.width), (3.5, 0.8));
    assert_eq!((color(&whole), whole.is_mixed), (Some(red), false));
    // 倍率。空白だけに効く書式は、変わったことにしない。
    let relative = parse(r"{\H1.5x;\H2x;大きい}\H9; ");
    assert_eq!((relative.format.height, relative.is_mixed), (6.0, false));

    let mixed = parse(r"{\H1;\C1;小}\Q15;大きい字");
    assert_eq!((mixed.format.height, mixed.format.slant), (2.0, 15.0));
    assert_eq!((color(&mixed), mixed.is_mixed), (None, true));
    // 同じなら、先のもの。
    assert!(parse(r"ab{\C1;cd}").format.paint.is_none());
    // 小さく添えた公差のほうが字の数が多くても、寸法の値の大きさにする。
    assert_eq!(parse(r"100{\H0.6x;±0.1}").format.height, 2.0);
    assert_eq!(parse(r"A{\H0.6x;とても長い説明}").format.height, 1.2);
    // フォントだけの違いは、数えない。線は別に数える。
    let lined = parse(r"{\fA;\L前\l}{\fB;後}");
    assert_eq!((lined.is_mixed, lined.is_lined), (false, true));
}

/// 色は、番号・レイヤに従う・ブロックに従う・1677 万色（青が上の桁）。
#[test]
fn colors_are_read() {
    let paint = |raw: &str| parse(raw).format.paint.expect("色");
    assert_eq!(paint(r"\C3;a").color, ColorSpec::Aci(AciColor(3)));
    assert_eq!(paint(r"\C256;a").color, ColorSpec::ByLayer);
    assert!(paint(r"\C0;a").is_byblock);
    let red = paint(r"\c255;a");
    assert_eq!(
        (red.color, red.is_recolored),
        (ColorSpec::Aci(AciColor(1)), false)
    );
    assert_eq!(paint(r"\c16711680;a").color, ColorSpec::Aci(AciColor(5)));
}
