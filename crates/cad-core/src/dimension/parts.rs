//! 寸法の、線・円弧・塗り・文字への展開。

use super::shape::{angle_span, direction, linear_direction, linear_ends};
use super::{ArrowShape, DimShape, Dimension};
use crate::geom::tolerance::{gt_len, is_zero_len};
use crate::geom::{Aabb, Arc, Circle, Line, Point2, Vec2};
use crate::text::{readable_angle, HAlign, Text, TextAlign, VAlign};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

/// 寸法を作る線・円弧・塗り・文字。図面の座標。
#[derive(Clone, Debug, PartialEq)]
pub struct DimParts {
    /// 寸法線・補助線・引き出し線と、線で描く矢印。
    pub lines: Vec<Line>,
    /// 角度の寸法線。
    pub arcs: Vec<Arc>,
    /// 塗りつぶす矢印と黒丸。
    pub fills: Vec<DimFill>,
    /// 文字。
    pub text: Text,
    /// 文字の足もと（[`Dimension::text_at`] の点。`None` なら、決まりどおりの場所）。
    pub text_at: Point2,
}

impl DimParts {
    /// `center` を中心に `angle` \[rad\] だけ、文字の向きごと回したもの（文字は読める向きに直さない）。
    fn rotated(self, center: Point2, angle: f64) -> Self {
        let rot = |p: Point2| center + (p - center).rotated(angle);
        let fill = |fill| match fill {
            DimFill::Triangle(points) => DimFill::Triangle(points.map(rot)),
            DimFill::Disc(c) => DimFill::Disc(Circle::new(rot(c.center), c.radius)),
        };
        let arc = |a: Arc| {
            let (start, end) = (a.start_angle + angle, a.end_angle + angle);
            Arc::new(rot(a.center), a.radius, start, end)
        };
        Self {
            lines: (self.lines.iter())
                .map(|l| Line::new(rot(l.a), rot(l.b)))
                .collect(),
            arcs: self.arcs.into_iter().map(arc).collect(),
            fills: self.fills.into_iter().map(fill).collect(),
            text: self.text.rotated(center, angle),
            text_at: rot(self.text_at),
        }
    }
}

/// 塗りつぶす形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DimFill {
    /// 矢印。先が最初。
    Triangle([Point2; 3]),
    /// 黒丸。
    Disc(Circle),
}

impl DimFill {
    /// 塗る形の輪郭。黒丸は、弦と弧の離れが `max_sagitta` 以下になる多角形。
    #[must_use]
    pub fn outline(&self, max_sagitta: f64) -> Vec<Point2> {
        match self {
            Self::Triangle(points) => points.to_vec(),
            Self::Disc(c) => {
                let mut points = c.tessellate(max_sagitta);
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                points
            }
        }
    }

    fn bbox(&self) -> Aabb {
        match self {
            Self::Triangle(points) => Aabb::from_points(*points),
            Self::Disc(c) => c.bbox(),
        }
    }

    /// 点との距離。中なら 0。
    fn dist_to(&self, p: Point2) -> f64 {
        match self {
            Self::Triangle([a, b, c]) => {
                let sides = [(*a, *b), (*b, *c), (*c, *a)];
                let turns = sides.map(|(from, to)| (to - from).cross(p - from));
                if turns.iter().all(|t| *t >= 0.0) || turns.iter().all(|t| *t <= 0.0) {
                    return 0.0;
                }
                sides
                    .map(|(from, to)| Line::new(from, to).dist_to(p))
                    .into_iter()
                    .fold(f64::INFINITY, f64::min)
            }
            Self::Disc(c) => (p.dist(c.center) - c.radius).max(0.0),
        }
    }
}

/// 塗りつぶしの矢印の、長さに対する半分の幅。先の角は約 19 度。
const ARROW_HALF_WIDTH: f64 = 1.0 / 6.0;
/// 開いた矢印の、線 1 本と寸法線の間の角 \[rad\]（15 度）。
const OPEN_ARROW_ANGLE: f64 = PI / 12.0;
/// 黒丸の半径の、矢印の大きさに対する割合。
const DOT_RADIUS: f64 = 0.2;
/// 寸法線が矢印のこの倍より短いと、矢印を外側から内向きに付ける。
const MIN_INSIDE: f64 = 2.5;
/// 外側に付けた矢印の、寸法線の延び。矢印に対する倍率。
const TAIL: f64 = 2.0;
/// 角度の寸法で、文字を弧の外の続きへ出せる、いちばん大きい延び \[rad\]。
const MAX_ARC_TAIL: f64 = FRAC_PI_2;

/// 見た目の大きさ。図面の単位。
#[derive(Clone, Copy)]
struct Sizes {
    text: f64,
    arrow: f64,
    offset: f64,
    overrun: f64,
    gap: f64,
}

