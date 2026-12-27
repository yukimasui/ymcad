//! 紙 1 枚を SVG の文字列にする。PDF（[`super::write`]）と同じ列を、同じ順に、同じ引き方で書く。
//!
//! 座標は紙の mm（`viewBox` の 1 が 1mm）。SVG は左上が原点で下が正なので、縦だけ裏返して書く。

use std::fmt::Write as _;

use super::sheet::{MarkKind, Sheet, Step};
use super::write::num;
use crate::geom::Point2;

/// SVG の大きさ（`width` と `height`）の書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgSize {
    /// 紙の大きさを mm で。貼り付けた先でも、尺度どおりの大きさになる。
    Paper,
    /// 画素の数で。画像にするときに、図を拡大縮小せずに済む。
    Pixels(u32, u32),
}

/// `sheet` を、題が `title` の SVG にする。`white` なら紙を白く塗り、そうでなければ透明のまま。
#[must_use]
pub fn write_svg(sheet: &Sheet, title: &str, size: SvgSize, white: bool) -> String {
    let paper = sheet.placed.paper;
    let (width, height) = (num(paper.width), num(paper.height));
    let as_pixels = matches!(size, SvgSize::Pixels(..));
    let size = match size {
        SvgSize::Paper => format!(r#"width="{width}mm" height="{height}mm""#),
        SvgSize::Pixels(w, h) => format!(r#"width="{w}" height="{h}""#),
    };
    let mut out = String::new();
    // 文字列への書き込みは失敗しない。
    let _ = writeln!(
        out,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" {size} viewBox="0 0 {width} {height}">
<title>{}</title>"#,
        escaped(title)
    );
    if white {
        let _ = writeln!(
            out,
            r##"<rect width="{width}" height="{height}" fill="#ffffff"/>"##
        );
    }
    // 画像にするときの紙の縁は、画像の縁で切れる。描くほうの切り抜きは、画像 3 枚ぶんのメモリを使う。
    let is_cut_anyway = as_pixels && sheet.clip == paper.rect();
    let clip = if sticks_out(sheet) && !is_cut_anyway {
        let clip = sheet.clip;
        let _ = writeln!(
            out,
            r#"<clipPath id="paper"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath>"#,
            num(clip.min.x),
            num(paper.height - clip.max.y),
            num(clip.width()),
            num(clip.height())
        );
        r#" clip-path="url(#paper)""#
    } else {
        ""
    };
    let _ = writeln!(
        out,
        r#"<g fill="none" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"{clip}>"#,
        num(sheet.line_width)
    );
    for mark in &sheet.marks {
        let (r, g, b) = mark.rgb;
        let _ = match mark.kind {
            MarkKind::Line([]) => write!(out, r##"<path stroke="#{r:02x}{g:02x}{b:02x}""##),
            // 破線の端は平ら（PDF と同じ理由）。
            MarkKind::Line(dashes) => {
                let list: Vec<String> = dashes.iter().map(|d| num(*d)).collect();
                write!(
                    out,
                    r##"<path stroke="#{r:02x}{g:02x}{b:02x}" stroke-dasharray="{}" stroke-linecap="butt""##,
                    list.join(" ")
                )
            }
            MarkKind::Fill => write!(
                out,
                r##"<path fill="#{r:02x}{g:02x}{b:02x}" fill-rule="evenodd""##
            ),
        };
        out.push_str(r#" d=""#);
        let at = |p: Point2| format!("{} {}", num(p.x), num(paper.height - p.y));
        for step in &mark.path {
            let _ = match step {
                Step::Move(p) => write!(out, "M{}", at(*p)),
                Step::Line(p) => write!(out, "L{}", at(*p)),
                Step::Curve(a, b, p) => write!(out, "C{} {} {}", at(*a), at(*b), at(*p)),
                Step::Close => write!(out, "Z"),
            };
        }
        out.push_str("\"/>\n");
    }
    out.push_str("</g>\n</svg>\n");
    out
}

/// 描いてよい所の外へ出るものがあるか。無ければ切り抜きを書かない（編集するソフトで開いたときに、
/// 図の全部が切り抜きの中に入っていると扱いにくい）。
fn sticks_out(sheet: &Sheet) -> bool {
    sheet.marks.iter().any(|mark| {
        let half = match mark.kind {
            MarkKind::Line(_) => sheet.line_width / 2.0,
            MarkKind::Fill => 0.0,
        };
        let room = sheet.clip.expanded(-half);
        !mark.path.iter().all(|step| match step {
            Step::Move(p) | Step::Line(p) => room.contains(*p),
            Step::Curve(a, b, p) => [a, b, p].iter().all(|p| room.contains(**p)),
            Step::Close => true,
        })
    })
}

/// XML の文字。使えない制御文字は捨てる。
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}
