//! ポリラインの円弧の区間を検算するための道具（テスト専用）。
//!
//! [`folded`] は円弧の区間を**ふくらみの定義だけ**から細かい折れ線に割る。
//! [`super::segment`] の式（半角の sin / cos、接線、中心）を 1 つも使わないので、
//! そちらの式が間違っていれば食い違いとして現れる。

use super::{Point2, PolyVertex, Polyline};
use crate::snap::test_util::Lcg;

/// 円弧の区間 1 つを割る回数（2 の何乗か）の標準。4096 本の弦になる。
pub(crate) const FOLD_DEPTH: u32 = 12;

/// 円弧の区間を `2^depth` 本の弦に割った、直線だけのポリライン。
pub(crate) fn folded(p: &Polyline, depth: u32) -> Polyline {
    let n = p.vertices.len();
    let mut points = Vec::new();
    for (i, v) in p.vertices.iter().enumerate() {
        let has_next = p.closed || i + 1 < n;
        points.push(v.point);
        if has_next && n > 1 {
            let next = p.vertices[(i + 1) % n].point;
            split(v.point, next, v.bulge, depth, &mut points);
        }
    }
    Polyline::new(points, p.closed)
}

/// `a` から `b` までの弧の途中の点を、順に `out` へ積む（両端は含まない）。
///
/// 弧の頂点は、弦の中点から**進行方向の右**へ `ふくらみ × 弦長 / 2`（サジッタの定義）。
/// 半分にした弧のふくらみは、半角の公式 `tan(x/2) = tan x / (1 + √(1 + tan² x))`。
fn split(a: Point2, b: Point2, bulge: f64, depth: u32, out: &mut Vec<Point2>) {
    if depth == 0 || bulge == 0.0 {
        return;
    }
    let v = b - a;
    let right = -v.perp();
    let apex = a.lerp(b, 0.5) + right * (bulge * 0.5);
    let half = bulge / (1.0 + (1.0 + bulge * bulge).sqrt());
    split(a, apex, half, depth - 1, out);
    out.push(apex);
    split(apex, b, half, depth - 1, out);
}

/// 割った折れ線が、もとの弧からどれだけ離れうるか（いちばん大きいサジッタ）。
///
/// サジッタは割るたびに 4 分の 1 になる（弦長とふくらみが半分ずつになる）ことから、
/// 実際に割った弦の長さと残りのふくらみで求める。
pub(crate) fn fold_error(p: &Polyline, depth: u32) -> f64 {
    let n = p.vertices.len();
    let mut worst = 0.0_f64;
    for (i, v) in p.vertices.iter().enumerate() {
        if !p.closed && i + 1 == n {
            break;
        }
        let mut chord = v.point.dist(p.vertices[(i + 1) % n].point);
        let mut bulge = v.bulge.abs();
        for _ in 0..depth {
            // 弦長は `cos(半分の中心角の半分)` で割り引かれる。弧の頂点までの距離がそれ。
            let half_chord = 0.5 * chord;
            chord = half_chord.hypot(half_chord * bulge);
            bulge /= 1.0 + (1.0 + bulge * bulge).sqrt();
        }
        worst = worst.max(0.5 * chord * bulge);
    }
    worst
}

/// ばらついた形のポリライン。頂点は 2〜6 個、座標は ±100。
///
/// ふくらみは、直線・ほぼ直線・浅い弧・半円・優弧を正負とも混ぜる。
pub(crate) fn random_polyline(rng: &mut Lcg, closed: bool) -> Polyline {
    let n = 2 + pick(rng, 5);
    let vertices = (0..n)
        .map(|_| {
            let point = Point2::new(rng.next_f64(-100.0, 100.0), rng.next_f64(-100.0, 100.0));
            PolyVertex::new(point, random_bulge(rng))
        })
        .collect();
    Polyline::with_bulges(vertices, closed)
}

/// `0..n` から 1 つ選ぶ。線形合同法は下位ビットの周期が短い（最下位は 0 と 1 が交互に出る）ので、
/// 上位のビットを使う。
pub(crate) fn pick(rng: &mut Lcg, n: u32) -> u32 {
    (rng.next_u32() >> 16) % n
}

/// ばらついたふくらみ。
pub(crate) fn random_bulge(rng: &mut Lcg) -> f64 {
    let sign = if pick(rng, 2) == 0 { 1.0 } else { -1.0 };
    sign * match pick(rng, 6) {
        0 => 0.0,
        // ほぼ直線（弦長 100 でサジッタがミクロン以下）。
        1 => rng.next_f64(0.0, 1.0) / 1.0e8,
        2 => rng.next_f64(0.001, 0.05),
        3 => rng.next_f64(0.05, 0.95),
        4 => 1.0,
        _ => rng.next_f64(1.05, 8.0),
    }
}
