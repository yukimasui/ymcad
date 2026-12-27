//! 何を測るかと、カーソルの位置から寸法の形を決める計算。画面にもツールの段階にも依存しない。

use cad_core::component::{shown_parts, FrameLimit, Slot};
use cad_core::dimension::{DimShape, DimStyle};
use cad_core::geom::tolerance::{eq_angle, eq_len, is_zero_len, wrap_signed};
use cad_core::geom::{Arc, Line, Point2, Segment, Vec2};
use cad_core::{Document, Entity, EntityId, Geometry};
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::rc::Rc;

use crate::tools::ToolCtx;

/// 尺度を決めていない図面で、最初の寸法の文字を見せる高さ [px]。
const FIRST_TEXT_PX: f64 = 14.0;
/// 段を重ねるときの、寸法線の間隔（紙の mm）。
const ROW_GAP: f64 = 7.0;

/// 部品を枠だけで見せる境目（[`Document::frame_limit`]）の控え。
///
/// 図面全部を数えるので、カーソルが動くたびに、その下に重なった部品 1 つごとには求めない。
///
/// 版番号は同じ図面の中でしか比べられないので、図面を入れ替えたら [`Self::clear`] すること。
#[derive(Debug, Default)]
pub struct FrameCache {
    kept: RefCell<Option<(u64, Rc<FrameLimit>)>>,
    /// 数えた回数。
    #[cfg(test)]
    pub(crate) runs: std::cell::Cell<u32>,
}

impl FrameCache {
    fn of(&self, doc: &Document) -> Rc<FrameLimit> {
        let mut kept = self.kept.borrow_mut();
        if let Some((_, limit)) = kept.as_ref().filter(|(r, _)| *r == doc.revision()) {
            return Rc::clone(limit);
        }
        #[cfg(test)]
        self.runs.set(self.runs.get() + 1);
        let limit = Rc::new(doc.frame_limit());
        *kept = Some((doc.revision(), Rc::clone(&limit)));
        limit
    }

    /// 控えを捨てる。
    pub fn clear(&self) {
        *self.kept.borrow_mut() = None;
    }
}

/// 測るもの。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    /// 2 点の間の長さ。`on_line` は、線を選んだか（2 点を指したのではなく）。
    Span { a: Point2, b: Point2, on_line: bool },
    /// 円・円弧。`arc` は円弧のとき（矢印は、その範囲だけに当てる）。
    Round {
        center: Point2,
        radius: f64,
        arc: Option<Arc>,
        is_diameter: bool,
    },
    /// 平行な 2 本の線の間。
    Gap(Line, Line),
    /// 2 本の線の間の角。
    Corner {
        vertex: Point2,
        first: Line,
        second: Line,
    },
}

/// 長さの寸法の、測る向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Turn {
    Horizontal,
    Vertical,
    Aligned,
}

impl Turn {
    /// `DimShape::Linear` の `angle`。
    fn angle(self) -> Option<f64> {
        match self {
            Self::Horizontal => Some(0.0),
            Self::Vertical => Some(FRAC_PI_2),
            Self::Aligned => None,
        }
    }
}

impl Target {
    /// `at` でクリックした図形から。寸法の付かない図形なら `None`。
    pub(super) fn of_shape(geom: &Geometry, at: Point2) -> Option<Self> {
        match geom {
            Geometry::Line(l) => Self::of_line(l),
            Geometry::Circle(c) => Some(Self::Round {
                center: c.center,
                radius: c.radius,
                arc: None,
                is_diameter: true,
            }),
            Geometry::Arc(a) => Some(Self::of_arc(a)),
            Geometry::Polyline(p) => match nearest_segment(p.segments(), at)? {
                Segment::Line(l) => Self::of_line(&l),
                Segment::Arc(a) => a.to_arc().map(|a| Self::of_arc(&a)),
            },
            Geometry::Xline(_)
            | Geometry::Instance(_)
            | Geometry::Text(_)
            | Geometry::Dimension(_)
            | Geometry::Hatch(_) => None,
        }
    }

    fn of_line(l: &Line) -> Option<Self> {
        (!l.is_degenerate()).then_some(Self::Span {
            a: l.a,
            b: l.b,
            on_line: true,
        })
    }

    fn of_arc(a: &Arc) -> Self {
        Self::Round {
            center: a.center,
            radius: a.radius,
            arc: Some(*a),
            is_diameter: false,
        }
    }

    /// 線を選んでいるなら、その線。
    pub(super) fn line(&self) -> Option<Line> {
        match *self {
            Self::Span {
                a,
                b,
                on_line: true,
            } => Some(Line::new(a, b)),
            _ => None,
        }
    }

