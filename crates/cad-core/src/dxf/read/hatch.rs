//! `HATCH` を塗りにする（ADR-0062 の決定 8）。
//!
//! `HATCH` のデータは、同じグループコードが、輪・模様・ハッチの起点のどれにも出てくる。並び順で見分ける。
//! 書いてある数（輪の数・頂点の数）は信用せず、並んでいるものを読む。

use std::collections::VecDeque;
use std::f64::consts::TAU;

use super::curve::{self, add_point, number, Budget, COARSE_RATIO};
use super::{Pair, RawShape};
use crate::dxf::deg_to_rad;
use crate::entity::Geometry;
use crate::geom::fill;
use crate::geom::tolerance::is_zero_len;
use crate::geom::{Aabb, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2};

/// 次の辺が順に並んでいないときに、つながる辺を探す範囲。
const SEARCH: usize = 100;
/// 輪の入れ子を、図形から調べる輪の数の上限。超えたら、書いてある印だけで決める。
const MAX_NESTED: usize = 300;
/// 輪の入れ子を、図形から調べる頂点の数の上限（輪を全部合わせて）。頂点の数 × 輪の数だけ手間がかかる。
const MAX_NESTED_VERTICES: usize = 20_000;

/// 輪が、いちばん外側のものだという印（92）。
const IS_EXTERNAL: i32 = 1;
/// 輪が、頂点を並べた折れ線だという印（92）。
const IS_POLYLINE: i32 = 2;
/// 輪が、文字の枠だという印（92）。文字に模様が重ならないように抜く所で、それ自身は塗らない。
const IS_TEXT_BOX: i32 = 8;
/// 輪が、外側の輪のすぐ内側の穴だという印（92）。
const IS_OUTERMOST: i32 = 16;

/// 輪 1 つぶんの辺。
#[derive(Default)]
struct Boundary {
    flags: i32,
    /// 辺をつないだもの。閉じているとは限らない。
    paths: Vec<Polyline>,
}

