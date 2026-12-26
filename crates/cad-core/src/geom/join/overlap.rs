//! 重なっている、同じ直線の上の線分と、同じ円の上の円弧を 1 つにする。まったく同じポリラインも 1 本にする。
//!
//! 端で接しているだけのものは、端をつなぐところ（[`super::reach`]）で 1 つになる。そこにほかの線の端も
//! 集まっていれば、どれとつなぐかをまとめて決めるため。

use std::f64::consts::TAU;

use super::{around, is_full, Strand, Tree};
use crate::entity::Geometry;
use crate::geom::tolerance::wrap_2pi;
use crate::geom::trim::meet::Carrier;
use crate::geom::{Aabb, Arc, Circle, Line, Point2, Polyline, Segment};

/// つなぐ線と、短すぎて使えない図形の番号。線は、含む図形の番号のいちばん小さい順に並ぶ。
pub(super) fn strands(geoms: &[&Geometry], near: f64) -> (Vec<Strand>, Vec<usize>) {
    let (mut lines, mut arcs, mut polylines) = (Vec::new(), Vec::new(), Vec::new());
    let mut short = Vec::new();
    for (i, geom) in geoms.iter().enumerate() {
        match geom {
            Geometry::Line(l) if l.length() > near => lines.push((i, *l)),
            Geometry::Arc(a) if a.length() > near && !is_full(a) => arcs.push((i, *a)),
            Geometry::Polyline(p) if p.length() > near && !p.closed => polylines.push((i, p)),
            _ => short.push(i),
        }
    }

    let mut out = Vec::new();
    let line_box = |(_, l): &(usize, Line)| Aabb::new(l.a, l.b);
    for group in groups(&lines, line_box, near, |a, b| overlaps(&a.1, &b.1, near)) {
        let all: Vec<Line> = group.iter().map(|k| lines[*k].1).collect();
        out.push(Strand::new(
            Geometry::Line(whole_line(&all)),
            group.iter().map(|k| lines[*k].0).collect(),
        ));
    }
    let arc_box = |(_, a): &(usize, Arc)| a.bbox();
    for group in groups(&arcs, arc_box, near, |a, b| shares_circle(&a.1, &b.1, near)) {
        let all: Vec<Arc> = group.iter().map(|k| arcs[*k].1).collect();
        out.push(Strand::new(
            whole_arc(&all, near),
            group.iter().map(|k| arcs[*k].0).collect(),
        ));
    }
    let bounds = |(_, p): &(usize, &Polyline)| p.bbox();
    for group in groups(&polylines, bounds, near, |a, b| is_copy(a.1, b.1, near)) {
        out.push(Strand::new(
            Geometry::Polyline(polylines[group[0]].1.clone()),
            group.iter().map(|k| polylines[*k].0).collect(),
        ));
    }
    out.sort_by_key(|s| s.members[0]);
    (out, short)
}

/// `same` が当てはまるものどうしをたどって分けた組。組の中も、組の先頭も、番号の順。
fn groups<T>(
    items: &[T],
    bounds: impl Fn(&T) -> Aabb,
    near: f64,
    same: impl Fn(&T, &T) -> bool,
) -> Vec<Vec<usize>> {
    let boxes: Vec<Aabb> = items.iter().map(|t| bounds(t).expanded(near)).collect();
    let tree = Tree::new(boxes.iter().copied().zip(0..).collect());
    let mut taken = vec![false; items.len()];
    let mut groups = Vec::new();
    for first in 0..items.len() {
        if std::mem::replace(&mut taken[first], true) {
            continue;
        }
        let mut group = vec![first];
        let mut next = 0;
        while let Some(&i) = group.get(next) {
            next += 1;
            let touching = |b: &Aabb| b.intersects(&boxes[i]);
            tree.visit(touching, |j| {
                if !taken[j] && same(&items[i], &items[j]) {
                    taken[j] = true;
                    group.push(j);
                }
            });
        }
        group.sort_unstable();
        groups.push(group);
    }
    groups
}

/// 同じ直線の上にあり、重なっているか。
fn overlaps(a: &Line, b: &Line, near: f64) -> bool {
    let (long, short) = if a.length() >= b.length() {
        (a, b)
    } else {
        (b, a)
    };
    let Some(dir) = long.dir() else {
        return false;
    };
    let (p, q) = (short.a - long.a, short.b - long.a);
    if dir.cross(p).abs() > near || dir.cross(q).abs() > near {
        return false;
    }
    let (s, t) = (dir.dot(p), dir.dot(q));
    s.min(t) < long.length() - near && s.max(t) > near
}

