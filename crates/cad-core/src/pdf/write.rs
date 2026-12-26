//! 紙 1 枚を PDF のバイト列にする。
//!
//! 使うのは線と塗りだけ。字も線なので、フォントは埋め込まない。中身は圧縮しない（圧縮の道具を持つ
//! 依存を足さない。大きさは、文字の多い図面で数 MB）。

use std::fmt::Write as _;

use super::sheet::{MarkKind, Sheet, Step};
use crate::geom::Point2;

/// 1mm の PDF での長さ（1/72 インチが 1）。
const POINTS_PER_MM: f64 = 72.0 / 25.4;

/// `sheet` を、題が `title` の 1 ページの PDF にする。
#[must_use]
pub fn write(sheet: &Sheet, title: &str) -> Vec<u8> {
    let paper = sheet.placed.paper;
    let content = content(sheet);
    let objects = [
        // 開いて印刷するときに、読む側のソフトが「用紙に合わせる」で縮めないように頼む。
        "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None >> >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << >> /Contents 4 0 R >>",
            points(paper.width),
            points(paper.height)
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ),
        format!("<< /Title {} /Producer (ymcad) >>", text_string(title)),
    ];

    // 2 行目の ASCII でない字は、行末を書き換える転送をされないための印（PDF の決まり）。
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let table_at = out.len();
    let count = objects.len() + 1;
    // 表の 1 行は、行末も入れてちょうど 20 バイト。
    let mut table = format!("xref\n0 {count}\n0000000000 65535 f \n");
    for offset in offsets {
        let _ = writeln!(table, "{offset:010} 00000 n ");
    }
    let _ = write!(
        table,
        "trailer\n<< /Size {count} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{table_at}\n%%EOF\n"
    );
    out.extend_from_slice(table.as_bytes());
    out
}

/// ページの中身。座標は mm で書き、先頭で PDF の単位に合わせる。
fn content(sheet: &Sheet) -> String {
    let mut out = String::new();
    let clip = sheet.clip;
    // 文字列への書き込みは失敗しない。角と、実線の端は丸い（ペンで引いたのと同じ）。
    let _ = writeln!(
        out,
        "{POINTS_PER_MM:.10} 0 0 {POINTS_PER_MM:.10} 0 0 cm\n{} {} {} {} re W n\n1 J 1 j {} w",
        num(clip.min.x),
        num(clip.min.y),
        num(clip.width()),
        num(clip.height()),
        num(sheet.line_width)
    );
    let mut dashes: &[f64] = &[];
    let (mut stroke, mut fill) = (None, None);
    for mark in &sheet.marks {
        let end = match mark.kind {
            MarkKind::Line(wanted) => {
                if stroke != Some(mark.rgb) {
                    stroke = Some(mark.rgb);
                    let _ = writeln!(out, "{}", color(mark.rgb, "G", "RG"));
                }
                if dashes != wanted {
                    dashes = wanted;
                    let list: Vec<String> = dashes.iter().map(|d| num(*d)).collect();
                    // 破線の端は平ら。丸い端は太さの半分ずつ隙間へ出て、太い線では実線に見える。
                    let cap = u8::from(dashes.is_empty());
                    let _ = writeln!(out, "{cap} J [{}] 0 d", list.join(" "));
                }
                "S"
            }
            MarkKind::Fill => {
                if fill != Some(mark.rgb) {
                    fill = Some(mark.rgb);
                    let _ = writeln!(out, "{}", color(mark.rgb, "g", "rg"));
                }
                "f*"
            }
        };
        for step in &mark.path {
            let _ = match step {
                Step::Move(p) => writeln!(out, "{} m", at(*p)),
                Step::Line(p) => writeln!(out, "{} l", at(*p)),
                Step::Curve(a, b, p) => writeln!(out, "{} {} {} c", at(*a), at(*b), at(*p)),
                Step::Close => writeln!(out, "h"),
            };
        }
        let _ = writeln!(out, "{end}");
    }
    out
}

/// 色を選ぶ命令。黒と灰色は、色のインクを混ぜて刷らないように、灰色の命令で書く。
fn color((r, g, b): (u8, u8, u8), gray: &str, rgb: &str) -> String {
    let [r, g, b] = [r, g, b].map(|v| num(f64::from(v) / 255.0));
    if r == g && g == b {
        format!("{r} {gray}")
    } else {
        format!("{r} {g} {b} {rgb}")
    }
}

fn at(p: Point2) -> String {
    format!("{} {}", num(p.x), num(p.y))
}

/// 小数 4 桁まで（0.1 マイクロメートル）。PDF は指数の表記を読めない。
pub(super) fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

/// 紙の辺。切り上げると、画像にするソフトが 1 画素大きい紙を作るので、切り捨てる。
fn points(mm: f64) -> String {
    num((mm * POINTS_PER_MM * 1.0e4).floor() / 1.0e4)
}

/// 文字列。日本語も書けるように、UTF-16BE の 16 進で書く。
fn text_string(text: &str) -> String {
    let mut out = "<FEFF".to_owned();
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}
