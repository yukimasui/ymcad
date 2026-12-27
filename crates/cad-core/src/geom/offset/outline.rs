//! ポリラインを平行にずらした輪郭を求める。
//!
//! # 考え方
//!
//! 元の線から距離 `d` 以内の範囲は、**区間ごとの太い帯**（区間から `d` 以内。両端は丸い）を
//! 全部重ねたもの。求める線は、この範囲の縁のうち指定した側にある部分になる。
//!
//! 1. 区間ごとに平行な線・同心の円弧を作り、凸の角では隣と交わるまで延ばすか、円弧でつなぐ
//! 2. それぞれを、ほかの区間の帯の縁と交わる所で切り分け、**帯の中に入った断片を捨てる**
//! 3. 残った断片の端どうしをつなぐ
//!
//! 角を尖らせるときは、延ばした先と角のあいだの範囲（[`Tip`]）も帯の仲間に入れる。入れないと、
//! 尖った先がほかの帯に食い込んだ所で、縁が途中で途切れる。
//!
//! できた線どうしの交点を全部求めて切り分け、向きや巻き数で残す部分を選ぶやり方は採らない。
//! 交わり方の場合分けが多く、線がちょうど重なる図形（直角と等間隔ばかりの図面では普通に出る）で
//! 選び間違える。区間 1 つと帯 1 つの関係だけを見るなら、どちらの場合も同じ計算で済む。

use super::OffsetCorner;
use crate::geom::intersect::{line_arc_segment, line_line, Rim};
use crate::geom::tolerance::{len_tolerance, EPS_ANGLE};
use crate::geom::{Aabb, Circle, Line, Point2, PolyVertex, Polyline, Segment, Vec2};
use std::f64::consts::{PI, TAU};

/// 角を尖らせて延ばす先の、角からの遠さの上限（距離の何倍か）。
///
/// ほとんど折り返す角では、延ばした先がいくらでも遠くなる。20 倍は約 6 度の角にあたり、
/// これより鋭い角は丸くつなぐ。
pub(super) const MAX_REACH: f64 = 20.0;

/// 断片の端どうしを同じ点とみなす幅（座標の誤差の何倍か）。
///
/// 浅い角度の交点は、2 本の線のどちらの上で求めるかで、線に沿った向きに誤差が広がる。
const JOIN_SLACK: f64 = 1000.0;

/// ほとんど真っすぐな角とみなす、2 本の端のすき間（距離の何割か）。
const SHALLOW: f64 = 0.1;

/// 帯をまとめて範囲で調べるときの、1 まとまりの数。
const BLOCK: usize = 16;

/// 交点を求めるために、区間を端の外まで延ばしたもの（直線か円周）。
#[derive(Clone, Copy, Debug)]
enum Carrier {
    Line(Point2, Vec2),
    Rim(Rim),
}

impl Carrier {
    /// 長さの無い区間には無い。
    fn of(s: &Segment) -> Option<Self> {
        match s {
            Segment::Line(l) => Some(Self::Line(l.a, l.dir()?)),
            Segment::Arc(a) => Some(Self::Rim(Rim::of_segment(a))),
        }
    }

    fn circle(center: Point2, radius: f64) -> Self {
        Self::Rim(Rim::of_circle(&Circle::new(center, radius)))
    }

    /// 2 つの交点。重なっているときと平行なときは空。
    fn meet(&self, other: &Self) -> impl Iterator<Item = Point2> {
        let found = match (self, other) {
            (Self::Line(p, u), Self::Line(q, v)) => {
                let sin = u.cross(*v);
                let crossing = *p + *u * ((*q - *p).cross(*v) / sin);
                [(sin.abs() > EPS_ANGLE).then_some(crossing), None]
            }
            (Self::Line(p, u), Self::Rim(r)) | (Self::Rim(r), Self::Line(p, u)) => {
                r.meet_line(*p, *u)
            }
            (Self::Rim(a), Self::Rim(b)) => a.meet(b),
        };
        found.into_iter().flatten()
    }
}

/// 点 `p` にいちばん近い所の、区間に沿ったパラメータ。端の外なら `0..=1` をはみ出す。
fn param_on(s: &Segment, p: Point2) -> f64 {
    match s {
        Segment::Line(l) => (p - l.a).dot(l.vector()) / l.vector().len_sq(),
        Segment::Arc(a) => a.closest_param(p),
    }
}

