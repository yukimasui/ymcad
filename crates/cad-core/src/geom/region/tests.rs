use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{RegionError, RegionIndex, RegionShape};
use crate::entity::Geometry;
use crate::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};

mod near_misses;
mod random;

/// 手計算の面積との差の上限。
const CLOSE: f64 = 0.000_001;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(x1: f64, y1: f64, x2: f64, y2: f64) -> Geometry {
    Geometry::Line(Line::new(p(x1, y1), p(x2, y2)))
}

fn circle(x: f64, y: f64, radius: f64) -> Geometry {
    Geometry::Circle(Circle::new(p(x, y), radius))
}

/// 角度は度。
fn arc(x: f64, y: f64, radius: f64, from: f64, to: f64) -> Geometry {
    Geometry::Arc(Arc::new(
        p(x, y),
        radius,
        from.to_radians(),
        to.to_radians(),
    ))
}

fn rect(x1: f64, y1: f64, x2: f64, y2: f64) -> Geometry {
    Geometry::Polyline(Polyline::rectangle(p(x1, y1), p(x2, y2)))
}

fn sides(points: &[(f64, f64)]) -> Vec<Geometry> {
    let next = points.iter().cycle().skip(1);
    points
        .iter()
        .zip(next)
        .map(|(a, b)| line(a.0, a.1, b.0, b.1))
        .collect()
}

fn find(geoms: &[Geometry], at: (f64, f64)) -> Result<RegionShape, RegionError> {
    RegionIndex::new(geoms).find(p(at.0, at.1), 0.0)
}

/// 面積と島の数を確かめる。平行移動と回転をしても同じになることも。
#[track_caller]
fn assert_region(geoms: &[Geometry], at: (f64, f64), area: f64, holes: usize) {
    let moves = [
        (0.0, Vec2::ZERO),
        (0.0, Vec2::new(12_345.678, -9_876.543)),
        (0.7, Vec2::new(-3.0, 8.0)),
        (PI / 2.0, Vec2::ZERO),
        (2.3, Vec2::new(500_000.0, 200_000.0)),
    ];
    for (angle, by) in moves {
        let moved: Vec<Geometry> = geoms
            .iter()
            .map(|g| g.rotated(Point2::ORIGIN, angle).translated(by))
            .collect();
        let at = Point2::ORIGIN + p(at.0, at.1).to_vec().rotated(angle) + by;
        let found = RegionIndex::new(&moved)
            .find(at, 0.0)
            .unwrap_or_else(|e| panic!("{e:?} 回転 {angle} 移動 {by:?}"));
        assert!(
            (found.area() - area).abs() < CLOSE * (1.0 + by.len()),
            "面積 {} ≠ {area}（回転 {angle} 移動 {by:?}）{found:?}",
            found.area()
        );
        assert_eq!(found.holes.len(), holes, "回転 {angle} 移動 {by:?}");
        assert!(found.outer.area() > 0.0 && found.holes.iter().all(|h| h.area() > 0.0));
    }
}

#[track_caller]
fn assert_open(geoms: &[Geometry], at: (f64, f64)) -> Option<super::Gap> {
    match find(geoms, at) {
        Err(RegionError::Open { gap }) => gap,
        other => panic!("{other:?}"),
    }
}

#[test]
fn four_lines_that_meet_at_their_ends() {
    let g = sides(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)]);
    assert_region(&g, (3.0, 2.0), 50.0, 0);
}

#[test]
fn lines_that_overshoot_the_corners() {
    let g = [
        line(-2.0, 0.0, 12.0, 0.0),
        line(10.0, -3.0, 10.0, 9.0),
        line(15.0, 5.0, -1.0, 5.0),
        line(0.0, 7.0, 0.0, -1.0),
    ];
    assert_region(&g, (3.0, 2.0), 50.0, 0);
    let shape = find(&g, (3.0, 2.0)).unwrap();
    assert_eq!(shape.outer.vertex_count(), 4);
}