/// 全部を覆う 1 本。向きは先頭のものに合わせる。
fn whole_line(lines: &[Line]) -> Line {
    let longest = lines
        .iter()
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap_or(&lines[0]);
    let Some(dir) = lines[0].dir() else {
        return lines[0];
    };
    let at = |p: &Point2| dir.dot(*p - longest.a);
    let ends = || lines.iter().flat_map(|l| [l.a, l.b]);
    let first = ends().min_by(|p, q| at(p).total_cmp(&at(q)));
    let last = ends().max_by(|p, q| at(p).total_cmp(&at(q)));
    match (first, last) {
        (Some(a), Some(b)) => Line::new(a, b),
        _ => lines[0],
    }
}

/// 同じ円の上にあるか。
pub(super) fn is_same_circle(a: &Arc, b: &Arc, near: f64) -> bool {
    let (long, short) = if a.length() >= b.length() {
        (a, b)
    } else {
        (b, a)
    };
    // 短い弧は中心と半径の誤差が大きいので、弧の上の点で比べる。
    let on = Circle::new(long.center, long.radius);
    [short.start_point(), short.mid_point(), short.end_point()]
        .iter()
        .all(|p| (p.dist(on.center) - on.radius).abs() <= near)
}

/// 同じ円の上にあり、重なっているか。
fn shares_circle(a: &Arc, b: &Arc, near: f64) -> bool {
    if !is_same_circle(a, b, near) {
        return false;
    }
    let slack = near / a.radius;
    let from = wrap_2pi(b.start_angle - a.start_angle);
    from < a.sweep() - slack || from + b.sweep() > TAU + slack
}

/// 全部を覆う円弧か、1 周していれば円。
fn whole_arc(arcs: &[Arc], near: f64) -> Geometry {
    let longest = arcs
        .iter()
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap_or(&arcs[0]);
    let slack = near / longest.radius;
    let mut spans: Vec<(f64, &Arc)> = arcs
        .iter()
        .map(|a| (wrap_2pi(a.start_angle - longest.start_angle), a))
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));

    // いちばん長い弧の始まりから 1 周たどる。途切れるのは多くても 1 か所。その先の弧は 1 周して始まりへ
    // つながり、どれもいちばん長い弧を越えない。
    let (mut start, mut end) = (longest, longest);
    let mut reach = longest.sweep();
    let mut broken = false;
    for (from, arc) in spans {
        if from > reach + slack {
            start = arc;
            broken = true;
            break;
        }
        if from + arc.sweep() > reach {
            reach = from + arc.sweep();
            end = arc;
        }
    }
    let (center, radius) = (longest.center, longest.radius);
    if !broken && reach >= TAU - slack {
        return Geometry::Circle(Circle::new(center, radius));
    }
    Geometry::Arc(Arc::new(center, radius, start.start_angle, end.end_angle))
}

/// 頂点までまったく同じ線か。向きは逆でもよい。
fn is_copy(a: &Polyline, b: &Polyline, near: f64) -> bool {
    let same = |a: &Polyline, b: &Polyline| {
        a.vertices.len() == b.vertices.len()
            && a.segments().zip(b.segments()).all(|(s, t)| {
                s.start().dist(t.start()) <= near
                    && s.end().dist(t.end()) <= near
                    && s.midpoint().dist(t.midpoint()) <= near
            })
    };
    same(a, b) || same(a, &b.reversed())
}

/// `a` の終わりから `b` の始まりへ進むと、同じ線の上を戻ってしまうか。
pub(super) fn doubles_back(a: &Segment, b: &Segment, near: f64) -> bool {
    let (Some(u), Some(v)) = (a.end_direction(), b.start_direction()) else {
        return false;
    };
    if u.dot(v) >= 0.0 {
        return false;
    }
    let (long, short) = if a.length() >= b.length() {
        (a, b)
    } else {
        (b, a)
    };
    let on = |p: Point2| Carrier::of(long).is_some_and(|c| c.offset(p).abs() <= near);
    on(short.start()) && on(short.midpoint()) && on(short.end())
}

/// 点の木。
pub(super) fn tree_of(points: impl Iterator<Item = (usize, Point2)>) -> Tree {
    Tree::new(points.map(|(i, p)| (around(p, 0.0), i)).collect())
}
