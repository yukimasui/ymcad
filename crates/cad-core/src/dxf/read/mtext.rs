//! 書式のある、複数行の文字（`MTEXT`）を読む（ADR-0080）。
//!
//! 中身には、書式の記号（`\H2.5;`・`{…}`）が混ざっている。文字の図形が持てる書式は 1 つなので、途中で変わるものは、
//! いちばん広く使われている書式（字の数と高さの積で比べる）にそろえる。

use super::looks::{self, TextLook};
use super::text::{self, Outcome, Style, Styles};
use super::{curve, encoding, CommonAttrs, Pair};
use crate::geom::tolerance::{eq_len, is_zero_len, wrap_signed};
use crate::geom::{Point2, Vec2};
use crate::layer::{AciColor, ColorSpec};
use crate::text::{font, HAlign, Text, TextAlign, VAlign};

/// 折り返しの幅を、これだけ広げる。
///
/// 元の CAD のフォントとは字の幅が違うので、そのままだと、ぎりぎりで収まっていた字が次の行へ落ちる。
const WRAP_ALLOWANCE: f64 = 1.05;

/// 書式の入れ子は、この深さまで覚える。それより深い所は、外側の書式のまま読む。
const MAX_DEPTH: usize = 1000;

/// 区別する書式の数の上限。それより後の書式は、数えない。
const MAX_FORMATS: usize = 256;

/// 行の数を元の CAD に合わせるのは、この長さまで。何度も組み直すので、長い文字では時間がかかる。
const MAX_FITTED_LENGTH: usize = 20_000;

/// 「中」と「下」の揃えで、文字をどれだけ上げるか。最後の行の字がベースラインから下がる量に対する割合。
///
/// 基準点に来る枠の下端が、字の下端か、ベースラインかで決まり、図面を書いたソフトによって違う（ADR-0080）。
#[derive(Clone, Copy)]
pub(super) struct Lift {
    middle: f64,
    bottom: f64,
}

impl Default for Lift {
    /// AutoCAD と同じ。枠の下端は、字の下端。
    fn default() -> Self {
        Self {
            middle: 0.5,
            bottom: 1.0,
        }
    }
}

impl Lift {
    /// ファイルの先頭の注釈 `comment`（書いたソフトの名前がある）から決める。
    pub(super) fn of_writer(comment: &str) -> Self {
        let (middle, bottom) = if comment.starts_with("dxflib 2.") {
            // LibreCAD 1 と QCAD 2。どちらの揃えも、ベースラインまで。
            (0.0, 0.0)
        } else if comment.starts_with("dxfrw ") {
            // LibreCAD 2。「中」だけ、ベースラインまで。
            (0.0, 1.0)
        } else {
            return Self::default();
        };
        Self { middle, bottom }
    }
}

/// 字の色。
#[derive(Clone, Copy, PartialEq)]
struct Paint {
    color: ColorSpec,
    is_byblock: bool,
    is_recolored: bool,
}

/// 1 文字の書式。
#[derive(Clone, Copy, PartialEq)]
struct Format {
    height: f64,
    width: f64,
    /// 傾き（度）。
    slant: f64,
    /// `None` は、図形の色。
    paint: Option<Paint>,
    /// 段落の揃え。`None` は、図形の揃え。
    align: Option<HAlign>,
}

/// 書式を外した中身。
struct Plain {
    content: String,
    /// いちばん広く使われている書式。
    format: Format,
    /// 途中で書式が変わる。上下に重ねた字も、1 行に並べたので、これに入れる。
    is_mixed: bool,
    /// 線を引いた字がある。
    is_lined: bool,
}

