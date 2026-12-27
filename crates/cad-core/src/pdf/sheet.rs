//! 図面をたどって、紙の上の「線と塗り」の列にする。
//!
//! 何が見えて何色かは `component::shown_parts`、寸法の線は `Dimension::parts`、字の線は線フォントが
//! 決める。どれも画面の描画と同じところなので、画面と紙で形が食い違わない。
//!
//! 図形は、紙の外に出る分を**図面の座標で切ってから**紙へ移す。遠くまで伸びる線や巨大な円の座標を、
//! そのまま PDF に書くと、読む側の桁が足りずに見えている所までずれる。

use std::f64::consts::{FRAC_PI_4, PI, TAU};

use super::place::Placed;
use crate::component::{self, Look};
use crate::dimension::{DimFill, Dimension};
use crate::entity::Geometry;
use crate::geom::intersect::line_arc_segment;
use crate::geom::tolerance::{eq_angle, wrap_2pi};
use crate::geom::{Aabb, Arc, ArcSegment, Hatch, HatchFill, Line, Point2, Segment};
use crate::layer::AciColor;
use crate::{Document, Text};

/// 色の出し方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// 全部を黒で。
    Black,
    /// 色の濃さを灰色で。
    Gray,
    /// 色のまま。
    Color,
}

/// 紙の色。
const PAPER_COLOR: (u8, u8, u8) = (255, 255, 255);

impl Ink {
    /// `color` を紙に出す色。白と、白い紙で沈む薄い色は、黒へ寄せる（[`AciColor::rgb_on`]）。
    #[must_use]
    pub fn rgb(self, color: AciColor) -> (u8, u8, u8) {
        /// 明るさの重み（ITU-R BT.601）。足して 1000。
        const WEIGHTS: (u32, u32, u32) = (299, 587, 114);
        let (r, g, b) = color.rgb_on(PAPER_COLOR);
        match self {
            Self::Black => (0, 0, 0),
            Self::Color => (r, g, b),
            Self::Gray => {
                let light =
                    u32::from(r) * WEIGHTS.0 + u32::from(g) * WEIGHTS.1 + u32::from(b) * WEIGHTS.2;
                let light = u8::try_from(light / 1000).unwrap_or(u8::MAX);
                (light, light, light)
            }
        }
    }
}

/// 線の引き方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    /// 線の太さ \[mm\]。
    pub width: f64,
    /// 色の出し方。
    pub ink: Ink,
}

/// 道のり 1 つぶん。紙の座標 \[mm\]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// ここから始める。
    Move(Point2),
    /// ここまで直線。
    Line(Point2),
    /// ここまで 3 次のベジエ（制御点 2 つと終点）。
    Curve(Point2, Point2, Point2),
    /// 始めた所へ閉じる。
    Close,
}

/// 道のりの描き方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkKind {
    /// 線を引く。破線なら「描く長さ・空ける長さ」の繰り返し \[mm\]、実線なら空。
    Line(&'static [f64]),
    /// 中を塗る（偶奇。穴は、もう 1 つの輪として入れる）。
    Fill,
}

/// 紙の上の線か塗り 1 つ。
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// 描き方。
    pub kind: MarkKind,
    /// 色。
    pub rgb: (u8, u8, u8),
    /// 道のり。
    pub path: Vec<Step>,
}

/// 紙 1 枚。
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// 紙への置き方。
    pub placed: Placed,
    /// 描いてよい所（紙の座標）。外は切り抜く。
    pub clip: Aabb,
    /// 線の太さ \[mm\]。
    pub line_width: f64,
    /// 線と塗り。下になるものから順に。
    pub marks: Vec<Mark>,
}

/// 図形を切る枠を、描いてよい所より広げる幅 \[mm\]。切り口（丸い線の端）と、巨大な円弧の計算の
/// ずれが、紙の上に出ないように。
const CLIP_PAD: f64 = 1.0;

/// これより細かい所は、紙の上で見分けられない \[mm\]（約 1200 dpi の 1 点）。
const FINEST: f64 = 0.02;

