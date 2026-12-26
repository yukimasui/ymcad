//! 塗りを、DXF R12 に書ける形に直す（ADR-0062）。
//!
//! R12 に `HATCH` は無いので、模様は線、塗りつぶしは `SOLID`（四角と三角の塗り）に割り、名前の無いブロック
//! （`*X1`…。R12 のころの CAD が塗りに使っていた名前）に入れて置く。ほかの CAD でも、1 つの図形として選べる。

use super::dimension::point;
use super::{write_entity_color, Context, Handles, Writer};
use crate::document::Document;
use crate::entity::{Entity, Geometry};
use crate::geom::{fill, Hatch, HatchFill, Point2};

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

/// レイヤと色は塗りと同じで、線は画面と同じくいつも実線。
fn write_contents(
    w: &mut Writer,
    handles: &mut Handles,
    entity: &Entity,
    hatch: &Hatch,
    cx: &Context<'_>,
) {
    let layer = cx.names.layer(entity.layer);
    let mut start = |w: &mut Writer, kind: &str| {
        w.pair(0, kind);
        w.pair(5, handles.next());
        w.pair(8, layer);
        w.pair(6, "CONTINUOUS");
        write_entity_color(w, entity.color);
    };
    if hatch.fill == HatchFill::Solid {
        let sagitta = hatch.bbox().size().len() * SAGITTA_RATIO;
        let rings: Vec<_> = hatch.loops.iter().map(|l| l.tessellate(sagitta)).collect();
        for [a, b, c, d] in fill::trapezoids(&rings) {
            // 3 つ目と 4 つ目は、ひと回りの順ではなく、左右を入れ替えて書く決まり。三角形は同じ点にする。
            let corners = if a == b { [d, c, a, a] } else { [a, b, d, c] };
            start(w, "SOLID");
            for (code, p) in (10..).zip(corners) {
                point(w, code, p);
            }
        }
        return;
    }
    let Some(lines) = hatch.pattern_lines() else {
        // 細かすぎて線にできない模様。どこを塗ってあったかだけ残す。
        for l in &hatch.loops {
            start(w, "POLYLINE");
            super::write_vertices(w, layer, l);
        }
        return;
    };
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
pub(super) fn losses(doc: &Document) -> Vec<String> {
    let placed = doc.entities().iter().map(|(_, entity)| entity);
    let inside = doc.definitions().iter().flat_map(|(_, def)| &def.entities);
    let (mut count, mut too_fine) = (0, 0);
    for entity in placed.chain(inside) {
        if let Geometry::Hatch(h) = &entity.geom {
            count += 1;
            too_fine += usize::from(h.pattern_lines().is_none());
        }
    }
    let mut warnings = Vec::new();
    if count > 0 {
        warnings.push(format!(
            "塗り {count} 個は DXF R12 に無いため、線か塗った四角の集まり（ブロック）として書き出しました"
        ));
    }
    if too_fine > 0 {
        warnings.push(format!(
            "塗り {too_fine} 個は、模様が細かすぎて線にできないため、輪だけを書き出しました"
        ));
    }
    warnings
}
