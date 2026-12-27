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

/// 丸めた角。2 つの直線の辺をつなぎ、どちらにもなめらかに続く円弧の辺 `arc`。その前後の辺の番号と向き。
struct Corner {
    arc: usize,
    radius: f64,
    before: (usize, Vec2),
    after: (usize, Vec2),
}

/// 区間 `arc` が丸めた角なら、それ。間に挟まった長さ 0 の区間（重ねて書いた頂点）は無いものとみなす。
fn corner_at(p: &Polyline, segments: &[Segment], arc: usize) -> Option<Corner> {
    let Segment::Arc(round) = segments.get(arc)? else {
        return None;
    };
    let count = segments.len();
    let (behind, ahead) = if p.closed {
        (count - 1, count - 1)
    } else {
        (arc, count - 1 - arc)
    };
    let straight = |steps: usize, at: &dyn Fn(usize) -> usize| {
        let mut near = (1..=steps).map(|k| at(k) % count);
        let i = near.find(|i| !segments[*i].is_degenerate())?;
        match &segments[i] {
            Segment::Line(l) => Some((i, l.dir()?)),
            Segment::Arc(_) => None,
        }
    };
    let before = straight(behind, &|k| arc + count - k)?;
    let after = straight(ahead, &|k| arc + k)?;
    let is_smooth = |a: Vec2, b: Vec2| a.dot(b) > 0.0 && a.cross(b).abs() < SMOOTH;
    let is_corner = before.0 != after.0
        && before.1.dot(after.1) > FOLDED_BACK
        && before.1.cross(after.1).abs() > SMOOTH
        && is_smooth(before.1, round.start_direction())
        && is_smooth(round.end_direction(), after.1)
        // 半周より大きく回る輪は、辺の曲がる角と円弧の回る角が合わない。
        && round.bulge().abs() < 1.0;
    is_corner.then(|| Corner {
        arc,
        radius: round.radius(),
        before,
        after,
    })
}

fn round_corners(p: &Polyline) -> Vec<Corner> {
    let segments: Vec<Segment> = p.segments().collect();
    let corners = (0..segments.len()).filter_map(|i| corner_at(p, &segments, i));
    corners.collect()
}

/// 頂点 `from` から `to` まで（両端を含む）。`n` 個で一回りする。
fn run(from: usize, to: usize, n: usize) -> impl Iterator<Item = usize> {
    (0..=(to + n - from) % n).map(move |k| (from + k) % n)
}

/// 辺を垂直に動かす向き（長さ 1）と、その向きに 1 動かしたときの、一緒に動く頂点の動き。
type Slide = (Vec2, Vec<(usize, Vec2)>);

/// 直線の辺 `edge` のとなりに丸めた角があるときの動かし方。無ければ `None`（どちらへも動かせる）。
///
/// 角の円弧は、先の辺に沿ってずらす。角が直角でなくても、半径も両どなりの辺とのつながりも変わらない。
fn slide(p: &Polyline, edge: usize) -> Option<Slide> {
    let n = p.vertices.len();
    let corners = round_corners(p);
    let behind = corners.iter().find(|c| c.after.0 == edge);
    let ahead = corners.iter().find(|c| c.before.0 == edge);
    let along = behind
        .map(|c| c.after.1)
        .or_else(|| ahead.map(|c| c.before.1))?;
    let across = along.perp();
    // 先の辺に沿ってどれだけずらせば、垂直に 1 動くか。角は `SMOOTH` より大きく曲がるので、0 では割らない。
    let along_next = |next: Vec2| next * (1.0 / next.dot(across));
    let mut moves = Vec::new();
    match behind {
        Some(c) => {
            let by = along_next(c.before.1);
            moves.extend(run(c.before.0 + 1, edge, n).map(|i| (i, by)));
        }
        None => moves.push((edge, across)),
    }
    let end = (edge + 1) % n;
    match ahead {
        Some(c) => {
            let by = along_next(c.after.1);
            moves.extend(run(end, c.after.0, n).map(|i| (i, by)));
        }
        None => moves.push((end, across)),
    }
    Some((across, moves))
}

