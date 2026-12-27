//! 丸め・面取りをした後の「元の角」。どの図形の点でもないが、寸法はそこまでの外形を測っている（ADR-0069 決定 5）。
//!
//! 丸めの弧か面取りの線が両隣の辺につながっているときだけ、辺を延ばした交点を元の角とみなす。ただの
//! 延長の交点まで拾うと、たまたまそこにある寸法を引っぱる。

use std::collections::BTreeSet;

use super::{near, Change};
use crate::dimension::Dimension;
use crate::entity::{EntityId, EntityStore, Geometry};
use crate::geom::tolerance::{eq_angle, eq_len, gt_len, len_tolerance};
use crate::geom::{Arc, Line, Point2, Polyline, Segment, Vec2};

/// 辺の端と、そこから外へ延びる向き。
type Ray = (Point2, Vec2);

/// 2 つの辺を延ばした交点と、そこが両方の端より先にあるか。平行なら `None`。
fn crossing((p, u): Ray, (q, v): Ray) -> Option<(Point2, bool)> {
    let cross = u.cross(v);
    if eq_angle(cross, 0.0) {
        return None;
    }
    let (along_u, along_v) = ((q - p).cross(v) / cross, (q - p).cross(u) / cross);
    let is_ahead = gt_len(along_u, 0.0) && gt_len(along_v, 0.0);
    Some((p + u * along_u, is_ahead))
}

/// `ray` の先が、中心 `center` の弧になめらかにつながるか。
fn is_tangent((p, u): Ray, center: Point2) -> bool {
    eq_len(u.dot(p - center), 0.0)
}

/// 角を作る辺の、角へ向かう向きと長さ。
type Side = (Vec2, f64);

/// `new` が、`old` と同じ向きの辺か。長さは見ない。
fn is_parallel((old, _): Side, (new, len): Side) -> bool {
    eq_len(old.cross(new) * len, 0.0)
}

/// ポリラインの区間 1 つの両隣の辺が作る、元の角。
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    /// 両隣の辺を延ばした交点。
    pub at: Point2,
    /// 間の区間が、丸めか面取りか。
    pub is_cut: bool,
    /// 間の区間が弧なら、両隣になめらかにつながっているか。
    is_smooth: bool,
    sides: [Side; 2],
}

impl Corner {
    /// 形を変えた後の角 `new` の場所。元の角とみなせなくなったら `None`。
    ///
    /// 弧の端だけを引くと、辺が傾いて弧と折れてつながる。延ばした交点は、触っていない辺の寸法まで変える所へ動く。
    /// 辺が向きを変えずにずれただけなら、弧が折れていても、測りたい外形は決まる。
    pub(super) fn now(&self, new: Option<&Self>) -> Option<Point2> {
        let new = new?;
        let mut sides = self.sides.iter().zip(&new.sides);
        let is_corner = new.is_smooth || sides.all(|(old, new)| is_parallel(*old, *new));
        (is_corner || new.at.eq_tol(self.at)).then_some(new.at)
    }
}

/// ポリラインの区間ごとの、両隣の辺が作る角。
pub(super) fn corners(p: &Polyline) -> Vec<Option<Corner>> {
    let segments: Vec<Segment> = p.segments().collect();
    let n = segments.len();
    let corner = |i: usize| {
        let is_inside = p.closed || (i > 0 && i + 1 < n);
        if n < 3 || !is_inside {
            return None;
        }
        let (before, after) = (&segments[(i + n - 1) % n], &segments[(i + 1) % n]);
        let rays = [
            (before.end(), before.end_direction()?),
            (after.start(), after.start_direction()? * -1.0),
        ];
        let (at, is_ahead) = crossing(rays[0], rays[1])?;
        let is_arc = |s: &Segment| matches!(s, Segment::Arc(_));
        let is_smooth = match &segments[i] {
            Segment::Arc(a) => rays.iter().all(|r| is_tangent(*r, a.center())),
            Segment::Line(_) => true,
        };
        let is_chamfer = !is_arc(before) && !is_arc(after);
        Some(Corner {
            at,
            is_cut: is_ahead && is_smooth && (is_arc(&segments[i]) || is_chamfer),
            is_smooth,
            sides: [(rays[0].1, before.length()), (rays[1].1, after.length())],
        })
    };
    (0..n).map(corner).collect()
}

/// 場所で引ける並び。そろえて描いた図面では x が同じ点が多いので、[`near`] のように x だけで絞ると遅い。
pub(super) struct Spots<T> {
    items: Vec<T>,
    /// x の升目、y の順の、y と `items` の番号。
    sorted: Vec<(f64, usize)>,
    /// 点のある x の升目と、それが `sorted` のどこから始まるか。
    columns: Vec<(f64, usize)>,
}