/// 複数行の文字を決めるもの。`MTEXT` と、同じ書き方の、属性・引き出し線の文字。
pub(super) struct Source {
    pub content: String,
    pub position: Point2,
    /// 行の向き。
    pub along: Vec2,
    pub height: f64,
    /// 字の幅の倍率と傾き。
    pub style: Style,
    /// 基準点（71）。1〜9 で、左上から右下へ。
    pub attachment: i32,
    /// 折り返しの幅（41）。0 は折り返さない。
    pub wrap: f64,
    /// 行送りの倍率（44）。
    pub spacing: f64,
    /// 行送りを、字の高さによらず一定にする（73 が 2）。
    pub is_exact: bool,
    /// 元の CAD で組んだときの、文字全体の高さ。書いてあれば、行の数が分かる。
    pub extent: Option<f64>,
    /// 色が、この文字だけのものか。引き出し線では、線や矢印と共通なので、中身の色の指定は使わない。
    pub has_own_color: bool,
    pub lift: Lift,
}

/// 書式を外した中身。寸法の文字のように、見た目は別に決まるものに使う。
pub(super) fn plain(raw: &str) -> String {
    let base = Format {
        height: 1.0,
        width: 1.0,
        slant: 0.0,
        paint: None,
        align: None,
    };
    Plain::parse(raw, base).content
}