/// 塗りつぶしの濃さ \[%\]。画面と同じ。重なる線と文字が読める。
const SOLID_PERCENT: u16 = 50;

/// 線にすると潰れる模様の代わりに塗る濃さ \[%\]。
const FINE_PERCENT: u16 = 25;

/// 模様の線の間隔が、紙の上でこれより細かければ、線にしない \[mm\]。
const FINEST_PATTERN: f64 = 0.1;

/// ベジエ 1 本で描く角度の上限（45 度）。円からのずれは半径の 40 万分の 1 で、A0 いっぱいの円でも
/// 0.002mm。
const MAX_TURN: f64 = FRAC_PI_4;

impl Sheet {
    /// 見えている図形を `placed` のとおりに置いて、`pen` で描く。
    ///
    /// `only_area` なら、置いた範囲の外は描かない（窓で選んだ所だけを出す）。そうでなければ紙の縁まで
    /// 描く（作図線は紙の端まで伸びる）。
    #[must_use]
    pub fn new(doc: &Document, placed: Placed, pen: Pen, only_area: bool) -> Self {
        let paper = placed.paper.rect();
        let clip = if only_area {
            // 範囲の縁に乗った線が、半分の太さにならないように。
            let area = placed.area_on_paper().expanded(pen.width / 2.0);
            Aabb {
                min: Point2::new(area.min.x.max(paper.min.x), area.min.y.max(paper.min.y)),
                max: Point2::new(area.max.x.min(paper.max.x), area.max.y.min(paper.max.y)),
            }
        } else {
            paper
        };
        let mut walk = Walk {
            placed,
            rect: placed.rect_to_model(clip.expanded(CLIP_PAD + pen.width)),
            path: Vec::new(),
            at: None,
            marks: Vec::new(),
            pale: Vec::new(),
        };
        let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
        // 塗りは、部品の中のものも、ほかの全部の下（画面と同じ）。
        for is_hatch in [true, false] {
            for (_, entity) in doc.entities().iter() {
                for part in component::shown_parts(entity, defs, layers, &limit) {
                    if matches!(*part.geom, Geometry::Hatch(_)) == is_hatch
                        && walk.rect.intersects(&part.geom.bbox(defs))
                    {
                        walk.geometry(&part.geom, part.look, pen);
                    }
                }
            }
            if is_hatch {
                // 面は透けないので、薄い面、塗りつぶし、模様の線の順。並びの順のままだと、後に描いた面が模様を隠し、
                // 薄い面が塗りつぶしを隠して、画面では濃く見える重なりが、かえって薄くなる。
                walk.marks.sort_by_key(|mark| mark.kind != MarkKind::Fill);
                walk.marks.splice(..0, std::mem::take(&mut walk.pale));
            }
        }
        Self {
            placed,
            clip,
            line_width: pen.width,
            marks: walk.marks,
        }
    }
}

/// 図形をたどる途中。
struct Walk {
    placed: Placed,
    /// 図形を切る枠（図面の座標）。
    rect: Aabb,
    /// 書きかけの道のり。
    path: Vec<Step>,
    /// 書きかけの道のりの終わり（図面の座標）。続けて描けなければ `None`。
    at: Option<Point2>,
    marks: Vec<Mark>,
    /// 線にすると潰れる模様の代わりの、薄い面。塗りつぶしより下に敷く。
    pale: Vec<Mark>,
}