/// 組み立ての途中。
struct Builder {
    size: Sizes,
    arrow: ArrowShape,
    /// 寸法に出す文字。場所と向きは、最後に決まる。
    text: Text,
    width: f64,
    /// 最初の行の大文字の上端から、最後の行のベースラインまで。
    block: f64,
    lines: Vec<Line>,
    arcs: Vec<Arc>,
    fills: Vec<DimFill>,
}

impl Dimension {
    /// 線・円弧・塗り・文字へ展開する。
    ///
    /// 測る点が重なっていても、値 0 の寸法として何かは返す。
    #[must_use]
    pub fn parts(&self) -> DimParts {
        let mut out = Builder::new(self);
        let at = self.text_at;
        let text_at = match self.shape {
            DimShape::Linear {
                a,
                b,
                angle,
                line_at,
            } => {
                let (from, to) = linear_ends(a, b, angle, line_at);
                out.extension(a, from);
                out.extension(b, to);
                out.straight(from, to, linear_direction(a, b, angle), [true, true], at)
            }
            DimShape::Radius { center, on } => {
                out.round(center, on, [center, on], [false, true], at)
            }
            DimShape::Diameter { center, on } => {
                let far = center + (center - on);
                out.round(center, on, [far, on], [true, true], at)
            }
            DimShape::Angular {
                vertex,
                a,
                b,
                arc_at,
            } => {
                let radius = arc_at.dist(vertex);
                for p in [a, b] {
                    if let Some(d) = direction(vertex, p) {
                        // 辺の端より内側を通る円弧は、辺そのものに当たる。補助線はいらない。
                        if gt_len(radius, p.dist(vertex)) {
                            out.extension(p, vertex + d * radius);
                        }
                    }
                }
                out.angular(vertex, a, b, arc_at, at)
            }
        };
        out.finish(text_at)
    }

    /// 境界ボックス。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        self.parts().bbox()
    }

    /// 点との距離。どの線でも、塗りでも、文字でも拾える。
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        self.parts().dist_to(p)
    }
}

impl DimParts {
    /// 境界ボックス。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        let lines = self.lines.iter().map(Line::bbox);
        let arcs = self.arcs.iter().map(Arc::bbox);
        let fills = self.fills.iter().map(DimFill::bbox);
        lines
            .chain(arcs)
            .chain(fills)
            .fold(self.text.bbox(), Aabb::union)
    }

    /// 点との距離。
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        let lines = self.lines.iter().map(|l| l.dist_to(p));
        let arcs = self.arcs.iter().map(|a| a.dist_to(p));
        let fills = self.fills.iter().map(|f| f.dist_to(p));
        lines
            .chain(arcs)
            .chain(fills)
            .fold(self.text.dist_to(p), f64::min)
    }
}

impl Dimension {
    /// `turn` \[rad\] だけ回して置いたときに、読める向きになる展開。回す前の座標で返す。
    pub(crate) fn parts_for_turn(&self, turn: f64) -> DimParts {
        if turn == 0.0 {
            return self.parts();
        }
        let center = self.shape.measured_points()[0];
        self.rotated(center, turn).parts().rotated(center, -turn)
    }
}

impl Builder {
    fn new(dim: &Dimension) -> Self {
        let style = &dim.style;
        let size = Sizes {
            text: style.text_height * style.scale,
            arrow: style.arrow_size * style.scale,
            offset: style.ext_offset * style.scale,
            overrun: style.ext_overrun * style.scale,
            gap: style.text_gap * style.scale,
        };
        let text = Text {
            align: TextAlign::new(HAlign::Center, VAlign::Middle),
            ..Text::new(Point2::ORIGIN, size.text, dim.label())
        };
        let layout = text.layout();
        let width = layout.width();
        let block =
            size.text + layout.lines[0].origin.y - layout.lines[layout.lines.len() - 1].origin.y;
        Self {
            size,
            arrow: style.arrow,
            text,
            width,
            block,
            lines: Vec::new(),
            arcs: Vec::new(),
            fills: Vec::new(),
        }
    }

    fn finish(self, text_at: Point2) -> DimParts {
        DimParts {
            lines: self.lines,
            arcs: self.arcs,
            fills: self.fills,
            text: self.text,
            text_at,
        }
    }

    /// 測る点 `from` から、寸法線の端 `to` への補助線。寸法線が測る点の上を通っていれば描かない。
    fn extension(&mut self, from: Point2, to: Point2) {
        let Some(d) = direction(from, to) else {
            return;
        };
        let start = from + d * self.size.offset.min(from.dist(to));
        self.line(start, to + d * self.size.overrun);
    }

    fn line(&mut self, a: Point2, b: Point2) {
        if !a.eq_tol(b) {
            self.lines.push(Line::new(a, b));
        }
    }