/// パラメータ `t` の所で進む向き（単位ベクトル）。
fn direction_at(s: &Segment, t: f64) -> Vec2 {
    match s {
        Segment::Line(l) => l.dir().unwrap_or(Vec2::ZERO),
        Segment::Arc(a) => {
            let chord = a.chord().vector();
            chord.rotated((t - 0.5) * a.sweep()) / chord.len()
        }
    }
}

/// 区間のうち `from..=to` の部分。端は与えた点にする（弧に沿って求め直した点とのずれを残さない）。
/// 端の外まで延ばすのにも使う。
fn part(s: &Segment, from: (f64, Point2), to: (f64, Point2)) -> Segment {
    let bulge = match s {
        Segment::Line(_) => 0.0,
        Segment::Arc(a) => (a.bulge().atan() * (to.0 - from.0)).tan(),
    };
    Segment::new(from.1, to.1, bulge)
}

/// 区間を進行方向の左へ `d` ずらしたもの（`d` が負なら右へ）。半径が残らない円弧は `None`。
///
/// 平らな円弧の半径はいくらでも大きくなるので、中心も半径も求めない（[`crate::geom::segment`]）。
/// 同心の円弧は中心角が同じ = **ふくらみが同じ**で、端が左右へ `d` ずれるだけ。
fn shifted(s: &Segment, d: f64, tol: f64) -> Option<Segment> {
    let start = s.start() + s.start_direction()?.perp() * d;
    let end = s.end() + s.end_direction()?.perp() * d;
    match s {
        Segment::Line(_) => Some(Segment::Line(Line::new(start, end))),
        Segment::Arc(a) => {
            let (sin, _) = a.half_sin_cos();
            // 曲率（反時計回りが正）。ずらした後の半径は `(1 - d × 曲率) / |曲率|`。
            let curvature = 2.0 * sin / a.chord().length();
            if 1.0 - d * curvature <= tol * curvature.abs() {
                return None;
            }
            Some(Segment::new(start, end, a.bulge()))
        }
    }
}

/// 区間を、弦とふくらみの高さで大まかに表したもの。遠く離れた組を早く除くのに使う。
#[derive(Clone, Copy, Debug)]
struct Rough {
    chord: Line,
    sagitta: f64,
}

impl Rough {
    fn of(s: &Segment) -> Self {
        Self {
            chord: Line::new(s.start(), s.end()),
            sagitta: match s {
                Segment::Line(_) => 0.0,
                Segment::Arc(a) => a.sagitta(),
            },
        }
    }

    /// どの点も `other` から `d` より近いか。近くても偽になることはあるが、逆は無い。
    ///
    /// 線分から `d` 以内の範囲は凸なので、両端が入っていれば間も入る。円弧は、弦からふくらみの高さまでしか
    /// 離れない。
    fn is_within(&self, other: &Self, d: f64) -> bool {
        let reach = d - self.sagitta - other.sagitta;
        [self.chord.a, self.chord.b]
            .iter()
            .all(|p| other.chord.dist_to(*p) < reach)
    }

    /// `other` から `d` より離れているか。離れていても偽になることはあるが、逆は無い。
    fn is_beyond(&self, other: &Self, d: f64) -> bool {
        let (a, b) = (&self.chord, &other.chord);
        let reach = d + self.sagitta + other.sagitta;
        let ends = [(a, b.a), (a, b.b), (b, a.a), (b, a.b)];
        // 交わらない 2 線分の距離は、どちらかの端で決まる。
        ends.iter().all(|(l, p)| l.dist_to(*p) > reach) && !strictly_cross(a, b)
    }
}

/// 2 線分が途中で交わるか。端が触れるだけの組は [`Rough::is_beyond`] が距離で見つける。
fn strictly_cross(a: &Line, b: &Line) -> bool {
    let splits = |l: &Line, m: &Line| {
        let v = l.vector();
        (v.cross(m.a - l.a) > 0.0) != (v.cross(m.b - l.a) > 0.0)
    };
    splits(a, b) && splits(b, a)
}

/// 区間 1 つの帯（区間から `d` 以内の範囲）。
struct Band {
    segment: Segment,
    rough: Rough,
    /// 縁。両側の平行な線と、両端の円。
    edges: Vec<Carrier>,
    bounds: Aabb,
}

