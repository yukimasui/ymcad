//! 文字を、DXF R12 の `TEXT` に直す（ADR-0074）。

use std::borrow::Cow;
use std::collections::HashSet;

use super::names::Names;
use super::{write_entity_color, Context, Handles, Writer};
use crate::component::{DefinitionId, DefinitionTable};
use crate::document::Document;
use crate::dxf::encoding::is_escape;
use crate::dxf::rad_to_deg;
use crate::entity::{Entity, Geometry};
use crate::geom::Point2;
use crate::text::{HAlign, Text, TextLine, VAlign};

/// 文字の書体（`STYLE` の表）の名前。
const STYLE: &str = "YMCAD";

/// 書体のフォント。
///
/// 日本語が出て、全角の字送りが線フォントとほぼ同じ（大文字の高さの 1.4 倍）なので、画面と同じ場所に
/// 収まる。無い環境では、ほかの CAD が代わりの字を選ぶ。
const FONT: &str = "msgothic.ttc";

/// R12 の値 1 行の長さの上限。
const MAX_ROW_BYTES: usize = 255;

/// 図面と全部のコンポーネントの中の文字。寸法の文字は中身だけで、場所と大きさは入れていない。
pub(super) fn texts(doc: &Document) -> impl Iterator<Item = Cow<'_, Text>> {
    let placed = doc.entities().iter().map(|(_, entity)| entity);
    let inside = doc.definitions().iter().flat_map(|(_, def)| &def.entities);
    placed
        .chain(inside)
        .filter_map(|entity| match &entity.geom {
            Geometry::Text(text) => Some(Cow::Borrowed(text)),
            Geometry::Dimension(d) => Some(Cow::Owned(Text::new(Point2::ORIGIN, 1.0, d.label()))),
            _ => None,
        })
}

/// 書体の表。文字のある図面だけに書く。
pub(super) fn write_style_table(w: &mut Writer) {
    w.pair(0, "TABLE");
    w.pair(2, "STYLE");
    w.pair_i32(70, 1);
    w.pair(0, "STYLE");
    w.pair(2, STYLE);
    w.pair_i32(70, 0);
    // 高さ 0 は、高さを図形ごとに決めるという意味。
    w.pair_f64(40, 0.0);
    w.pair_f64(41, 1.0);
    w.pair_f64(50, 0.0);
    w.pair_i32(71, 0);
    w.pair_f64(42, 1.0);
    w.pair(3, FONT);
    w.pair(4, "");
    w.pair(0, "ENDTAB");
}

/// 見える字のある行。
fn rows(text: &Text) -> Vec<TextLine<'_>> {
    let lines = text.layout().lines.into_iter();
    lines.filter(|line| !line.text.trim().is_empty()).collect()
}

/// 書くと、行ごとの `TEXT` に分かれるか。
pub(in crate::dxf) fn is_split(text: &Text) -> bool {
    rows(text).len() > 1
}

/// 1 行ごとに 1 つの `TEXT` を書く。R12 の `TEXT` は 1 行しか持てない。
pub(super) fn write_text(
    w: &mut Writer,
    handles: &mut Handles,
    handle: &str,
    entity: &Entity,
    text: &Text,
    cx: &Context<'_>,
) {
    let mut handle = Some(handle.to_owned());
    // 1 行だけなら、縦の揃えもそのまま書ける。何行もあるときは、行ごとのベースラインに置く。
    let is_single = text.layout().lines.len() == 1;
    let vertical = if is_single {
        text.align.v
    } else {
        VAlign::Baseline
    };
    for line in rows(text) {
        w.pair(0, "TEXT");
        w.pair(5, handle.take().unwrap_or_else(|| handles.next()));
        w.pair(8, cx.names.layer(entity.layer));
        write_entity_color(w, entity.color);
        let start = text.to_model(line.origin);
        w.pair_f64(10, start.x);
        w.pair_f64(20, start.y);
        w.pair_f64(40, text.height);
        w.pair(1, cx.names.text(line.text));
        w.pair_f64(50, rad_to_deg(text.rotation));
        w.pair_f64(41, text.width_factor);
        w.pair(7, STYLE);
        let h = match text.align.h {
            HAlign::Left => 0,
            HAlign::Center => 1,
            HAlign::Right => 2,
        };
        let v = match vertical {
            VAlign::Baseline => 0,
            VAlign::Middle => 2,
            VAlign::Top => 3,
        };
        if (h, v) == (0, 0) {
            continue;
        }
        // 揃えの基準点。左揃え・ベースラインのほかは、読む側は 10 / 20 ではなくこちらを使う。
        let anchor = if is_single {
            text.position
        } else {
            text.to_model(Point2::new(0.0, line.origin.y))
        };
        w.pair_i32(72, h);
        w.pair_f64(11, anchor.x);
        w.pair_f64(21, anchor.y);
        w.pair_i32(73, v);
    }
}