impl Walk {
    fn geometry(&mut self, geom: &Geometry, look: Look, pen: Pen) {
        let rgb = pen.ink.rgb(look.color);
        let dashes = MarkKind::Line(look.linetype.dash_pattern_mm());
        match geom {
            Geometry::Line(l) => {
                self.line(l);
                self.finish(dashes, rgb);
            }
            Geometry::Circle(c) => {
                self.arc(&Arc::new(c.center, c.radius, 0.0, TAU));
                self.finish(dashes, rgb);
            }
            Geometry::Arc(a) => {
                self.arc(a);
                self.finish(dashes, rgb);
            }
            Geometry::Xline(x) => {
                if let Some(l) = x.clip_to(self.rect) {
                    self.line(&l);
                }
                self.finish(dashes, rgb);
            }
            Geometry::Polyline(p) => {
                let mut whole = true;
                for segment in p.segments() {
                    whole &= match segment {
                        Segment::Line(l) => self.line(&l),
                        Segment::Arc(a) => self.arc_segment(&a),
                    };
                }
                if p.closed && whole && !self.path.is_empty() {
                    self.path.push(Step::Close);
                }
                self.finish(dashes, rgb);
            }
            // 字の細かい線と寸法線は、破線のレイヤでも実線（画面と同じ）。
            Geometry::Text(t) => self.text(t, rgb),
            Geometry::Dimension(d) => self.dimension(d, rgb),
            Geometry::Hatch(h) => self.hatch(h, rgb, pen.width),
            // `shown_parts` が、見えている中身へ展開してある。
            Geometry::Instance(_) => {}
        }
    }

    fn text(&mut self, t: &Text, rgb: (u8, u8, u8)) {
        t.for_each_visible_stroke(FINEST / self.placed.factor, |points| {
            self.at = None;
            for w in points.windows(2) {
                self.line(&Line::new(w[0], w[1]));
            }
        });
        self.finish(MarkKind::Line(&[]), rgb);
    }

    fn dimension(&mut self, d: &Dimension, rgb: (u8, u8, u8)) {
        let parts = d.parts();
        for l in &parts.lines {
            self.line(l);
        }
        for a in &parts.arcs {
            self.arc(a);
        }
        self.finish(MarkKind::Line(&[]), rgb);
        for fill in &parts.fills {
            self.dimension_fill(fill, rgb);
        }
        self.text(&parts.text, rgb);
    }

    /// 塗り。模様の線は、破線のレイヤでも実線（画面と同じ）。
    fn hatch(&mut self, h: &Hatch, rgb: (u8, u8, u8), pen_width: f64) {
        // 線の太さの 2 倍より詰まった線は、塗りつぶしより濃くなって、重なる文字が読めない。
        let finest = FINEST_PATTERN.max(2.0 * pen_width) / self.placed.factor;
        let lines = match h.min_spacing() {
            Some(spacing) if spacing >= finest => h.pattern_lines_in(self.rect),
            _ => None,
        };
        if let Some(lines) = lines {
            for l in &lines {
                self.at = None;
                self.line(l);
            }
            self.finish(MarkKind::Line(&[]), rgb);
            return;
        }
        let sagitta = FINEST / 4.0 / self.placed.factor;
        let loops: Vec<_> = h.loops.iter().map(|l| l.tessellate(sagitta)).collect();
        match h.fill {
            HatchFill::Solid => self.fill(&loops, tint(rgb, SOLID_PERCENT)),
            HatchFill::Lines(_) => {
                let before = self.marks.len();
                self.fill(&loops, tint(rgb, FINE_PERCENT));
                self.pale.extend(self.marks.drain(before..));
            }
        }
    }

    fn dimension_fill(&mut self, fill: &DimFill, rgb: (u8, u8, u8)) {
        self.fill(&[fill.outline(FINEST / 4.0 / self.placed.factor)], rgb);
    }

    /// 輪の列 `loops` の中を塗る（偶奇）。
    fn fill(&mut self, loops: &[Vec<Point2>], rgb: (u8, u8, u8)) {
        for points in loops {
            let inside = clip_polygon(points, self.rect);
            // 切った形が線や点につぶれたら、塗る所は無い。
            if inside.len() < 3 {
                continue;
            }
            self.at = None;
            self.move_to(inside[0]);
            for p in &inside[1..] {
                self.path.push(Step::Line(self.placed.to_paper(*p)));
            }
            self.path.push(Step::Close);
        }
        self.finish(MarkKind::Fill, rgb);
    }