#[test]
fn a_line_across_splits_the_room() {
    let g = [rect(0.0, 0.0, 10.0, 6.0), line(4.0, 0.0, 4.0, 6.0)];
    assert_region(&g, (1.0, 1.0), 24.0, 0);
    assert_region(&g, (9.0, 1.0), 36.0, 0);
}

#[test]
fn a_t_joint_leaves_no_extra_vertex_on_the_far_side() {
    // 右の部屋の仕切りが、左の部屋の右の壁に外から触れている。
    let g = [
        rect(0.0, 0.0, 10.0, 6.0),
        line(10.0, 3.0, 20.0, 3.0),
        line(10.0, 2.0, 20.0, 2.0),
    ];
    assert_region(&g, (5.0, 1.0), 60.0, 0);
    assert_eq!(find(&g, (5.0, 1.0)).unwrap().outer.vertex_count(), 4);
}

#[test]
fn a_dangling_branch_inside_is_ignored() {
    let g = [
        rect(0.0, 0.0, 10.0, 6.0),
        line(4.0, 0.0, 4.0, 3.0),
        line(4.0, 3.0, 6.0, 4.0),
        line(4.0, 3.0, 2.0, 4.0),
    ];
    assert_region(&g, (1.0, 1.0), 60.0, 0);
}

#[test]
fn a_circle_alone() {
    assert_region(&[circle(1.0, 2.0, 3.0)], (2.0, 2.0), 9.0 * PI, 0);
    assert_eq!(
        find(&[circle(1.0, 2.0, 3.0)], (1.0, 2.0))
            .unwrap()
            .outer
            .vertex_count(),
        2
    );
}

#[test]
fn islands_are_left_out_and_things_inside_them_are_ignored() {
    let g = [
        rect(0.0, 0.0, 100.0, 50.0),
        circle(20.0, 20.0, 10.0),
        circle(20.0, 20.0, 5.0),
        line(18.0, 20.0, 22.0, 20.0),
        rect(50.0, 10.0, 70.0, 20.0),
        // 開いた線は島にならない。
        line(80.0, 5.0, 90.0, 45.0),
    ];
    assert_region(&g, (2.0, 2.0), 5000.0 - 100.0 * PI - 200.0, 2);
    // 島の中を指すと、その中の島だけが抜ける。
    assert_region(&g, (28.0, 20.0), 75.0 * PI, 1);
    assert_region(&g, (60.0, 15.0), 200.0, 0);
}

#[test]
fn overlapping_islands_become_one() {
    let g = [
        rect(0.0, 0.0, 100.0, 50.0),
        rect(20.0, 20.0, 40.0, 30.0),
        rect(30.0, 25.0, 50.0, 35.0),
    ];
    assert_region(&g, (2.0, 2.0), 5000.0 - 350.0, 1);
}

#[test]
fn an_island_joined_to_the_wall_by_a_line() {
    let g = [
        rect(0.0, 0.0, 100.0, 50.0),
        circle(50.0, 25.0, 10.0),
        line(0.0, 25.0, 40.0, 25.0),
    ];
    assert_region(&g, (2.0, 2.0), 5000.0 - 100.0 * PI, 1);
    assert_region(&g, (98.0, 26.0), 5000.0 - 100.0 * PI, 1);
}

#[test]
fn a_circle_touching_two_walls() {
    // 左の壁と下の壁に接する円。角のすき間は別の所になる。
    let g = [rect(0.0, 0.0, 40.0, 30.0), circle(5.0, 5.0, 5.0)];
    let corner = 25.0 - 25.0 * PI / 4.0;
    assert_region(&g, (0.5, 0.5), corner, 0);
    assert_region(&g, (30.0, 20.0), 1200.0 - 25.0 * PI - corner, 0);
    assert_region(&g, (5.0, 5.0), 25.0 * PI, 0);
}

#[test]
fn a_circle_touching_one_wall_is_an_island() {
    let g = [rect(0.0, 0.0, 40.0, 30.0), circle(20.0, 5.0, 5.0)];
    assert_region(&g, (30.0, 20.0), 1200.0 - 25.0 * PI, 1);
    assert_region(&g, (20.0, 5.0), 25.0 * PI, 0);
}

