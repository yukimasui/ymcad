//! 文字（`TEXT`・`ATTRIB`・`ATTDEF`・`MTEXT`）を、文字の図形にする（ADR-0080）。
//!
//! 元の CAD のフォントは使わないので、字の幅は変わる。位置・高さ・向き・行の分かれ方は合わせる。

use std::collections::HashMap;

use super::looks::TextLook;
use super::mtext::Lift;
use super::{curve, deg_to_rad, encoding, mtext, CommonAttrs, Ocs, Pair, Record, Y_AXIS};
use crate::entity::Geometry;
use crate::geom::tolerance::{eq_len, is_zero_len, wrap_signed};
use crate::geom::{Point2, Vec2};
use crate::text::{font, HAlign, Text, TextAlign, VAlign};
use std::f64::consts::{FRAC_PI_2, PI};

/// ここで読む種類。
pub(super) const KINDS: [&str; 4] = ["TEXT", "MTEXT", "ATTRIB", "ATTDEF"];

/// 文字の下端（「g」などの下）が、ベースラインから下がる量。高さに対する倍率。
///
/// フォントで違う（CAD の線のフォントで 0.33、Arial で 0.3）。`DXF` の「下」の揃えは、ここが基準点に来る。
const DESCENDER: f64 = 0.3;

/// 読んだ結果。
pub(super) enum Outcome {
    /// 文字の図形。
    Read(Text),
    /// 見える字が 1 つも無い。元の CAD でも見えないので、欠けたものとしても数えない。
    Blank,
    /// 大きさや位置が決まらない。
    Broken,
}

/// 文字スタイル（`STYLE`）のうち、文字の大きさと形を決めるもの。
#[derive(Clone, Copy)]
pub(super) struct Style {
    /// 決まった高さ。0 は、決まっていない。
    height: f64,
    /// 字の幅の倍率。
    pub width: f64,
    /// 字の傾き（度）。
    pub slant: f64,
}

impl Style {
    /// 何も決めないスタイル。
    pub(super) const PLAIN: Self = Self {
        height: 0.0,
        width: 1.0,
        slant: 0.0,
    };
}

/// 図面の文字スタイル。
#[derive(Default)]
pub(super) struct Styles {
    /// 名前（大文字にそろえたもの）→ スタイル。
    by_name: HashMap<String, Style>,
    /// ハンドル（5）→ スタイル。引き出し線の文字は、名前でなくこちらで指す。
    by_handle: HashMap<String, Style>,
    /// ヘッダに書いてある、文字の高さ（`$TEXTSIZE`）。
    size: f64,
    /// 複数行の文字の、縦の揃え方。
    pub lift: Lift,
}

impl Styles {
    /// 先頭の注釈が `comment` の図面の、まだ 1 つも読んでいないもの。
    pub(super) fn new(comment: &str) -> Self {
        Self {
            lift: Lift::of_writer(comment),
            ..Self::default()
        }
    }

    /// `STYLE` テーブルの 1 レコード。
    pub(super) fn add(&mut self, record: &Record<'_>) {
        let number = |code, otherwise| record.find(code).map_or(otherwise, curve::number);
        let style = Style {
            height: number(40, 0.0),
            width: Some(number(41, 1.0)).filter(|w| *w > 0.0).unwrap_or(1.0),
            slant: number(50, 0.0),
        };
        if let Some(name) = record.find(2) {
            self.by_name.insert(name.value.to_uppercase(), style);
        }
        if let Some(handle) = record.find(5) {
            self.by_handle.insert(handle.value.to_uppercase(), style);
        }
    }

    /// ハンドルで指されたスタイル。
    pub(super) fn by_handle(&self, handle: &str) -> Style {
        let style = self.by_handle.get(&handle.to_uppercase()).copied();
        style.unwrap_or(Style::PLAIN)
    }

    /// ヘッダの変数 1 つ。
    pub(super) fn take_header(&mut self, name: &str, value: Pair<'_>) {
        if name == "$TEXTSIZE" {
            self.size = curve::number(value);
        }
    }