impl<T> Spots<T> {
    pub(super) fn new(items: Vec<T>, at: impl Fn(&T) -> Point2) -> Self {
        let places = items.iter().map(at).enumerate();
        let mut sorted: Vec<_> = places.map(|(i, p)| (cell(p.x), p.y, i)).collect();
        sorted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut columns: Vec<(f64, usize)> = Vec::new();
        for (start, (x, ..)) in sorted.iter().enumerate() {
            if columns.last().is_none_or(|(last, _)| last != x) {
                columns.push((*x, start));
            }
        }
        Self {
            items,
            sorted: sorted.into_iter().map(|(_, y, i)| (y, i)).collect(),
            columns,
        }
    }

    /// 作ったときの順の、全部。
    pub(super) fn items(&self) -> &[T] {
        &self.items
    }

    /// `p` に重なるかもしれないもの。
    pub(super) fn near(&self, p: Point2) -> impl Iterator<Item = &T> {
        // `eq_len` の幅は両方の値で決まるので、少し広く取る。
        let reach = |v: f64| 2.0 * len_tolerance(v, v);
        let (low, high) = (p.y - reach(p.y), p.y + reach(p.y));
        // ふつうは 1 つか 2 つの升目に収まる。座標が何億もあると許す幅も広がり、間の升目にもまたがる。
        let (first, last) = (cell(p.x - reach(p.x)), cell(p.x + reach(p.x)));
        let from = self.columns.partition_point(|(x, _)| *x < first);
        let columns = self.columns[from..].iter().enumerate();
        let columns = columns.take_while(move |(_, (x, _))| *x <= last);
        columns.flat_map(move |(i, (_, start))| {
            let next = self.columns.get(from + i + 1);
            let end = next.map_or(self.sorted.len(), |(_, start)| *start);
            let column = &self.sorted[*start..end];
            let here = &column[column.partition_point(|(y, _)| *y < low)..];
            let here = here.iter().take_while(move |(y, _)| *y <= high);
            here.map(|(_, i)| &self.items[*i])
        })
    }
}

/// x の升目。1 を 1024 に分ける。`-0.0` は `0.0` にそろえる（`total_cmp` では別の升目になる）。
fn cell(x: f64) -> f64 {
    (x * 1024.0).floor() + 0.0
}

/// ばらばらの図形でできた、丸め・面取りの角。2 本の線と、その端どうしをつなぐ弧か線。
#[derive(Debug)]
pub(super) struct Joint<K> {
    /// 辺の線と、つながっている側が終点か。
    sides: [(K, bool); 2],
    via: K,
    /// 元の角。
    pub at: Point2,
}

fn as_line(geom: &Geometry) -> Option<&Line> {
    match geom {
        Geometry::Line(l) => Some(l),
        _ => None,
    }
}

/// 線の端（終点なら `is_end`）から、外へ。
fn ray(line: &Line, is_end: bool) -> Option<Ray> {
    let (from, to) = if is_end {
        (line.a, line.b)
    } else {
        (line.b, line.a)
    };
    Some((to, (to - from).normalized()?))
}

/// つなぐ弧か線の両端。
fn ends(via: &Geometry) -> Option<[Point2; 2]> {
    match via {
        Geometry::Line(l) => Some([l.a, l.b]),
        Geometry::Arc(a) => Some([a.start_point(), a.end_point()]),
        _ => None,
    }
}

