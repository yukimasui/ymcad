//! 角を丸めたポリライン（Issue #143、ADR-0056）。辺を動かしても角の形を保ち、角の半径をまとめて変える。

use super::polyline::Polyline;
use super::segment::Segment;
use super::tolerance::gt_len;
use super::Vec2;

/// 2 つの辺がこれより向かい合って折り返すなら、間の円弧は角ではない（長円の端の半円など）。
/// 向きの内積で、154 度ほど。
const FOLDED_BACK: f64 = -0.9;
/// 円弧が辺となめらかにつながっていると見る、向きのずれ [ラジアン]。目には見えないが、よその図面の丸めは通す。
const SMOOTH: f64 = 0.001;

/// 2 つの直線の辺をつなぐ、円弧の辺 `arc`。その前後の辺の番号と向き。
struct Corner {
    arc: usize,
    before: (usize, Vec2),
    after: (usize, Vec2),
}

fn corner_at(p: &Polyline, segments: &[Segment], arc: usize) -> Option<Corner> {
    if !matches!(segments.get(arc)?, Segment::Arc(_)) {
        return None;
    }
    let count = segments.len();
    let before = match arc.checked_sub(1) {
        Some(before) => before,
        None => p.closed.then(|| count - 1)?,
    };
    let after = if p.closed { (arc + 1) % count } else { arc + 1 };
    let straight = |i: usize| match segments.get(i)? {
        Segment::Line(l) => Some((i, l.dir()?)),
        Segment::Arc(_) => None,
    };
    let (before, after) = (straight(before)?, straight(after)?);
    (before.0 != after.0 && before.1.dot(after.1) > FOLDED_BACK).then_some(Corner {
        arc,
        before,
        after,
    })
}

/// 直線の辺 `edge` を `by` だけ動かす。隣が角の円弧なら、円弧ごと動かして角の形を保つ。
///
/// 円弧の先の辺まで丸ごと動いてしまう形（長円・扇形など）では、辺の両端だけを動かす。円弧は弦に合わせて
/// 伸び縮みする。
///
/// 動かしすぎて、円弧の先の辺が裏返る（角どうしがぶつかる）なら `None`。
#[must_use]
pub fn move_edge(p: &Polyline, edge: usize, by: Vec2) -> Option<Polyline> {
    let mut moved = p.clone();
    let vertices = moved_with_edge(p, edge);
    let keeps_corners = vertices.len() > 2;
    for i in vertices {
        moved.vertices[i].point += by;
    }
    let is_turned = |(old, new): (Segment, Segment)| match (old, new) {
        (Segment::Line(old), Segment::Line(new)) => old.vector().dot(new.vector()) <= 0.0,
        _ => false,
    };
    let collides = keeps_corners && p.segments().zip(moved.segments()).any(is_turned);
    (!collides).then_some(moved)
}

/// 直線の辺 `edge` を動かすと、隣の円弧の形が変わるか。
#[must_use]
pub fn bends_beside(p: &Polyline, edge: usize) -> bool {
    let moved = moved_with_edge(p, edge);
    let n = p.vertices.len();
    let is_bent = |(i, s): (usize, Segment)| {
        matches!(s, Segment::Arc(_)) && moved.contains(&i) != moved.contains(&((i + 1) % n))
    };
    p.segments().enumerate().any(is_bent)
}

/// 直線の辺 `edge` と一緒に動く頂点（[`move_edge`]）。
#[must_use]
pub fn moved_with_edge(p: &Polyline, edge: usize) -> Vec<usize> {
    let n = p.vertices.len();
    let segments: Vec<Segment> = p.segments().collect();
    let ends = vec![edge, (edge + 1) % n];
    let mut moved = ends.clone();
    // 円弧の先の辺の、動かない側の端。
    let mut fixed = Vec::new();
    for corner in (0..segments.len()).filter_map(|i| corner_at(p, &segments, i)) {
        if corner.before.0 == edge {
            moved.push(corner.after.0);
            fixed.push((corner.after.0 + 1) % n);
        } else if corner.after.0 == edge {
            moved.push(corner.arc);
            fixed.push(corner.before.0);
        }
    }
    if fixed.iter().any(|i| moved.contains(i)) {
        return ends;
    }
    moved
}

