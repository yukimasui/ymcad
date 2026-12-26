//! 数値を打つ所での計算（`1200-45*2`・`100/3`。Issue #135、ADR-0073）。
//!
//! 「打った文字 → 数値」の入口はここ 1 つ（[`read`]）。計算そのものはパラメータの式と同じ
//! [`cad_core::expr`] で、角度は度、`NaN` と無限大は作らない（ADR-0031）。
//!
//! - **ただの数値は式の計算を通さない。** 今までどおり Rust の `f64` として読む。最後の桁まで変わらない
//! - 名前や式そのものを打つ段階（`Tool::wants_raw_text`）では使わない。`1/2` という名前も付けられる

use cad_core::expr;

use super::coord::{self, CoordInput};
use crate::properties::fmt_short;

/// 式の長さの上限 [文字]。長い貼り付けで、入れ子の括弧がスタックを溢れさせないように。
const MAX_CHARS: usize = 200;

/// 打った文字の読み方。
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    /// ただの数値。
    Number(f64),
    /// 式を計算した値。
    Calculated(f64),
    /// 式の途中（`1200-`・`(1+2`）。中身は、そのまま確定したときの断り。
    Unfinished(String),
    /// 計算できない（0 で割る・知らない名前）。中身は理由。
    Broken(String),
    /// 数値でも式でもない（コマンド・オプション・座標・`-` だけ）。
    Other,
}

/// 式の字句。式かどうかを見分けるためだけのもの（計算は [`expr`] が読み直す）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece<'a> {
    Number,
    Word(&'a str),
    /// `+` `-`
    Sign,
    /// `*` `/`
    Factor,
    Open,
    Close,
    Comma,
}

/// 打った文字を数値か式として読む。全角でもよい。変換中の文字に使わないこと（ADR-0002）。
#[must_use]
pub fn read(text: &str) -> Typed {
    let normalized = normalize(text);
    let t = normalized.trim();
    if let Some(n) = coord::parse_number(t) {
        return Typed::Number(n);
    }
    // 式の文法には、前に付ける `+` が無い。ただの数値の `+5` と同じに読めるように落とす。
    let t = t.trim_start_matches('+').trim_start();
    let Some(pieces) = split(t).filter(|p| is_expression(p)) else {
        return Typed::Other;
    };
    if t.chars().count() > MAX_CHARS {
        return Typed::Broken(format!("式が長すぎます（{MAX_CHARS} 文字まで）"));
    }
    let unfinished = || Typed::Unfinished(format!("式が途中です: 「{t}」"));
    for (i, piece) in pieces.iter().enumerate() {
        let Piece::Word(word) = piece else { continue };
        let name = word.to_lowercase();
        let is_last = i + 1 == pieces.len();
        if is_last && expr::function_names().any(|f| f.starts_with(&name)) {
            return unfinished();
        }
        if !expr::function_names().any(|f| f == name) {
            return Typed::Broken(format!(
                "「{word}」は使えません（使えるのは + - * / ( ) と sqrt・sin・cos など）"
            ));
        }
    }
    let count = |wanted| pieces.iter().filter(|p| **p == wanted).count();
    let ends_open = matches!(
        pieces.last(),
        Some(Piece::Sign | Piece::Factor | Piece::Comma)
    );
    if ends_open || count(Piece::Open) > count(Piece::Close) {
        return unfinished();
    }
    // 関数の名前は小文字だけ。CapsLock のままでも通す。
    let value = match expr::parse(&t.to_lowercase()) {
        Ok(e) => expr::eval(&e, &expr::Env::new()).map_err(|e| e.to_string()),
        Err(e) => Err(format!("式として読めません: {e}")),
    };
    match value.map(|v| v.as_number()) {
        Ok(Some(n)) if n.is_finite() => Typed::Calculated(n),
        Ok(_) => Typed::Broken("計算の結果が数値になりません".to_owned()),
        Err(why) => Typed::Broken(why),
    }
}

