//! ymcad に同じ種類の無い図形を、今ある図形の線にする（ADR-0078）。

use super::{curve, leader, mesh, CommonAttrs, InsertRecord, Ocs, Pair, RawShape, Reader, Record};
use crate::dxf::encoding;
use crate::entity::Geometry;
use crate::geom::tolerance::CURVE_FIT_RATIO;
use crate::geom::{Line, Point2, Polyline, Vec2, Xline};

/// ここで読む種類。
pub(super) const KINDS: [&str; 14] = [
    "SPLINE",
    "ELLIPSE",
    "HELIX",
    "DIMENSION",
    "ARC_DIMENSION",
    "LARGE_RADIAL_DIMENSION",
    "ACAD_TABLE",
    "LEADER",
    "MULTILEADER",
    "MLEADER",
    "SOLID",
    "TRACE",
    "3DFACE",
    "XLINE",
];

/// 何本もの線になる図形を、まとめるグループの名前（後ろに番号を付ける）。1 本で済む種類は `None`。
pub(super) fn group_name(kind: &str) -> Option<&'static str> {
    match kind {
        "DIMENSION" | "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" => Some("寸法"),
        "ACAD_TABLE" => Some("表"),
        "LEADER" | "MULTILEADER" | "MLEADER" => Some("引き出し線"),
        _ => None,
    }
}

/// レイヤや色など、どの図形にもある属性を探す範囲。
///
/// 表とマルチ引き出し線は、同じグループコードを、マスの色などにも使う。
pub(super) fn common_attrs<'p, 'a>(record: &'p Record<'a>) -> &'p [Pair<'a>] {
    match record.kind {
        "ACAD_TABLE" | "MULTILEADER" | "MLEADER" => part(&record.attrs, "AcDbEntity"),
        _ => &record.attrs,
    }
}

/// `KINDS` の図形 1 つを読む。形が決まらないか、出す線が 1 本も無ければ `None`。
///
/// 大きすぎる値は、ほかの種類と同じく、読んだあとで [`super::range`] が見つける。
pub(super) fn parse(
    reader: &mut Reader<'_>,
    record: &Record<'_>,
    common: &mut CommonAttrs,
) -> Option<RawShape> {
    if matches!(group_name(record.kind), Some("寸法" | "表")) {
        return Some(RawShape::Picture(picture(reader, record)));
    }
    if matches!(record.kind, "SOLID" | "TRACE") {
        // 頂点は、折れ線の順ではなく、向かい合う辺を同じ向きに書く。
        let [a, b, c, d] = corners(record)?;
        return outline(&[a, b, d, c]).map(RawShape::Geom);
    }
    // ほかはどれも、座標はワールド座標。
    common.ocs = Ocs::Identity;
    let attrs = &record.attrs[..];
    let ratio = curve_ratio(reader);
    let shape = match record.kind {
        "ELLIPSE" => RawShape::Geom(curve::ellipse(attrs, ratio)?),
        "HELIX" => RawShape::Geom(curve::spline(part(attrs, "AcDbSpline"), ratio)?),
        "SPLINE" => RawShape::Geom(curve::spline(attrs, ratio)?),
        "3DFACE" => face(record)?,
        "XLINE" => RawShape::Geom(Geometry::Xline(xline(record)?)),
        "LEADER" => RawShape::Lines(leader::leader(&reader.dim_styles, record, common, ratio)?),
        _ => RawShape::Lines(leader::multileader(record, ratio)?),
    };
    let lines = match &shape {
        RawShape::Geom(geom) => std::slice::from_ref(geom),
        RawShape::Lines(lines) => lines,
        RawShape::Insert(_) | RawShape::Picture(_) => &[],
    };
    for line in lines {
        if let Geometry::Polyline(p) = line {
            reader.curve_vertices += p.vertices.len();
        }
    }
    Some(shape)
}