    /// 文字を、`foot` の上（読む向きの上側）に、`along` \[rad\] に沿って置く。`lift` は足す離れ。
    fn place_text(&mut self, foot: Point2, along: f64, lift: f64) {
        let rotation = readable_angle(along);
        let up = Vec2::from_angle(rotation).perp();
        self.text.rotation = rotation;
        self.text.position = foot + up * (self.size.gap + lift + 0.5 * self.block);
    }

    /// 矢印を 1 つ。`back` は、先 `tip` から矢印の根元への向き。
    fn head(&mut self, tip: Point2, back: Vec2) {
        let size = self.size.arrow;
        match self.arrow {
            ArrowShape::Filled => {
                let side = back.perp() * (size * ARROW_HALF_WIDTH);
                let base = tip + back * size;
                self.fills
                    .push(DimFill::Triangle([tip, base + side, base - side]));
            }
            ArrowShape::Open => {
                for turn in [OPEN_ARROW_ANGLE, -OPEN_ARROW_ANGLE] {
                    let arm = back.rotated(turn) * (size / OPEN_ARROW_ANGLE.cos());
                    self.line(tip, tip + arm);
                }
            }
            ArrowShape::Dot => self
                .fills
                .push(DimFill::Disc(Circle::new(tip, size * DOT_RADIUS))),
            // 読む向きから見て、いつも右上がり。
            ArrowShape::Oblique => {
                let slash = Vec2::from_angle(readable_angle(back.angle()) + FRAC_PI_4);
                self.line(tip - slash * (0.5 * size), tip + slash * (0.5 * size));
            }
            ArrowShape::None => {}
        }
    }

    /// 矢印を外側から内向きに付ける長さか。
    fn is_tight(&self, length: f64) -> bool {
        self.arrow.is_pointed() && length < MIN_INSIDE * self.size.arrow
    }

    /// 文字が、両側の補助線に触れずに寸法線の上に入るか。
    fn fits(&self, length: f64) -> bool {
        self.width + 2.0 * self.size.gap <= length
    }

    /// 狭くて文字が入らないとき、寸法線の端から文字の始まりまでの離れ。
    fn outside_start(&self, is_tight: bool) -> f64 {
        if is_tight {
            self.size.arrow.max(self.size.gap)
        } else {
            self.size.gap
        }
    }

    /// まっすぐな寸法線。`heads` は `from`・`to` に矢印を付けるか。文字の足もとを返す。
    ///
    /// `fallback` は、両端が重なっているときの寸法線の向き。
    fn straight(
        &mut self,
        from: Point2,
        to: Point2,
        fallback: Vec2,
        heads: [bool; 2],
        text_at: Option<Point2>,
    ) -> Point2 {
        let d = direction(from, to).unwrap_or(fallback);
        let length = from.dist(to);
        let is_tight = self.is_tight(length);
        let (mut low, mut high) = (0.0, length);
        for (tip, back, has_head) in [(from, d, heads[0]), (to, -d, heads[1])] {
            if has_head {
                self.head(tip, if is_tight { -back } else { back });
            }
        }
        if is_tight {
            let tail = TAIL * self.size.arrow;
            low -= if heads[0] { tail } else { 0.0 };
            high += if heads[1] { tail } else { 0.0 };
        }

        let foot = if let Some(at) = text_at {
            // 端の先へ動かした文字の下まで、寸法線を延ばす。線から離したものには延ばさない。
            let (x, away) = ((at - from).dot(d), (at - from).cross(d).abs());
            if away <= self.size.gap + self.size.text && !(0.0..=length).contains(&x) {
                low = low.min(x - 0.5 * self.width);
                high = high.max(x + 0.5 * self.width);
            }
            at
        } else if !self.fits(length) {
            let start = length + self.outside_start(is_tight);
            high = high.max(start + self.width);
            from + d * (start + 0.5 * self.width)
        } else {
            from + d * (0.5 * length)
        };
        self.place_text(foot, d.angle(), 0.0);
        self.line(from + d * low, from + d * high);
        foot
    }

