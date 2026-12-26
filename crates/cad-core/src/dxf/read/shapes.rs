//! ymcad に同じ種類の無い図形を、今ある図形にする（ADR-0078）。

use super::{
    curve, hatch, leader, mesh, CommonAttrs, InsertRecord, Ocs, Pair, RawShape, Reader, Record,
};
use crate::dxf::encoding;
use crate::entity::Geometry;
use crate::geom::{Hatch, HatchFill, Line, Point2, Polyline, Vec2, Xline};

/// ここで読む種類。
pub(super) const KINDS: [&str; 15] = [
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
    "HATCH",
    "3DFACE",
    "XLINE",
];

/// 何本もの線になる図形を、まとめるグループの名前（後ろに番号を付ける）。1 本で済む種類は `None`。
pub(super) fn group_name(kind: &str) -> Option<&'static str> {
    match kind {
        "DIMENSION" | "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" => Some("寸法"),
        "ACAD_TABLE" => Some("表"),
        "LEADER" | "MULTILEADER" | "MLEADER" => Some("引き出し線"),
        "HATCH" => Some("ハッチング"),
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
        let dim = super::dimension::parse(reader, record).map(Box::new);
        return Some(RawShape::Picture(picture(reader, record), dim));
    }
    if matches!(record.kind, "SOLID" | "TRACE") {
        // 頂点は、折れ線の順ではなく、向かい合う辺を同じ向きに書く。
        let [a, b, c, d] = corners(record)?;
        return outline(&[a, b, d, c]).map(filled).map(RawShape::Geom);
    }
    if record.kind == "HATCH" {
        return hatch::hatch(hatch_data(record), &mut reader.curves);
    }
    // ほかはどれも、座標はワールド座標。
    common.ocs = Ocs::Identity;
    let attrs = &record.attrs[..];
    Some(match record.kind {
        "ELLIPSE" => RawShape::Geom(curve::ellipse(attrs, &mut reader.curves)?),
        "HELIX" => RawShape::Geom(curve::spline(
            part(attrs, "AcDbSpline"),
            &mut reader.curves,
        )?),
        "SPLINE" => RawShape::Geom(curve::spline(attrs, &mut reader.curves)?),
        "3DFACE" => face(record)?,
        "XLINE" => RawShape::Geom(Geometry::Xline(xline(record)?)),
        "LEADER" => RawShape::Lines(leader::leader(reader, record, common)?),
        _ => RawShape::Lines(leader::multileader(reader, record, common)?),
    })
}

/// `HATCH` だけのデータ。種類の印（100）を書かないソフトもある。
pub(super) fn hatch_data<'p, 'a>(record: &'p Record<'a>) -> &'p [Pair<'a>] {
    match part(&record.attrs, "AcDbHatch") {
        [] => &record.attrs,
        data => data,
    }
}

/// 輪郭の中を塗る。つぶれていて塗る所が無ければ、輪郭のまま。
fn filled(outline: Geometry) -> Geometry {
    match outline {
        Geometry::Polyline(ring) => match Hatch::new(vec![ring.clone()], HatchFill::Solid) {
            Ok(hatch) => Geometry::Hatch(hatch),
            Err(_) => Geometry::Polyline(ring),
        },
        flat => flat,
    }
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

/// 上書きすると、元の種類ではなくなるか。形や見た目の一部を省いて読んだものと、作図線（そのまま読めるが、
/// 書くときに長い線分になる）。`HATCH` も、書くときに線や `SOLID` のブロックになる。円や円弧ちょうどにできたものと、
/// 塗れた `SOLID` は、省いていない。
///
/// 絵がブロックにあるもの（寸法・表）は、絵を見つけたあとで数える（[`super::build`]）。
pub(super) fn is_simplified(kind: &str, shape: &RawShape) -> bool {
    let is_exact = matches!(
        shape,
        RawShape::Geom(Geometry::Circle(_) | Geometry::Arc(_)) | RawShape::Picture(..)
    );
    let is_solid = kind != "HATCH" && matches!(shape, RawShape::Geom(Geometry::Hatch(_)));
    KINDS.contains(&kind) && !(is_exact || is_solid)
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