/// 尖らせた角で、角と延ばした先のあいだの範囲。
struct Tip {
    /// 角 → 1 本目の端 → 尖った先 → 2 本目の端。
    corners: [Point2; 4],
    /// 1 本目の端から先まで・先から 2 本目の端まで。
    sides: [Segment; 2],
    /// `sides` を延ばした元の区間の番号。
    owners: [usize; 2],
    edges: Vec<Carrier>,
    bounds: Aabb,
}

impl Tip {
    fn contains(&self, p: Point2) -> bool {
        let mut inside = false;
        for i in 0..4 {
            let (a, b) = (self.corners[i], self.corners[(i + 1) % 4]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                inside = !inside;
            }
        }
        // 円弧の辺は、弦と弧に挟まれた部分のぶんだけ内外が入れ替わる。
        self.sides
            .iter()
            .fold(inside, |inside, s| inside != is_between_chord(s, p))
    }
}

/// 線分と区間の交点（どちらも端まで）。
fn crossings(l: &Line, s: &Segment) -> Vec<Point2> {
    match s {
        Segment::Line(other) => line_line(l, other),
        Segment::Arc(a) => line_arc_segment(l, a),
    }
}

/// 点が、区間の弦と弧に挟まれた部分にあるか。
fn is_between_chord(s: &Segment, p: Point2) -> bool {
    let Segment::Arc(a) = s else {
        return false;
    };
    let (u, v) = (a.start() - p, a.end() - p);
    // 弧は、反時計回りなら弦の右にある（そこから見ると、始点 → 終点は時計回り）。
    let turn = -u.cross(v) * a.bulge().signum();
    // 円周角の定理: 弧の上から両端を見込む角は `π − 中心角の半分` で、内側ではそれより大きい。
    turn > 0.0 && turn.atan2(u.dot(v)) > PI - 0.5 * a.sweep().abs()
}

/// ずらした線の候補 1 本。
struct Candidate {
    curve: Segment,
    carrier: Carrier,
    /// 元の区間の番号。角をつなぐ円弧なら `None`。
    owner: Option<usize>,
    /// 使う範囲（区間に沿ったパラメータ）。
    range: (f64, f64),
}

impl Candidate {
    fn new(curve: Segment, owner: Option<usize>) -> Option<Self> {
        Some(Self {
            carrier: Carrier::of(&curve)?,
            curve,
            owner,
            range: (0.0, 1.0),
        })
    }
}

/// 進行方向の左へ `d` だけずらした線。無ければ空。
pub(super) fn left_of(p: &Polyline, d: f64, corner: OffsetCorner) -> Vec<Polyline> {
    let bounds = p.bbox();
    if bounds.is_empty() {
        return Vec::new();
    }
    // 図面の原点から遠い図形で桁落ちしないように、図形の近くを原点にして計算する。
    let shift = bounds.center().to_vec();
    let size = bounds.size().len() + d;
    // 遠い座標では、与えられた点そのものが丸められている。
    let rounding = 16.0 * f64::EPSILON * (shift.len() + size);
    let segments: Vec<Segment> = p
        .translated(-shift)
        .segments()
        .filter(|s| !s.is_degenerate())
        .collect();
    let boxes: Vec<Aabb> = segments.iter().map(Segment::bbox).collect();
    let work = Outline {
        blocks: blocks(boxes.iter().copied()),
        boxes,
        d,
        tol: len_tolerance(size, 0.0).max(rounding),
        segments,
        closed: p.closed,
    };
    work.trace(corner)
        .into_iter()
        .map(|p| p.translated(shift))
        .collect()
}

struct Outline {
    d: f64,
    /// これより小さいずれは、計算の誤差とみなす。
    tol: f64,
    segments: Vec<Segment>,
    /// 区間ごとの範囲と、それをまとめたもの。
    boxes: Vec<Aabb>,
    blocks: (usize, Vec<Aabb>),
    closed: bool,
}

impl Outline {
    /// 断片の端どうしを同じ点とみなす幅。
    fn slack(&self) -> f64 {
        JOIN_SLACK * self.tol
    }