/// 数値か、計算した値。どちらでもなければ `None`。
#[must_use]
pub fn number(text: &str) -> Option<f64> {
    match read(text) {
        Typed::Number(n) | Typed::Calculated(n) => Some(n),
        Typed::Unfinished(_) | Typed::Broken(_) | Typed::Other => None,
    }
}

/// 打った文字が計算を含むなら、その答え（`1110`・`33.3333,100`）か、計算できない理由。
///
/// 計算を含まなければ `None`（ただの数値・座標・コマンド・オプション）。
#[must_use]
pub fn answer(text: &str) -> Option<Result<String, String>> {
    match read_coord(text) {
        Ok(Some((c, true))) => return Some(Ok(describe(c))),
        Ok(Some((_, false))) => return None,
        Err(why) => return Some(Err(why)),
        Ok(None) => {}
    }
    match read(text) {
        Typed::Calculated(n) => Some(Ok(fmt_short(n))),
        Typed::Unfinished(why) | Typed::Broken(why) => Some(Err(why)),
        Typed::Number(_) | Typed::Other => None,
    }
}

/// 座標として読む。2 つの値のどちらも式でよい。座標の形でなければ `Ok(None)`。
///
/// 2 つ目は、計算を含んでいたか。[`coord::parse`] は、名前を打つ段階が「座標は名前にできません」と
/// 断るのに使うので、式を通さないまま残している（`梁1/2,3` のような名前を断らないように）。
///
/// # Errors
///
/// 座標の形で、どちらかの値が計算できなければ、その理由。
pub fn read_coord(text: &str) -> Result<Option<(CoordInput, bool)>, String> {
    let mut calculated = false;
    let mut trouble = None;
    let c = coord::parse_with(text, &mut |s| match read(s) {
        Typed::Number(n) => Some(n),
        Typed::Calculated(n) => {
            calculated = true;
            Some(n)
        }
        Typed::Unfinished(why) | Typed::Broken(why) => {
            trouble = Some(why);
            None
        }
        Typed::Other => None,
    });
    match trouble {
        Some(why) => Err(why),
        None => Ok(c.map(|c| (c, calculated))),
    }
}

/// 座標を、打つときと同じ書き方にする。
fn describe(c: CoordInput) -> String {
    let pair = |x, y| format!("{},{}", fmt_short(x), fmt_short(y));
    match c {
        CoordInput::Absolute(p) => pair(p.x, p.y),
        CoordInput::Relative(v) => format!("@{}", pair(v.x, v.y)),
        CoordInput::RelativePolar { length, angle } => {
            let degrees = fmt_short(angle.to_degrees());
            format!("@{}<{degrees}", fmt_short(length))
        }
    }
}

/// 半角へ畳む。かな入力のまま `/` を打つと出る `・` と、`×` `÷` も演算子にする。
#[must_use]
pub fn normalize(text: &str) -> String {
    let operator = |c| match c {
        '×' => '*',
        '÷' | '・' => '/',
        other => other,
    };
    coord::normalize_ascii(text).chars().map(operator).collect()
}

/// 字句に分ける。式に使えない文字があれば `None`。
fn split(t: &str) -> Option<Vec<Piece<'_>>> {
    let is_digit = |c: char| c.is_ascii_digit() || c == '.';
    let mut pieces = Vec::new();
    let mut rest = t;
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        if is_digit(c) {
            len = rest.find(|c| !is_digit(c)).unwrap_or(rest.len());
            len += exponent_len(&rest[len..]);
            pieces.push(Piece::Number);
        } else if c.is_alphabetic() || c == '_' {
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            pieces.push(Piece::Word(&rest[..len]));
        } else if !c.is_whitespace() {
            pieces.push(match c {
                '+' | '-' => Piece::Sign,
                '*' | '/' => Piece::Factor,
                '(' => Piece::Open,
                ')' => Piece::Close,
                ',' => Piece::Comma,
                _ => return None,
            });
        }
        rest = &rest[len..];
    }
    Some(pieces)
}

