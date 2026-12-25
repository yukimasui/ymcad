//! 寸法を、DXF R12 の `DIMENSION` に直す（ADR-0068）。
//!
//! 見える絵は、[`Dimension::parts`] を名前の無いブロック（`*D1`…）に書く。`DIMENSION` には、測る点と
//! 見た目の設定（`DIMSTYLE`）も書くので、ほかの CAD で動かしたときも寸法として働く。

use super::{text, write_entity_color, Context, Handles, Writer};
use crate::dimension::{ArrowShape, DimFill, DimParts, DimShape, DimStyle, Dimension};
use crate::document::Document;
use crate::dxf::rad_to_deg;
use crate::entity::{Entity, Geometry};
use crate::geom::tolerance::{eq_angle, wrap_2pi};
use crate::geom::Point2;

/// 図形を書くあいだに増える、寸法の絵のブロックと見た目の表。
#[derive(Default)]
pub(super) struct Dimensions {
    /// 名前の無いブロック。`BLOCKS` のいちばん前に置く。
    pub blocks: Writer,
    count: usize,
    /// 使った見た目。名前は並びの番号で決まる。
    styles: Vec<DimStyle>,
}

fn style_name(index: usize) -> String {
    match index {
        0 => "YMCAD".to_owned(),
        n => format!("YMCAD_{}", n + 1),
    }
}

pub(super) fn is_dimension(entity: &Entity) -> bool {
    matches!(entity.geom, Geometry::Dimension(_))
}

fn point(w: &mut Writer, code: i32, p: Point2) {
    w.pair_f64(code, p.x);
    w.pair_f64(code + 10, p.y);
}

/// 寸法 1 つを書く。絵のブロックは、別に溜める。
pub(super) fn write_dimension(
    w: &mut Writer,
    handles: &mut Handles,
    handle: &str,
    entity: &Entity,
    dim: &Dimension,
    cx: &Context<'_>,
) {
    let parts = dim.parts();
    handles.dimensions.count += 1;
    let block = format!("*D{}", handles.dimensions.count);
    let styles = &mut handles.dimensions.styles;
    let style = styles.iter().position(|s| *s == dim.style);
    let style = style.unwrap_or_else(|| {
        styles.push(dim.style);
        styles.len() - 1
    });

    w.pair(0, "DIMENSION");
    w.pair(5, handle);
    w.pair(8, cx.names.layer(entity.layer));
    write_entity_color(w, entity.color);
    w.pair(2, &block);
    w.pair(3, style_name(style));
    let mut rotation = None;
    let kind = match dim.shape {
        DimShape::Linear { a, b, angle, .. } => {
            point(w, 10, dim.line_ends()[1]);
            point(w, 13, a);
            point(w, 14, b);
            rotation = angle;
            i32::from(angle.is_none())
        }
        DimShape::Diameter { center, on } => {
            point(w, 10, center + (center - on));
            point(w, 15, on);
            3
        }
        DimShape::Radius { center, on } => {
            point(w, 10, center);
            point(w, 15, on);
            4
        }
        DimShape::Angular {
            vertex,
            a,
            b,
            arc_at,
        } => {
            // 反時計回りに見て、弧の始まりの側から書く。弧の通る側を見ずに、この順だけで測るソフトがある。
            let turn = wrap_2pi((b - vertex).angle() - (a - vertex).angle());
            let (first, second) = if eq_angle(turn, dim.measured()) {
                (a, b)
            } else {
                (b, a)
            };
            point(w, 10, arc_at);
            point(w, 13, first);
            point(w, 14, second);
            point(w, 15, vertex);
            5
        }
    };
    // 文字の真ん中。
    point(w, 11, parts.text.position);
    // 128 は、文字を決まりと違う場所へ動かしてあるという印。
    w.pair_i32(70, kind + if dim.text_at.is_some() { 128 } else { 0 });
    if let Some(rotation) = rotation {
        w.pair_f64(50, rad_to_deg(rotation));
    }
    // 書かなければ測った値になる。ほかの CAD で動かしたときに、値が付いてくる。
    if let Some(content) = &dim.text {
        w.pair(1, cx.names.text(content).replace('\n', "\\P"));
    }

    // 絵の中の番号も `handles` から取るので、溜めているものを一度外す。
    let mut blocks = std::mem::take(&mut handles.dimensions.blocks);
    blocks.pair(0, "BLOCK");
    blocks.pair(8, "0");
    blocks.pair(2, &block);
    // 1 は、名前の無いブロック。
    blocks.pair_i32(70, 1);
    blocks.pair_f64(10, 0.0);
    blocks.pair_f64(20, 0.0);
    blocks.pair_f64(30, 0.0);
    blocks.pair(3, &block);
    write_picture(&mut blocks, handles, entity, &parts, cx);
    blocks.pair(0, "ENDBLK");
    blocks.pair(8, "0");
    handles.dimensions.blocks = blocks;
}