    /// 図形の文字スタイル（7）。
    pub(super) fn of(&self, attrs: &[Pair<'_>]) -> Style {
        let name = attrs.iter().find(|p| p.code == 7);
        let name = name.map_or("STANDARD", |p| p.value);
        let style = self.by_name.get(&name.to_uppercase()).copied();
        style.unwrap_or(Style::PLAIN)
    }

    /// 高さ。図形（`own`）、スタイル、ヘッダの順に、0 でないもの。どこにも無ければ `None`。
    pub(super) fn height(&self, own: f64, style: Style) -> Option<f64> {
        let mut all = [own, style.height, self.size].into_iter();
        all.find(|height| *height > 0.0)
    }
}

/// 図形のうち、`101`（埋め込みの図形）の手前と、その後ろ。
///
/// 複数行の属性と、段組みの `MTEXT` は、後ろに、同じグループコードで別のことを書く。
pub(super) fn split_embedded<'p, 'a>(attrs: &'p [Pair<'a>]) -> (&'p [Pair<'a>], &'p [Pair<'a>]) {
    let at = attrs.iter().position(|p| p.code == 101);
    attrs.split_at(at.unwrap_or(attrs.len()))
}

/// 属性のひな形で、置いた所には出ないものか。`ATTDEF` のうち、定数（70 の 2）だけが、そのまま出る。
pub(super) fn is_template(record: &Record<'_>) -> bool {
    record.kind == "ATTDEF" && record.number(70) & 2 == 0
}

/// 見えない属性か（70 の 1）。
pub(super) fn is_invisible(record: &Record<'_>) -> bool {
    let is_attribute = record.kind == "ATTRIB" || record.kind == "ATTDEF" && !is_template(record);
    is_attribute && record.number(70) & 1 != 0
}

/// `KINDS` の図形 1 つを読む。
pub(super) fn parse(styles: &Styles, record: &Record<'_>, common: &mut CommonAttrs) -> Outcome {
    common.looks.forget_line();
    let (own, embedded) = split_embedded(&record.attrs);
    if record.kind == "MTEXT" {
        return mtext::parse(styles, own, embedded, common);
    }
    if !embedded.is_empty() && !is_template(record) {
        let style = styles.of(own);
        let lines = mtext::parse_embedded(styles, style, embedded, common);
        if !matches!(lines, Outcome::Blank) {
            return lines;
        }
    }
    single(styles, record, own, common)
}