    /// 2 本の線の間。平行なら距離、そうでなければ角度。同じ直線の上にあるなら `None`。
    pub(super) fn between(first: Line, second: Line) -> Option<Self> {
        let (u, v) = (first.dir()?, second.dir()?);
        let turn = wrap_signed(v.angle() - u.angle()).abs();
        if eq_angle(turn, 0.0) || eq_angle(turn, PI) {
            let apart = (second.a - first.a).cross(u).abs();
            return (!is_zero_len(apart)).then_some(Self::Gap(first, second));
        }
        let along = (second.a - first.a).cross(v) / u.cross(v);
        let vertex = first.a + u * along;
        let is_finite = vertex.x.is_finite() && vertex.y.is_finite();
        is_finite.then_some(Self::Corner {
            vertex,
            first,
            second,
        })
    }

    /// カーソルが `at` のときの形。`turn` は固定した向き、`typed` は打った離れ（角度では弧の半径）。
    pub(super) fn shape(
        &self,
        at: Point2,
        turn: Option<Turn>,
        typed: Option<f64>,
        px_len: f64,
    ) -> Option<DimShape> {
        match *self {
            Self::Span { a, b, on_line } => {
                let angle = turn.unwrap_or_else(|| auto_turn(a, b, on_line, at)).angle();
                let line_at = typed.map_or(at, |d| offset_line(a, b, angle, at, d));
                Some(DimShape::Linear {
                    a,
                    b,
                    angle,
                    line_at,
                })
            }
            Self::Round {
                center,
                radius,
                arc,
                is_diameter,
            } => {
                let d = (at - center)
                    .normalized()
                    .unwrap_or_else(|| Vec2::from_angle(FRAC_PI_4));
                let on = match arc {
                    Some(arc) if !arc.contains_angle(d.angle()) => {
                        let ends = [arc.start_point(), arc.end_point()];
                        if ends[0].dist(at) <= ends[1].dist(at) {
                            ends[0]
                        } else {
                            ends[1]
                        }
                    }
                    _ => center + d * radius,
                };
                Some(if is_diameter {
                    DimShape::Diameter { center, on }
                } else {
                    DimShape::Radius { center, on }
                })
            }
            Self::Gap(first, second) => {
                let n = first.dir()?.perp();
                Some(DimShape::Linear {
                    a: first.closest_point(at),
                    b: second.closest_point(at),
                    angle: Some(n.angle()),
                    line_at: at,
                })
            }
            Self::Corner {
                vertex,
                first,
                second,
            } => corner_shape(vertex, [first, second], at, typed, px_len),
        }
    }

    /// 文字を置く所。円の外を指したときは、そこまで引き出す。
    pub(super) fn text_at(&self, at: Point2) -> Option<Point2> {
        match self {
            Self::Round { center, radius, .. } => (center.dist(at) > *radius).then_some(at),
            _ => None,
        }
    }

    /// 図形に乗せただけのときの見本の、寸法線の位置。
    pub(super) fn sample_at(&self, at: Point2, style: &DimStyle) -> Point2 {
        match *self {
            Self::Span { a, b, .. } => {
                let Some(up) = Line::new(a, b).dir().map(Vec2::perp) else {
                    return at;
                };
                // 線のどちら側にいるか。真上なら、水平な線では上、縦の線では左。
                let side = (at - a).dot(up);
                let up = if is_zero_len(side) {
                    if up.y < 0.0 || (is_zero_len(up.y) && up.x > 0.0) {
                        -up
                    } else {
                        up
                    }
                } else {
                    up * side.signum()
                };
                Line::new(a, b).midpoint() + up * (1.5 * ROW_GAP * style.scale)
            }
            // 2 本目の線に乗せている間は、カーソルの 1px の違いで角が入れ替わる。線のある側の角にし、線が
            // 頂点の両側に伸びていれば、小さいほうにする。
            Self::Corner {
                vertex,
                first,
                second,
            } => small_corner(vertex, [first, second], at.dist(vertex)).unwrap_or(at),
            Self::Gap(..) | Self::Round { .. } => at,
        }
    }
}

/// 線のある側の角のうち、いちばん小さいものの真ん中で、頂点から `radius` の点。
fn small_corner(vertex: Point2, lines: [Line; 2], radius: f64) -> Option<Point2> {
    let arms = lines.map(|line| {
        [line.a, line.b]
            .map(|p| p - vertex)
            .into_iter()
            .filter_map(Vec2::normalized)
    });
    let [first, second] = arms;
    let pairs = first.flat_map(|u| second.clone().map(move |v| (u, v)));
    let (u, v) = pairs.max_by(|a, b| a.0.dot(a.1).total_cmp(&b.0.dot(b.1)))?;
    Some(vertex + (u + v).normalized()? * radius)
}