    fn trace(&self, corner: OffsetCorner) -> Vec<Polyline> {
        let bodies: Vec<Option<Segment>> = self
            .segments
            .iter()
            .map(|s| shifted(s, self.d, self.tol))
            .collect();
        let (candidates, tips) = self.candidates(&bodies, corner);
        let bands = self.bands(&bodies);
        let used = used_bodies(&bodies, &candidates);
        let band_blocks = blocks(bands.iter().map(|b| b.bounds));
        let tip_blocks = blocks(tips.iter().map(|t| t.bounds));

        let mut pieces = Vec::new();
        for c in &candidates {
            let mut alive = Alive::new(c, self.tol);
            let mut bounds = c.curve.bbox();
            let mut rough = Rough::of(&c.curve);
            // 自分の近くの区間から調べる。たいていはそこで捨てられて、残りを見ずに済む。
            let near = c.owner.map_or(0, |i| i / BLOCK);
            // 距離が大きいと、ほとんどの候補は 1 つの帯に丸ごと入る。切り分ける前に除く。
            let below = nearest_block(&self.blocks, c.curve.midpoint()).unwrap_or(near);
            let is_buried = in_blocks(&band_blocks, bounds, below)
                .any(|i| c.owner != Some(i) && rough.is_within(&bands[i].rough, self.d - self.tol));
            if is_buried {
                continue;
            }
            for i in in_blocks(&band_blocks, bounds, near) {
                let band = &bands[i];
                if c.owner == Some(i)
                    || !band.bounds.intersects(&bounds)
                    || rough.is_beyond(&band.rough, self.d + self.tol)
                {
                    continue;
                }
                let has_changed = alive.remove(&band.edges, |m, normal| {
                    self.is_in_band(c, i, band, used[i].as_ref(), m, normal)
                });
                if has_changed {
                    // 残りに届かない帯は、もう調べなくてよい。
                    let Some(rest) = alive.rest() else {
                        break;
                    };
                    (bounds, rough) = (rest.bbox(), Rough::of(&rest));
                }
            }
            if alive.is_empty() {
                continue;
            }
            for i in in_blocks(&tip_blocks, bounds, near) {
                if !tips[i].bounds.intersects(&bounds) {
                    continue;
                }
                let has_changed = alive.remove(&tips[i].edges, |m, normal| {
                    self.is_in_tip(c, &tips[i], m, normal)
                });
                if has_changed {
                    let Some(rest) = alive.rest() else {
                        break;
                    };
                    bounds = rest.bbox();
                }
            }
            pieces.extend(alive.pieces());
        }
        self.stitch(pieces)
    }

    fn bands(&self, bodies: &[Option<Segment>]) -> Vec<Band> {
        let d = self.d;
        self.segments
            .iter()
            .zip(bodies)
            .map(|(s, body)| {
                let other = shifted(s, -d, self.tol);
                let sides = [body.as_ref(), other.as_ref()];
                Band {
                    segment: *s,
                    rough: Rough::of(s),
                    edges: sides
                        .into_iter()
                        .flatten()
                        .filter_map(Carrier::of)
                        .chain([Carrier::circle(s.start(), d), Carrier::circle(s.end(), d)])
                        .collect(),
                    bounds: s.bbox().expanded(d + self.tol),
                }
            })
            .collect()
    }

    /// 候補 `c` の上の点 `m`（`normal` は進行方向の左）が、区間 `i` の帯の中にあるか。
    /// `body` … 区間 `i` をずらした線の、使う部分。
    fn is_in_band(
        &self,
        c: &Candidate,
        i: usize,
        band: &Band,
        body: Option<&Segment>,
        m: Point2,
        normal: Vec2,
    ) -> bool {
        let away = m - band.segment.closest_point(m);
        let gap = away.len() - self.d;
        if gap.abs() > self.tol {
            return gap < 0.0;
        }
        // 帯の縁とちょうど重なっている。向かい合わせなら、2 つの帯がすき間なく接している所なので、
        // 範囲の縁ではない（ちょうど 2d の幅のくびれは、線 1 本ぶんの厚みも残さずに閉じる）。
        if away.dot(normal) < 0.0 {
            return true;
        }
        // 同じ向きなら、同じ線が 2 本ある。番号の小さいほうだけを残す。
        c.owner.is_some_and(|own| i < own) && body.is_some_and(|b| b.dist_to(m) <= self.tol)
    }

