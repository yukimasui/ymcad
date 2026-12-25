//! メッシュを線にする（ADR-0070 の決定 8）。
//!
//! 面を持つ立体や曲面も、DXF では `POLYLINE` で書かれる。頂点を並んだ順に結ぶと 1 本のでたらめな折れ線になるので、
//! 上から見た辺に直す。

use std::collections::HashSet;

use crate::entity::Geometry;
use crate::geom::{Line, Point2, Polyline};

/// 面を 1 つずつ書くメッシュ（ポリフェースメッシュ）の、見えている辺。
///
/// 面は、頂点の番号（1 から）を 4 つまで並べたもの。番号が負なら、そこから次の頂点への辺は見えない。
/// 0 は使っていない番号。隣り合う面の境目など、上から見て重なる辺は 1 回だけにする。
pub(super) fn faces(points: &[Point2], faces: &[[i32; 4]]) -> Vec<Geometry> {
    let point = |number: i32| {
        let index = usize::try_from(number.unsigned_abs())
            .ok()?
            .checked_sub(1)?;
        points.get(index).copied()
    };
    // `-0.0` と `0.0` は同じ所。
    let place = |p: Point2| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits());
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for face in faces {
        let corners = || face.iter().copied().filter(|number| *number != 0);
        for (from, to) in corners().zip(corners().skip(1).chain(corners().take(1))) {
            let (Some(a), Some(b)) = (point(from), point(to)) else {
                continue;
            };
            let ends = (place(a).min(place(b)), place(a).max(place(b)));
            // 垂直な辺は、上から見ると点になる。
            if from > 0 && ends.0 != ends.1 && seen.insert(ends) {
                lines.push(Geometry::Line(Line::new(a, b)));
            }
        }
    }
    lines
}

/// 格子状のメッシュの寸法。
#[derive(Clone, Copy)]
pub(super) struct Grid {
    /// 行の数（M）と、1 行の頂点の数（N）。
    pub rows: i32,
    pub columns: i32,
    /// 最後の行が最初の行へつながる。
    pub rows_close: bool,
    /// 行の終わりが、その行の始まりへつながる。
    pub columns_close: bool,
}