/// 直線の辺 `edge` を動かせる向き（長さ 1）。どちらへも動かせるなら `None`。
///
/// となりに丸めた角がある辺は、辺に垂直にだけ動かす。斜めに動かすと、角のつなぎ目が折れる。
#[must_use]
pub fn edge_axis(p: &Polyline, edge: usize) -> Option<Vec2> {
    slide(p, edge).map(|(across, _)| across)
}

/// 直線の辺 `edge` を `by` だけ動かす。となりに丸めた角があれば、`by` のうち辺に垂直な分だけ動かし、
/// 角は半径もつながりもそのままで付いてくる。
///
/// 角ではない円弧（長円の端・扇形など）のとなりでは、辺の両端だけを動かす。円弧は弦に合わせて伸び縮みする。
///
/// 丸めた角があって、どれかの辺が裏返るか無くなる（角どうしがぶつかる）なら `None`。
#[must_use]
pub fn move_edge(p: &Polyline, edge: usize, by: Vec2) -> Option<Polyline> {
    let mut moved = p.clone();
    let Some((across, moves)) = slide(p, edge) else {
        for i in [edge, (edge + 1) % p.vertices.len()] {
            moved.vertices[i].point += by;
        }
        return Some(moved);
    };
    let distance = by.dot(across);
    for (i, each) in moves {
        moved.vertices[i].point += each * distance;
    }
    // もともと長さ 0 の区間には、裏返る向きが無い。
    let is_turned = |(old, new): (Segment, Segment)| match (old, new) {
        (Segment::Line(old), Segment::Line(new)) => {
            !old.is_degenerate() && old.vector().dot(new.vector()) <= 0.0
        }
        _ => false,
    };
    let collides = p.segments().zip(moved.segments()).any(is_turned);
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
    match slide(p, edge) {
        Some((_, moves)) => moves.into_iter().map(|(i, _)| i).collect(),
        None => vec![edge, (edge + 1) % p.vertices.len()],
    }
}