    /// `tip` の角から見て、`p` が元の線の向こう側にあるか。
    ///
    /// 尖った先は遠くまで伸びるので、向かいの線を突き抜けることがある。突き抜けた先は、
    /// ずらす側とはつながっていない別の場所なので、線を残すのにも消すのにも使わない。
    fn is_hidden(&self, tip: &Tip, p: Point2) -> bool {
        let sight = Line::new(tip.corners[0], p);
        let bounds = Aabb::new(sight.a, sight.b).expanded(self.tol);
        // 角ごとに周りの区間を控えておくと、距離が大きいときに頂点数の 2 乗のメモリが要る。
        let along = sight.vector();
        // 視線の片側だけにある区間は交わらない。範囲だけでは、斜めの視線のそばの区間がたくさん残る。
        let is_aside = |b: &Aabb| {
            let center = along.cross(b.center() - sight.a);
            let half = 0.5 * b.size();
            let reach = along.x.abs() * half.y + along.y.abs() * half.x;
            center.abs() > reach + self.tol * along.len()
        };
        let (count, merged) = &self.blocks;
        let near = tip.owners[0] / BLOCK;
        (0..merged.len())
            .map(|k| (near + k) % merged.len())
            .filter(|k| merged[*k].intersects(&bounds) && !is_aside(&merged[*k]))
            .flat_map(|k| k * BLOCK..(*count).min((k + 1) * BLOCK))
            .filter(|k| self.boxes[*k].intersects(&bounds) && !is_aside(&self.boxes[*k]))
            .any(|k| {
                crossings(&sight, &self.segments[k])
                    .iter()
                    .any(|x| x.dist(sight.a) > self.slack())
            })
    }

    /// 候補 `c` の上の点 `m` が、尖らせた角の範囲の中にあるか。縁と重なるときの扱いは帯と同じ。
    fn is_in_tip(&self, c: &Candidate, tip: &Tip, m: Point2, normal: Vec2) -> bool {
        for (side, owner) in tip.sides.iter().zip(tip.owners) {
            if side.dist_to(m) <= self.tol {
                if c.owner == Some(owner) {
                    return self.is_hidden(tip, m);
                }
                let along = direction_at(side, param_on(side, m)).perp();
                let covered = along.dot(normal) < 0.0 || c.owner.is_some_and(|own| owner < own);
                return covered && !self.is_hidden(tip, m);
            }
        }
        tip.contains(m) && !self.is_hidden(tip, m)
    }

    /// ずらした線の候補と、尖らせた角の範囲を作る。
    fn candidates(
        &self,
        bodies: &[Option<Segment>],
        corner: OffsetCorner,
    ) -> (Vec<Candidate>, Vec<Tip>) {
        let n = self.segments.len();
        // 区間ごとの、延ばした始点と終点（パラメータと位置）。
        let mut ends: Vec<Option<[(f64, Point2); 2]>> = bodies
            .iter()
            .map(|b| b.map(|b| [(0.0, b.start()), (1.0, b.end())]))
            .collect();
        let mut joins: Vec<Option<Segment>> = vec![None; n];
        let mut shallow = Vec::new();
        let mut tips = Vec::new();

        let corners = if self.closed { n } else { n.saturating_sub(1) };
        for i in 0..corners {
            let j = (i + 1) % n;
            let (Some(into), Some(out)) = (
                self.segments[i].end_direction(),
                self.segments[j].start_direction(),
            ) else {
                continue;
            };
            let gap = (into - out).len() * self.d;
            if gap <= self.slack() {
                continue; // 折れずにつながっている。
            }
            let (sin, cos) = (into.cross(out), into.dot(out));
            if sin > EPS_ANGLE || (sin > -EPS_ANGLE && cos > 0.0) {
                // 左へ曲がる = すき間のできない側。帯で切れるが、ごく浅い角では食い込みが誤差に埋もれる。
                if gap <= SHALLOW * self.d {
                    shallow.push((i, j, gap));
                }
                continue;
            }
            let vertex = self.segments[j].start();
            let sharp = match (corner, &bodies[i], &bodies[j]) {
                (OffsetCorner::Sharp, Some(a), Some(b)) => self.sharp_end(vertex, a, b),
                _ => None,
            };
            if let (Some((ta, tb, apex)), Some(a), Some(b)) = (sharp, &bodies[i], &bodies[j]) {
                if let Some(e) = &mut ends[i] {
                    e[1] = (ta, apex);
                }
                if let Some(e) = &mut ends[j] {
                    e[0] = (tb, apex);
                }
                tips.push(self.tip(vertex, [(i, a, ta), (j, b, tb)], apex));
            } else {
                let from = vertex + into.perp() * self.d;
                let to = vertex + out.perp() * self.d;
                // 右へ曲がるので時計回り。
                let turn = sin.min(0.0).abs().atan2(cos);
                joins[i] = Some(Segment::new(from, to, -(0.25 * turn).tan()));
            }
        }

        let mut candidates = Vec::with_capacity(n);
        let mut place = vec![None; n];
        for i in 0..n {
            if let (Some(body), Some([from, to])) = (&bodies[i], ends[i]) {
                if let Some(c) = Candidate::new(part(body, from, to), Some(i)) {
                    place[i] = Some(candidates.len());
                    candidates.push(c);
                }
            }
            candidates.extend(joins[i].and_then(|s| Candidate::new(s, None)));
        }
        for (i, j, gap) in shallow {
            if let (Some(a), Some(b)) = (place[i], place[j]) {
                self.cut_shallow_corner(&mut candidates, a, b, gap);
            }
        }
        (candidates, tips)
    }

