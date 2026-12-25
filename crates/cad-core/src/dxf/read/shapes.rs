//! ymcad に同じ種類の無い図形を、今ある図形の線にする（ADR-0078）。

use super::{curve, CommonAttrs, Ocs, Pair, RawShape, Reader, Record};
use crate::entity::Geometry;
use crate::geom::tolerance::CURVE_FIT_RATIO;

/// ここで読む種類。
pub(super) const KINDS: [&str; 3] = ["SPLINE", "ELLIPSE", "HELIX"];

/// `KINDS` の図形 1 つを読む。形が決まらないか、値が壊れていれば `None`。
///
/// 大きすぎる値は、ほかの種類と同じく、読んだあとで [`super::range`] が見つける。
pub(super) fn parse(
    reader: &mut Reader<'_>,
    record: &Record<'_>,
    common: &mut CommonAttrs,
) -> Option<RawShape> {
    // どれも、座標はワールド座標。
    common.ocs = Ocs::Identity;
    let attrs = &record.attrs[..];
    let ratio = curve_ratio(reader);
    let shape = match record.kind {
        "ELLIPSE" => curve::ellipse(attrs, ratio),
        "HELIX" => curve::spline(part(attrs, "AcDbSpline"), ratio),
        _ => curve::spline(attrs, ratio),
    }?;
    if let Geometry::Polyline(p) = &shape {
        reader.curve_vertices += p.vertices.len();
    }
    Some(RawShape::Geom(shape))
}

/// 形や見た目の一部を省いて読んだか。ちょうど同じ形にできたものは、省いていない。
pub(super) fn is_simplified(kind: &str, shape: &RawShape) -> bool {
    let is_exact = matches!(
        shape,
        RawShape::Geom(Geometry::Circle(_) | Geometry::Arc(_))
    );
    KINDS.contains(&kind) && !is_exact
}

/// 図面全体で、曲線の近似に使った頂点がこの数を超えたら、残りの曲線は粗くする。
///
/// 楕円 1 つは、ファイルでは 70 バイト、近似すると 100 頂点（2.7 KB）ほどになる。楕円だけの 10 MB の DXF を
/// 全部細かく近似すると、400 MB・7 秒かかる。実務の図面の曲線は、多くても数千本で、ここには届かない。
const MANY_CURVE_VERTICES: usize = 2_000_000;

/// 次の曲線を、差し渡しのどれだけの比まで離してよいか。
fn curve_ratio(reader: &Reader<'_>) -> f64 {
    if reader.curve_vertices > MANY_CURVE_VERTICES {
        CURVE_FIT_RATIO * 100.0
    } else {
        CURVE_FIT_RATIO
    }
}

/// 属性のうち、`100` の印が `name` の部分。無ければ空。
///
/// らせん（`HELIX`）は、曲線の後ろに、軸と巻き数を同じグループコードで書く。
fn part<'p, 'a>(attrs: &'p [Pair<'a>], name: &str) -> &'p [Pair<'a>] {
    let mut parts = attrs.split(|p| p.code == 100);
    let is_named = |p: &Pair<'_>| p.code == 100 && p.value == name;
    let before = attrs.iter().take_while(|p| !is_named(p));
    parts
        .nth(before.filter(|p| p.code == 100).count() + 1)
        .unwrap_or(&[])
}