/// 数字のすぐ後ろに続く指数（`e3`・`e-3`・打ちかけの `e-`）の長さ。
fn exponent_len(after: &str) -> usize {
    let Some(power) = after.strip_prefix(['e', 'E']) else {
        return 0;
    };
    let digits = power.strip_prefix(['+', '-']).unwrap_or(power);
    let end = digits.find(|c: char| !c.is_ascii_digit());
    let count = end.unwrap_or(digits.len());
    if count == 0 && digits.len() == power.len() {
        return 0;
    }
    after.len() - digits.len() + count
}

/// 式とみなすか。`2P`・`.5X`・`C`・`sin` のようなオプションや名前、`-` だけの打ちかけは式ではない。
fn is_expression(pieces: &[Piece<'_>]) -> bool {
    let signs = pieces.iter().take_while(|p| **p == Piece::Sign).count();
    let body = &pieces[signs..];
    let has = |wanted: Piece<'_>| body.contains(&wanted);
    let strong = has(Piece::Factor) || has(Piece::Open) || has(Piece::Close);
    let has_words = body.iter().any(|p| matches!(p, Piece::Word(_)));
    let calculates = if has_words {
        // `A-1` のような名前と見分ける。
        strong || (body.first() == Some(&Piece::Number) && has(Piece::Sign))
    } else {
        strong || has(Piece::Sign)
    };
    calculates && (has(Piece::Number) || has(Piece::Open)) && !has_bare_comma(body)
}

/// 括弧の外に `,` があるか（座標の書き方）。
fn has_bare_comma(pieces: &[Piece<'_>]) -> bool {
    let mut depth = 0_usize;
    pieces.iter().any(|p| {
        match p {
            Piece::Open => depth += 1,
            Piece::Close => depth = depth.saturating_sub(1),
            _ => {}
        }
        *p == Piece::Comma && depth == 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::COMMANDS;

    fn calculated(text: &str) -> f64 {
        match read(text) {
            Typed::Calculated(n) => n,
            other => panic!("{text}: {other:?}"),
        }
    }

    /// ただの数値は、今までの読み取りとビットまで同じ。
    #[test]
    fn plain_numbers_are_read_as_before() {
        for text in [
            "0",
            "-0",
            "1",
            "+5",
            "-3",
            "42",
            "100",
            "1200",
            "12.5",
            ".5",
            "5.",
            "-.5",
            "0.1",
            "0.2",
            "0.3",
            "33.3333",
            "1e3",
            "1E3",
            "１ｅ－３",
            "2.5e+2",
            "123456789",
            "1000000.000001",
            "3.141592653589793",
            " 7 ",
            "１２．５",
            "－７",
            "ー７",
            "0.0000001",
            "9007199254740993",
            "1e300",
        ] {
            let old = coord::parse_number(text).expect(text);
            match read(text) {
                Typed::Number(n) => assert_eq!(n.to_bits(), old.to_bits(), "{text}"),
                other => panic!("{text}: {other:?}"),
            }
            assert_eq!(answer(text), None, "{text}");
        }
    }

    #[test]
    fn expressions_are_calculated() {
        for (text, expected) in [
            ("1200-45*2", 1110.0),
            ("100/3", 100.0 / 3.0),
            ("(1+2)*3", 9.0),
            ("5-3", 2.0),
            ("+5*2", 10.0),
            ("-5*2", -10.0),
            ("10*-2", -20.0),
            ("sqrt(16)*50", 200.0),
            ("SQRT(16)", 4.0),
            ("max(1,2)+1", 3.0),
            ("2*atan2(1,0)", 180.0),
            ("1e3*2", 2000.0),
            (" 1 + 2 ", 3.0),
            ("１２００－４５＊２", 1110.0),
            ("（１＋２）／２", 1.5),
            ("１００・４", 25.0),
            ("3×4÷2", 6.0),
        ] {
            assert_eq!(calculated(text).to_bits(), f64::to_bits(expected), "{text}");
        }
    }

    #[test]
    fn unfinished_expressions_wait_for_the_rest() {
        for text in [
            "1200-", "100/", "(1+2", "(", "2*(3+", "50*s", "50*sqrt", "sqrt(", "sqrt(2", "max(1,",
        ] {
            assert!(matches!(read(text), Typed::Unfinished(_)), "{text}");
        }
        let why = Typed::Unfinished("式が途中です: 「(1+2」".to_owned());
        assert_eq!(read("（１＋２"), why);
    }

    #[test]
    fn broken_expressions_say_why() {
        for (text, why) in [
            ("1/0", "0 で割れません"),
            ("sqrt(-1)", "sqrt に負の値は渡せません"),
            ("100*x", "「x」は使えません"),
            ("100*foo(2)", "「foo」は使えません"),
            ("100mm/2", "「mm」は使えません"),
            ("if(1)", "「if」は使えません"),
            ("max(1)", "max は引数が 2 個です"),
            ("1+2)", "式として読めません"),
            ("(100,50)", "式として読めません"),
            ("1.2.3*2", "式として読めません"),
            ("1e300*1e300", "結果が数値になりません"),
        ] {
            match read(text) {
                Typed::Broken(reason) => assert!(reason.contains(why), "{text}: {reason}"),
                other => panic!("{text}: {other:?}"),
            }
        }
        let deep = "(".repeat(100_000);
        assert!(matches!(read(&deep), Typed::Broken(_)));
    }

    /// コマンド・オプション・名前・打ちかけの数値は、式に化けない。
    #[test]
    fn words_are_not_expressions() {
        let names = COMMANDS.iter().map(|c| c.name);
        let aliases = COMMANDS.iter().flat_map(|c| c.aliases.iter().copied());
        let others = [
            "",
            " ",
            "-",
            "+",
            ".",
            "*",
            "/",
            "2P",
            "3P",
            "2X",
            ".5X",
            "0.5XP",
            "sin",
            "sqrt",
            "abc",
            "A-1",
            "1e",
            "1e-",
            "1.2.3",
            "--5",
            "1:50",
            "100,50",
            "@10",
            "@10<45",
            "100<45",
            "inf",
            "nan",
            "1e400",
            "データー",
            "45°",
        ];
        for text in names.chain(aliases).chain(others) {
            assert_eq!(read(text), Typed::Other, "{text:?}");
        }
    }

    #[test]
    fn both_values_of_a_coordinate_can_be_expressions() {
        for (text, expected) in [
            ("100/3,50*2", "33.3333,100"),
            ("max(1,2),5", "2,5"),
            ("5,max(1,2)", "5,2"),
            ("@1200-45*2,0", "@1110,0"),
            ("@50<360/7", "@50<51.4286"),
            ("＠（１＋２）＊２＜９０／２", "@6<45"),
        ] {
            assert_eq!(answer(text), Some(Ok(expected.to_owned())), "{text}");
        }
        for text in ["100,50", "@10<45", "100/3<45", "1,2,3", "1/2,foo", "abc"] {
            assert_eq!(answer(text), None, "{text}");
        }
        let refused = |text: &str| answer(text).expect(text).expect_err(text);
        assert!(refused("1/0,5").contains("0 で割れません"));
        assert!(refused("5,(1+2").contains("式が途中です: 「(1+2」"));
        assert!(refused("(1,2").contains("式が途中です"));
    }

    /// 座標の値がただの数値なら、式を通さない読み方と同じ。
    #[test]
    fn plain_coordinates_are_read_as_before() {
        for text in [
            "100,50",
            "-12.5, 0.25",
            "@1e3,-5",
            "@100<45",
            "１，２",
            "",
            "@",
            "@5",
            "1,",
        ] {
            let read = read_coord(text).expect(text);
            assert_eq!(read, coord::parse(text).map(|c| (c, false)), "{text}");
        }
    }
}
