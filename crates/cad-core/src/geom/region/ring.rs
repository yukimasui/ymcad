//! 閉じた輪と、点がその中にあるかの判定。

use std::f64::consts::PI;

use crate::geom::{Aabb, Point2, Polyline, Segment, Vec2};

/// 帯に分けて調べるようにする、辺の数。
const MANY: usize = 32;

/// 閉じた輪。辺は、点の判定が速いように横の帯ごとに分けてある。
#[derive(Debug)]
pub(super) struct Ring {
    pub(super) shape: Polyline,
    pub(super) bounds: Aabb,
    sides: Vec<Segment>,
    /// 下からの帯ごとの、かかっている辺の番号。辺が少なければ空。
    strips: Vec<Vec<usize>>,
}

impl Ring {
    pub(super) fn new(shape: Polyline) -> Self {
        let sides: Vec<Segment> = shape.segments().collect();
        let bounds = shape.bbox();
        let mut ring = Self {
            shape,
            bounds,
            strips: Vec::new(),
            sides,
        };
        if ring.sides.len() > MANY {
            let count = ring.sides.len().isqrt();
            let mut strips = vec![Vec::new(); count];
            for (k, side) in ring.sides.iter().enumerate() {
                let b = side.bbox();
                let (from, to) = (
                    strip_at(&bounds, count, b.min.y),
                    strip_at(&bounds, count, b.max.y),
                );
                strips[from..=to].iter_mut().for_each(|s| s.push(k));
            }
            ring.strips = strips;
        }
        ring
    }

    /// 点が輪の中にあるか。輪の上では、どちらになるか決めない。
    pub(super) fn contains(&self, p: Point2) -> bool {
        let b = &self.bounds;
        if p.x < b.min.x || p.x > b.max.x || p.y < b.min.y || p.y > b.max.y {
            return false;
        }
        let flips = |s: &Segment| is_flipped_by(s, p);
        let count = if self.strips.is_empty() {
            self.sides.iter().filter(|s| flips(s)).count()
        } else {
            let strip = &self.strips[strip_at(b, self.strips.len(), p.y)];
            strip.iter().filter(|k| flips(&self.sides[**k])).count()
        };
        count % 2 == 1
    }
}

/// 点から右へ出した光線が、区間 `s` を横切る回数が奇数か。
///
/// 弦を横切るかを数え、円弧なら弦と弧に挟まれた部分のぶんだけ入れ替える。点が弦のどちら側にあるかは 1 回だけ
/// 求めて、両方に使う。別々に求めると、弦のちょうど上の点（円の中心など）で答えが食い違う。
fn is_flipped_by(s: &Segment, p: Point2) -> bool {
    let (from, to) = (s.start() - p, s.end() - p);
    let along = to - from;
    // 弦の上の点は、ほんの少し右（弦が水平なら上）にあるものとみなす。
    let side = [
        from.cross(to),
        Vec2::new(1.0, 0.0).cross(-along),
        Vec2::new(0.0, 1.0).cross(-along),
    ];
    let is_left = side
        .into_iter()
        .find(|v| *v != 0.0)
        .is_some_and(|v| v > 0.0);
    let is_up = to.y > 0.0;
    let crosses = (from.y > 0.0) != is_up && is_left == is_up;
    let Segment::Arc(a) = s else {
        return crosses;
    };
    // 弧は、反時計回りなら弦の右にある。弧の上から両端を見込む角は `π − 中心角の半分` で、内側ではそれより大きい。
    let is_between = is_left != (a.bulge() > 0.0)
        && from.cross(to).abs().atan2(from.dot(to)) > PI - 0.5 * a.sweep().abs();
    crosses != is_between
}

/// 高さ `y` のある帯（下から何番目か）。外なら端の帯。
fn strip_at(bounds: &Aabb, count: usize, y: f64) -> usize {
    let (mut low, mut high) = (0, count);
    let (mut from, mut to) = (bounds.min.y, bounds.max.y);
    // 割り算で番号を出すと、小数から整数への変換が要る。半分ずつに絞る。
    while high - low > 1 {
        let middle = 0.5 * (from + to);
        let half = low + (high - low) / 2;
        if y < middle {
            (high, to) = (half, middle);
        } else {
            (low, from) = (half, middle);
        }
    }
    low
}