/// `MTEXT`。`embedded` には、段組みと、元の CAD で組んだときの大きさがある。
pub(super) fn parse(
    styles: &Styles,
    attrs: &[Pair<'_>],
    embedded: &[Pair<'_>],
    common: &mut CommonAttrs,
) -> Outcome {
    let find = |code: i32| embedded.iter().find(|p| p.code == code).copied();
    let is_in_columns = find(72).is_some_and(|p| p.value.parse().unwrap_or(0) > 1);
    let column = find(44).map(curve::number).filter(|_| is_in_columns);
    let extent = find(43).map(curve::number).filter(|_| !is_in_columns);
    if is_in_columns {
        common.looks.add_text(TextLook::Columns);
    }
    read(styles, styles.of(attrs), attrs, extent, column, common)
}

/// 複数行の属性。`MTEXT` と同じグループコードが、属性の後ろに埋め込まれている。
pub(super) fn parse_embedded(
    styles: &Styles,
    style: Style,
    attrs: &[Pair<'_>],
    common: &mut CommonAttrs,
) -> Outcome {
    let extent = attrs.iter().find(|p| p.code == 43).copied();
    read(
        styles,
        style,
        attrs,
        extent.map(curve::number),
        None,
        common,
    )
}

fn read(
    styles: &Styles,
    style: Style,
    attrs: &[Pair<'_>],
    extent: Option<f64>,
    column: Option<f64>,
    common: &mut CommonAttrs,
) -> Outcome {
    let find = |code: i32| attrs.iter().find(|p| p.code == code).copied();
    let number = |code: i32, otherwise: f64| find(code).map_or(otherwise, curve::number);
    let choice = |code: i32| find(code).and_then(|p| p.value.parse().ok()).unwrap_or(0);
    // 長い中身は、250 字ごとに 3 に分け、最後を 1 に書く。
    let content: String = attrs
        .iter()
        .filter(|p| matches!(p.code, 1 | 3))
        .map(|p| p.value)
        .collect();
    let Some(height) = styles.height(number(40, 0.0), style) else {
        return Outcome::Broken;
    };
    let along = Vec2::new(number(11, 0.0), number(21, 0.0));
    let along = if is_zero_len(along.len()) {
        Vec2::from_angle(text::angle(number(50, 0.0)))
    } else {
        along
    };
    // 1 = 塗る、2 = 画面の色で塗る、16 = 枠。
    if choice(90) & (1 | 2 | 16) != 0 {
        common.looks.add_text(TextLook::Boxed);
    }
    let source = Source {
        content,
        position: Point2::new(number(10, 0.0), number(20, 0.0)),
        along,
        height,
        style,
        attachment: choice(71),
        wrap: column.filter(|w| *w > 0.0).unwrap_or(number(41, 0.0)),
        spacing: number(44, 1.0),
        is_exact: choice(73) == 2,
        extent,
        has_own_color: true,
        lift: styles.lift,
    };
    source.to_text(common)
}

impl Source {
    /// 文字の図形にする。色と、表せない見た目は、`common` に入れる。
    pub(super) fn to_text(&self, common: &mut CommonAttrs) -> Outcome {
        let base = Format {
            height: self.height,
            width: self.style.width,
            slant: self.style.slant,
            paint: None,
            align: None,
        };
        let plain = Plain::parse(&self.content, base);
        if !text::has_visible(&plain.content) {
            return Outcome::Blank;
        }
        let format = plain.format;
        if let Some(paint) = format.paint.filter(|_| self.has_own_color) {
            common.color = paint.color;
            common.looks.is_byblock = paint.is_byblock;
            common.looks.is_recolored = paint.is_recolored;
        }
        for (is_there, look) in [
            (plain.is_mixed, TextLook::Mixed),
            (plain.is_lined, TextLook::Lined),
            (!eq_len(format.slant, 0.0), TextLook::Slanted),
        ] {
            if is_there {
                common.looks.add_text(look);
            }
        }

        let (position, along) = text::to_ocs(common.ocs, self.position, self.along);
        let cell = (self.attachment.clamp(1, 9) - 1) % 9;
        let h =
            [HAlign::Left, HAlign::Center, HAlign::Right][usize::try_from(cell % 3).unwrap_or(0)];
        let v = match cell / 3 {
            0 => VAlign::Top,
            1 => VAlign::Middle,
            _ => VAlign::Baseline,
        };
        let mut text = Text::new(position, format.height, plain.content);
        text.rotation = wrap_signed(along.angle());
        text.align = TextAlign::new(h, v);
        text.width_factor = format.width;
        text.line_spacing = Some(self.spacing).filter(|s| *s > 0.0).unwrap_or(1.0);
        if self.is_exact {
            text.line_spacing *= self.height / format.height;
        }
        if self.wrap > 0.0 {
            text.wrap_width = Some(self.wrap);
            wrap_like_the_original(&mut text, self.extent);
            fit_the_longest_word(&mut text);
        }
        let lift = match v {
            VAlign::Top => 0.0,
            VAlign::Middle => self.lift.middle,
            VAlign::Baseline => self.lift.bottom,
        };
        let lift = lift * drop_below_baseline(&text);
        text.position += Vec2::from_angle(text.rotation).perp() * lift;
        if let Some(align) = format.align.filter(|align| *align != h) {
            // 段落の揃えは、折り返しの幅の中での揃え。基準点を、その側へ動かす。
            let widths = text.layout().lines.into_iter().map(|line| line.width);
            let width = if self.wrap > 0.0 {
                self.wrap
            } else {
                widths.fold(0.0, f64::max)
            };
            let side = |align| match align {
                HAlign::Left => 0.0,
                HAlign::Center => 0.5,
                HAlign::Right => 1.0,
            };
            text.position += Vec2::from_angle(text.rotation) * ((side(align) - side(h)) * width);
            text.align.h = align;
        }
        Outcome::Read(text)
    }
}

/// 最後の行の字が、ベースラインから下がる量。「g」や「(」があれば高さの 2〜3 割、大文字と数字だけなら 0。
fn drop_below_baseline(text: &Text) -> f64 {
    let layout = text.layout();
    let last = layout.lines.last().map_or("", |line| line.text);
    let strokes = last.chars().flat_map(|c| font::glyph(c).strokes());
    let lowest = strokes.flat_map(|stroke| stroke.points()).map(|p| p.y);
    -lowest.fold(0.0, f64::min) * text.height
}

/// 折り返しの幅を、いちばん長い単語の幅まで広げる。元の CAD は単語の途中で行を分けず、はみ出させる
/// （ymcad の組版は、入らない単語を途中で分ける）。
fn fit_the_longest_word(text: &mut Text) {
    let is_joined = |c: char| c.is_ascii_graphic() || c.is_alphabetic() && u32::from(c) < 0x2E80;
    let words = text.content.split(|c| !is_joined(c));
    let Some(longest) = words.max_by_key(|word| word.len()).map(str::to_owned) else {
        return;
    };
    let word = Text {
        content: longest,
        wrap_width: None,
        ..text.clone()
    };
    let width = word.layout().lines.first().map_or(0.0, |line| line.width);
    text.wrap_width = text.wrap_width.map(|wrap| wrap.max(width));
}

/// 行の分かれ方を、元の CAD に寄せる。`extent` は、元の CAD で組んだときの、文字全体の高さ。
fn wrap_like_the_original(text: &mut Text, extent: Option<f64>) {
    let Some(wrap) = text.wrap_width else {
        return;
    };
    let lines =
        |text: &Text| f64::from(u32::try_from(text.layout().lines.len()).unwrap_or(u32::MAX));
    let extent = extent.filter(|_| text.content.len() <= MAX_FITTED_LENGTH);
    // 高さは、1 行目の字の高さと、行送りの合計。字の下に出る部分（行送りの 2 割まで）が足されることもある。
    let wanted = extent.map(|extent| ((extent - text.height) / text.line_pitch()).round() + 1.0);
    if let Some(wanted) = wanted.filter(|wanted| *wanted >= 1.0) {
        let (mut narrow, mut wide) = (wrap / 2.0, wrap * 2.0);
        let mut width = wrap;
        for _ in 0..12 {
            text.wrap_width = Some(width);
            let now = lines(text);
            if eq_len(now, wanted) {
                return;
            }
            if now > wanted {
                narrow = width;
            } else {
                wide = width;
            }
            width = f64::midpoint(narrow, wide);
        }
    }
    text.wrap_width = Some(wrap * WRAP_ALLOWANCE);
}

impl Plain {
    fn parse(raw: &str, base: Format) -> Self {
        let mut parser = Parser {
            out: String::with_capacity(raw.len()),
            now: base,
            outer: Vec::new(),
            skipped: 0,
            formats: vec![(base, 0)],
            now_at: None,
            has_no_semicolon: false,
            is_stacked: false,
            is_lined: false,
        };
        parser.run(raw);
        let formats = &parser.formats;
        let used = formats.iter().filter(|(_, count)| *count > 0).count();
        // 同じなら、先に出てきたほう。
        let area = |(format, count): &(Format, usize)| {
            f64::from(u32::try_from(*count).unwrap_or(u32::MAX)) * format.height
        };
        let most = formats
            .iter()
            .rev()
            .max_by(|a, b| area(a).total_cmp(&area(b)));
        Self {
            format: most.map_or(base, |(format, _)| *format),
            is_mixed: used > 1 || parser.is_stacked,
            is_lined: parser.is_lined,
            content: parser.out,
        }
    }
}

struct Parser {
    out: String,
    now: Format,
    /// 外側の `{` の手前の書式。
    outer: Vec<Format>,
    /// [`MAX_DEPTH`] を超えたので、覚えなかった `{` の数。
    skipped: usize,
    /// 出てきた書式と、それが効いている字の数。
    formats: Vec<(Format, usize)>,
    /// `now` の、`formats` での番号。`None` は、まだ探していない。1 字ごとに探すと、書式の多い文字で遅い。
    now_at: Option<usize>,
    /// この先に `;` が無い。記号のたびに最後まで探すと、長さの 2 乗の時間がかかる。
    has_no_semicolon: bool,
    is_stacked: bool,
    is_lined: bool,
}

impl Parser {
    /// 読める所まで読む。形の崩れた記号（`;` の無い `\H`・閉じていない `{`・最後の `\`）では止まらない。
    fn run(&mut self, raw: &str) {
        let mut rest = raw;
        while !rest.is_empty() {
            if let Some((c, used)) = text::symbol(rest) {
                self.put(c);
                rest = &rest[used..];
                continue;
            }
            let (c, used) = text::first(rest);
            rest = &rest[used..];
            match c {
                Some('\\') => rest = self.command(rest),
                Some('{') if self.outer.len() < MAX_DEPTH => self.outer.push(self.now),
                Some('{') => self.skipped += 1,
                Some('}') if self.skipped > 0 => self.skipped -= 1,
                Some('}') => self.change(|now, outer| *now = outer.pop().unwrap_or(*now)),
                _ => self.put(c),
            }
        }
    }

    fn put(&mut self, c: Option<char>) {
        let Some(c) = c else {
            return;
        };
        self.out.push(if c == '\t' { ' ' } else { c });
        if c.is_whitespace() {
            return;
        }
        let at = self.now_at.unwrap_or_else(|| {
            let known = self.formats.iter().position(|(f, _)| *f == self.now);
            known.unwrap_or(self.formats.len())
        });
        self.now_at = Some(at);
        if at == self.formats.len() && at < MAX_FORMATS {
            self.formats.push((self.now, 0));
        }
        // 上限の後の書式は、数えない。
        if let Some((_, count)) = self.formats.get_mut(at) {
            *count += 1;
        }
    }

    /// 書式（1 つ目）を変える。2 つ目は、外側の書式。
    fn change(&mut self, change: impl FnOnce(&mut Format, &mut Vec<Format>)) {
        change(&mut self.now, &mut self.outer);
        self.now_at = None;
    }

    /// 次の `;` の手前と後ろ。
    fn split_at_semicolon<'a>(&mut self, rest: &'a str) -> Option<(&'a str, &'a str)> {
        if self.has_no_semicolon {
            return None;
        }
        let found = rest.split_once(';');
        self.has_no_semicolon = found.is_none();
        found
    }

    /// `\` の後ろを読み、その残りを返す。
    fn command<'a>(&mut self, rest: &'a str) -> &'a str {
        let mut chars = rest.chars();
        let Some(command) = chars.next() else {
            return "";
        };
        let after = chars.as_str();
        match command {
            // 改行・次の段・寸法線の下側。
            'P' | 'N' | 'X' => self.put(Some('\n')),
            '~' => self.put(Some('\u{A0}')),
            'L' | 'O' | 'K' => self.is_lined = true,
            'l' | 'o' | 'k' => {}
            'S' => return self.stack(after),
            // フォント。`;` が無ければ、どこまでが名前か分からない。
            'f' | 'F' => {
                return self
                    .split_at_semicolon(after)
                    .map_or(after, |(_, rest)| rest)
            }
            'p' => return self.paragraph(after),
            'H' | 'W' | 'Q' | 'T' | 'A' | 'C' | 'c' => {
                let (value, is_relative, rest) = value(after);
                if let Some(value) = value {
                    self.set(command, value, is_relative);
                }
                return rest;
            }
            // 知らないもの。`\\`・`\{`・`\}` は、記号そのもの。
            c => {
                if !matches!(c, '\\' | '{' | '}') {
                    self.put(Some('\\'));
                }
                self.put(Some(c));
            }
        }
        after
    }

    /// 値のある書式。
    fn set(&mut self, command: char, value: f64, is_relative: bool) {
        let scaled = |now: f64| if is_relative { now * value } else { value };
        let is_size = |v: &f64| v.is_finite() && *v > 0.0;
        self.change(|now, _| match command {
            'H' => {
                now.height = Some(scaled(now.height))
                    .filter(is_size)
                    .unwrap_or(now.height);
            }
            'W' => now.width = Some(scaled(now.width)).filter(is_size).unwrap_or(now.width),
            'Q' => now.slant = value,
            'C' | 'c' => now.paint = paint(command, value).or(now.paint),
            // 字の間隔（`\T`）と、行の中の縦の位置（`\A`）は、持つ所が無く、見た目もほとんど変わらない。
            _ => {}
        });
    }

    /// 上下に重ねた字（`\S1/2;`）。1 行に並べる。
    ///
    /// 公差（`+0.1^-0.2`）も分数も、`/` でつなげば読める。前が数字なら、`3 1/2` のように間を空ける
    /// （空けないと `31/2` になる）。
    fn stack<'a>(&mut self, rest: &'a str) -> &'a str {
        let mut parts = [String::new(), String::new()];
        let mut at = 0;
        let mut left = rest;
        while !left.is_empty() {
            let bytes = left.as_bytes();
            let mut escaped = left.strip_prefix('\\').unwrap_or("").chars();
            let (c, used) = match bytes[0] {
                b';' => {
                    left = &left[1..];
                    break;
                }
                b'/' | b'#' | b'^' if at == 0 => {
                    at = 1;
                    (None, 1)
                }
                b'\\' if encoding::escaped_char(left).is_none() => {
                    let c = escaped.next();
                    (c, 1 + c.map_or(0, char::len_utf8))
                }
                b'^' => text::first(left),
                _ => text::symbol(left).unwrap_or_else(|| text::first(left)),
            };
            parts[at].extend(c);
            left = &left[used..];
        }
        let [upper, lower] = parts.each_ref().map(|part| part.trim());
        let ends_with_digit = self.out.ends_with(|c: char| c.is_ascii_digit());
        if ends_with_digit && !lower.is_empty() && upper.starts_with(|c: char| c.is_ascii_digit()) {
            self.put(Some(' '));
        }
        let slash = if upper.is_empty() || lower.is_empty() {
            ""
        } else {
            "/"
        };
        for c in [upper, slash, lower].into_iter().flat_map(str::chars) {
            self.put(Some(c));
        }
        self.is_stacked = true;
        left
    }

    /// 段落の書式（`\pxi-3,l4,qc;`）。使うのは揃え（`q`）だけ。
    fn paragraph<'a>(&mut self, rest: &'a str) -> &'a str {
        let Some((settings, after)) = self.split_at_semicolon(rest) else {
            return rest;
        };
        let mut settings = settings
            .split(',')
            .map(|s| s.trim().trim_start_matches('x'));
        if let Some(align) = settings.find_map(|s| s.strip_prefix('q')) {
            let align = match align.chars().next() {
                Some('c') => Some(HAlign::Center),
                Some('r') => Some(HAlign::Right),
                Some('l' | 'j' | 'd') => Some(HAlign::Left),
                _ => None,
            };
            self.change(|now, _| now.align = align);
        }
        after
    }
}