/// 丸めた角の半径を、辺の順に。丸めた角が無ければ空。
#[must_use]
pub fn corner_radii(p: &Polyline) -> Vec<f64> {
    round_corners(p).into_iter().map(|c| c.radius).collect()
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
    for corner in &corners {
        let turn = corner.before.1.cross(corner.after.1);
        let turn = turn.atan2(corner.before.1.dot(corner.after.1)).abs();
        let reach = (turn / 2.0).tan();
        for (side, _) in [corner.before, corner.after] {
            sides[side].0 += corner.radius * reach;
            sides[side].1 += reach;
        }
        let by = (radius - corner.radius) * reach;
        for i in run(corner.before.0 + 1, corner.arc, n) {
            moved.vertices[i].point += corner.before.1 * -by;
        }
        for i in run(corner.arc + 1, corner.after.0, n) {
            moved.vertices[i].point += corner.after.1 * by;
        }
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

/// 丸めた角をすべて尖った角に戻した形。辺の乗っている線は変わらない。
#[derive(Clone, Debug, PartialEq)]
pub struct Sharpened {
    /// 角ごとに頂点が 1 つの形。
    pub shape: Polyline,
    /// 元と同じ数の頂点が、角で重なった形。元の点の行き先を、番号で突き合わせるのに使う。
    pub folded: Polyline,
}

/// 丸めた角を尖った角に戻す。丸めた角が無ければ `None`。
///
/// 角でない円弧（長円の端など）は、そのまま残る。
#[must_use]
pub fn without_corners(p: &Polyline) -> Option<Sharpened> {
    let corners = round_corners(p);
    if corners.is_empty() {
        return None;
    }
    let folded = with_corner_radius(p, 0.0).ok()?;
    let n = p.vertices.len();
    let mut is_kept = vec![true; n];
    for corner in &corners {
        for i in run(corner.before.0 + 1, corner.after.0, n) {
            is_kept[i] = i == corner.after.0;
        }
    }
    let kept = folded.vertices.iter().zip(is_kept);
    let kept = kept.filter_map(|(v, is_kept)| is_kept.then_some(*v));
    let shape = Polyline::with_bulges(kept.collect(), p.closed);
    Some(Sharpened { shape, folded })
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

    /// 角を順に `radius` で丸めた、閉じた形。
    fn round_off(corners: &[Point2], radius: f64) -> Polyline {
        let n = corners.len();
        let mut vertices = Vec::new();
        for (i, at) in corners.iter().enumerate() {
            let into = (*at - corners[(i + n - 1) % n]).normalized().unwrap();
            let out = (corners[(i + 1) % n] - *at).normalized().unwrap();
            let turn = into.cross(out).atan2(into.dot(out));
            let reach = radius * (turn.abs() / 2.0).tan();
            vertices.push(PolyVertex::new(*at - into * reach, (turn / 4.0).tan()));
            vertices.push(PolyVertex::from(*at + out * reach));
        }
        Polyline::with_bulges(vertices, true)
    }

    /// 斜めに引いても、辺に垂直な分だけ動く。直角でない角でも、尖った形の辺を動かしてから丸めたのと同じになる。
    #[test]
    fn an_oblique_drag_moves_the_edge_squarely() {
        let sharp = [(0.0, 0.0), (100.0, 0.0), (30.0, 80.0)].map(|(x, y)| Point2::new(x, y));
        for flip in [1.0, -1.0] {
            let sharp = sharp.map(|p| Point2::new(p.x, p.y * flip));
            for edge in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|i| sharp[(edge + i) % 3]);
                let across = (b - a).normalized().unwrap().perp();
                for by in [-8.0, 3.0] {
                    // 辺を平行に動かした線と、両どなりの辺との交点。
                    let meet = |on: Point2| {
                        let side = c - on;
                        on + side * (by / side.dot(across))
                    };
                    let mut wanted = sharp;
                    wanted[edge] = meet(a);
                    wanted[(edge + 1) % 3] = meet(b);
                    let p = round_off(&sharp, 5.0);
                    // 角 `edge` の円弧の次が、その角から次の角までの辺。
                    let i = edge * 2 + 1;
                    assert!(edge_axis(&p, i).unwrap().eq_tol(across));
                    let slip = (b - a).normalized().unwrap() * 6.0;
                    let moved = move_edge(&p, i, across * by + slip).unwrap();
                    assert!(same(&moved, &round_off(&wanted, 5.0)), "辺 {edge} {by}");
                    let radii = corner_radii(&moved);
                    assert!(radii.len() == 3 && radii.iter().all(|r| eq_len(*r, 5.0)));
                }
            }
        }
        let sharp = Polyline::rectangle(Point2::ORIGIN, Point2::new(10.0, 10.0));
        assert_eq!(edge_axis(&sharp, 0), None);
    }

    /// 片側だけ丸めた辺も垂直に動き、反対の端は尖った角のまま。
    #[test]
    fn an_edge_rounded_on_one_side_moves_squarely() {
        let v = |x, y, bulge| PolyVertex::new(Point2::new(x, y), bulge);
        let quarter = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        let shape = |bottom: f64| {
            let vertices = vec![
                v(0.0, bottom, 0.0),
                v(45.0, bottom, quarter),
                v(50.0, bottom + 5.0, 0.0),
                v(50.0, 40.0, 0.0),
                v(0.0, 40.0, 0.0),
            ];
            Polyline::with_bulges(vertices, true)
        };
        let moved = move_edge(&shape(0.0), 0, Vec2::new(4.0, -7.0)).unwrap();
        assert!(same(&moved, &shape(-7.0)), "{moved:?}");
        // 先の辺が無くなるところまでは動かせない。
        assert!(move_edge(&shape(0.0), 0, Vec2::new(0.0, 36.0)).is_none());
    }

    /// よその図面にある、先頭の点を最後にもう一度書いた形でも、辺を引けて、角も全部数える。
    #[test]
    fn a_repeated_vertex_changes_nothing() {
        let repeat = |p: &Polyline| {
            let mut vertices = p.vertices.clone();
            vertices.push(PolyVertex::from(vertices[0].point));
            Polyline::with_bulges(vertices, true)
        };
        let (plain, p) = (rounded(), repeat(&rounded()));
        for edge in [0, 2, 4, 6] {
            let by = Vec2::new(0.5, 0.5);
            let wanted = repeat(&move_edge(&plain, edge, by).unwrap());
            assert!(same(&move_edge(&p, edge, by).unwrap(), &wanted), "{edge}");
        }
        assert_eq!(corner_radii(&p).len(), 4);
        let wanted = repeat(&with_corner_radius(&plain, 6.0).unwrap());
        assert!(same(&with_corner_radius(&p, 6.0).unwrap(), &wanted));
    }

    /// 270 度回る輪は、丸めた角に数えない。半径も変えず、となりの辺は今までどおり自由に動く。
    #[test]
    fn a_loop_is_not_a_corner() {
        let v = |x, y, bulge| PolyVertex::new(Point2::new(x, y), bulge);
        let around = (270.0_f64.to_radians() / 4.0).tan();
        let vertices = vec![
            v(0.0, 0.0, 0.0),
            v(20.0, 0.0, around),
            v(15.0, 5.0, 0.0),
            v(15.0, -20.0, 0.0),
        ];
        let p = Polyline::with_bulges(vertices, false);
        assert!(corner_radii(&p).is_empty());
        assert_eq!(edge_axis(&p, 0), None);
        assert_eq!(moved_with_edge(&p, 0), [0, 1]);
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

    /// 角丸の矩形は、丸める前の矩形に戻る。直角でない角も、重ねて書いた頂点があっても同じ。
    #[test]
    fn corners_become_sharp_again() {
        let (a, b) = (Point2::ORIGIN, Point2::new(100.0, 50.0));
        let mut repeated = rounded();
        repeated
            .vertices
            .push(PolyVertex::from(repeated.vertices[0].point));
        for p in [rounded(), repeated] {
            let made = without_corners(&p).unwrap();
            assert_eq!(made.folded.vertices.len(), p.vertices.len());
            assert_eq!(made.shape.vertices.len(), 4, "{:?}", made.shape);
            assert!(made.shape.vertices.iter().all(|v| v.bulge == 0.0));
            for corner in [a, Point2::new(b.x, a.y), b, Point2::new(a.x, b.y)] {
                assert!(made.shape.points().any(|p| p.eq_tol(corner)), "{corner:?}");
            }
            assert!(without_corners(&made.shape).is_none());
        }
        let sharp = [(0.0, 0.0), (100.0, 0.0), (30.0, 80.0)].map(|(x, y)| Point2::new(x, y));
        let made = without_corners(&round_off(&sharp, 5.0)).unwrap().shape;
        assert!(
            made.points().zip(sharp).all(|(a, b)| a.eq_tol(b)),
            "{made:?}"
        );
    }

    /// 開いた線も、中の角だけが尖る。長円の端のような、角でない円弧は残る。
    #[test]
    fn other_arcs_stay_when_corners_become_sharp() {
        let v = |x, y, bulge| PolyVertex::new(Point2::new(x, y), bulge);
        let quarter = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        let vertices = vec![
            v(0.0, 0.0, 0.0),
            v(45.0, 0.0, quarter),
            v(50.0, 5.0, 0.0),
            v(50.0, 40.0, 1.0),
            v(30.0, 40.0, 0.0),
            v(30.0, 20.0, 0.0),
        ];
        let made = without_corners(&Polyline::with_bulges(vertices, false)).unwrap();
        let wanted = vec![
            v(0.0, 0.0, 0.0),
            v(50.0, 0.0, 0.0),
            v(50.0, 40.0, 1.0),
            v(30.0, 40.0, 0.0),
            v(30.0, 20.0, 0.0),
        ];
        let wanted = Polyline::with_bulges(wanted, false);
        assert!(same(&made.shape, &wanted), "{:?}", made.shape);
    }
}