    /// 書きかけの道のりを、1 つの線か塗りにする。
    fn finish(&mut self, kind: MarkKind, rgb: (u8, u8, u8)) {
        let path = std::mem::take(&mut self.path);
        self.at = None;
        let is_finite = |p: &Point2| p.x.is_finite() && p.y.is_finite();
        // f64 の端に近い座標の図形は、切る計算があふれて数でなくなる。その図形だけを除く。
        let sound = path.iter().all(|step| match step {
            Step::Move(p) | Step::Line(p) => is_finite(p),
            Step::Curve(a, b, p) => is_finite(a) && is_finite(b) && is_finite(p),
            Step::Close => true,
        });
        if sound && !path.is_empty() {
            self.marks.push(Mark { kind, rgb, path });
        }
    }

    /// 道のりの終わりを `p` へ動かす。もうそこにあれば続ける。
    fn move_to(&mut self, p: Point2) {
        if !self.at.is_some_and(|at| at.eq_tol(p)) {
            self.path.push(Step::Move(self.placed.to_paper(p)));
        }
    }

    /// 線分のうち枠に入る所を続ける。全体を描いたら真。
    fn line(&mut self, l: &Line) -> bool {
        let Some(shown) = l.clip_to(self.rect) else {
            self.at = None;
            return false;
        };
        self.move_to(shown.a);
        self.path.push(Step::Line(self.placed.to_paper(shown.b)));
        let reached = shown.b.eq_tol(l.b);
        self.at = reached.then_some(shown.b);
        reached && shown.a.eq_tol(l.a)
    }

    fn arc(&mut self, a: &Arc) {
        let sweep = a.sweep();
        let visible = if self.rect.contains_aabb(&a.bbox()) {
            vec![(0.0, 1.0)]
        } else {
            let turns = edge_angles(a, self.rect);
            let cuts = turns.map(|angle| wrap_2pi(angle - a.start_angle) / sweep);
            visible_params(cuts.collect(), |t| a.point_at(t), self.rect)
        };
        self.at = None;
        self.turn(sweep, &visible, |t| a.point_at(t));
        if eq_angle(sweep, TAU) && visible == [(0.0, 1.0)] {
            self.path.push(Step::Close);
        }
        self.at = None;
    }

    /// 円弧の区間のうち枠に入る所を続ける。全体を描いたら真。
    fn arc_segment(&mut self, a: &ArcSegment) -> bool {
        let visible = if self.rect.contains_aabb(&a.bbox()) {
            vec![(0.0, 1.0)]
        } else {
            let sides = sides(self.rect);
            let crossings = sides.iter().flat_map(|side| line_arc_segment(side, a));
            let cuts = crossings.map(|p| a.closest_param(p));
            visible_params(cuts.collect(), |t| a.point_at(t), self.rect)
        };
        self.turn(a.sweep(), &visible, |t| a.point_at(t));
        visible == [(0.0, 1.0)]
    }

    /// 掃引角 `sweep` の弧の、`visible`（始点が 0、終点が 1）の所をベジエで続ける。
    fn turn(&mut self, sweep: f64, visible: &[(f64, f64)], point_at: impl Fn(f64) -> Point2) {
        self.at = self.at.filter(|_| !visible.is_empty());
        for &(from, to) in visible {
            let shown = sweep * (to - from);
            let mut pieces = 1_u32;
            while shown.abs() > f64::from(pieces) * MAX_TURN {
                pieces += 1;
            }
            self.move_to(point_at(from));
            let mut start = self.placed.to_paper(point_at(from));
            for i in 1..=pieces {
                let t = from + (to - from) * f64::from(i) / f64::from(pieces);
                let end = self.placed.to_paper(point_at(t));
                self.path.push(curve(start, end, shown / f64::from(pieces)));
                start = end;
            }
            self.at = (to >= 1.0).then(|| point_at(1.0));
        }
    }
}

/// `rgb` を、濃さ `percent` で白い紙に塗った色。
///
/// 透かす命令は使わない。扱えないプリンタでは、ページの全部が画像になって線が荒れる。
fn tint((r, g, b): (u8, u8, u8), percent: u16) -> (u8, u8, u8) {
    let mix = |v: u8| {
        let mixed = u16::from(v) * percent + u16::from(u8::MAX) * (100 - percent);
        u8::try_from(mixed / 100).unwrap_or(u8::MAX)
    };
    (mix(r), mix(g), mix(b))
}