/// `TEXT` の中身に書く形。文字コードはまだ見ていない（[`super::names::Names::text`]）。
///
/// `%%`・`^`・`\U+XXXX` は、読む側が別の字に直す記号なので、その字のまま読まれるように書く。
/// `°` `±` `⌀` は、文字コードによらず読める `%%d` `%%p` `%%c` にする。
pub(super) fn escaped(row: &str) -> String {
    let code = |c| match c {
        '°' => Some("%%d"),
        '±' => Some("%%p"),
        '⌀' => Some("%%c"),
        _ => None,
    };
    let mut out = String::with_capacity(row.len());
    let mut before = None;
    for (at, c) in row.char_indices() {
        let rest = &row[at..];
        let after = rest.chars().nth(1);
        match c {
            // 1 つだけの `%` はそのまま読まれる。`%%%` を知らないソフトがあるので、要るときだけにする。
            '%' if before == Some('%') || after.is_some_and(|a| a == '%' || code(a).is_some()) => {
                out.push_str("%%%");
            }
            '^' => out.push_str("^ "),
            '\\' if is_escape(rest) => out.push_str("\\U+005C"),
            _ => match code(c) {
                Some(code) => out.push_str(code),
                None => out.push(c),
            },
        }
        before = Some(c);
    }
    out
}

/// 文字のうち、ほかの CAD で違って見えるものの警告。
pub(super) fn losses(doc: &Document, names: &Names) -> Vec<String> {
    let mut warnings = Vec::new();
    // 寸法の文字は、絵の中だけで分かれる。寸法そのものには、何行のままで書いてある。
    let placed = doc.entities().iter().map(|(_, entity)| entity);
    let inside = doc.definitions().iter().flat_map(|(_, def)| &def.entities);
    let is_split = |e: &&Entity| matches!(&e.geom, Geometry::Text(text) if is_split(text));
    let split = placed.chain(inside).filter(is_split).count();
    if split > 0 {
        warnings.push(format!(
            "何行もある文字 {split} 個は、DXF R12 では 1 行ずつしか書けないため、行ごとの文字に分けました"
        ));
    }
    let written = texts(doc).flat_map(|text| -> Vec<String> {
        let rows = rows(&text).into_iter();
        rows.map(|row| names.text(row.text)).collect()
    });
    let bytes = |row: &String| match names.code_page {
        Some(page) => page.encode(row).len(),
        None => row.len(),
    };
    let long = written.filter(|row| bytes(row) > MAX_ROW_BYTES).count();
    if long > 0 {
        warnings.push(format!(
            "文字の長い行 {long} 本は、DXF R12 の 1 行の上限（{MAX_ROW_BYTES} バイト）を超えます。ほかの CAD では途中で切れることがあります"
        ));
    }
    let flipped = flipped_with_text(doc);
    if flipped > 0 {
        warnings.push(format!(
            "反転して置いたコンポーネント {flipped} 個の中の文字は、ほかの CAD では裏返しに見えることがあります"
        ));
    }
    warnings
}

/// 中（入れ子の中も）に文字のある、反転した配置の数。
fn flipped_with_text(doc: &Document) -> usize {
    let is_text = |e: &Entity| matches!(e.geom, Geometry::Text(_) | Geometry::Dimension(_));
    let with_text = definitions_with(doc.definitions(), is_text);
    let placed = doc.entities().iter().map(|(_, entity)| entity);
    let inside = doc.definitions().iter().flat_map(|(_, def)| &def.entities);
    let is_flipped = |entity: &&Entity| {
        matches!(&entity.geom, Geometry::Instance(i)
            if i.placement.flipped && with_text.contains(&i.definition))
    };
    placed.chain(inside).filter(is_flipped).count()
}

/// `is_wanted` な図形が、中（入れ子の中も）にある定義。
pub(super) fn definitions_with(
    definitions: &DefinitionTable,
    is_wanted: impl Fn(&Entity) -> bool,
) -> HashSet<DefinitionId> {
    let mut found = HashSet::new();
    // 入れ子の外側へ 1 段ずつ広げる。
    loop {
        let has = |entity: &Entity| match &entity.geom {
            Geometry::Instance(i) => found.contains(&i.definition),
            _ => is_wanted(entity),
        };
        let all = definitions.iter();
        let next: HashSet<_> = all
            .filter(|(_, def)| def.entities.iter().any(has))
            .map(|(id, _)| id)
            .collect();
        if next.len() == found.len() {
            return found;
        }
        found = next;
    }
}

/// 中身の文字コードを決めるために見る、全部の行。
pub(super) fn all_rows(doc: &Document) -> impl Iterator<Item = String> + '_ {
    texts(doc).flat_map(|text| -> Vec<String> {
        let rows = rows(&text).into_iter();
        rows.map(|row| escaped(row.text)).collect()
    })
}