/// 先頭の数と、後ろに倍率の印 `x` があるかと、終わりの `;` の後ろ。`;` は無くてもよい。
fn value(rest: &str) -> (Option<f64>, bool, &str) {
    let is_part = |c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-');
    let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
    let (number, after) = rest.split_at(end);
    let unmarked = after.strip_prefix(['x', 'X']);
    let after = unmarked.unwrap_or(after);
    let value = number.parse().ok();
    (
        value,
        unmarked.is_some(),
        after.strip_prefix(';').unwrap_or(after),
    )
}

/// 色の番号（`\C`）か、1677 万色（`\c`。青が上の桁）。
fn paint(command: char, value: f64) -> Option<Paint> {
    // 数として読んだものを、整数に戻す。
    let number: u32 = format!("{value:.0}").parse().ok()?;
    let (color, is_recolored) = if command == 'C' {
        let aci = u8::try_from(number).ok().filter(|aci| *aci > 0);
        (
            aci.map_or(ColorSpec::ByLayer, |aci| ColorSpec::Aci(AciColor(aci))),
            false,
        )
    } else {
        let [_, blue, green, red] = number.to_be_bytes();
        let rgb = u32::from_be_bytes([0, red, green, blue]);
        let (color, is_recolored) = looks::true_color(&rgb.to_string())?;
        (ColorSpec::Aci(color), is_recolored)
    };
    Some(Paint {
        color,
        is_byblock: command == 'C' && number == 0,
        is_recolored,
    })
}

#[cfg(test)]
mod tests;