/// `start` から `end` へ、`sweep` だけ回る弧のベジエ。
///
/// 両端の接線は、弦から `sweep / 2` ずつ傾く。制御点までの長さ `4/3·tan(sweep/4)·半径` を弦の長さで
/// 書くと `弦 / (3·cos²(sweep/4))` になり、ほとんど平らな弧でも半径（巨大になる）を使わずに済む。
fn curve(start: Point2, end: Point2, sweep: f64) -> Step {
    let chord = end - start;
    let cos = (sweep / 4.0).cos();
    let arm = chord * (1.0 / (3.0 * cos * cos));
    Step::Curve(
        start + arm.rotated(-sweep / 2.0),
        end - arm.rotated(sweep / 2.0),
        end,
    )
}

/// 矩形の 4 辺。
fn sides(rect: Aabb) -> [Line; 4] {
    let corners = [
        rect.min,
        Point2::new(rect.max.x, rect.min.y),
        rect.max,
        Point2::new(rect.min.x, rect.max.y),
    ];
    [0, 1, 2, 3].map(|i| Line::new(corners[i], corners[(i + 1) % 4]))
}

/// `a` の円が、矩形の辺（を延ばした直線）を横切る角度。
fn edge_angles(a: &Arc, rect: Aabb) -> impl Iterator<Item = f64> {
    let across = |edge: f64, center: f64| (edge - center) / a.radius;
    let (left, right) = (
        across(rect.min.x, a.center.x),
        across(rect.max.x, a.center.x),
    );
    let (bottom, top) = (
        across(rect.min.y, a.center.y),
        across(rect.max.y, a.center.y),
    );
    let vertical = [left, right].map(|v| [v.acos(), -v.acos()]);
    let horizontal = [bottom, top].map(|v| [v.asin(), PI - v.asin()]);
    // 届かない辺では数でなくなる。
    let angles = vertical.into_iter().chain(horizontal).flatten();
    angles.filter(|angle| angle.is_finite())
}

/// 弧のうち、矩形 `rect` に入っている所（始点が 0、終点が 1）。
///
/// `cuts` は、弧が矩形の辺を横切る所。区切りと区切りの間は、丸ごと中か丸ごと外になる。
fn visible_params(
    mut cuts: Vec<f64>,
    point_at: impl Fn(f64) -> Point2,
    rect: Aabb,
) -> Vec<(f64, f64)> {
    cuts.retain(|t| *t > 0.0 && *t < 1.0);
    cuts.extend([0.0, 1.0]);
    cuts.sort_by(f64::total_cmp);
    let mut visible: Vec<(f64, f64)> = Vec::new();
    for w in cuts.windows(2) {
        let (from, to) = (w[0], w[1]);
        if from < to && rect.contains(point_at(0.5 * (from + to))) {
            match visible.last_mut() {
                // 辺に触れただけの所では区切らない。
                Some(last) if last.1 >= from => last.1 = to,
                _ => visible.push((from, to)),
            }
        }
    }
    visible
}

/// 多角形 `points` の、矩形 `rect` に入る所（Sutherland–Hodgman 法）。
fn clip_polygon(points: &[Point2], rect: Aabb) -> Vec<Point2> {
    if points.iter().all(|p| rect.contains(*p)) {
        return points.to_vec();
    }
    // 辺ごとの、内側へ向かう深さ（負なら外）。
    let depths: [&dyn Fn(Point2) -> f64; 4] = [
        &|p| p.x - rect.min.x,
        &|p| rect.max.x - p.x,
        &|p| p.y - rect.min.y,
        &|p| rect.max.y - p.y,
    ];
    let mut kept = points.to_vec();
    for depth in depths {
        let mut next = Vec::with_capacity(kept.len() + 4);
        for (i, to) in kept.iter().enumerate() {
            let from = kept[(i + kept.len() - 1) % kept.len()];
            let (before, after) = (depth(from), depth(*to));
            if (before < 0.0) != (after < 0.0) {
                next.push(from.lerp(*to, before / (before - after)));
            }
            if after >= 0.0 {
                next.push(*to);
            }
        }
        kept = next;
    }
    kept
}