#[test]
fn circles_touching_from_inside_and_outside() {
    let g = [
        circle(0.0, 0.0, 10.0),
        circle(5.0, 0.0, 5.0),
        circle(-6.0, 0.0, 4.0),
        circle(15.0, 0.0, 5.0),
    ];
    assert_region(&g, (0.0, 8.0), PI * (100.0 - 25.0 - 16.0), 2);
    assert_region(&g, (5.0, 0.0), 25.0 * PI, 0);
    assert_region(&g, (15.0, 1.0), 25.0 * PI, 0);
}

#[test]
fn two_circles_crossing() {
    let g = [circle(0.0, 0.0, 5.0), circle(6.0, 0.0, 5.0)];
    // 中心の間が 6、半径 5 の円どうしの重なり。
    let lens = 2.0 * 25.0 * 0.6_f64.acos() - 3.0 * 8.0;
    assert_region(&g, (3.0, 0.0), lens, 0);
    assert_region(&g, (-3.0, 0.0), 25.0 * PI - lens, 0);
}

#[test]
fn the_same_line_drawn_twice_and_partly_overlapping() {
    let mut g = sides(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)]);
    g.extend(g.clone());
    g.push(line(3.0, 0.0, 14.0, 0.0));
    g.push(line(10.0, 4.0, 10.0, -4.0));
    g.push(rect(0.0, 0.0, 10.0, 5.0));
    assert_region(&g, (3.0, 2.0), 50.0, 0);
    // 重なった線を、別の線が横切る。
    g.push(line(5.0, -3.0, 5.0, 8.0));
    assert_region(&g, (3.0, 2.0), 25.0, 0);
}

#[test]
fn the_same_circle_drawn_twice_with_an_arc_on_it() {
    let g = [
        circle(0.0, 0.0, 5.0),
        circle(0.0, 0.0, 5.0),
        arc(0.0, 0.0, 5.0, 30.0, 200.0),
        line(0.0, -9.0, 0.0, 9.0),
    ];
    assert_region(&g, (2.0, 0.0), 12.5 * PI, 0);
    assert_region(&g, (-2.0, 0.0), 12.5 * PI, 0);
}

#[test]
fn many_lines_through_one_point() {
    let mut g = vec![circle(0.0, 0.0, 10.0)];
    for k in 0..12 {
        let v = Vec2::from_angle(PI * f64::from(k) / 12.0) * 13.0;
        g.push(line(-v.x, -v.y, v.x, v.y));
    }
    let v = Vec2::from_angle(PI / 24.0) * 5.0;
    assert_region(&g, (v.x, v.y), 100.0 * PI / 24.0, 0);
}

#[test]
fn a_rounded_slot_made_of_lines_and_arcs() {
    let g = [
        line(0.0, 0.0, 20.0, 0.0),
        arc(20.0, 5.0, 5.0, -90.0, 90.0),
        line(20.0, 10.0, 0.0, 10.0),
        arc(0.0, 5.0, 5.0, 90.0, 270.0),
    ];
    assert_region(&g, (3.0, 2.0), 200.0 + 25.0 * PI, 0);
}

#[test]
fn a_polyline_with_a_major_arc() {
    // 優弧と弦でできた形を、中心を通る線で割る。
    let bulge = (3.0 * PI / 8.0).tan();
    let shape = Polyline::with_bulges(
        vec![PolyVertex::new(p(5.0, 0.0), bulge), p(0.0, -5.0).into()],
        true,
    );
    let area = shape.area();
    let g = [Geometry::Polyline(shape)];
    assert_region(&g, (-1.0, 1.0), area, 0);
    let g = [g[0].clone(), line(-9.0, 9.0, 9.0, -9.0)];
    assert_region(&g, (-1.0, -1.0), area / 2.0, 0);
}