/// 1 行の文字。
fn single(
    styles: &Styles,
    record: &Record<'_>,
    attrs: &[Pair<'_>],
    common: &mut CommonAttrs,
) -> Outcome {
    let find = |code: i32| attrs.iter().find(|p| p.code == code).copied();
    let number = |code: i32, otherwise: f64| find(code).map_or(otherwise, curve::number);
    let choice = |code: i32| find(code).and_then(|p| p.value.parse().ok()).unwrap_or(0);

    // ひな形は、名前（2）が見える。
    let content = find(if is_template(record) { 2 } else { 1 });
    let (content, is_lined) = plain(content.map_or("", |p| p.value));
    if !has_visible(&content) {
        return Outcome::Blank;
    }
    let style = styles.of(attrs);
    let Some(height) = styles.height(number(40, 0.0), style) else {
        return Outcome::Broken;
    };
    let width_factor = match number(41, 1.0) {
        0.0 => 1.0,
        width => width.abs(),
    };
    let first = Point2::new(number(10, 0.0), number(20, 0.0));
    let second = find(11).map(|x| Point2::new(curve::number(x), number(21, 0.0)));
    // 属性では、71 に別の意味（複数行の属性か）もあり、後ろの部分に書く。
    let is_attribute = |p: &&Pair<'_>| p.code == 100 && p.value.starts_with("AcDbAttribute");
    let mut head = attrs.iter().take_while(|p| !is_attribute(p));
    let turned = head
        .find(|p| p.code == 71)
        .and_then(|p| p.value.parse().ok());
    let turned: i32 = turned.unwrap_or(0);
    let (is_backward, is_upside_down) = (turned & 2 != 0, turned & 4 != 0);

    let across = choice(72);
    let up = choice(if record.kind == "TEXT" { 73 } else { 74 });
    let (h, v) = match (across, up) {
        (4, _) => (HAlign::Center, VAlign::Middle),
        (_, 3) => (across_align(across), VAlign::Top),
        (_, 2) => (across_align(across), VAlign::Middle),
        _ => (across_align(across), VAlign::Baseline),
    };
    let mut text = Text::new(first, height, content);
    text.rotation = wrap_signed(deg_to_rad(number(50, 0.0)));
    text.width_factor = width_factor;
    text.align = TextAlign::new(h, v);
    let span = second.map(|second| second - first);
    match (across, second, span) {
        // 2 点の間に収める。
        (3 | 5, Some(second), Some(span)) if !is_zero_len(span.len()) => {
            text.rotation = span.angle();
            let natural: f64 = text.layout().lines.iter().map(|l| l.width).sum();
            // 高さは、元の CAD が書いたままにする。どちらの揃えでも、2 点の間に収めた後の高さが書いてある。
            text.width_factor *= span.len() / natural;
            if is_backward && is_upside_down {
                text.position = second;
                text.rotation = wrap_signed(text.rotation + PI);
            } else if is_upside_down {
                text.align.v = VAlign::Top;
            }
        }
        _ => {
            if let Some(second) = second.filter(|_| (across, up) != (0, 0)) {
                text.position = second;
            }
            if is_backward && is_upside_down {
                text.rotation = wrap_signed(text.rotation + PI);
            } else if is_backward {
                text.align.h = h.swapped();
            } else if is_upside_down {
                text.align.v = match v {
                    VAlign::Top => VAlign::Baseline,
                    VAlign::Middle => VAlign::Middle,
                    VAlign::Baseline => VAlign::Top,
                };
            }
            if (up, across == 4) == (1, false) {
                let raised = Vec2::from_angle(text.rotation).perp() * (DESCENDER * height);
                let is_flipped = is_upside_down && !is_backward;
                text.position += if is_flipped { -raised } else { raised };
            }
        }
    }
    // 裏返した字は、同じ場所に、読める字で出す。
    if is_backward != is_upside_down {
        common.looks.add_text(TextLook::Flipped);
        text = text.upright();
    }
    if !eq_len(number(51, 0.0), 0.0) {
        common.looks.add_text(TextLook::Slanted);
    }
    if is_lined {
        common.looks.add_text(TextLook::Lined);
    }
    Outcome::Read(text)
}

fn across_align(across: i32) -> HAlign {
    match across {
        1 | 4 => HAlign::Center,
        2 => HAlign::Right,
        _ => HAlign::Left,
    }
}

/// 押し出し方向が Z<0 の文字を、ワールドへ移す。元の CAD では裏返しに見えるが、読める字で出す。
pub(super) fn mirrored(text: &Text, common: &mut CommonAttrs) -> Geometry {
    common.looks.add_text(TextLook::Flipped);
    Geometry::Text(text.mirrored(&Y_AXIS).upright())
}

/// 角度（50、度）を、ラジアンにする。
///
/// 度でなくラジアンで書く CAD がある（見本で、一周ちょうどの `6.283185307`）。直角の倍数ちょうどのものだけを
/// ラジアンとみなす。度の値としては、半端すぎて現れない。
pub(super) fn angle(value: f64) -> f64 {
    // 小数点の後ろを 6 桁で書くものまで受ける。
    let is_quarter = |n| (value.abs() - f64::from(n) * FRAC_PI_2).abs() < 1.0 / 1_000_000.0;
    let is_radian = (1..=4).any(is_quarter);
    wrap_signed(if is_radian { value } else { deg_to_rad(value) })
}

/// ワールド座標の点と向きを、押し出し方向が Z<0 なら、その座標系へ移す。後で [`mirrored`] が元へ戻す。
pub(super) fn to_ocs(ocs: Ocs, point: Point2, along: Vec2) -> (Point2, Vec2) {
    if ocs == Ocs::MirrorX {
        (Point2::new(-point.x, point.y), Vec2::new(-along.x, along.y))
    } else {
        (point, along)
    }
}

/// 見える字があるか。
pub(super) fn has_visible(content: &str) -> bool {
    let mut glyphs = content.chars().map(font::glyph);
    glyphs.any(|glyph| glyph.strokes().next().is_some())
}

/// `TEXT` の中身の記号を、文字に直す。線（`%%u` など）を引く指定があったかも返す。
fn plain(raw: &str) -> (String, bool) {
    let mut out = String::with_capacity(raw.len());
    let mut is_lined = false;
    let mut rest = raw;
    while !rest.is_empty() {
        let (c, used) = match symbol(rest) {
            Some(found) => found,
            None if is_line_switch(rest) => {
                is_lined = true;
                (None, 3)
            }
            None => first(rest),
        };
        // 1 行の文字の中の改行とタブは、空白にする。
        out.extend(c.map(|c| if matches!(c, '\n' | '\t') { ' ' } else { c }));
        rest = &rest[used..];
    }
    (out, is_lined)
}

/// 下線・上線・取り消し線の、始まりと終わりの印か。
fn is_line_switch(rest: &str) -> bool {
    let code = rest.strip_prefix("%%").and_then(|rest| rest.chars().next());
    code.is_some_and(|c| matches!(c.to_ascii_lowercase(), 'u' | 'o' | 'k'))
}

/// 先頭の 1 文字と、その長さ。改行とタブのほかの制御文字は、文字にしない。
pub(super) fn first(rest: &str) -> (Option<char>, usize) {
    let c = rest.chars().next();
    let is_kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    (c.filter(is_kept), c.map_or(0, char::len_utf8))
}

/// 先頭が、`TEXT` と `MTEXT` に共通の記号なら、それが表す文字（見えないものなら `None`）と、記号の長さ。
///
/// `\U+XXXX`・`\M+nXXXX`・`%%d` `%%p` `%%c` `%%%` `%%nnn`・`^I`（制御文字）・`^ `（「^」そのもの）。
pub(super) fn symbol(rest: &str) -> Option<(Option<char>, usize)> {
    let kept = |c: char| Some(c).filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    match *rest.as_bytes().first()? {
        b'\\' => encoding::escaped_char(rest).map(|(c, used)| (kept(c), used)),
        b'^' => match rest.as_bytes().get(1)? {
            b' ' => Some((Some('^'), 2)),
            code @ b'@'..=b'_' => Some((kept(char::from(code - b'@')), 2)),
            _ => None,
        },
        b'%' => {
            let code = rest.strip_prefix("%%")?;
            let c = match code.as_bytes().first()?.to_ascii_lowercase() {
                b'd' => '°',
                b'p' => '±',
                b'c' => '⌀',
                b'%' => '%',
                _ => {
                    let digits = code.get(..3)?;
                    let is_number = digits.bytes().all(|b| b.is_ascii_digit());
                    let number = digits.parse().ok().filter(|_| is_number)?;
                    // 127〜129 は、昔の CAD の字の番号。
                    let c = match number {
                        127 => '°',
                        128 => '±',
                        129 => '⌀',
                        _ => char::from_u32(number)?,
                    };
                    return Some((kept(c), 5));
                }
            };
            Some((Some(c), 3))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::tolerance::eq_angle;

    /// 記号は文字になり、形の違うものはそのまま残る。
    #[test]
    fn symbols_become_characters() {
        for (raw, expected) in [
            ("45%%d", "45°"),
            ("%%C20%%P0.1", "⌀20±0.1"),
            ("50%%%", "50%"),
            ("%%065%%176", "A°"),
            ("90%%127%%1281%%12920", "90°±1⌀20"),
            ("%%u下線%%U", "下線"),
            (r"\U+90E8\U+54C1", "部品"),
            (r"\M+182A0", "あ"),
            ("a^Ib^Jc^M", "a b c"),
            ("x^ 2 と x^2", "x^2 と x^2"),
            ("100%% %%z %%12", "100%% %%z %%12"),
            (r"C:\dir\", r"C:\dir\"),
            ("%%", "%%"),
            ("^", "^"),
            ("%%あ", "%%あ"),
        ] {
            let (content, is_lined) = plain(raw);
            assert_eq!(content, expected, "{raw}");
            assert_eq!(is_lined, raw.starts_with("%%u"));
        }
    }

    /// 角度は度。直角の倍数ちょうどのラジアンだけは、ラジアンとみなす。
    #[test]
    fn angles_are_degrees_unless_they_are_exact_radians() {
        assert!(eq_angle(angle(90.0), FRAC_PI_2));
        assert!(eq_angle(angle(-270.0), FRAC_PI_2));
        assert!(eq_angle(angle(6.0), deg_to_rad(6.0)));
        assert!(eq_angle(angle(std::f64::consts::TAU), 0.0));
        // 丸めた値は、そのまま使う。
        // 10 桁に丸めて書いた、直角。
        let rounded = (FRAC_PI_2 * 1e8).round() / 1e8;
        assert!((angle(-rounded) + FRAC_PI_2).abs() < 0.001);
        assert!(eq_angle(angle(1.57), deg_to_rad(1.57)));
    }
}
