//! 寸法を、DXF R12 の `DIMENSION` に直す（ADR-0068）。
//!
//! 見える絵は、[`Dimension::parts`] を名前の無いブロック（`*D1`…）に書く。`DIMENSION` には、測る点と
//! 見た目の設定（`DIMSTYLE`）も書くので、ほかの CAD で動かしたときも寸法として働く。

use super::blocks::Placed;
use super::{text, write_entity_color, Context, Handles, Writer};
use crate::dimension::{ArrowShape, DimFill, DimParts, DimShape, DimStyle, Dimension, TextPlace};
use crate::dxf::{rad_to_deg, DIM_APP};
use crate::entity::{Entity, Geometry};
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

pub(super) fn point(w: &mut Writer, code: i32, p: Point2) {
    w.pair_f64(code, p.x);
    w.pair_f64(code + 10, p.y);
}

/// 寸法 1 つを書く。絵のブロックは、別に溜める。`outer` は、入っているブロックの置かれ方。
pub(super) fn write_dimension(
    w: &mut Writer,
    handles: &mut Handles,
    handle: &str,
    entity: &Entity,
    dim: &Dimension,
    cx: &Context<'_>,
    outer: Placed,
) {
    let parts = dim.parts_for_turn(outer.text_turn());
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
            // 弧の点は真ん中にする。辺の上の点では、どちらの側の角かが読む側の誤差で変わる。
            let ends = dim.counterclockwise().unwrap_or([a, b, arc_at]);
            point(w, 10, ends[2]);
            point(w, 13, ends[0]);
            point(w, 14, ends[1]);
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
    if let Some(content) = dim.template_without_symbols() {
        w.pair(1, cx.names.text(&content).replace('\n', "\\P"));
    }
    write_own_style(w, &dim.style);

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

/// R12 の寸法スタイルに無い設定を、拡張データに書く（ADR-0085）。ほかの CAD は読み飛ばす。
///
/// 絵だけからは決まらない。`100` と出る寸法の桁は 0 とも 2 とも読めて、測る点を動かすと値が変わる。
fn write_own_style(w: &mut Writer, style: &DimStyle) {
    let arrow = ArrowShape::ALL.iter().position(|a| *a == style.arrow);
    w.pair(1001, DIM_APP);
    w.pair_i32(1070, arrow.and_then(|n| i32::try_from(n).ok()).unwrap_or(0));
    w.pair_i32(1070, i32::from(style.decimals));
    w.pair_i32(1070, i32::from(style.angle_decimals));
    w.pair_i32(1070, i32::from(style.thousands));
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

/// `DIMSTYLE` の表と、拡張データに使う名前の表（`APPID`）。寸法のある図面だけに書く。
///
/// 矢印の形は、塗りつぶしと斜線のほかは R12 の表に書けない（ブロックの名前で指す）。絵のブロックには
/// どの形も入っているので、開いただけなら変わらない。ymcad は、拡張データから読む。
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
        let is_level = i32::from(style.text_place == TextPlace::Level);
        let is_above = i32::from(style.text_place == TextPlace::Above);
        for (code, value) in [
            (73, is_level),                             // DIMTIH: 補助線の間の文字を水平に
            (74, is_level),                             // DIMTOH: 補助線の外の文字を水平に
            (77, is_above),                             // DIMTAD: 文字は寸法線の上
            (78, if style.trim_zeros { 8 } else { 0 }), // DIMZIN
            (172, is_above),                            // DIMTOFL: 外から指しても寸法線を引く
        ] {
            w.pair_i32(code, value);
        }
    }
    w.pair(0, "ENDTAB");

    // 表に無い名前の拡張データがあると、開かない CAD がある。
    w.pair(0, "TABLE");
    w.pair(2, "APPID");
    w.pair_i32(70, 1);
    w.pair(0, "APPID");
    w.pair(2, DIM_APP);
    w.pair_i32(70, 0);
    w.pair(0, "ENDTAB");
}