    /// ほとんど真っすぐな角の内側で、`a` の終わりと `b` の始まりを交点までにする。
    fn cut_shallow_corner(&self, candidates: &mut [Candidate], a: usize, b: usize, gap: f64) {
        let (first, second) = (&candidates[a], &candidates[b]);
        let vertex = self.segments[second.owner.unwrap_or_default()].start();
        let hit = first
            .carrier
            .meet(&second.carrier)
            .filter(|x| (x.dist(vertex) - self.d).abs() <= gap)
            .map(|x| (param_on(&first.curve, x), param_on(&second.curve, x)));
        // 平行に近いほど、交点は線に沿って大きく揺れ、線の外に出ることもある。そのときは、重なりの
        // 真ん中（どちらの端からも、すき間の半分）で切る。曲がりの分のずれは、すき間の 2 乗で小さい。
        let half = 0.5 * gap;
        let middle = (
            1.0 - half / first.curve.length(),
            half / second.curve.length(),
        );
        let on_both = |(t, u): &(f64, f64)| (0.0..=1.0).contains(t) && (0.0..=1.0).contains(u);
        if let Some((t, u)) = hit.chain([middle]).find(on_both) {
            candidates[a].range.1 = t;
            candidates[b].range.0 = u;
        }
    }

    /// 凸の角で、`a` の終わりと `b` の始まりを延ばして交わる所。それぞれのパラメータと位置。
    fn sharp_end(&self, vertex: Point2, a: &Segment, b: &Segment) -> Option<(f64, f64, Point2)> {
        Carrier::of(a)?
            .meet(&Carrier::of(b)?)
            .filter(|x| x.dist(vertex) <= MAX_REACH * self.d)
            .filter_map(|x| Some((extended(a, x, true)?, extended(b, x, false)?, x)))
            .min_by(|(_, _, x), (_, _, y)| x.dist(vertex).total_cmp(&y.dist(vertex)))
    }

    fn tip(&self, vertex: Point2, [a, b]: [(usize, &Segment, f64); 2], apex: Point2) -> Tip {
        let (from, to) = (a.1.end(), b.1.start());
        let sides = [
            part(a.1, (1.0, from), (a.2, apex)),
            part(b.1, (b.2, apex), (0.0, to)),
        ];
        let spokes = [from, to].map(|p| Segment::Line(Line::new(vertex, p)));
        let bounds = sides
            .iter()
            .fold(Aabb::new(vertex, apex), |b, s| b.union(s.bbox()))
            .expanded(self.tol);
        Tip {
            corners: [vertex, from, apex, to],
            edges: sides
                .iter()
                .chain(&spokes)
                .filter_map(Carrier::of)
                .collect(),
            bounds,
            sides,
            owners: [a.0, b.0],
        }
    }

    /// 断片の端どうしをつないで、ポリラインにする。
    fn stitch(&self, pieces: Vec<Segment>) -> Vec<Polyline> {
        let next = self.links(&pieces);
        let mut has_before = vec![false; pieces.len()];
        for j in next.iter().flatten() {
            has_before[*j] = true;
        }
        let mut used = vec![false; pieces.len()];
        let mut found = Vec::new();
        // 前につながるものの無い断片（開いた線の先頭）から先にたどる。
        let heads = (0..pieces.len()).filter(|i| !has_before[*i]);
        for head in heads.chain(0..pieces.len()) {
            let mut chain = Vec::new();
            let mut at = Some(head);
            while let Some(i) = at.filter(|i| !used[*i]) {
                used[i] = true;
                chain.push(i);
                at = next[i];
            }
            if !chain.is_empty() {
                let closed = at.is_some();
                found.extend(
                    self.assemble(chain.iter().map(|i| &pieces[*i]), closed)
                        .map(|p| (chain[0], p)),
                );
            }
        }
        // 元の線をたどる順に並べる。
        found.sort_by_key(|(first, _)| *first);
        found.into_iter().map(|(_, p)| p).collect()
    }

