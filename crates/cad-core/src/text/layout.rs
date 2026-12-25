//! 文字の組版。行に分けて、行ごとの位置と幅を決める。
//!
//! 座標は**文字の座標系**（原点が揃えの基準点、`x` が行の向き、`y` が字の上向き、長さは図面の単位）。
//! 図面の座標へは [`Text::to_model`] で移す。

use super::font;
use super::{HAlign, Text, VAlign};
use crate::geom::tolerance::gt_len;
use crate::geom::Point2;

/// 行の先頭に来てはいけない文字。前の行の最後の字と一緒に、次の行へ送る。
const NOT_AT_START: &str = "、。，．・：；？！）］｝」』】〕〉》’”ゝゞ々ー\
    ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ,.:;?!)]}%°℃…‥";

/// 行の最後に来てはいけない文字。次の行の先頭へ送る。
const NOT_AT_END: &str = "（［｛「『【〔〈《‘“([{";

/// 文字を行に分けた結果。
#[derive(Clone, Debug, PartialEq)]
pub struct Layout<'a> {
    /// 行。上から順。中身が空でも 1 行ある。
    pub lines: Vec<TextLine<'a>>,
}

/// 1 行。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLine<'a> {
    /// 行の中身。折り返した所の空白は入らない。
    pub text: &'a str,
    /// ベースラインの左端（文字の座標系）。
    pub origin: Point2,
    /// 字送りの幅の合計。
    pub width: f64,
}

impl<'a> Layout<'a> {
    /// `text` を組む。
    pub(super) fn of(text: &'a Text) -> Self {
        // 1 em ではなく「大文字の高さ = 1」の字送りを、図面の長さに直す倍率。
        let scale = text.height * text.width_factor;
        let limit = text.wrap_width.map(|w| w / scale);
        let mut lines = Vec::new();
        for paragraph in text.content.split('\n') {
            break_lines(paragraph, limit, |line, width| {
                let width = width * scale;
                let x = match text.align.h {
                    HAlign::Left => 0.0,
                    HAlign::Center => -0.5 * width,
                    HAlign::Right => -width,
                };
                lines.push(TextLine {
                    text: line,
                    origin: Point2::new(x, 0.0),
                    width,
                });
            });
        }

        // 上から数えて `i` 行目のベースラインを、最後の行のベースラインから測る。
        let pitch = text.line_pitch();
        let (below, mut above) = (vertical_offset(text, lines.len()), lines.len());
        for line in &mut lines {
            above -= 1;
            line.origin.y = below + as_f64(above) * pitch;
        }
        Self { lines }
    }

    /// いちばん長い行の幅。
    #[must_use]
    pub fn width(&self) -> f64 {
        self.lines.iter().map(|l| l.width).fold(0.0, f64::max)
    }
}

/// 揃えの基準点から見た、最後の行のベースラインの高さ。
fn vertical_offset(text: &Text, lines: usize) -> f64 {
    // 最初の行の大文字の上端から、最後の行のベースラインまで。
    let block = text.height + as_f64(lines - 1) * text.line_pitch();
    match text.align.v {
        VAlign::Top => -block,
        VAlign::Middle => -0.5 * block,
        VAlign::Baseline => 0.0,
    }
}

/// 行の数を `f64` にする。
#[allow(clippy::cast_precision_loss)]
fn as_f64(lines: usize) -> f64 {
    lines as f64
}

/// 改行を含まない `text` を、幅 `limit` に収まるように分けて、行と幅を順に `emit` へ渡す。
///
/// 幅の単位は「大文字の高さ = 1」。欧文は単語の切れ目、和文は 1 文字ごとに分けられる。どこでも
/// 分けられない長い単語は、幅を超えた所で切る。1 文字も入らない幅でも、1 行に 1 文字は置く。
fn break_lines<'a>(text: &'a str, limit: Option<f64>, mut emit: impl FnMut(&'a str, f64)) {
    /// 行を分けられる所。
    #[derive(Clone, Copy)]
    struct Break {
        /// この行の終わり（空白を除いた後）と、そこまでの幅。
        end: usize,
        end_width: f64,
        /// 次の行の始まりと、そこまでの幅。
        next: usize,
        next_width: f64,
    }

    let mut start = 0;
    let mut width = 0.0;
    let mut last_break: Option<Break> = None;
    // 空白でない最後の文字の終わりと、そこまでの幅。行を分けたら、行はここで終わる。
    let mut solid = (0, 0.0);
    let mut before: Option<char> = None;
    for (at, c) in text.char_indices() {
        let advance = font::glyph(c).advance();
        if let Some(limit) = limit {
            if solid.0 > start && before.is_some_and(|b| can_break(b, c)) {
                last_break = Some(Break {
                    end: solid.0,
                    end_width: solid.1,
                    next: at,
                    next_width: width,
                });
            }
            // 空白は行の終わりにはみ出してよい（次の行の先頭には出さない）。
            while !is_space(c) && advance > 0.0 && solid.0 > start && gt_len(width + advance, limit)
            {
                let here = Break {
                    end: solid.0,
                    end_width: solid.1,
                    next: at,
                    next_width: width,
                };
                let cut = last_break.take().unwrap_or(here);
                emit(&text[start..cut.end], cut.end_width);
                start = cut.next;
                width -= cut.next_width;
                solid.1 -= cut.next_width;
            }
        }
        width += advance;
        if !is_space(c) {
            solid = (at + c.len_utf8(), width);
        }
        before = Some(c);
    }
    emit(&text[start..], width);
}

/// `before` と `after` の間で行を分けてよいか。
fn can_break(before: char, after: char) -> bool {
    // 前の字に重なる記号（濁点や異体字セレクタ）は、前の字から離さない。
    if is_space(after) || font::glyph(after).advance() <= 0.0 {
        return false;
    }
    if NOT_AT_START.contains(after) || NOT_AT_END.contains(before) {
        return false;
    }
    is_space(before) || is_wide(before) || is_wide(after)
}

/// 行を分けられる空白（分けない空白 U+00A0 は入れない）。
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{3000}')
}

/// 1 文字ごとに行を分けてよい文字（漢字・かな・全角の記号）。
fn is_wide(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
}