impl<K: Copy + Ord> Joint<K> {
    /// `shapes` の中にある角を全部探す。
    pub(super) fn among<'a>(shapes: impl Iterator<Item = (K, &'a Geometry)>) -> Vec<Self> {
        Self::find(shapes, |_| true)
    }

    fn find<'a>(
        shapes: impl Iterator<Item = (K, &'a Geometry)>,
        is_wanted: impl Fn(Point2) -> bool,
    ) -> Vec<Self> {
        let mut vias: Vec<(K, [Point2; 2], Option<&Arc>)> = Vec::new();
        let mut line_ends: Vec<(Ray, K, bool)> = Vec::new();
        for (key, geom) in shapes {
            let arc = match geom {
                Geometry::Arc(a) => Some(a),
                _ => None,
            };
            if let Some(ends) = ends(geom) {
                vias.push((key, ends, arc));
            }
            if let Some(line) = as_line(geom) {
                let rays = [false, true].map(|end| Some((ray(line, end)?, key, end)));
                line_ends.extend(rays.into_iter().flatten());
            }
        }
        let line_ends = Spots::new(line_ends, |((p, _), ..)| *p);
        let mut joints = Vec::new();
        for (via, [start, end], arc) in vias {
            let at_end = |p: Point2| {
                let others = line_ends.near(p).copied();
                let others = others.filter(move |((q, _), key, _)| *key != via && q.eq_tol(p));
                others.filter(move |(ray, ..)| arc.is_none_or(|a| is_tangent(*ray, a.center)))
            };
            let mut others = at_end(end).peekable();
            // 1 点に何千本も集まっていても、反対の端に何もつながっていなければ、角は無い。
            if others.peek().is_none() {
                continue;
            }
            let others: Vec<_> = others.collect();
            for (one, a, a_end) in at_end(start) {
                for (other, b, b_end) in others.iter().copied().filter(|(_, b, _)| *b != a) {
                    if let Some((at, true)) = crossing(one, other) {
                        if is_wanted(at) {
                            let sides = [(a, a_end), (b, b_end)];
                            joints.push(Self { sides, via, at });
                        }
                    }
                }
            }
        }
        joints
    }

    /// 形が変わった後の、2 本の辺を延ばした交点。`old` は変える前の 2 本。
    ///
    /// つながりが切れたか、平行になったら `None`。弧と折れてつながったときは、[`Corner::now`] と同じ。
    pub(super) fn now<'a>(
        &self,
        get: &impl Fn(K) -> Option<&'a Geometry>,
        old: [Option<Line>; 2],
    ) -> Option<Point2> {
        let [a, b] = self.sides;
        let of = |(key, is_end): (K, bool)| ray(as_line(get(key)?)?, is_end);
        let rays = [of(a)?, of(b)?];
        let via = get(self.via)?;
        let [start, end] = ends(via)?;
        if !rays[0].0.eq_tol(start) || !rays[1].0.eq_tol(end) {
            return None;
        }
        let (at, _) = crossing(rays[0], rays[1])?;
        let is_smooth = match via {
            Geometry::Arc(arc) => rays.iter().all(|r| is_tangent(*r, arc.center)),
            _ => true,
        };
        let is_kept = |i: usize| {
            let old = old[i].and_then(|l| l.dir());
            let len = as_line(get(self.sides[i].0)?)?.length();
            old.map(|dir| is_parallel((dir, len), (rays[i].1, len)))
        };
        let is_corner = is_smooth || (is_kept(0)? && is_kept(1)?);
        (is_corner || at.eq_tol(self.at)).then_some(at)
    }

    /// 2 本の辺。
    pub(super) fn lines<'a>(&self, get: &impl Fn(K) -> Option<&'a Geometry>) -> [Option<Line>; 2] {
        self.sides.map(|(key, _)| as_line(get(key)?).copied())
    }

    /// この角の 2 本の辺。
    pub(super) fn on(&self) -> [K; 2] {
        self.sides.map(|(side, _)| side)
    }
}

impl Joint<EntityId> {
    /// 図面の角のうち、`dims` が測っているもの。
    pub(super) fn measured(entities: &EntityStore, dims: &[(EntityId, Dimension)]) -> Vec<Self> {
        let points = dims.iter().flat_map(|(_, d)| d.shape.measured_points());
        let mut points: Vec<Point2> = points.collect();
        points.sort_by(|a, b| a.x.total_cmp(&b.x));
        let is_wanted = |at: Point2| near(&points, at, |p| *p).iter().any(|p| p.eq_tol(at));
        Self::find(entities.iter().map(|(id, e)| (id, &e.geom)), is_wanted)
    }

    /// 形を変えた後（`get`）の角。辺が 2 本とも前（`old`）のままなら、間の弧だけを動かしても角は変わらない。
    pub(super) fn after<'a>(
        &self,
        get: &impl Fn(EntityId) -> Option<&'a Geometry>,
        old: [Option<Line>; 2],
    ) -> Option<Point2> {
        if self.lines(get) == old {
            return Some(self.at);
        }
        self.now(get, old)
    }

    /// `targets` だけが `by` 動いたときの角。
    pub(super) fn shifted(&self, targets: &BTreeSet<EntityId>, by: Vec2) -> Option<Point2> {
        let is_moved = |id: EntityId| targets.contains(&id);
        match self.sides.map(|(id, _)| is_moved(id)) {
            [false, false] => Some(self.at),
            [true, true] if is_moved(self.via) => Some(self.at + by),
            _ => None,
        }
    }
}

/// 角の行き先を、2 本の辺の変わり方に足す。`changes` は `targets` と同じ順。
pub(super) fn add_all<'a>(
    corners: impl Iterator<Item = (&'a Joint<EntityId>, Option<Point2>)>,
    changes: &mut [Change],
    targets: &BTreeSet<EntityId>,
) {
    let targets: Vec<EntityId> = targets.iter().copied().collect();
    for (joint, new) in corners {
        for id in joint.on() {
            if let Ok(i) = targets.binary_search(&id) {
                changes[i].add(joint.at, new);
            }
        }
    }
}

/// `targets` に、角を通して形の決まり方がつながっている辺を足したもの。
pub(super) fn with_lines(
    targets: &BTreeSet<EntityId>,
    joints: &[Joint<EntityId>],
) -> BTreeSet<EntityId> {
    let mut all = targets.clone();
    for joint in joints {
        let sides = joint.on();
        if sides
            .iter()
            .chain([&joint.via])
            .any(|id| targets.contains(id))
        {
            all.extend(sides);
        }
    }
    all
}