/// 塗りや面の、4 つの角。4 つ目が無ければ（三角形）、3 つ目と同じ点。3 つ目まで無ければ `None`。
fn corners(record: &Record<'_>) -> Option<[Point2; 4]> {
    let corner = |code: i32| {
        let [x, y] = [code, code + 10].map(|code| record.find(code).map(curve::number));
        Some(Point2::new(x?, y?))
    };
    let third = corner(12)?;
    let fourth = corner(13).unwrap_or(third);
    Some([corner(10)?, corner(11)?, third, fourth])
}

/// 角を順につないだ輪郭。重なる角は 1 つにする。つぶれて線になっていれば線分、点なら `None`。
fn outline(corners: &[Point2]) -> Option<Geometry> {
    let mut points = corners.to_vec();
    points.dedup();
    while points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    match points[..] {
        [] | [_] => None,
        [a, b] => Some(Geometry::Line(Line::new(a, b))),
        _ => Some(Geometry::Polyline(Polyline::new(points, true))),
    }
}

/// `3DFACE` の、上から見た辺。どの辺も見えなければ `None`。
fn face(record: &Record<'_>) -> Option<RawShape> {
    let corners = corners(record)?;
    // 70 の旗は、どの角から次の角への辺が見えないか。
    let hidden = record.number(70);
    if hidden & 0b1111 == 0 {
        return outline(&corners).map(RawShape::Geom);
    }
    let numbers = [1, 2, 3, 4].map(|n| {
        let is_hidden = hidden & (1 << (n - 1)) != 0;
        if is_hidden {
            -n
        } else {
            n
        }
    });
    let edges = mesh::faces(&corners, &[numbers]);
    (!edges.is_empty()).then_some(RawShape::Lines(edges))
}

/// `XLINE`。真上へ伸びるものは、上から見ると向きが無いので `None`。
fn xline(record: &Record<'_>) -> Option<Xline> {
    let value = |code| record.find(code).map_or(0.0, curve::number);
    let direction = Vec2::new(value(11), value(21));
    let origin = Point2::new(value(10), value(20));
    if direction.len().is_finite() {
        return Xline::new(origin, direction);
    }
    // 向きの値が壊れている。通る点も壊れた値にして、ほかの壊れた図形と同じに数えさせる。
    Some(Xline::horizontal(Point2::new(f64::NAN, f64::NAN)))
}

/// 絵のブロック（2）を、どこに、どの向きで置くか。
///
/// 寸法の絵は、図面の座標で描いてある（12 は、そこから動かした量で、ふつうは無い）。表の絵は、左上を原点に
/// 描いてあり、置く所（10）と横の向き（11）を別に持つ。
fn picture(reader: &mut Reader<'_>, record: &Record<'_>) -> InsertRecord {
    let block = record.find(2).map_or("", |p| p.value);
    let block = encoding::unescape(block);
    let point = |code: i32, otherwise: Point2| {
        let at = |code, otherwise| record.find(code).map_or(otherwise, curve::number);
        Point2::new(at(code, otherwise.x), at(code + 10, otherwise.y))
    };
    let (at, rotation) = if record.kind == "ACAD_TABLE" {
        let across = point(11, Point2::new(1.0, 0.0));
        (point(10, Point2::ORIGIN), across.y.atan2(across.x))
    } else {
        (point(12, Point2::ORIGIN), 0.0)
    };
    let key = reader.block_number(&block);
    InsertRecord::at(block, key, at, rotation)
}

/// 形や見た目の一部を省いて読んだか。ちょうど同じ形にできたものは、省いていない。
///
/// 絵がブロックにあるもの（寸法・表）は、絵を見つけたあとで数える（[`super::build`]）。
pub(super) fn is_simplified(kind: &str, shape: &RawShape) -> bool {
    let is_exact = matches!(
        shape,
        RawShape::Geom(Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Xline(_))
            | RawShape::Picture(_)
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