    /// 断片ごとの、次につながる断片。近い端どうしから決める。
    fn links(&self, pieces: &[Segment]) -> Vec<Option<usize>> {
        let slack = self.slack();
        let mut starts: Vec<(f64, usize)> = pieces
            .iter()
            .enumerate()
            .map(|(j, s)| (s.start().x, j))
            .collect();
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut pairs = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            let end = piece.end();
            let first = starts.partition_point(|(x, _)| *x < end.x - slack);
            for (x, j) in &starts[first..] {
                if *x > end.x + slack {
                    break;
                }
                let gap = end.dist(pieces[*j].start());
                if gap <= slack && *j != i {
                    pairs.push((gap, i, *j));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut next = vec![None; pieces.len()];
        let mut taken = vec![false; pieces.len()];
        for (_, i, j) in pairs {
            if next[i].is_none() && !taken[j] {
                next[i] = Some(j);
                taken[j] = true;
            }
        }
        next
    }

    /// つながった断片を 1 本のポリラインにする。広がりの残らないものは `None`。
    fn assemble<'a>(
        &self,
        chain: impl Iterator<Item = &'a Segment>,
        closed: bool,
    ) -> Option<Polyline> {
        let mut vertices = Vec::new();
        let mut last = None;
        for s in chain.filter(|s| s.length() > self.slack()) {
            let bulge = match s {
                Segment::Line(_) => 0.0,
                Segment::Arc(a) => a.bulge(),
            };
            vertices.push(PolyVertex::new(s.start(), bulge));
            last = Some(s.end());
        }
        let last = last?;
        if !closed {
            vertices.push(PolyVertex::from(last));
        }
        let p = Polyline::with_bulges(vertices, closed);
        let is_flat = || p.area().abs() <= self.slack() * p.length();
        (!closed || (p.can_close() && !is_flat())).then_some(p)
    }
}

/// ずらした線のうち、浅い角で切り詰めた後に使う部分。
///
/// 切り捨てた余りは隣の線とほとんど重なっている。残しておくと、隣の線のほうが「同じ線が 2 本ある」と
/// みなされて削られ、つなぎ目が空く。
fn used_bodies(bodies: &[Option<Segment>], candidates: &[Candidate]) -> Vec<Option<Segment>> {
    let mut used = bodies.to_vec();
    for c in candidates {
        let Some(body) = c.owner.and_then(|i| used[i].as_mut()) else {
            continue;
        };
        let cut = |t: f64| {
            let x = c.curve.point_at(t);
            (param_on(body, x), x)
        };
        let (from, to) = c.range;
        let start = if from > 0.0 {
            cut(from)
        } else {
            (0.0, body.start())
        };
        let end = if to < 1.0 { cut(to) } else { (1.0, body.end()) };
        *body = part(body, start, end);
    }
    used
}

/// 点 `x` まで `s` を延ばしたときの、`x` のパラメータ。`forward` なら終わりを、でなければ始まりを延ばす。
///
/// 円弧は半周まで、しかも両端を延ばしても 1 周しない範囲に限る。
fn extended(s: &Segment, x: Point2, forward: bool) -> Option<f64> {
    let t = param_on(s, x);
    // 終わりを延ばすのも始まりを延ばすのも同じ式にするため、終わりからの延びに直す。
    let beyond = if forward { t - 1.0 } else { -t };
    let beyond = match s {
        Segment::Line(_) => beyond,
        Segment::Arc(a) => {
            let sweep = a.sweep().abs();
            // 円周の裏側にある点は、反対の端から近いものとして返ってくる。
            let beyond = if beyond < -0.5 {
                beyond + TAU / sweep
            } else {
                beyond
            };
            let room = PI.min(0.49 * (TAU - sweep));
            if beyond * sweep > room {
                return None;
            }
            beyond
        }
    };
    (beyond > 0.0).then_some(if forward { 1.0 + beyond } else { -beyond })
}

/// 候補のうち、まだ捨てられていない範囲。
struct Alive<'a> {
    candidate: &'a Candidate,
    ranges: Vec<(f64, f64)>,
    /// これより短い範囲は見分けない（パラメータの幅）。
    step: f64,
}