#[test]
fn a_polyline_that_crosses_itself() {
    let shape = Polyline::new(
        vec![p(0.0, 0.0), p(10.0, 10.0), p(10.0, 0.0), p(0.0, 10.0)],
        true,
    );
    let g = [Geometry::Polyline(shape)];
    assert_region(&g, (1.0, 5.0), 25.0, 0);
    assert_region(&g, (9.0, 5.0), 25.0, 0);
    assert_open(&g, (5.0, 9.0));
}

#[test]
fn construction_lines_are_walls_too() {
    let xline = |x, y, dx, dy| Geometry::Xline(Xline::new(p(x, y), Vec2::new(dx, dy)).unwrap());
    let g = [
        xline(0.0, 0.0, 1.0, 0.0),
        xline(0.0, 0.0, 0.0, 1.0),
        xline(8.0, 0.0, -1.0, 1.0),
        xline(0.0, 30.0, 1.0, 0.0),
    ];
    assert_region(&g, (1.0, 1.0), 32.0, 0);
    assert_open(&g, (20.0, 10.0));
    assert_open(&g, (-20.0, 10.0));
}

#[test]
fn an_island_touching_the_wall_at_a_corner() {
    let mut g = vec![rect(0.0, 0.0, 20.0, 20.0)];
    g.extend(sides(&[(0.0, 10.0), (5.0, 5.0), (10.0, 10.0), (5.0, 15.0)]));
    assert_region(&g, (15.0, 1.0), 350.0, 1);
}

#[test]
fn a_shape_with_an_arc_that_barely_leaves_the_line() {
    // 弦とほとんど同じ向きに出る円弧と、その弦。
    let flat = Polyline::with_bulges(
        vec![PolyVertex::new(p(0.0, 0.0), 0.001), p(100.0, 0.0).into()],
        false,
    );
    let area = flat.area();
    let g = [
        Geometry::Polyline(flat),
        line(0.0, 0.0, 100.0, 0.0),
        rect(0.0, 0.0, 100.0, 40.0),
        line(100.0, 0.0, 0.0, -30.0),
        line(0.0, 0.0, 0.0, -30.0),
    ];
    assert_region(&g, (50.0, -0.02), area, 0);
    assert_region(&g, (20.0, 20.0), 4000.0, 0);
    assert_region(&g, (10.0, -10.0), 1500.0 - area, 0);
}

#[test]
fn text_is_not_a_wall_and_an_empty_drawing_is_open() {
    assert_eq!(assert_open(&[], (0.0, 0.0)), None);
    assert_eq!(assert_open(&[circle(0.0, 0.0, 1.0)], (5.0, 0.0)), None);
    let mut index = RegionIndex::new(&[circle(0.0, 0.0, 1.0)]);
    assert_eq!(
        index.find(p(f64::NAN, 0.0), 0.0),
        Err(RegionError::Open { gap: None })
    );
}

#[test]
fn a_point_on_a_line_is_refused() {
    let g = [rect(0.0, 0.0, 10.0, 6.0)];
    assert_eq!(find(&g, (10.0, 3.0)), Err(RegionError::OnLine));
    assert_eq!(find(&g, (0.0, 0.0)), Err(RegionError::OnLine));
}

#[test]
fn a_gap_between_two_ends_is_reported_and_can_be_allowed() {
    // 右下の角が 0.3 と 0.4 だけ開いている。
    let g = [
        line(0.0, 0.0, 9.7, 0.0),
        line(10.0, 0.4, 10.0, 6.0),
        line(10.0, 6.0, 0.0, 6.0),
        line(0.0, 6.0, 0.0, 0.0),
    ];
    let gap = assert_open(&g, (3.0, 3.0)).unwrap();
    assert!((gap.width() - 0.5).abs() < CLOSE);
    let mut ends = [gap.from, gap.to];
    ends.sort_by(|a, b| a.x.total_cmp(&b.x));
    assert_eq!(ends, [p(9.7, 0.0), p(10.0, 0.4)]);

    let mut index = RegionIndex::new(&g);
    assert!(index.find(p(3.0, 3.0), 0.49).is_err());
    let shape = index.find(p(3.0, 3.0), 0.5).unwrap();
    assert!((shape.area() - (60.0 - 0.06)).abs() < CLOSE);
}