/// 格子状のメッシュの、行と列の線。頂点は 1 行ずつ順に並ぶ。
///
/// 数が合わないときは、ある頂点だけで線を引く。
pub(super) fn grid(points: &[Point2], grid: Grid) -> Vec<Geometry> {
    let count = |n: i32| usize::try_from(n).ok().filter(|n| *n > 0);
    // 1 行の数が分からなければ、行の数から求める。
    let (rows, columns) = match (count(grid.rows), count(grid.columns)) {
        (Some(rows), Some(columns)) => (rows, columns),
        (None, Some(columns)) => (points.len().div_ceil(columns), columns),
        (Some(rows), None) => (rows, points.len().div_ceil(rows).max(1)),
        (None, None) => return Vec::new(),
    };
    let points = &points[..points.len().min(rows.saturating_mul(columns))];
    let line = |points: Vec<Point2>, is_whole: bool, closes: bool| {
        let closed = closes && is_whole && points.len() > 2;
        let line = Polyline::new(points, closed);
        (!line.is_degenerate()).then_some(Geometry::Polyline(line))
    };
    let along = points
        .chunks(columns)
        .map(|row| line(row.to_vec(), row.len() == columns, grid.columns_close));
    let across = (0..columns.min(points.len())).map(|column| {
        let column: Vec<Point2> = points
            .iter()
            .skip(column)
            .step_by(columns)
            .copied()
            .collect();
        let is_whole = column.len() == rows;
        line(column, is_whole, grid.rows_close)
    });
    along.chain(across).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(all: &[(f64, f64)]) -> Vec<Point2> {
        all.iter().map(|&(x, y)| Point2::new(x, y)).collect()
    }

    /// 図形を、頂点の並びと閉じているかで書く。
    fn shapes(all: &[Geometry]) -> Vec<(Vec<(f64, f64)>, bool)> {
        let at = |p: Point2| (p.x, p.y);
        all.iter()
            .map(|geom| match geom {
                Geometry::Line(l) => (vec![at(l.a), at(l.b)], false),
                Geometry::Polyline(p) => (p.points().map(at).collect(), p.closed),
                _ => panic!("線分かポリラインのはず: {geom:?}"),
            })
            .collect()
    }

    const SQUARE: [(f64, f64); 4] = [(0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)];

    /// 四角形を 2 つの三角形に分けた面。分け目（1 と 3 の間）は、番号が負で見えない。
    #[test]
    fn edges_shared_by_faces_are_drawn_once_and_hidden_ones_are_not() {
        let square = points(&SQUARE);
        let lines = faces(&square, &[[1, 2, -3, 0], [-1, 3, 4, 0]]);
        let [a, b, c, d] = SQUARE;
        let edge = |from, to| (vec![from, to], false);
        assert_eq!(
            shapes(&lines),
            [edge(a, b), edge(b, c), edge(c, d), edge(d, a)]
        );
        // どちらの面からも見える分け目は、1 本だけ。
        let lines = faces(&square, &[[1, 2, 3, 0], [1, 3, 4, 0]]);
        assert_eq!(lines.len(), 5);
        assert_eq!(faces(&square, &[[1, 2, 3, 4], [4, 3, 2, 1]]).len(), 4);
    }

    /// 立方体を上から見ると、上の面と下の面が重なり、柱は点になる。
    #[test]
    fn a_box_seen_from_above_is_one_rectangle() {
        let mut corners = SQUARE.to_vec();
        corners.extend(SQUARE);
        let sides = [[1, 2, 6, 5], [2, 3, 7, 6], [3, 4, 8, 7], [4, 1, 5, 8]];
        let faces_of_box = [&[[1, 2, 3, 4], [5, 6, 7, 8]][..], &sides].concat();
        assert_eq!(faces(&points(&corners), &faces_of_box).len(), 4);
    }

    /// 番号が壊れた面は、引ける辺だけを引く。
    #[test]
    fn faces_with_broken_numbers_keep_the_edges_that_exist() {
        let square = points(&SQUARE);
        let lines = faces(&square, &[[1, 2, 9, 4], [i32::MIN, i32::MAX, 0, 0]]);
        assert_eq!(shapes(&lines).len(), 2, "1-2 と 4-1");
        assert!(faces(&square, &[[2, 0, 0, 0], [0; 4]]).is_empty());
        assert!(faces(&square, &[]).is_empty());
    }

    /// 2 行 × 3 個の格子。行の線 2 本と、列の線 3 本になる。
    #[test]
    fn a_grid_becomes_its_rows_and_columns() {
        let six = [(0, 0), (1, 0), (2, 0), (0, 5), (1, 5), (2, 5)];
        let six = points(&six.map(|(x, y)| (f64::from(x), f64::from(y))));
        let open = Grid {
            rows: 2,
            columns: 3,
            rows_close: false,
            columns_close: false,
        };
        let row = |y| vec![(0.0, y), (1.0, y), (2.0, y)];
        let column = |x| vec![(x, 0.0), (x, 5.0)];
        let expected = [row(0.0), row(5.0), column(0.0), column(1.0), column(2.0)];
        let lines = shapes(&grid(&six, open));
        assert_eq!(lines, expected.clone().map(|line| (line, false)));

        // 閉じる向きは、行と列で別。2 点の線は、閉じても同じ線を往復するだけなので閉じない。
        let closed = |rows_close, columns_close| {
            let grid = grid(
                &six,
                Grid {
                    rows_close,
                    columns_close,
                    ..open
                },
            );
            shapes(&grid).iter().map(|(_, c)| *c).collect::<Vec<_>>()
        };
        assert_eq!(closed(false, true), [true, true, false, false, false]);
        assert_eq!(closed(true, false), [false; 5]);

        // 頂点が足りない。2 行目は途中までで、3 列目は 1 点しか無い。
        let lines = shapes(&grid(&six[..5], open));
        let expected = [row(0.0), row(5.0)[..2].to_vec(), column(0.0), column(1.0)];
        assert_eq!(lines, expected.map(|line| (line, false)));
    }

    /// 行や列の数が書いていない・でたらめなときも、頂点の数で決まるぶんだけ。
    #[test]
    fn grids_with_broken_counts_use_the_vertices_that_exist() {
        let line = points(&[(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (3.0, 1.0)]);
        let of = |rows, columns| {
            let closes = Grid {
                rows,
                columns,
                rows_close: true,
                columns_close: true,
            };
            shapes(&grid(&line, closes)).len()
        };
        assert_eq!(of(2, 2), 4);
        assert_eq!(of(0, 2), 4, "1 行の数だけ分かる");
        assert_eq!(of(2, -1), 4, "行の数だけ分かる");
        assert_eq!(of(0, 0), 0);
        assert_eq!(of(i32::MAX, i32::MAX), 1, "途中までの 1 行");
        assert!(grid(
            &[],
            Grid {
                rows: 2,
                columns: 2,
                rows_close: false,
                columns_close: false
            }
        )
        .is_empty());
    }
}