/// `at` にいちばん近い区間。
fn nearest_segment(segments: impl Iterator<Item = Segment>, at: Point2) -> Option<Segment> {
    segments
        .filter(|s| !s.is_degenerate())
        .min_by(|a, b| a.dist_to(at).total_cmp(&b.dist_to(at)))
}

/// `entity` の `at` の所で測るもの。コンポーネントの配置では、中身のいちばん近い図形。
///
/// 多すぎる中身の代わりの枠は測らない（ADR-0093）。図面に無い線の長さが、部品の寸法として残る。
pub(super) fn target_of(ctx: &ToolCtx<'_>, entity: &Entity, at: Point2) -> Option<Target> {
    let defs = ctx.doc.definitions();
    // 部品の無い図面では、1 回も数えない。
    let limit = match entity.geom {
        Geometry::Instance(_) => ctx.frames.of(ctx.doc),
        _ => Rc::default(),
    };
    shown_parts(entity, defs, ctx.doc.layers(), &limit)
        .filter(|part| !part.is_frame)
        .filter_map(|part| {
            Some((
                part.geom.dist_to(defs, at),
                Target::of_shape(&part.geom, at)?,
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, target)| target)
}

/// 固定していないときの、測る向き。
///
/// - 水平・垂直に並んだ 2 点は、その向き
/// - 線を選んだときは、線の真横にいる間は線に平行（線を選んだ人が知りたいのは、線の長さ）
/// - それ以外は、2 点の作る四角の上下なら水平、左右なら垂直、角の外と中なら平行
fn auto_turn(a: Point2, b: Point2, on_line: bool, at: Point2) -> Turn {
    let line = Line::new(a, b);
    if on_line {
        let t = line.closest_param(at);
        if t > 0.0 && t < 1.0 {
            return Turn::Aligned;
        }
    }
    let (flat, upright) = (eq_len(a.y, b.y), eq_len(a.x, b.x));
    if flat || upright {
        return match (on_line, flat) {
            (true, _) => Turn::Aligned,
            (false, true) => Turn::Horizontal,
            (false, false) => Turn::Vertical,
        };
    }
    let in_x = (a.x.min(b.x)..=a.x.max(b.x)).contains(&at.x);
    let in_y = (a.y.min(b.y)..=a.y.max(b.y)).contains(&at.y);
    match (in_x, in_y) {
        (true, false) => Turn::Horizontal,
        (false, true) => Turn::Vertical,
        _ => Turn::Aligned,
    }
}

/// 測る向き（単位ベクトル）。
pub(super) fn direction(a: Point2, b: Point2, angle: Option<f64>) -> Vec2 {
    match angle {
        Some(angle) => Vec2::from_angle(angle),
        None => Line::new(a, b).dir().unwrap_or(Vec2::new(1.0, 0.0)),
    }
}

/// `n` の向きの、`a`・`b` の低いほうと高いほう。
fn levels(a: Point2, b: Point2, n: Vec2) -> (f64, f64) {
    let (p, q) = (a.to_vec().dot(n), b.to_vec().dot(n));
    (p.min(q), p.max(q))
}

/// 測る 2 点から、`at` の側へ `d` 離れた寸法線の位置。
fn offset_line(a: Point2, b: Point2, angle: Option<f64>, at: Point2, d: f64) -> Point2 {
    let n = direction(a, b, angle).perp();
    let (low, high) = levels(a, b, n);
    let level = at.to_vec().dot(n);
    let to = if level >= 0.5 * (low + high) {
        high + d
    } else {
        low - d
    };
    at + n * (to - level)
}

/// 測る 2 点から寸法線までの離れ。2 点の間を通っているなら 0。
pub(super) fn distance_of(shape: &DimShape) -> Option<f64> {
    match *shape {
        DimShape::Linear {
            a,
            b,
            angle,
            line_at,
        } => {
            let n = direction(a, b, angle).perp();
            let (low, high) = levels(a, b, n);
            let level = line_at.to_vec().dot(n);
            Some((level - high).max(low - level).max(0.0))
        }
        DimShape::Angular { vertex, arc_at, .. } => Some(vertex.dist(arc_at)),
        DimShape::Radius { .. } | DimShape::Diameter { .. } => None,
    }
}

/// `at` のある側の角。測る点は、線のその側の端（線がその側に無ければ、頂点のすぐそば）。
fn corner_shape(
    vertex: Point2,
    lines: [Line; 2],
    at: Point2,
    typed: Option<f64>,
    px_len: f64,
) -> Option<DimShape> {
    /// 線の上とみなす幅 [px]。どちら側か決まらないので、線のある側にする。
    const ON_LINE_PX: f64 = 3.0;
    let [u, v] = [lines[0].dir()?, lines[1].dir()?];
    let from = at - vertex;
    let radius = typed.unwrap_or(from.len());
    if is_zero_len(radius) {
        return None;
    }
    let cross = u.cross(v);
    // at = vertex + u * s + v * t
    let (s, t) = (from.cross(v) / cross, u.cross(from) / cross);
    let arm = |line: &Line, dir: Vec2, amount: f64| {
        let ends = [line.a, line.b].map(|p| (p - vertex).dot(dir));
        let body = 0.5 * (ends[0] + ends[1]);
        let is_unclear = amount.abs() * cross.abs() < ON_LINE_PX * px_len;
        let sign = if is_unclear { body } else { amount };
        let sign = if sign < 0.0 { -1.0 } else { 1.0 };
        let far = (ends[0] * sign).max(ends[1] * sign);
        let reach = if far > 0.0 && !is_zero_len(far) {
            far
        } else {
            0.1 * radius
        };
        (vertex + dir * (sign * reach), dir * sign)
    };
    let (a, to_a) = arm(&lines[0], u, s);
    let (b, to_b) = arm(&lines[1], v, t);
    let arc_at = match typed {
        None => at,
        // 打った半径では、必ず 2 本の間を通す。
        Some(r) => vertex + (to_a + to_b).normalized()? * r,
    };
    Some(DimShape::Angular {
        vertex,
        a,
        b,
        arc_at,
    })
}

/// 近くの寸法線にそろえた位置と、そろえた相手の寸法線の端。
///
/// 相手は、同じ向きの長さの寸法。寸法線の高さが同じになる所と、そこから 1 段（[`ROW_GAP`]）離れた所に
/// 吸い付く。`reach` は吸い付く範囲。`held`（いま動かしている寸法）は相手にしない。
pub(super) fn line_up(
    doc: &Document,
    held: &[EntityId],
    shape: &DimShape,
    style: &DimStyle,
    reach: f64,
) -> Option<(Point2, Option<Point2>)> {
    let DimShape::Linear {
        a,
        b,
        angle,
        line_at,
    } = *shape
    else {
        return None;
    };
    let u = direction(a, b, angle);
    let n = u.perp();
    let level = line_at.to_vec().dot(n);
    let gap = ROW_GAP * style.scale;
    let mut best: Option<(f64, Option<[Point2; 2]>)> = None;
    for (id, e) in doc.entities().iter() {
        let Geometry::Dimension(d) = &e.geom else {
            continue;
        };
        if held.contains(&id) {
            continue;
        }
        let DimShape::Linear {
            a: p, b: q, angle, ..
        } = d.shape
        else {
            continue;
        };
        if !eq_angle(direction(p, q, angle).cross(u), 0.0) || !doc.layers().is_entity_visible(e) {
            continue;
        }
        let ends = d.line_ends();
        let other = ends[0].to_vec().dot(n);
        for (to, is_same) in [(other, true), (other + gap, false), (other - gap, false)] {
            let off = (to - level).abs();
            if off <= reach && best.is_none_or(|(to, _)| off < (to - level).abs()) {
                best = Some((to, is_same.then_some(ends)));
            }
        }
    }
    let (to, ends) = best?;
    let at = line_at + n * (to - level);
    let near = ends.map(|ends| {
        if ends[0].dist(at) <= ends[1].dist(at) {
            ends[0]
        } else {
            ends[1]
        }
    });
    Some((at, near))
}

/// 続けて置く寸法（連続・並列）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Chain {
    /// 測る向き（単位ベクトル）。
    dir: Vec2,
    /// いちばん外の寸法線が通る点。
    line_at: Point2,
    /// 寸法のある範囲の両端。`dir` の向きの順。
    ends: [Point2; 2],
}

impl Chain {
    /// 長さの寸法のあとに続けるもの。
    pub(super) fn after(shape: &DimShape) -> Option<Self> {
        let DimShape::Linear {
            a,
            b,
            angle,
            line_at,
        } = *shape
        else {
            return None;
        };
        let dir = direction(a, b, angle);
        let ends = if (b - a).dot(dir) >= 0.0 {
            [a, b]
        } else {
            [b, a]
        };
        Some(Self { dir, line_at, ends })
    }

    /// `p` まで続けた寸法と、その次。`stacks` なら反対の端から測って段を重ねる。もう寸法のある範囲の中なら
    /// `None`。
    pub(super) fn next(
        &self,
        p: Point2,
        stacks: bool,
        style: &DimStyle,
    ) -> Option<(DimShape, Self)> {
        let [low, high] = self.ends;
        let beyond = |from: Point2| (p - from).dot(self.dir);
        let (near, far, ends) = if beyond(high) > 0.0 && !is_zero_len(beyond(high)) {
            (high, low, [low, p])
        } else if beyond(low) < 0.0 && !is_zero_len(beyond(low)) {
            (low, high, [p, high])
        } else {
            return None;
        };
        let n = self.dir.perp();
        let line_at = if stacks {
            let (bottom, top) = levels(low, high, n);
            let out = if self.line_at.to_vec().dot(n) >= 0.5 * (bottom + top) {
                n
            } else {
                -n
            };
            self.line_at + out * (ROW_GAP * style.scale)
        } else {
            self.line_at
        };
        let shape = DimShape::Linear {
            a: if stacks { far } else { near },
            b: p,
            angle: Some(self.dir.angle()),
            line_at,
        };
        let next = Self {
            line_at,
            ends,
            ..*self
        };
        Some((shape, next))
    }
}

/// いまの表示で、文字が [`FIRST_TEXT_PX`] くらいに見える、切りのよい尺度（1・2・5 × 10 の累乗）。
#[must_use]
pub fn first_scale(px_len: f64) -> f64 {
    let want = px_len * FIRST_TEXT_PX / DimStyle::default().text_height;
    if !want.is_finite() || want <= 0.0 {
        return 1.0;
    }
    let digits = want.log10().floor();
    let round = |step: f64| {
        // 小さい側は割る。掛けると 0.2 が 0.2 からわずかにずれる。
        if digits < 0.0 {
            step / 10_f64.powf(-digits)
        } else {
            step * 10_f64.powf(digits)
        }
    };
    let off = |scale: f64| (scale / want).ln().abs();
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(round)
        .min_by(|a, b| off(*a).total_cmp(&off(*b)))
        .unwrap_or(1.0)
}

/// 大きさ（尺度）を合わせ直す図形。寸法は尺度が違うもの、文字は高さを同じ割合で変える。
///
/// 文字の高さの割合は、前の尺度が分かっているときだけ決まる。ロックしたレイヤのものは変えない。
/// コンポーネントの編集中は、高さが式で決まる文字も変えない（変えても、編集を終えると式の値に戻る）。
pub(super) fn resized(ctx: &ToolCtx<'_>, from: Option<f64>, to: f64) -> Vec<(EntityId, Geometry)> {
    let doc = ctx.doc;
    let is_height_bound = |id| {
        let bindings = ctx.editing.map(|e| e.bindings(doc, id));
        bindings.is_some_and(|b| b.iter().any(|b| b.slot == Slot::TextHeight))
    };
    let ratio = from.map(|from| to / from);
    let resize = |geom: &Geometry| match geom {
        Geometry::Dimension(d) if d.style.scale.total_cmp(&to).is_ne() => {
            let mut d = d.clone();
            d.style.scale = to;
            Some(Geometry::Dimension(d))
        }
        Geometry::Text(t) => {
            let mut t = t.clone();
            t.height *= ratio.filter(|r| !eq_len(*r, 1.0))?;
            t.wrap_width = t.wrap_width.zip(ratio).map(|(w, r)| w * r);
            Some(Geometry::Text(t))
        }
        _ => None,
    };
    doc.entities()
        .iter()
        .filter(|(id, e)| doc.layers().is_entity_editable(e) && !is_height_bound(*id))
        .filter_map(|(id, e)| Some((id, resize(&e.geom)?)))
        .collect()
}

/// 水平か垂直だけの種類（`DIMLINEAR`）で、固定していないときの向き。カーソルが 2 点の作る四角の左右に
/// 出ていれば垂直、そうでなければ水平。測る長さが 0 になる向きにはしない。
pub(super) fn straight_turn(a: Point2, b: Point2, at: Point2) -> Turn {
    if eq_len(a.x, b.x) {
        return Turn::Vertical;
    }
    if eq_len(a.y, b.y) {
        return Turn::Horizontal;
    }
    let past = |p: f64, q: f64, v: f64| (p.min(q) - v).max(v - p.max(q));
    if past(a.x, b.x, at.x) > past(a.y, b.y, at.y).max(0.0) {
        Turn::Vertical
    } else {
        Turn::Horizontal
    }
}