/// 絵の中身。レイヤと色は寸法と同じで、線は画面と同じくいつも実線。
fn write_picture(
    w: &mut Writer,
    handles: &mut Handles,
    entity: &Entity,
    parts: &DimParts,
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
    for line in &parts.lines {
        start(w, "LINE");
        point(w, 10, line.a);
        point(w, 11, line.b);
    }
    for arc in &parts.arcs {
        start(w, "ARC");
        point(w, 10, arc.center);
        w.pair_f64(40, arc.radius);
        w.pair_f64(50, rad_to_deg(arc.start_angle));
        w.pair_f64(51, rad_to_deg(arc.end_angle));
    }
    for fill in &parts.fills {
        match fill {
            DimFill::Triangle([a, b, c]) => {
                start(w, "SOLID");
                // 三角形は、3 つ目と 4 つ目の点を同じにする。
                for (code, p) in [(10, a), (11, b), (12, c), (13, c)] {
                    point(w, code, *p);
                }
            }
            // R12 に塗った円は無い。半径の半分の円を、半径と同じ太さの線で描く。
            DimFill::Disc(disc) => {
                start(w, "POLYLINE");
                w.pair_i32(66, 1);
                w.pair_i32(70, 1);
                w.pair_f64(40, disc.radius);
                w.pair_f64(41, disc.radius);
                for side in [-0.5, 0.5] {
                    w.pair(0, "VERTEX");
                    w.pair(8, layer);
                    w.pair_f64(10, disc.center.x + side * disc.radius);
                    w.pair_f64(20, disc.center.y);
                    w.pair_f64(42, 1.0);
                }
                w.pair(0, "SEQEND");
            }
        }
    }
    let handle = handles.next();
    text::write_text(w, handles, &handle, entity, &parts.text, cx);
}

/// `DIMSTYLE` の表。寸法のある図面だけに書く。
///
/// 矢印の形は、塗りつぶしと斜線のほかは R12 の表に書けない（ブロックの名前で指す）。絵のブロックには
/// どの形も入っているので、開いただけなら変わらない。
pub(super) fn write_style_table(w: &mut Writer, dimensions: &Dimensions) {
    let styles = &dimensions.styles;
    if styles.is_empty() {
        return;
    }
    w.pair(0, "TABLE");
    w.pair(2, "DIMSTYLE");
    w.pair_i32(70, i32::try_from(styles.len()).unwrap_or(i32::MAX));
    for (index, style) in styles.iter().enumerate() {
        w.pair(0, "DIMSTYLE");
        w.pair(2, style_name(index));
        w.pair_i32(70, 0);
        let tick = match style.arrow {
            ArrowShape::Oblique => 0.5 * style.arrow_size,
            _ => 0.0,
        };
        for (code, value) in [
            (40, style.scale),           // DIMSCALE
            (41, style.arrow_size),      // DIMASZ
            (42, style.ext_offset),      // DIMEXO
            (44, style.ext_overrun),     // DIMEXE
            (140, style.text_height),    // DIMTXT
            (142, tick),                 // DIMTSZ
            (144, style.measure_factor), // DIMLFAC
            (147, style.text_gap),       // DIMGAP
        ] {
            w.pair_f64(code, value);
        }
        for (code, value) in [
            (73, 0),                                    // DIMTIH: 文字は寸法線に沿わせる
            (74, 0),                                    // DIMTOH
            (77, 1),                                    // DIMTAD: 文字は寸法線の上
            (78, if style.trim_zeros { 8 } else { 0 }), // DIMZIN
            (172, 1),                                   // DIMTOFL: 外から指しても寸法線を引く
        ] {
            w.pair_i32(code, value);
        }
    }
    w.pair(0, "ENDTAB");
}

/// 寸法のうち、DXF で変わるものの警告。
pub(super) fn losses(doc: &Document) -> Option<String> {
    let placed = doc.entities().iter().map(|(_, entity)| entity);
    let inside = doc.definitions().iter().flat_map(|(_, def)| &def.entities);
    let count = placed.chain(inside).filter(|e| is_dimension(e)).count();
    (count > 0).then(|| {
        format!(
            "寸法 {count} 個は、ほかの CAD では寸法のままですが、ymcad で開き直すと線と文字のグループになります"
        )
    })
}