/// 塗りの色が、だんだん変わるか（1 色で読む）。
pub(super) fn is_gradient(attrs: &[Pair<'_>]) -> bool {
    attrs.iter().any(|p| p.code == 450 && p.value == "1")
}

/// `HATCH` の中身（`100 AcDbHatch` の後ろ）を読む。塗れないものは輪郭の線にし、線も無ければ `None`。
pub(super) fn hatch(attrs: &[Pair<'_>], budget: &mut Budget) -> Option<RawShape> {
    let mut rest = attrs;
    let mut is_solid = false;
    // 最初の輪までは、高さ（10〜30）・向き・模様の名前など。
    while let Some((p, after)) = rest.split_first() {
        if p.code == 92 {
            break;
        }
        if p.code == 70 {
            is_solid = p.value == "1";
        }
        rest = after;
    }
    let mut boundaries = Vec::new();
    while let Some((p, after)) = rest.split_first().filter(|(p, _)| p.code == 92) {
        let len = after.iter().take_while(|p| is_boundary_code(p.code));
        let (data, after) = after.split_at(len.count());
        rest = after;
        let flags = p.value.parse().unwrap_or(0);
        let paths = if flags & IS_POLYLINE != 0 {
            vec![polyline(data)]
        } else {
            chained(edges(data, budget)?)
        };
        boundaries.push(Boundary { flags, paths });
    }
    let paths = || boundaries.iter().flat_map(|b| &b.paths);
    let is_empty = paths().all(|l| l.vertices.is_empty());
    if is_empty {
        return None;
    }
    let is_finite = |v: &PolyVertex| {
        [v.point.x, v.point.y, v.bulge]
            .iter()
            .all(|n| n.is_finite())
    };
    let is_broken = !paths().flat_map(|l| &l.vertices).all(is_finite);
    let is_open = paths().any(|l| !l.closed);
    let outlines = |boundaries: Vec<Boundary>| {
        let paths = boundaries.into_iter().flat_map(|b| b.paths);
        let paths = paths.filter(|l| l.vertices.len() > 1);
        let paths: Vec<_> = paths.map(Geometry::Polyline).collect();
        (!paths.is_empty()).then_some(RawShape::Lines(paths))
    };
    // 値の壊れたものは、線のまま渡せば、壊れた図形として数えられる。
    if is_broken || is_open {
        return outlines(boundaries);
    }

    let style = rest.iter().find(|p| p.code == 75).map_or("0", |p| p.value);
    let loops = shown(&boundaries, style);
    let fill = if is_solid {
        HatchFill::Solid
    } else {
        HatchFill::Lines(pattern(rest))
    };
    match Hatch::new(loops, fill) {
        Ok(hatch) => Some(RawShape::Geom(Geometry::Hatch(hatch))),
        Err(_) => outlines(boundaries),
    }
}

/// 輪のデータに使うグループコードか。
fn is_boundary_code(code: i32) -> bool {
    matches!(
        code,
        10..=13 | 20..=23 | 30 | 40 | 42 | 50 | 51 | 72..=74 | 93..=97 | 330
    )
}

/// 頂点を並べた輪。閉じていないと書いてあっても、塗るときは閉じている。
fn polyline(data: &[Pair<'_>]) -> Polyline {
    let mut vertices: Vec<PolyVertex> = Vec::new();
    for &p in data {
        match (p.code, vertices.last_mut()) {
            (10, _) => vertices.push(PolyVertex::from(Point2::new(number(p), 0.0))),
            (20, Some(last)) => last.point.y = number(p),
            (42, Some(last)) => last.bulge = number(p),
            _ => {}
        }
    }
    closed(Polyline::with_bulges(vertices, true))
}

/// 輪の辺を、ばらばらの線として読む。曲線が多すぎれば `None`。
fn edges(data: &[Pair<'_>], budget: &mut Budget) -> Option<Vec<Polyline>> {
    let starts = data.iter().enumerate().filter(|(_, p)| p.code == 72);
    let starts: Vec<usize> = starts.map(|(i, _)| i).collect();
    let ends = starts.iter().skip(1).copied().chain([data.len()]);
    let mut out = Vec::with_capacity(starts.len());
    for (start, end) in starts.iter().zip(ends) {
        let (kind, data) = (data[*start].value, &data[start + 1..end]);
        let edge = match kind {
            "1" => {
                let ends = points(data, 10).into_iter().chain(points(data, 11));
                Some(Geometry::Polyline(Polyline::new(ends.collect(), false)))
            }
            "2" => arc(data, budget),
            "3" => ellipse(data, budget),
            "4" => spline(data, budget),
            _ => None,
        };
        if budget.is_over {
            return None;
        }
        // 点に潰れた辺は無くてもよい。値の壊れた辺は、輪が閉じなくなる。
        out.extend(edge.and_then(as_path));
    }
    Some(out)
}

/// `code`（x）と `code + 10`（y）の点。
fn points(data: &[Pair<'_>], code: i32) -> Vec<Point2> {
    let mut points = Vec::new();
    for p in data {
        if p.code == code || p.code == code + 10 {
            add_point(&mut points, *p, p.code == code);
        }
    }
    points
}

/// 円弧と楕円の辺の、始まりと終わりの角度 [rad]。時計回り（73 が 0）なら、角度も時計回りに測ってある。
fn angles(data: &[Pair<'_>]) -> (f64, f64, bool) {
    let (mut from, mut to, mut is_ccw) = (0.0, 360.0, true);
    for &p in data {
        match p.code {
            50 => from = number(p),
            51 => to = number(p),
            73 => is_ccw = p.value != "0",
            _ => {}
        }
    }
    (deg_to_rad(from), deg_to_rad(to), is_ccw)
}

fn first_number(data: &[Pair<'_>], code: i32) -> f64 {
    let first = data.iter().find(|p| p.code == code);
    first.map_or(f64::NAN, |p| number(*p))
}

fn arc(data: &[Pair<'_>], budget: &mut Budget) -> Option<Geometry> {
    let center = *points(data, 10).first()?;
    let radius = first_number(data, 40);
    let across = Vec2::new(radius, 0.0);
    curved(data, center, across, radius, |angle| angle, budget)
}

fn ellipse(data: &[Pair<'_>], budget: &mut Budget) -> Option<Geometry> {
    let center = *points(data, 10).first()?;
    let major = points(data, 11).first()?.to_vec();
    let ratio = first_number(data, 40);
    // 50 と 51 は、中心から見た向き。楕円のパラメータに直す。
    let parameter = |angle: f64| {
        let within = (angle.sin() / ratio).atan2(angle.cos());
        // 何周目かは、元の角度に合わせる。
        within + ((angle - within) / TAU).round() * TAU
    };
    curved(data, center, major, major.len() * ratio, parameter, budget)
}

/// 中心・長軸・短軸の長さ・角度（`parameter` で楕円のパラメータに直す）で決まる弧。
fn curved(
    data: &[Pair<'_>],
    center: Point2,
    major: Vec2,
    minor: f64,
    parameter: impl Fn(f64) -> f64,
    budget: &mut Budget,
) -> Option<Geometry> {
    let (from, to, is_ccw) = angles(data);
    let up = major.normalized()?.perp() * if is_ccw { minor } else { -minor };
    let (from, to) = (parameter(from), parameter(to));
    curve::elliptical(center, major, up, (from, to), budget)
}

/// スプラインの辺。`SPLINE` とは、次数・重み・種類のグループコードが違う。
fn spline(data: &[Pair<'_>], budget: &mut Budget) -> Option<Geometry> {
    // どれも同じ重みなら、無いのと同じ。全部に -1 を書くソフトがある。
    let mut weights = data.iter().filter(|p| p.code == 42).map(|p| p.value);
    let first = weights.next();
    let is_weighted = weights.any(|w| Some(w) != first);
    let renamed = data.iter().filter_map(|p| {
        let code = match p.code {
            94 => 71,
            42 if is_weighted => 41,
            40 | 10..=13 | 20..=23 => p.code,
            _ => return None,
        };
        Some(Pair { code, ..*p })
    });
    curve::spline(&renamed.collect::<Vec<_>>(), budget)
}

/// 辺 1 本を、つなげられる形にする。
fn as_path(edge: Geometry) -> Option<Polyline> {
    let bulged = |a, b, bulge| {
        Polyline::with_bulges(vec![PolyVertex::new(a, bulge), PolyVertex::from(b)], false)
    };
    match edge {
        Geometry::Line(Line { a, b }) => Some(Polyline::new(vec![a, b], false)),
        Geometry::Circle(c) => {
            let side = Vec2::new(c.radius, 0.0);
            let circle = bulged(c.center + side, c.center - side, 1.0);
            let mut circle = circle.with_closed(true);
            circle.vertices[1].bulge = 1.0;
            Some(circle)
        }
        Geometry::Arc(a) => {
            // 半円より大きい弧は、2 つに分ける（ふくらみは、1 周に近づくと限りなく大きくなる）。
            let half = (a.sweep() / 8.0).tan();
            let mut path = bulged(a.start_point(), a.mid_point(), half);
            path.vertices[1].bulge = half;
            path.vertices.push(PolyVertex::from(a.end_point()));
            Some(path)
        }
        Geometry::Polyline(p) => Some(p),
        _ => None,
    }
}

/// 端が重なる辺をつないで、輪にする。わずかなすき間は、直線でつなぐ。閉じなかったものは開いたまま返す。
///
/// 辺は、ふつう 1 周の順に並んでいるが、向きが逆のものや、順がばらばらのもの、輪が 2 つ以上入ったものがある。
fn chained(edges: Vec<Polyline>) -> Vec<Polyline> {
    let points = || edges.iter().flat_map(Polyline::points);
    let gap = Aabb::from_points(points()).size().len() * COARSE_RATIO;
    let (mut out, open): (Vec<_>, Vec<_>) = edges.into_iter().partition(|e| e.closed);
    let mut rest: VecDeque<Polyline> = open.into();
    while let Some(mut path) = rest.pop_front() {
        // 1 本目の辺は、どちらの端から先へ進むか決まっていない。
        let mut is_first = true;
        loop {
            let [start, end] = ends(&path);
            if path.vertices.len() > 2 && start.eq_tol(end) {
                break;
            }
            let joins = |next: &Polyline| {
                let [a, b] = ends(next);
                let near = |p: Point2, q: Point2| p.dist(q) <= gap;
                near(end, a) || near(end, b) || (is_first && (near(start, a) || near(start, b)))
            };
            let Some(at) = rest.iter().take(SEARCH).position(joins) else {
                break;
            };
            let mut next = rest.remove(at).expect("いま見つけた");
            let [a, b] = ends(&next);
            if end.dist(a).min(end.dist(b)) > gap {
                path = path.reversed();
            }
            let [_, end] = ends(&path);
            if end.dist(b) < end.dist(a) {
                next = next.reversed();
            }
            path.vertices.pop();
            path.vertices.append(&mut next.vertices);
            is_first = false;
        }
        let [start, end] = ends(&path);
        if start.dist(end) <= gap {
            path.vertices.pop();
            path = closed(path);
        }
        // 点に潰れた辺の残りは、塗る所が無い。
        if !path.closed || path.can_close() {
            out.push(path);
        }
    }
    out
}

fn ends(path: &Polyline) -> [Point2; 2] {
    let at = |v: Option<&PolyVertex>| v.map_or(Point2::ORIGIN, |v| v.point);
    [at(path.vertices.first()), at(path.vertices.last())]
}

/// 閉じた輪にする。始点を終わりにもう一度書いてあれば、1 つにする。
fn closed(mut path: Polyline) -> Polyline {
    let [start, end] = ends(&path);
    if path.vertices.len() > 1 && start.eq_tol(end) {
        path.vertices.pop();
    }
    path.with_closed(true)
}

/// 島の扱い（75）に従って、塗るのに使う輪だけを残す。
///
/// 0 は偶奇で決めるので、そのまま。1 は、いちばん外側の輪と、そのすぐ内側の穴だけ（穴の中の島は塗らない）。
/// 2 は、いちばん外側の輪だけ（穴も塗る）。印（92）は、書いていないソフトが多いので、輪の入れ子を図形から調べる。
fn shown(boundaries: &[Boundary], style: &str) -> Vec<Polyline> {
    let all = boundaries
        .iter()
        .flat_map(|b| b.paths.iter().map(|l| (b.flags, l)))
        // 面積の無い輪は、塗る所を変えない。
        .filter(|(_, l)| Hatch::new(vec![(*l).clone()], HatchFill::Solid).is_ok());
    let all: Vec<(i32, &Polyline)> = all.collect();
    let deepest = match style {
        "1" => 1,
        "2" => 0,
        _ => usize::MAX,
    };
    let vertices: usize = all.iter().map(|(_, l)| l.vertices.len()).sum();
    let is_heavy = all.len() > MAX_NESTED || vertices > MAX_NESTED_VERTICES;
    let is_shown = |i: usize| {
        let is_text_box = all[i].0 & IS_TEXT_BOX != 0;
        if deepest == usize::MAX && !is_text_box {
            return true;
        }
        if is_heavy {
            let shown = match deepest {
                0 => IS_EXTERNAL,
                1 => IS_EXTERNAL | IS_OUTERMOST,
                _ => return true,
            };
            return all[i].0 & shown != 0;
        }
        let others = all.iter().enumerate().filter(|(k, _)| *k != i);
        let depth = others.filter(|(_, (_, outer))| is_within(all[i].1, outer));
        let depth = depth.count();
        depth <= deepest && !(is_text_box && depth == 0)
    };
    let shown = (0..all.len()).filter(|i| is_shown(*i));
    shown.map(|i| all[i].1.clone()).collect()
}

/// `inner` が `outer` の中にあるか。縁で接することがあるので、いくつかの頂点の多いほうで決める。
fn is_within(inner: &Polyline, outer: &Polyline) -> bool {
    if inner == outer || !outer.bbox().contains_aabb(&inner.bbox()) {
        return false;
    }
    let step = inner.vertices.len().div_ceil(7);
    let samples = inner.segments().step_by(step);
    let (mut inside, mut outside) = (0, 0);
    for s in samples {
        if fill::is_inside(std::slice::from_ref(outer), s.midpoint()) {
            inside += 1;
        } else {
            outside += 1;
        }
    }
    inside > outside
}

/// 模様の線の束（78 個）。角度・間隔・破線は、模様の角度（52）と尺度（41）を当てはめた値で書いてある。
fn pattern(attrs: &[Pair<'_>]) -> Vec<HatchLine> {
    let mut lines: Vec<HatchLine> = Vec::new();
    for &p in attrs {
        if p.code == 53 {
            lines.push(HatchLine {
                angle: deg_to_rad(number(p)),
                base: Point2::ORIGIN,
                offset: Vec2::ZERO,
                dashes: Vec::new(),
            });
        }
        let Some(line) = lines.last_mut() else {
            continue;
        };
        match p.code {
            43 => line.base.x = number(p),
            44 => line.base.y = number(p),
            45 => line.offset.x = number(p),
            46 => line.offset.y = number(p),
            49 => line.dashes.push(number(p)),
            _ => {}
        }
    }
    // 使えない束（間隔が 0 など）だけを外す。ほかの束で、模様だとは分かる。
    lines.retain(|line| !is_zero_len(line.spacing()) && line.is_usable());
    lines
}

#[cfg(test)]
mod tests;