impl<'a> Alive<'a> {
    fn new(candidate: &'a Candidate, tol: f64) -> Self {
        let step = tol / candidate.curve.length();
        let (from, to) = candidate.range;
        Self {
            candidate,
            ranges: if to - from > step {
                vec![(from, to)]
            } else {
                Vec::new()
            },
            step,
        }
    }

    fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// `edges` と交わる所で切り分け、真ん中の点が `inside` の部分を捨てる。
    /// `inside` には、点と、そこでの進行方向の左を渡す。残りが変わったかを返す。
    fn remove(&mut self, edges: &[Carrier], inside: impl Fn(Point2, Vec2) -> bool) -> bool {
        let c = self.candidate;
        let mut cuts: Vec<f64> = edges
            .iter()
            .flat_map(|e| c.carrier.meet(e))
            .map(|x| param_on(&c.curve, x))
            .collect();
        cuts.sort_by(f64::total_cmp);
        let mut kept: Vec<(f64, f64)> = Vec::with_capacity(self.ranges.len());
        for &(from, to) in &self.ranges {
            let mut start = from;
            let inner = cuts
                .iter()
                .copied()
                .filter(|t| *t > from + self.step && *t < to - self.step);
            for end in inner.chain([to]) {
                if end - start <= self.step {
                    continue;
                }
                let middle = 0.5 * (start + end);
                let normal = direction_at(&c.curve, middle).perp();
                if !inside(c.curve.point_at(middle), normal) {
                    match kept.last_mut() {
                        Some(last) if last.1 >= start && last.0 >= from => last.1 = end,
                        _ => kept.push((start, end)),
                    }
                }
                start = end;
            }
        }
        let has_changed = self.ranges != kept;
        self.ranges = kept;
        has_changed
    }

    /// 残った範囲を全部含む部分。無ければ `None`。
    fn rest(&self) -> Option<Segment> {
        let curve = &self.candidate.curve;
        let (from, to) = (self.ranges.first()?.0, self.ranges.last()?.1);
        let end = |t: f64| (t, curve.point_at(t));
        Some(part(curve, end(from), end(to)))
    }

    fn pieces(&self) -> impl Iterator<Item = Segment> + '_ {
        let curve = &self.candidate.curve;
        self.ranges
            .iter()
            .map(|(a, b)| part(curve, (*a, curve.point_at(*a)), (*b, curve.point_at(*b))))
    }
}

/// 続いた [`BLOCK`] 個ずつをまとめた範囲と、全体の数。
fn blocks(bounds: impl ExactSizeIterator<Item = Aabb>) -> (usize, Vec<Aabb>) {
    let count = bounds.len();
    let mut merged = vec![Aabb::EMPTY; count.div_ceil(BLOCK)];
    for (i, b) in bounds.enumerate() {
        merged[i / BLOCK] = merged[i / BLOCK].union(b);
    }
    (count, merged)
}

/// `p` にいちばん近いまとまり。
fn nearest_block((_, merged): &(usize, Vec<Aabb>), p: Point2) -> Option<usize> {
    let away = |b: &Aabb| {
        let half = 0.5 * b.size();
        let from = p - b.center();
        let past = |x: f64, half: f64| (x.abs() - half).max(0.0);
        Vec2::new(past(from.x, half.x), past(from.y, half.y)).len_sq()
    };
    (0..merged.len()).min_by(|a, b| away(&merged[*a]).total_cmp(&away(&merged[*b])))
}

/// `bounds` と重なるまとまりの中の番号。`near` 番目のまとまりから始める。
fn in_blocks(
    (count, merged): &(usize, Vec<Aabb>),
    bounds: Aabb,
    near: usize,
) -> impl Iterator<Item = usize> + '_ {
    let count = *count;
    (0..merged.len())
        .map(move |k| (near + k) % merged.len())
        .filter(move |k| merged[*k].intersects(&bounds))
        .flat_map(move |k| k * BLOCK..count.min((k + 1) * BLOCK))
}