/// 二重に描かれた線の端には複製も届いているが、どこかへ続いているわけではない。
#[test]
fn a_gap_is_reported_even_if_the_lines_are_drawn_twice() {
    let corner = [
        line(0.0, 0.0, 9.7, 0.0),
        line(10.0, 0.4, 10.0, 6.0),
        line(10.0, 6.0, 0.0, 6.0),
        line(0.0, 6.0, 0.0, 0.0),
    ];
    let twice: Vec<Geometry> = corner.iter().chain(&corner).cloned().collect();
    let gap = assert_open(&twice, (3.0, 3.0)).unwrap();
    assert!((gap.width() - 0.5).abs() < CLOSE, "{gap:?}");
    let shape = RegionIndex::new(&twice).find(p(3.0, 3.0), 0.5).unwrap();
    assert!((shape.area() - (60.0 - 0.06)).abs() < CLOSE);

    // 一直線の上のすき間。片側だけが二重、長さの違う重なり、すき間の端が角、のどれでも。
    let walls = [
        line(10.0, 0.0, 10.0, 6.0),
        line(10.0, 6.0, 0.0, 6.0),
        line(0.0, 6.0, 0.0, 0.0),
    ];
    let bottoms = [
        vec![
            line(0.0, 0.0, 4.0, 0.0),
            line(6.0, 0.0, 10.0, 0.0),
            line(6.0, 0.0, 10.0, 0.0),
        ],
        vec![
            line(0.0, 0.0, 4.0, 0.0),
            line(6.0, 0.0, 8.0, 0.0),
            line(10.0, 0.0, 6.0, 0.0),
        ],
        vec![
            line(0.0, 0.0, 4.0, 0.0),
            line(4.0, 0.0, 4.0, 3.0),
            line(6.0, 0.0, 10.0, 0.0),
        ],
    ];
    for bottom in bottoms {
        let g: Vec<Geometry> = walls.iter().cloned().chain(bottom.clone()).collect();
        let gap = assert_open(&g, (8.0, 3.0)).unwrap();
        let mut ends = [gap.from, gap.to];
        ends.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(ends, [p(4.0, 0.0), p(6.0, 0.0)], "{bottom:?}");
    }

    // 円弧でも。
    let g = [
        arc(0.0, 0.0, 5.0, 10.0, 350.0),
        arc(0.0, 0.0, 5.0, 10.0, 350.0),
    ];
    let gap = assert_open(&g, (1.0, 1.0)).unwrap();
    assert!((gap.width() - 10.0 * 10.0_f64.to_radians().sin()).abs() < CLOSE);
}

/// 交わる線が多すぎれば、途中でやめる。同じ所をもう一度探しても、はじめからやり直さない。
#[test]
fn a_huge_grid_gives_up_instead_of_freezing() {
    let count = 1100_u32;
    let size = f64::from(count);
    let mut g = Vec::new();
    for k in 0..count {
        let k = f64::from(k) + 0.5;
        g.push(line(k, 0.0, k, size));
        g.push(line(0.0, k, size, k));
    }
    g.push(rect(-10.0, -10.0, size + 10.0, size + 10.0));
    let mut index = RegionIndex::new(&g);
    let between = p(-5.0, 300.0);
    assert_eq!(index.find(between, 0.0), Err(RegionError::TooComplex));
    let size = index.net.size();
    assert!(size > super::MAX_CUTS);
    assert_eq!(
        index.find(p(-4.0, 301.0), 0.0),
        Err(RegionError::TooComplex)
    );
    assert_eq!(index.net.size(), size);
    // 枠に面した所からは、格子が島になる。島を抜けないなら答えず、そこでも求め直さない。
    let beside = p(f64::from(count) + 5.0, 300.0);
    let mut index = RegionIndex::new(&g);
    assert_eq!(index.find(beside, 0.0), Err(RegionError::TooComplex));
    let near = p(beside.x + 1.0, 302.0);
    assert_eq!(index.find(near, 0.0), Err(RegionError::TooComplex));
    assert_eq!(index.forgotten, 0);
    // 升目の中なら、すぐに見つかる。
    let cell = index.find(p(500.0, 500.0), 0.0).unwrap();
    assert!((cell.area() - 1.0).abs() < CLOSE);
}

