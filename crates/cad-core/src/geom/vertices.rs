//! ポリラインの頂点を足す・消す・開く・閉じる（Issue #129、ADR-0087）。
//!
//! 形をなるべく変えない。円弧の辺に頂点を足しても弧は同じ円の上に残り、同じ円の上の頂点を消しても弧のまま。

use super::polyline::{PolyVertex, Polyline};
use super::segment::Segment;
use super::tolerance::{eq_len, len_tolerance};
use super::trim::meet::along;
use super::Point2;
use crate::error::{CadError, Result};

const NO_EDGE: CadError = CadError::NotEditable("辺の無いポリラインです");
const ON_VERTEX: CadError = CadError::NotEditable("ここにはもう頂点があります");
const TOO_FEW: CadError = CadError::NotEditable("これ以上は頂点を減らせません");
const CANNOT_CLOSE: CadError =
    CadError::NotEditable("閉じるには頂点が 3 つ以上（円弧があれば 2 つ以上）要ります");

/// つないだ円弧がこれ以上 1 周に近ければ、1 つの辺にしない。ふくらみが無限大に近づく。
const MOST_OF_A_TURN: f64 = 0.99;

/// `at` にいちばん近い辺の番号。辺 `i` は頂点 `i` から次の頂点まで。
#[must_use]
pub fn edge_at(p: &Polyline, at: Point2) -> Option<usize> {
    let dists = p.segments().map(|s| s.dist_to(at)).enumerate();
    dists.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// いちばん近い辺の、`at` に近い所へ頂点を足す。形は変わらない。
///
/// # Errors
///
/// 辺が無いとき・頂点の上を指したとき。
pub fn add_vertex(p: &Polyline, at: Point2) -> Result<Polyline> {
    let edge = edge_at(p, at).ok_or(NO_EDGE)?;
    let s = p.segments().nth(edge).ok_or(NO_EDGE)?;
    let length = s.length();
    let from_start = along(&s, at);
    let tol = len_tolerance(length, length);
    if s.is_degenerate() || from_start <= tol || length - from_start <= tol {
        return Err(ON_VERTEX);
    }
    let t = from_start / length;
    let quarter = p.vertices[edge].bulge.atan();
    let mut made = p.clone();
    made.vertices[edge].bulge = (quarter * t).tan();
    let added = PolyVertex::new(s.point_at(t), (quarter * (1.0 - t)).tan());
    made.vertices.insert(edge + 1, added);
    checked(made)
}

/// 頂点を消して、両隣を 1 つの辺で結ぶ。両側が同じ円の上の弧なら弧のまま、そうでなければ直線。
/// 開いたポリラインの端なら、端の辺ごと消える。
///
/// # Errors
///
/// 頂点が足りなくなるとき。
pub fn remove_vertex(p: &Polyline, index: usize) -> Result<Polyline> {
    let n = p.vertices.len();
    if index >= n || n <= 2 {
        return Err(TOO_FEW);
    }
    let mut made = p.clone();
    let is_end = !p.closed && (index == 0 || index == n - 1);
    if !is_end {
        let before = (index + n - 1) % n;
        let segments = (p.segments().nth(before), p.segments().nth(index));
        made.vertices[before].bulge = match segments {
            (Some(a), Some(b)) => joined_bulge(&a, &b),
            _ => 0.0,
        };
    }
    made.vertices.remove(index);
    if made.closed && !made.can_close() {
        return Err(TOO_FEW);
    }
    if !made.closed {
        if let Some(last) = made.vertices.last_mut() {
            last.bulge = 0.0;
        }
    }
    checked(made)
}

/// 続いた 2 つの辺を 1 つにしたときのふくらみ。同じ円の上を同じ向きに進むのでなければ 0。
fn joined_bulge(a: &Segment, b: &Segment) -> f64 {
    let (Segment::Arc(a), Segment::Arc(b)) = (a, b) else {
        return 0.0;
    };
    let turn = a.sweep() + b.sweep();
    let is_same = eq_len(a.radius(), b.radius())
        && (a.bulge() > 0.0) == (b.bulge() > 0.0)
        && a.center().dist(b.center()) <= len_tolerance(a.radius(), a.center().to_vec().len());
    if is_same && turn.abs() < MOST_OF_A_TURN * std::f64::consts::TAU {
        (turn / 4.0).tan()
    } else {
        0.0
    }
}

/// 閉じたポリラインから、`edge` 番目の辺を消して開く。
///
/// # Errors
///
/// もう開いているとき。
pub fn open_at(p: &Polyline, edge: usize) -> Result<Polyline> {
    let n = p.vertices.len();
    if !p.closed || edge >= n {
        return Err(CadError::NotEditable("もう開いています"));
    }
    let mut made = p.clone();
    made.closed = false;
    made.vertices.rotate_left((edge + 1) % n);
    if let Some(last) = made.vertices.last_mut() {
        last.bulge = 0.0;
    }
    checked(made)
}

/// 端と端を結んで閉じる。端が重なっていれば、重なった頂点を 1 つにする。
///
/// # Errors
///
/// もう閉じているとき・頂点が足りないとき。
pub fn close(p: &Polyline) -> Result<Polyline> {
    if p.closed {
        return Err(CadError::NotEditable("もう閉じています"));
    }
    let mut made = p.clone();
    if let [first, .., last] = &p.vertices[..] {
        if p.vertices.len() > 2 && first.point.eq_tol(last.point) {
            made.vertices.pop();
        }
    }
    if !made.can_close() {
        return Err(CANNOT_CLOSE);
    }
    checked(made.with_closed(true))
}

fn checked(p: Polyline) -> Result<Polyline> {
    crate::entity::Geometry::Polyline(p.clone()).validate()?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::test_util::{pick, random_polyline};
    use crate::snap::test_util::Lcg;

    fn poly(points: &[(f64, f64, f64)], closed: bool) -> Polyline {
        let vertex = |(x, y, b): &(f64, f64, f64)| PolyVertex::new(Point2::new(*x, *y), *b);
        Polyline::with_bulges(points.iter().map(vertex).collect(), closed)
    }

    const SQUARE: [(f64, f64, f64); 4] = [
        (0.0, 0.0, 0.0),
        (10.0, 0.0, 0.0),
        (10.0, 10.0, 0.0),
        (0.0, 10.0, 0.0),
    ];

    /// 頂点を足しても、長さも面積も通る所も変わらない。消せば元へ戻る。
    #[test]
    fn adding_a_vertex_keeps_the_shape_and_removing_it_restores() {
        let mut rng = Lcg::new(129);
        let mut arcs = 0;
        for round in 0..400 {
            let shape = random_polyline(&mut rng, round % 2 == 0);
            let count = u32::try_from(shape.segment_count()).unwrap();
            let edge = pick(&mut rng, count) as usize;
            let s = shape.segments().nth(edge).unwrap();
            let at = s.point_at(rng.next_f64(0.1, 0.9));
            let Some(nearest) = edge_at(&shape, at) else {
                panic!("辺がある")
            };
            if nearest != edge {
                continue;
            }
            let made = add_vertex(&shape, at).unwrap();
            assert_eq!(made.vertices.len(), shape.vertices.len() + 1);
            assert!(made.vertices[edge + 1].point.dist(at) < 0.000_001);
            assert!((made.length() - shape.length()).abs() < 0.000_001 * shape.length());
            for s in shape.segments() {
                for t in [0.2, 0.5, 0.8] {
                    assert!(made.dist_to(s.point_at(t)) < 0.000_01, "{round}");
                }
            }
            // ほぼ直線の弧は半径が大きすぎて、同じ円かどうかを決められない。
            if s.length() > 1.0 && (0.01..4.0).contains(&shape.vertices[edge].bulge.abs()) {
                arcs += 1;
                let back = remove_vertex(&made, edge + 1).unwrap();
                let (a, b) = (back.vertices[edge].bulge, shape.vertices[edge].bulge);
                assert!(
                    (a - b).abs() < 0.000_001 * (1.0 + b.abs()),
                    "{round}: {a} {b}"
                );
            }
        }
        assert!(arcs > 80, "{arcs}");
    }

    #[test]
    fn removing_a_corner_makes_a_straight_edge() {
        let square = poly(&SQUARE, true);
        let three = remove_vertex(&square, 0).unwrap();
        assert_eq!(three, poly(&SQUARE[1..], true));
        assert_eq!(remove_vertex(&three, 1), Err(TOO_FEW));

        let open = poly(&SQUARE, false);
        assert_eq!(remove_vertex(&open, 0).unwrap(), poly(&SQUARE[1..], false));
        assert_eq!(remove_vertex(&open, 3).unwrap(), poly(&SQUARE[..3], false));
        let two = poly(&SQUARE[..2], false);
        assert_eq!(remove_vertex(&two, 1), Err(TOO_FEW));
    }

    #[test]
    fn a_vertex_is_not_added_twice() {
        let square = poly(&SQUARE, true);
        assert_eq!(add_vertex(&square, Point2::new(10.0, 0.0)), Err(ON_VERTEX));
        let made = add_vertex(&square, Point2::new(-0.3, 4.0)).unwrap();
        assert_eq!(made.vertices.len(), 5);
        assert!(made.vertices[4].point.eq_tol(Point2::new(0.0, 4.0)));
    }

    /// 指した辺だけが消え、残りの辺と円弧はそのまま。
    #[test]
    fn opening_drops_the_chosen_edge() {
        let mut points = SQUARE;
        points[2].2 = 0.5;
        points[1].2 = -0.3;
        let shape = poly(&points, true);
        for edge in 0..4 {
            let made = open_at(&shape, edge).unwrap();
            assert!(!made.closed);
            let mut left: Vec<Segment> = shape.segments().collect();
            left.rotate_left(edge);
            left.remove(0);
            assert_eq!(made.segments().collect::<Vec<_>>(), left);
        }
        assert!(open_at(&poly(&SQUARE, false), 0).is_err());
    }

    /// 端が重なっていれば、同じ所に頂点を 2 つ残さない。
    #[test]
    fn closing_drops_the_repeated_end() {
        let mut points = SQUARE.to_vec();
        points.push(SQUARE[0]);
        assert_eq!(close(&poly(&points, false)).unwrap(), poly(&SQUARE, true));
        assert_eq!(close(&poly(&SQUARE, false)).unwrap(), poly(&SQUARE, true));
        assert_eq!(close(&poly(&SQUARE[..2], false)), Err(CANNOT_CLOSE));
        assert!(close(&poly(&SQUARE, true)).is_err());
    }
}
