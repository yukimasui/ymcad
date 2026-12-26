//! 塗りを、DXF R12 に書ける形に直す（ADR-0062）。
//!
//! R12 に `HATCH` は無いので、模様は線、塗りつぶしは `SOLID`（四角と三角の塗り）に割り、名前の無いブロック
//! （`*X1`…。R12 のころの CAD が塗りに使っていた名前）に入れて置く。ほかの CAD でも、1 つの図形として選べる。

use super::dimension::point;
use super::{write_entity_color, Context, Handles, Writer};
use crate::entity::Entity;
use crate::geom::fill::{self, Trapezoid};
use crate::geom::tolerance::is_zero_len;
use crate::geom::{Hatch, HatchFill, Line, Point2};

/// 塗りつぶしの円弧を割る細かさ（塗りの差し渡しに対する、弧からのずれ）。1 周がおよそ 160 個の `SOLID` になる。
const SAGITTA_RATIO: f64 = 1.0 / 10_000.0;

/// 塗り 1 つを書く。中身のブロックは、別に溜める。
pub(super) fn write_hatch(
    w: &mut Writer,
    handles: &mut Handles,
    handle: &str,
    entity: &Entity,
    hatch: &Hatch,
    cx: &Context<'_>,
) {
    if let Some(corners) = solid_corners(hatch) {
        w.pair(0, "SOLID");
        w.pair(5, handle);
        w.pair(8, cx.names.layer(entity.layer));
        write_entity_color(w, entity.color);
        write_corners(w, corners);
        return;
    }
    handles.hatches += 1;
    let block = format!("*X{}", handles.hatches);

    w.pair(0, "INSERT");
    w.pair(5, handle);
    w.pair(8, cx.names.layer(entity.layer));
    write_entity_color(w, entity.color);
    w.pair(2, &block);
    point(w, 10, Point2::ORIGIN);

    // 中身の番号も `handles` から取るので、溜めているものを一度外す。
    let mut blocks = std::mem::take(&mut handles.hatch_blocks);
    blocks.pair(0, "BLOCK");
    blocks.pair(8, "0");
    blocks.pair(2, &block);
    // 1 は、名前の無いブロック。
    blocks.pair_i32(70, 1);
    point(&mut blocks, 10, Point2::ORIGIN);
    blocks.pair_f64(30, 0.0);
    blocks.pair(3, &block);
    write_contents(&mut blocks, handles, entity, hatch, cx);
    blocks.pair(0, "ENDBLK");
    blocks.pair(8, "0");
    handles.hatch_blocks = blocks;
}

/// 1 つの `SOLID` で書ける塗りなら、その角（書く順）。三角形か、へこみの無い四角形の塗りつぶしだけ。
///
/// `SOLID` を読んで書いたときに、元と同じものに戻る。
fn solid_corners(hatch: &Hatch) -> Option<[Point2; 4]> {
    let [ring] = &hatch.loops[..] else {
        return None;
    };
    if hatch.fill != HatchFill::Solid || ring.has_bulge() {
        return None;
    }
    let points: Vec<Point2> = ring.points().collect();
    let turns = (0..points.len()).map(|i| {
        let at = |k: usize| points[(i + k) % points.len()];
        (at(1) - at(0)).cross(at(2) - at(1))
    });
    let turns: Vec<f64> = turns.collect();
    let is_convex = turns.iter().all(|t| *t > 0.0) || turns.iter().all(|t| *t < 0.0);
    match points[..] {
        [a, b, c] => Some([a, b, c, c]),
        // 3 つ目と 4 つ目は、ひと回りの順ではなく、左右を入れ替えて書く決まり。
        [a, b, c, d] if is_convex => Some([a, b, d, c]),
        _ => None,
    }
}

fn write_corners(w: &mut Writer, corners: [Point2; 4]) {
    for (code, p) in (10..).zip(corners) {
        point(w, code, p);
    }
}

/// 塗りつぶしの四角と、模様の線。細かすぎて、どちらにもできなければ `None`。
fn content_of(hatch: &Hatch) -> Option<(Vec<Trapezoid>, Vec<Line>)> {
    if hatch.fill != HatchFill::Solid {
        return Some((Vec::new(), hatch.pattern_lines()?));
    }
    let sagitta = hatch.bbox().size().len() * SAGITTA_RATIO;
    let rings: Vec<_> = hatch.loops.iter().map(|l| l.tessellate(sagitta)).collect();
    let mut pieces = fill::trapezoids(&rings)?;
    // 高さが丸めの誤差しか違わない頂点のあいだにも、帯ができる。書いても線にしか見えない。
    pieces.retain(|[a, _, _, d]| !is_zero_len(d.y - a.y));
    Some((pieces, Vec::new()))
}

/// レイヤと色は塗りと同じで、線は画面と同じくいつも実線。
fn write_contents(
    w: &mut Writer,
    handles: &mut Handles,
    entity: &Entity,
    hatch: &Hatch,
    cx: &Context<'_>,
) {
    let layer = cx.names.layer(entity.layer);
    let content = content_of(hatch);
    handles.outlined_hatches += usize::from(content.is_none());
    let mut start = |w: &mut Writer, kind: &str| {
        w.pair(0, kind);
        w.pair(5, handles.next());
        w.pair(8, layer);
        w.pair(6, "CONTINUOUS");
        write_entity_color(w, entity.color);
    };
    let Some((pieces, lines)) = content else {
        // どこを塗ってあったかだけ残す。
        for l in &hatch.loops {
            start(w, "POLYLINE");
            super::write_vertices(w, layer, l);
        }
        return;
    };
    for [a, b, c, d] in pieces {
        // 三角形では、3 つ目と 4 つ目を同じ点にする。
        let corners = if a == b { [d, c, a, a] } else { [a, b, d, c] };
        start(w, "SOLID");
        write_corners(w, corners);
    }
    for line in lines {
        if line.is_degenerate() {
            start(w, "POINT");
            point(w, 10, line.a);
        } else {
            start(w, "LINE");
            point(w, 10, line.a);
            point(w, 11, line.b);
        }
    }
}

/// 塗りのうち、DXF で変わるものの警告。
pub(super) fn losses(handles: &Handles) -> Vec<String> {
    let (count, outlined) = (handles.hatches, handles.outlined_hatches);
    let mut warnings = Vec::new();
    if count > 0 {
        warnings.push(format!(
            "塗り {count} 個は DXF R12 に無いため、線か塗った四角の集まり（ブロック）として書き出しました"
        ));
    }
    if outlined > 0 {
        warnings.push(format!(
            "塗り {outlined} 個は、模様か形が細かすぎるため、輪だけを書き出しました"
        ));
    }
    warnings
}