/// 合図が出たら、並べている間でも、探している間でもやめる。出なければ、ふつうに作ったものと同じ。
#[test]
fn preparing_stops_when_told_to() {
    let g: Vec<Geometry> = (0..60)
        .flat_map(|k| {
            let k = f64::from(k);
            [line(k, -1.0, k, 60.0), line(-1.0, k, 60.0, k)]
        })
        .collect();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let at = p(30.5, 20.5);
    let mut index = RegionIndex::new_unless(&stop, &g, Some(at), 0.0).unwrap();
    let known = index.net.size();
    assert!(known > 0, "もう探してある");
    assert!((index.find(at, 0.0).unwrap().area() - 1.0).abs() < CLOSE);
    assert_eq!(index.net.size(), known, "求め直さない");

    // 途中まで並べた所で合図が出る。
    let mut taken = 0;
    let shapes = g.iter().inspect(|_| {
        taken += 1;
        stop.store(taken == 10, Ordering::Relaxed);
    });
    assert!(RegionIndex::new_unless(&stop, shapes, Some(at), 0.0).is_none());
    assert_eq!(taken, 10, "残りは並べない");

    let mut index = RegionIndex::new(&g);
    index.net.stop = Some(std::sync::Arc::clone(&stop));
    assert!(index.preview(at, 0.0).is_none(), "探している間");
    assert!(index.net.size() < known);
}

#[test]
fn a_gap_width_that_is_not_a_number_allows_no_gap() {
    let g = sides(&[(0.0, 0.0), (10.0, 0.0), (10.0, 6.0)]);
    let mut index = RegionIndex::new(&g[..2]);
    assert!(index.find(p(9.0, 1.0), f64::NAN).is_err());
}

#[test]
fn a_gap_between_an_end_and_a_line_is_reported() {
    let g = [
        rect(0.0, 0.0, 30.0, 6.0),
        line(10.0, 6.0, 10.0, 0.2),
        line(20.0, 6.0, 20.0, 0.0),
    ];
    // 仕切りが届いていないだけなら、隣とつながった 1 つの部屋として囲まれている。
    assert_region(&g, (3.0, 3.0), 120.0, 0);
    let shape = RegionIndex::new(&g).find(p(3.0, 3.0), 0.2).unwrap();
    assert!((shape.area() - 60.0).abs() < CLOSE);

    let g = [
        line(0.0, 0.0, 10.0, 0.0),
        line(12.0, 6.0, -2.0, 6.0),
        line(10.0, 5.9, 10.0, 0.0),
        line(0.0, 6.0, 0.0, 0.0),
    ];
    let gap = assert_open(&g, (3.0, 3.0)).unwrap();
    assert_eq!((gap.from, gap.to), (p(10.0, 5.9), p(10.0, 6.0)));
}

#[test]
fn the_reported_gap_is_the_one_that_has_to_be_closed() {
    // 遠くの小さなすき間でなく、この部屋のいちばん広いすき間を答える。
    let mut g = vec![
        line(0.0, 0.0, 10.0, 0.0),
        line(10.0, 0.5, 10.0, 6.0),
        line(10.0, 6.0, 0.1, 6.0),
        line(0.0, 6.0, 0.0, 0.0),
    ];
    g.extend([
        line(50.0, 0.0, 60.0, 0.0),
        line(60.0, 0.01, 60.0, 5.0),
        line(60.0, 5.0, 50.0, 0.0),
    ]);
    let gap = assert_open(&g, (3.0, 3.0)).unwrap();
    assert!((gap.width() - 0.5).abs() < CLOSE, "{gap:?}");
}