/// なめらかに丸めた角。
fn round_corners(p: &Polyline) -> Vec<(Corner, f64)> {
    let segments: Vec<Segment> = p.segments().collect();
    let is_smooth = |a: Vec2, b: Vec2| a.dot(b) > 0.0 && a.cross(b).abs() < SMOOTH;
    let corners = (0..segments.len()).filter_map(|i| {
        let corner = corner_at(p, &segments, i)?;
        let Segment::Arc(arc) = &segments[i] else {
            return None;
        };
        let joins = is_smooth(corner.before.1, arc.start_direction())
            && is_smooth(arc.end_direction(), corner.after.1);
        joins.then(|| (corner, arc.radius()))
    });
    corners.collect()
}

/// 丸めた角の半径を、辺の順に。丸めた角が無ければ空。
#[must_use]
pub fn corner_radii(p: &Polyline) -> Vec<f64> {
    round_corners(p).into_iter().map(|(_, r)| r).collect()
}

/// 丸めた角をすべて半径 `radius` にした形。辺の乗っている線は変わらない。
///
/// # Errors
///
/// 角どうしがぶつかって辺が残らないなら、使える半径の限り（この値は含まない）。
pub fn with_corner_radius(p: &Polyline, radius: f64) -> Result<Polyline, f64> {
    let corners = round_corners(p);
    let mut moved = p.clone();
    let n = p.vertices.len();
    // 辺ごとの、角を丸める前の長さと、半径 1 あたりに角が使う長さ。
    let mut sides: Vec<(f64, f64)> = p.segments().map(|s| (s.length(), 0.0)).collect();
    for (corner, now) in &corners {
        let turn = corner.before.1.cross(corner.after.1);
        let turn = turn.atan2(corner.before.1.dot(corner.after.1)).abs();
        let reach = (turn / 2.0).tan();
        for (side, _) in [corner.before, corner.after] {
            sides[side].0 += now * reach;
            sides[side].1 += reach;
        }
        let by = (radius - now) * reach;
        moved.vertices[corner.arc].point += corner.before.1 * -by;
        moved.vertices[(corner.arc + 1) % n].point += corner.after.1 * by;
    }
    let used = sides.iter().filter(|(_, reach)| *reach > 0.0);
    let limit = used.map(|(length, reach)| length / reach);
    let limit = limit.fold(f64::INFINITY, f64::min);
    if gt_len(limit, radius) {
        Ok(moved)
    } else {
        Err(limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::tolerance::eq_len;
    use crate::geom::{Point2, PolyVertex};

    fn rounded() -> Polyline {
        Polyline::rounded_rectangle(Point2::ORIGIN, Point2::new(100.0, 50.0), 10.0).unwrap()
    }

    fn same(a: &Polyline, b: &Polyline) -> bool {
        let pairs = a.vertices.iter().zip(&b.vertices);
        a.vertices.len() == b.vertices.len()
            && pairs
                .into_iter()
                .all(|(a, b)| a.point.eq_tol(b.point) && eq_len(a.bulge, b.bulge))
    }

    /// 角丸の矩形の辺を外へ引くと、その分だけ大きい角丸の矩形になる。4 辺とも。
    #[test]
    fn moving_an_edge_keeps_the_corners() {
        let (a, b) = (Point2::ORIGIN, Point2::new(100.0, 50.0));
        let wanted = [
            (Vec2::new(0.0, -7.0), Point2::new(0.0, -7.0), b),
            (Vec2::new(7.0, 0.0), a, Point2::new(107.0, 50.0)),
            (Vec2::new(0.0, 7.0), a, Point2::new(100.0, 57.0)),
            (Vec2::new(-7.0, 0.0), Point2::new(-7.0, 0.0), b),
        ];
        let p = rounded();
        for (edge, (by, a, b)) in [0, 2, 4, 6].into_iter().zip(wanted) {
            assert!(matches!(p.segments().nth(edge), Some(Segment::Line(_))));
            let moved = move_edge(&p, edge, by).unwrap();
            let wanted = Polyline::rounded_rectangle(a, b, 10.0).unwrap();
            assert!(same(&moved, &wanted), "辺 {edge}: {moved:?}");
            assert!(!bends_beside(&p, edge));
        }
        // 右の辺を左へ 80 引くと、角どうしがぶつかる。
        assert!(move_edge(&p, 2, Vec2::new(-79.0, 0.0)).is_some());
        assert!(move_edge(&p, 2, Vec2::new(-81.0, 0.0)).is_none());
    }

    /// 角でない円弧は連れて行かない。長円・コの字は幅が変わり、扇形は辺だけが動く。
    #[test]
    fn arcs_that_are_not_corners_stretch() {
        let v = |x, y, bulge| PolyVertex::new(Point2::new(x, y), bulge);
        let slot = [
            v(0.0, 0.0, 0.0),
            v(50.0, 0.0, 1.0),
            v(50.0, 20.0, 0.0),
            v(0.0, 20.0, 1.0),
        ];
        let sector = [v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.4), v(0.0, 10.0, 0.0)];
        let by = Vec2::new(0.0, -6.0);
        for (vertices, closed) in [
            (&slot[..], true),
            (&slot[..3], false),
            (&slot[..], false),
            (&sector[..], true),
        ] {
            let p = Polyline::with_bulges(vertices.to_vec(), closed);
            let moved = move_edge(&p, 0, by).unwrap();
            for (i, (a, b)) in p.vertices.iter().zip(&moved.vertices).enumerate() {
                let wanted = if i < 2 { a.point + by } else { a.point };
                assert!(b.point.eq_tol(wanted), "{vertices:?} の {i}");
            }
            assert!(bends_beside(&p, 0));
        }
        // 直線だけの矩形は、今までどおり。
        let sharp = Polyline::rectangle(Point2::ORIGIN, Point2::new(10.0, 10.0));
        assert!(!bends_beside(&sharp, 0));
    }

    /// 半径を変えた形は、その半径で描いた角丸の矩形と同じ。大きすぎれば限りを返す。
    #[test]
    fn a_new_radius_matches_a_fresh_rectangle() {
        let (a, b) = (Point2::ORIGIN, Point2::new(100.0, 50.0));
        for radius in [0.5, 10.0, 24.0] {
            let wanted = Polyline::rounded_rectangle(a, b, radius).unwrap();
            let made = with_corner_radius(&rounded(), radius).unwrap();
            assert!(same(&made, &wanted), "{radius}: {made:?}");
        }
        for radius in [25.0, 80.0] {
            let limit = with_corner_radius(&rounded(), radius).unwrap_err();
            assert!(eq_len(limit, 25.0), "{limit}");
        }
    }

    /// 半径が違う角もそろう。直角でない角・開いたポリライン・逆回りでも、辺の乗っている線は変わらない。
    #[test]
    fn uneven_corners_become_even() {
        let sharp = [(0.0, 0.0), (80.0, 0.0), (120.0, 60.0), (10.0, 90.0)];
        for closed in [true, false] {
            for flip in [1.0, -1.0] {
                let corner = |i: usize| Point2::new(sharp[i % 4].0, sharp[i % 4].1 * flip);
                let round = |radius: [f64; 4]| {
                    let mut vertices = Vec::new();
                    for (i, r) in radius.into_iter().enumerate() {
                        if !closed && (i == 0 || i == 3) {
                            vertices.push(PolyVertex::from(corner(i)));
                            continue;
                        }
                        let into = (corner(i) - corner(i + 3)).normalized().unwrap();
                        let out = (corner(i + 1) - corner(i)).normalized().unwrap();
                        let turn = into.cross(out).atan2(into.dot(out));
                        let reach = r * (turn.abs() / 2.0).tan();
                        let from = corner(i) - into * reach;
                        vertices.push(PolyVertex::new(from, (turn / 4.0).tan()));
                        vertices.push(PolyVertex::from(corner(i) + out * reach));
                    }
                    Polyline::with_bulges(vertices, closed)
                };
                let uneven = round([3.0, 5.0, 8.0, 12.0]);
                assert_eq!(corner_radii(&uneven).len(), if closed { 4 } else { 2 });
                let made = with_corner_radius(&uneven, 6.0).unwrap();
                assert!(same(&made, &round([6.0; 4])), "{closed} {flip}: {made:?}");
            }
        }
    }
}