    /// 半径・直径。`span` は円の中に引くときの寸法線の両端。
    ///
    /// 円の中に文字が入るなら、寸法線を引いてその上に。入らないなら、円の外から矢印を当て、
    /// 折れ線の水平なところに文字を乗せる。
    fn round(
        &mut self,
        center: Point2,
        on: Point2,
        span: [Point2; 2],
        heads: [bool; 2],
        text_at: Option<Point2>,
    ) -> Point2 {
        let d = direction(center, on).unwrap_or(Vec2::new(1.0, 0.0));
        let radius = center.dist(on);
        let is_inside = match text_at {
            Some(at) => at.dist(center) < radius,
            None => {
                let [from, to] = span;
                from.dist(to) >= self.width + MIN_INSIDE * self.size.arrow
            }
        };
        if is_inside {
            return self.straight(span[0], span[1], d, heads, text_at);
        }

        let knee = text_at.unwrap_or(on + d * (TAIL * self.size.arrow));
        self.head(on, direction(on, knee).unwrap_or(d));
        self.line(on, knee);
        // 折れ線の水平なところは、中心から遠ざかる側へ。真上と真下では右へ。
        let side = match direction(center, knee) {
            Some(out) if out.x < 0.0 => -1.0,
            _ => 1.0,
        };
        let along = Vec2::new(side, 0.0);
        self.line(knee, knee + along * (2.0 * self.size.gap + self.width));
        self.place_text(knee + along * (self.size.gap + 0.5 * self.width), 0.0, 0.0);
        knee
    }

    /// 角度の寸法線と文字。文字の足もとを返す。
    fn angular(
        &mut self,
        vertex: Point2,
        a: Point2,
        b: Point2,
        arc_at: Point2,
        text_at: Option<Point2>,
    ) -> Point2 {
        let span = angle_span(vertex, a, b, arc_at);
        let radius = span.radius;
        if is_zero_len(radius) {
            let foot = text_at.unwrap_or(vertex);
            self.place_text(foot, 0.0, 0.0);
            return foot;
        }
        let point = |angle: f64| vertex + Vec2::polar(angle, radius);
        let (start, end) = (span.start, span.start + span.sweep);
        let length = radius * span.sweep;
        let is_tight = self.is_tight(length);
        let (mut low, mut high) = (start, end);

        // 矢印の根元も円弧の上に来る向き。
        let chord = 2.0 * (0.5 * self.size.arrow / radius).min(1.0).asin();
        let inward = if is_tight { -chord } else { chord };
        for (tip, base) in [(start, start + inward), (end, end - inward)] {
            if let Some(back) = direction(point(tip), point(base)) {
                self.head(point(tip), back);
            }
        }
        if is_tight {
            let tail = (TAIL * self.size.arrow / radius).min(MAX_ARC_TAIL);
            low -= tail;
            high += tail;
        }

        let half = 0.5 * self.width / radius;
        let middle = start + 0.5 * span.sweep;
        let mut lift = 0.0;
        let foot = if let Some(at) = text_at {
            // 弧の先へ動かした文字の下まで、弧を延ばす。
            let from_middle = crate::geom::tolerance::wrap_signed((at - vertex).angle() - middle);
            let away = (at.dist(vertex) - radius).abs();
            let beyond = from_middle.abs() - 0.5 * span.sweep;
            if away <= self.size.gap + self.size.text
                && beyond > 0.0
                && beyond + half < MAX_ARC_TAIL
            {
                low = low.min(middle + from_middle - half);
                high = high.max(middle + from_middle + half);
            }
            at
        } else {
            let past = self.outside_start(is_tight) / radius + half;
            if self.fits(length) {
                point(middle)
            } else if past + half < MAX_ARC_TAIL {
                // 狭い角では、文字を b の側の続きへ。
                if span.b_is_end {
                    high = high.max(end + past + half);
                    point(end + past)
                } else {
                    low = low.min(start - past - half);
                    point(start - past)
                }
            } else {
                // 弧が小さすぎて続きにも乗らない。補助線の先より外へ置く。
                let out = Vec2::from_angle(middle);
                let half_extent = 0.5 * (self.width * out.x.abs() + self.block * out.y.abs());
                let reach = radius + self.size.overrun + self.size.gap + half_extent;
                let below = Vec2::new(0.0, self.size.gap + 0.5 * self.block);
                let foot = vertex + out * reach - below;
                self.place_text(foot, 0.0, 0.0);
                self.arc(vertex, radius, low, high);
                return foot;
            }
        };
        // 弧の内側に乗る文字は、両端が弧に当たらないように、弧のふくらみのぶん離す。
        let along = (foot - vertex).angle() - FRAC_PI_2;
        let is_under = Vec2::from_angle(readable_angle(along))
            .perp()
            .dot(foot - vertex)
            < 0.0;
        if is_under {
            let half_width = (0.5 * self.width).min(radius);
            lift = radius - (radius * radius - half_width * half_width).sqrt();
        }
        self.place_text(foot, along, lift);
        self.arc(vertex, radius, low, high);
        foot
    }

    fn arc(&mut self, center: Point2, radius: f64, low: f64, high: f64) {
        // 延ばした両端が重なるほど小さい弧では、1 周の円にする。
        if high - low >= TAU {
            self.arcs.push(Arc::new(center, radius, 0.0, TAU));
        } else {
            self.arcs.push(Arc::new(center, radius, low, high));
        }
    }
}