#[test]
fn an_overshooting_end_is_not_tied_back_to_the_wall_it_crossed() {
    // 壁を斜めに 1 だけ突き抜けた線。すき間を許しても、端から壁へのつなぎで部屋が欠けない。
    let g = [rect(0.0, 0.0, 10.0, 10.0), line(-3.0, 4.0, 1.0, 5.0)];
    let shape = RegionIndex::new(&g).find(p(5.0, 5.0), 2.0).unwrap();
    assert!((shape.area() - 100.0).abs() < CLOSE);
}

#[test]
fn a_ray_that_hits_the_other_of_two_overlapping_lines_first() {
    // ほとんど平らな円弧と弦が重なっている。どちらに先に当たっても、同じ所をたどる。
    let g = [
        Geometry::Polyline(Polyline::with_bulges(
            vec![
                p(4.0, 10.0).into(),
                p(0.0, 10.0).into(),
                PolyVertex::new(p(3.0, 7.0), 1.0),
                PolyVertex::new(p(0.0, 10.0), 0.000_000_01),
            ],
            true,
        )),
        rect(-50.0, -50.0, 50.0, 50.0),
    ];
    // 半円のうち、水平な線より下。
    let area = 2.25 * PI - (1.125 * PI - 2.25);
    let shape = find(&g, (0.8, 9.3)).unwrap();
    assert!((shape.area() - area).abs() < 0.000_1, "{shape:?} {area}");
}

#[test]
fn a_far_away_figure_does_not_make_the_answer_coarse() {
    let mut g = sides(&[(0.0, 0.0), (0.01, 0.0), (0.01, 0.01), (0.0, 0.01)]);
    g.extend((0..20).map(|k| circle(f64::from(k), 5.0, 0.4)));
    g.push(circle(1.0e11, 0.0, 1.0));
    let shape = find(&g, (0.005, 0.005)).unwrap();
    assert!((shape.area() - 0.000_1).abs() < CLOSE / 100.0);
}

#[test]
fn a_circle_that_misses_the_walls_by_a_rounding_error_still_touches_them() {
    // 小数第 6 位で丸めた図面で起きるずれ。壁と、隣の円の両方で試す。
    let r = 5.0 - 0.000_000_4;
    let g = [rect(0.0, 0.0, 40.0, 30.0), circle(5.0, 5.0, r)];
    let corner = 25.0 - 25.0 * PI / 4.0;
    for at in [(0.5, 0.5), (30.0, 20.0)] {
        let area = find(&g, at).unwrap().area();
        let wanted = if at.0 < 1.0 {
            corner
        } else {
            1200.0 - 25.0 * PI - corner
        };
        assert!((area - wanted).abs() < 0.000_1, "{area} ≠ {wanted}");
    }
    let g = [
        circle(0.0, 0.0, r),
        circle(10.0, 0.0, r),
        circle(5.0, 75.0_f64.sqrt(), r),
    ];
    let area = find(&g, (5.0, 3.0)).unwrap().area();
    assert!((area - (25.0 * 3.0_f64.sqrt() - 12.5 * PI)).abs() < 0.000_1);
}

#[test]
fn walls_drawn_twice_a_rounding_error_apart_and_crossed_at_a_slant() {
    // 2 本の壁との交点は、線に沿って壁の間隔の 20 倍ずれる。
    for off in [0.000_000_6, -0.000_000_6] {
        let g = [
            line(0.0, 0.0, 10.0, 0.0),
            line(0.0, off, 10.0, off),
            line(10.0, 0.0, 10.0, 5.0),
            line(10.0, 5.0, 0.0, 5.0),
            line(0.0, 5.0, 0.0, 0.0),
            line(1.0, -0.2, 9.0, 0.2),
            line(9.0, 0.2, 9.0, -1.0),
        ];
        let area = |at| find(&g, at).unwrap().area();
        assert!((area((3.0, 2.0)) - 49.6).abs() < 0.000_1);
        assert!((area((8.0, 0.05)) - 0.4).abs() < 0.000_1);
    }
}
