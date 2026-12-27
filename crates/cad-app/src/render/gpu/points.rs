//! 図形を、GPU に渡す点の並びにする。
//!
//! 点は、図形ごとに続けて並べる。シェーダは、続いた 4 点（前・ここから・ここまで・次）を 1 組として読む。線は真ん中の
//! 2 点の間を描き、矢印は初めの 3 点、台形は 4 点を使う。[`STOP`] の点から先は描かない。

use super::super::curve::{is_sharp, turns_back};
use super::super::dimension::{clip_convex, MIN_FILL_PX};
use super::super::hatch::{DOT_RADIUS_PX, MIN_PATTERN_PX};
use super::super::text::{FADED_PX, LINE_INSTEAD_OPACITY, SHARP_TURN};
use super::Cover;
use crate::viewport::{px_to_f32, Anchor};
use cad_core::dimension::{DimFill, DimParts};
use cad_core::geom::{Aabb, Arc, Circle, Line, Point2, Polyline, Segment};
use cad_core::layer::LineType;
use cad_core::text::{COARSE_PX, READABLE_PX};
use cad_core::Text;
use std::f64::consts::TAU;
use std::ops::Range;

/// 点 1 つの大きさ。位置（`f32` 2 つ）・色・印・値（4 バイト）。
///
/// 値は、[`When`] で比べる大きさか黒丸の半径（図面の長さ。`f32`）。破線なら、曲線の始点からの長さを
/// [`Cover::dash_bits`] の目盛りで数えた整数の、下の 32 桁。
pub const BYTES: usize = 20;

/// この点から次の点までは描かない。
const STOP: u32 = 1;
/// 線の端。
const CAP: u32 = 1 << 1;
/// 1 本だけの線分。縦か横なら、画素に寄せる。
const SEGMENT: u32 = 1 << 2;
/// 切り落とした鋭い角の、2 本の弦の間を埋める。
const WEDGE: u32 = 1 << 3;
/// 線の幅（[`Width`]）。2 ビット。
const WIDTH_SHIFT: u32 = 4;
/// 線種（[`linetype_index`]）。2 ビット。
const LINETYPE_SHIFT: u32 = 6;
/// 一周する線。鋭い角は無いことを確かめてあるので、直角のあたりの角を切り落とさない（egui と同じ）。
const LOOP: u32 = 1 << 8;
/// 線のほかの形。`TRIANGLE` から `QUAD` までのどれか。3 ビット。
const SHAPE_SHIFT: u32 = 9;
/// 矢印（縁をぼかす三角形）。
const TRIANGLE: u32 = 1;
/// 寸法の黒丸。半径は図面の長さ。
const DISC: u32 = 2;
/// 模様の点。半径は画面の長さ。
const DOT: u32 = 3;
/// 塗りの台形。縁はぼかさない。
const QUAD: u32 = 4;
/// いつ見せるか（[`When`]）。3 ビット。
const WHEN_SHIFT: u32 = 12;
/// 台形の濃さ（[`Shade`]）。7 ビットずつ。
const SHADE_SHIFT: u32 = 16;
const SHADE_POWER_SHIFT: u32 = 23;
/// 破線の、曲線の始点からの長さの、上の 16 桁。台形の濃さと同じ場所を使う。
const DASH_SHIFT: u32 = 16;
/// [`Shade::power`] の刻み。
const SHADE_POWER_STEPS: f64 = 32.0;

/// [`READABLE_PX`] と [`COARSE_PX`]。`cad-core` に `f32` は無いので、同じ値を書く（テストで確かめる）。
const READABLE: f32 = 4.0;
const COARSE: f32 = 12.0;

/// 画面での大きさ（値 × 倍率）が、この間にあるときだけ見せる。番号の順。
const LIMITS: [[f32; 2]; 7] = [
    [f32::NEG_INFINITY, f32::INFINITY],
    [f32::NEG_INFINITY, READABLE],
    [READABLE, COARSE],
    [COARSE, f32::INFINITY],
    [MIN_PATTERN_PX, f32::INFINITY],
    [f32::NEG_INFINITY, MIN_PATTERN_PX],
    [MIN_FILL_PX, f32::INFINITY],
];

/// いつ見せるか。拡大しただけで変わるものを、点を作り直さずに切り替える。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum When {
    Always,
    /// 読めない字の代わりの線。
    Unreadable,
    /// 小さい字。
    Small,
    /// ふつうの字。
    Large,
    /// 間隔が見える模様。
    Coarse,
    /// 細かすぎて、面で塗る模様。
    Fine,
    /// 点に縮んでいない矢印。
    Visible,
}

impl When {
    fn code(self) -> u32 {
        match self {
            Self::Always => 0,
            Self::Unreadable => 1,
            Self::Small => 2,
            Self::Large => 3,
            Self::Coarse => 4,
            Self::Fine => 5,
            Self::Visible => 6,
        }
    }
}

/// 上と同じ値を、シェーダの頭に足す。
pub fn styles() -> String {
    let flags = [
        ("STOP", STOP),
        ("CAP", CAP),
        ("SEGMENT", SEGMENT),
        ("WEDGE", WEDGE),
        ("LOOP", LOOP),
        ("WIDTH_SHIFT", WIDTH_SHIFT),
        ("LINETYPE_SHIFT", LINETYPE_SHIFT),
        ("SHAPE_SHIFT", SHAPE_SHIFT),
        ("TRIANGLE", TRIANGLE),
        ("DISC", DISC),
        ("DOT", DOT),
        ("QUAD", QUAD),
        ("WHEN_SHIFT", WHEN_SHIFT),
        ("UNREADABLE", When::Unreadable.code()),
        ("SMALL", When::Small.code()),
        ("SHADE_SHIFT", SHADE_SHIFT),
        ("SHADE_POWER_SHIFT", SHADE_POWER_SHIFT),
        ("DASH_SHIFT", DASH_SHIFT),
    ];
    let mut text = String::new();
    for (name, value) in flags {
        text += &format!("const {name} = {value}u;\n");
    }
    // WGSL に無限大の書き方は無い。
    let limits = LIMITS.map(|pair| {
        let [from, to] = pair.map(|v| v.clamp(-f32::MAX / 2.0, f32::MAX / 2.0));
        format!("vec2f({from:?}, {to:?})")
    });
    text += &format!(
        "const LIMITS = array<vec2f, {}>({});\n",
        limits.len(),
        limits.join(", ")
    );
    // 今までの描き方と同じ値。シェーダに写すと、片方だけ変えたときに絵がずれる。
    let shared = [
        ("MIN_FILL_PX", MIN_FILL_PX),
        ("MIN_PATTERN_PX", MIN_PATTERN_PX),
        ("DOT_RADIUS_PX", DOT_RADIUS_PX),
        ("SHARP_TURN", SHARP_TURN),
        ("FADED_PX", FADED_PX),
        ("LINE_INSTEAD_OPACITY", LINE_INSTEAD_OPACITY),
    ];
    for (name, value) in shared {
        text += &format!("const {name} = {value:?};\n");
    }
    text + &format!("const SHADE_POWER_STEPS = {SHADE_POWER_STEPS:?};\n")
}

/// 使わない値。
const NOTHING: [u8; 4] = [0; 4];

/// バッファの頭と終わりに置く、何も描かない点。
pub const LEAD: [u8; BYTES] = nothing();
pub const TRAIL: [u8; 2 * BYTES] = {
    let one = nothing();
    let mut two = [0; 2 * BYTES];
    let mut i = 0;
    while i < two.len() {
        two[i] = one[i % BYTES];
        i += 1;
    }
    two
};

const fn nothing() -> [u8; BYTES] {
    let mut bytes = [0; BYTES];
    let stop = STOP.to_ne_bytes();
    let mut i = 0;
    while i < 4 {
        bytes[12 + i] = stop[i];
        i += 1;
    }
    bytes
}

/// 番号の順。
pub const LINETYPES: [LineType; 4] = [
    LineType::Continuous,
    LineType::Dashed,
    LineType::Center,
    LineType::Hidden,
];

pub const fn linetype_index(linetype: LineType) -> usize {
    match linetype {
        LineType::Continuous => 0,
        LineType::Dashed => 1,
        LineType::Center => 2,
        LineType::Hidden => 3,
    }
}

/// 線の幅。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Width {
    Normal,
    Selected,
    Pattern,
}

impl Width {
    /// 番号の順。
    pub const ALL: [Self; 3] = [Self::Normal, Self::Selected, Self::Pattern];

    fn code(self) -> u32 {
        match self {
            Self::Normal => 0,
            Self::Selected => 1,
            Self::Pattern => 2,
        }
    }
}

/// 線の見た目。
#[derive(Debug, Clone, Copy)]
pub struct Pen {
    pub color: egui::Color32,
    pub width: Width,
    pub linetype: LineType,
    pub when: When,
    /// `when` で比べる大きさ。
    pub size: f32,
}

impl Pen {
    /// いつも見える実線。
    pub fn solid(color: egui::Color32, width: Width) -> Self {
        Self {
            color,
            width,
            linetype: LineType::Continuous,
            when: When::Always,
            size: 0.0,
        }
    }

    /// 大きさ `size`（図面の長さ）が `when` の間にあるときだけ見える実線。
    pub fn shown(self, when: When, size: f64) -> Self {
        Self {
            linetype: LineType::Continuous,
            when,
            size: px_to_f32(size),
            ..self
        }
    }

    fn style(self) -> u32 {
        let linetype: u32 = match self.linetype {
            LineType::Continuous => 0,
            LineType::Dashed => 1,
            LineType::Center => 2,
            LineType::Hidden => 3,
        };
        (linetype << LINETYPE_SHIFT)
            | (self.width.code() << WIDTH_SHIFT)
            | (self.when.code() << WHEN_SHIFT)
    }
}

/// `v` × 2^`power` の、小数点より下を捨てて、下の 64 桁だけを残した整数。`v` は 0 以上。
///
/// 値を小数で渡すと、とても長い破線では、模様の 1 周期より細かい桁が `f32` に残らない。整数の掛け算なら、
/// あふれた桁（模様の周期の整数倍）が捨てられるだけで、残りの桁は正しい。
pub fn fixed(v: f64, power: i32) -> u64 {
    let bits = v.to_bits();
    let exponent = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    if exponent == 0 || exponent == 0x7ff {
        return 0;
    }
    let digits = (bits & ((1 << 52) - 1)) | (1 << 52);
    let up = exponent - 1075 + power;
    let by = up.unsigned_abs();
    if up >= 0 {
        digits.checked_shl(by).unwrap_or(0)
    } else {
        digits.checked_shr(by).unwrap_or(0)
    }
}

/// 上の 32 桁と、下の 32 桁。
pub fn halves(v: u64) -> [u32; 2] {
    let [a, b, c, d, e, f, g, h] = v.to_be_bytes();
    [[a, b, c, d], [e, f, g, h]].map(u32::from_be_bytes)
}

/// 台形の濃さ。模様を面で塗るときは、縮小するほど濃くなる（[`cad_core::geom::Hatch::face_percent`]）。
///
/// 模様の間隔が [`MIN_PATTERN_PX`] に見えるときの濃さと、そこから縮小したときの増え方で表す。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    pub percent: f64,
    /// 倍率の何乗に反比例するか。0 なら変わらない。
    pub power: f64,
}

impl Shade {
    fn style(self) -> u32 {
        // いちばん近い 0〜127 の整数を、変換を使わずに、上の桁から決める。台形ごとに呼ばれる。
        let whole = |v: f64| {
            (0..7).rev().fold(0_u32, |n, digit| {
                let more = n | (1 << digit);
                if f64::from(more) <= v + 0.5 {
                    more
                } else {
                    n
                }
            })
        };
        (whole(self.percent) << SHADE_SHIFT)
            | (whole(self.power * SHADE_POWER_STEPS) << SHADE_POWER_SHIFT)
    }
}

/// 続いた図形のひとかたまり。見えないかたまりは、描くときに飛ばす。
#[derive(Debug, Clone)]
pub struct Block {
    /// 並びの中の、点の番号。
    pub points: Range<usize>,
    pub area: Aabb,
}

/// 矢印を切るほど大きいのは、範囲の幅の何倍からか。
const HUGE: f64 = 64.0;
/// かたまり 1 つの、点の数の目安。
const BLOCK: usize = 4_096;

/// 点の並びを分ける長さの目安 [バイト]。長すぎると、バッファ 1 つに載らない。
const LONG: usize = 4 * 1024 * 1024;

/// 集めた点の並び。
#[derive(Debug, Default)]
pub struct Piece {
    pub bytes: Vec<u8>,
    pub blocks: Vec<Block>,
}

/// 図形を、GPU に渡す点の並びにして集める。
#[derive(Debug)]
pub struct Points {
    anchor: Anchor,
    /// この外は集めない。
    area: Aabb,
    sagitta: f64,
    /// 描く倍率の範囲。
    scales: (f64, f64),
    dash_bits: i32,
    piece: Piece,
    /// 長くなったので分けた、`piece` の前のもの。
    full: Vec<Piece>,
    /// いま集めている曲線の点と、曲線の始点からの長さ。
    trace: Vec<(egui::Pos2, f64)>,
    /// `trace` の中の、ひと続きの部分。最後のものは、まだ続くことがある。
    runs: Vec<Range<usize>>,
    travelled: f64,
    is_connected: bool,
}

impl Points {
    pub fn new(cover: &Cover) -> Self {
        Self {
            anchor: cover.anchor,
            area: cover.area,
            sagitta: cover.sagitta,
            scales: cover.shown_scales(),
            dash_bits: cover.dash_bits(),
            piece: Piece::default(),
            full: Vec::new(),
            trace: Vec::new(),
            runs: Vec::new(),
            travelled: 0.0,
            is_connected: false,
        }
    }

    pub fn area(&self) -> Aabb {
        self.area
    }

    /// ここまでに集めた点の並び（描く順）。空から集め直す。次は [`Self::next_entity`] から。
    pub fn take(&mut self) -> Vec<Piece> {
        self.close_block();
        self.full.push(std::mem::take(&mut self.piece));
        std::mem::take(&mut self.full)
    }

    /// `count` 個の台形を足す前に、場所を用意する。1 つずつ広げると、写し直しに時間が掛かる。
    pub fn expect_faces(&mut self, count: usize) {
        self.piece.bytes.reserve(4 * BYTES * count);
    }

    /// 次の図形に移る。`bounds` は、その図形の範囲。部品の中身は、1 つずつこれを呼ぶ（部品 1 つで、中身が 100 万個に
    /// なることがある）。
    pub fn next_entity(&mut self, bounds: &Aabb) {
        if self.piece.bytes.len() >= LONG {
            self.close_block();
            self.full.push(std::mem::take(&mut self.piece));
        }
        let count = self.piece.bytes.len() / BYTES;
        match self.piece.blocks.last_mut() {
            Some(block) if count - block.points.start < BLOCK => {
                block.area = block.area.union(*bounds);
            }
            _ => {
                self.close_block();
                self.piece.blocks.push(Block {
                    points: count..count,
                    area: *bounds,
                });
            }
        }
    }

    fn close_block(&mut self) {
        let count = self.piece.bytes.len() / BYTES;
        if let Some(block) = self.piece.blocks.last_mut() {
            block.points.end = count;
        }
    }

    /// 大きさ `size` のものが、描く倍率の範囲のどこかで `when` の間に入るか。
    pub fn may_show(&self, when: When, size: f64) -> bool {
        let limits = usize::try_from(when.code()).map(|i| LIMITS[i]);
        let [from, to] = limits.expect("7 つ").map(f64::from);
        size * self.scales.1 >= from && size * self.scales.0 < to
    }

    pub fn segment(&mut self, line: &Line, pen: Pen) {
        let Some(line) = line.clip_to(self.area) else {
            return;
        };
        let (style, value) = self.along(pen, 0.0);
        self.push(line.a, pen.color, style | SEGMENT, value);
        self.push(line.b, pen.color, style | STOP, value);
    }

    pub fn circle(&mut self, circle: &Circle, pen: Pen) {
        let mut points = circle.tessellate(self.sagitta);
        // 円の点列は始点を繰り返さない。一周して始点へ戻るところまでたどる。
        points.extend(points.first().copied());
        self.begin();
        self.follow(&points, TAU * circle.radius);
        self.end(true, pen);
    }

    pub fn arc(&mut self, arc: &Arc, pen: Pen) {
        self.begin();
        self.follow(&arc.tessellate(self.sagitta), arc.length());
        self.end(false, pen);
    }

    /// ポリライン。円弧の区間があれば、全体を 1 本の線にする（`curve::draw_polyline` と同じ）。
    pub fn polyline(&mut self, polyline: &Polyline, pen: Pen) {
        let is_straight = |s: &Segment| matches!(s, Segment::Line(_));
        if polyline.segments().all(|s| is_straight(&s)) {
            for segment in polyline.segments() {
                if let Segment::Line(line) = segment {
                    self.segment(&line, pen);
                }
            }
            return;
        }
        self.begin();
        for segment in polyline.segments() {
            match segment {
                Segment::Line(l) => self.follow(&[l.a, l.b], l.length()),
                Segment::Arc(a) if self.area.intersects(&a.bbox()) => {
                    self.follow(&a.tessellate(self.sagitta), a.length());
                }
                Segment::Arc(a) => {
                    self.travelled += a.length();
                    self.is_connected = false;
                }
            }
        }
        self.end(polyline.closed, pen);
    }

    /// 文字。倍率で変わる 3 通りの描き方（`text::draw_text`）のうち、使うかもしれないものを全部入れる。
    pub fn text(&mut self, text: &Text, pen: Pen) {
        // 1 画素の長さをこれにすると、`Text::for_each_visible_stroke` がその描き方の線を返す。
        let ways = [
            (When::Unreadable, 2.0 / READABLE_PX),
            (When::Small, 1.0 / (1.5 * READABLE_PX)),
            (When::Large, 1.0 / (2.0 * COARSE_PX)),
        ];
        for (when, px) in ways {
            if self.may_show(when, text.height) {
                let pen = pen.shown(when, text.height);
                text.for_each_visible_stroke(px * text.height, |points| {
                    self.begin();
                    self.follow(points, 0.0);
                    self.end(false, pen);
                });
            }
        }
    }

    /// 展開した寸法（`dimension::draw_parts` と同じ順）。
    pub fn dimension(&mut self, parts: &DimParts, pen: Pen) {
        let pen = Pen::solid(pen.color, pen.width);
        for line in &parts.lines {
            self.segment(line, pen);
        }
        for arc in &parts.arcs {
            self.arc(arc, pen);
        }
        for fill in &parts.fills {
            match fill {
                DimFill::Triangle(corners) => self.triangle(*corners, pen.color),
                DimFill::Disc(c) => {
                    let radius = px_to_f32(c.radius);
                    let style = DISC << SHAPE_SHIFT;
                    self.push(c.center, pen.color, style, radius.to_ne_bytes());
                }
            }
        }
        self.text(&parts.text, pen);
    }

    /// 模様の線。長さ 0 の線は点。
    pub fn pattern_line(&mut self, line: &Line, pen: Pen) {
        if line.a != line.b {
            self.segment(line, pen);
        } else if self.area.contains(line.a) {
            let style = pen.style() | (DOT << SHAPE_SHIFT);
            self.push(line.a, pen.color, style, pen.size.to_ne_bytes());
        }
    }

    fn triangle(&mut self, corners: [Point2; 3], color: egui::Color32) {
        let bounds = Aabb::from_points(corners);
        if !self.area.intersects(&bounds) {
            return;
        }
        // 範囲よりずっと大きいと、遠い角の `f32` の誤差で縁がずれる。切って、縁のぼかしをあきらめる。
        if bounds.width().max(bounds.height()) > HUGE * self.area.width() {
            let shade = Shade {
                percent: 100.0,
                power: 0.0,
            };
            self.face(&corners, color, When::Always, 0.0, shade);
            return;
        }
        let style = (TRIANGLE << SHAPE_SHIFT) | (When::Visible.code() << WHEN_SHIFT);
        let size = px_to_f32(bounds.size().len());
        let [a, b, c] = corners;
        self.push(a, color, STOP, NOTHING);
        self.push(b, color, style, size.to_ne_bytes());
        self.push(c, color, STOP, NOTHING);
        self.push(c, color, STOP, NOTHING);
    }

    /// 凸な多角形を塗る。`size` が `when` の間に入るときだけ見える。
    pub fn face(
        &mut self,
        corners: &[Point2],
        color: egui::Color32,
        when: When,
        size: f64,
        shade: Shade,
    ) {
        let bounds = Aabb::from_points(corners.iter().copied());
        if !self.area.intersects(&bounds) {
            return;
        }
        let seen = clip_convex(corners.to_vec(), self.area);
        let style = (QUAD << SHAPE_SHIFT) | (when.code() << WHEN_SHIFT) | shade.style();
        // 1 つめの角から、2 つずつの三角形に分ける。
        for i in (1..seen.len().saturating_sub(1)).step_by(2) {
            let last = seen.len() - 1;
            let four = [seen[0], seen[i], seen[i + 1], seen[(i + 2).min(last)]];
            for (at, corner) in four.into_iter().enumerate() {
                let style = if at == 1 { style } else { STOP };
                self.push(corner, color, style, px_to_f32(size).to_ne_bytes());
            }
        }
    }

    fn begin(&mut self) {
        self.trace.clear();
        self.runs.clear();
        self.travelled = 0.0;
        self.is_connected = false;
    }

    /// 長さ `length` の区間を、折れ線に割った点列（両端を含む）に沿って進む。
    fn follow(&mut self, points: &[Point2], length: f64) {
        let end = self.travelled + length;
        let is_inside = points.iter().all(|p| self.area.contains(*p));
        for pair in points.windows(2) {
            let chord = Line::new(pair[0], pair[1]);
            let from = self.travelled;
            self.travelled += chord.length();
            let seen = if is_inside {
                Some(chord)
            } else {
                chord.clip_to(self.area)
            };
            if let Some(seen) = seen {
                if !self.is_connected {
                    let from = if is_inside {
                        from
                    } else {
                        from + chord.a.dist(seen.a)
                    };
                    self.runs.push(self.trace.len()..self.trace.len());
                    self.show(seen.a, from);
                }
                self.show(seen.b, self.travelled);
            }
            self.is_connected = is_inside || (seen.is_some() && self.area.contains(chord.b));
        }
        // 弦の長さの和は弧よりわずかに短い。弧の長さに合わせる（`curve::Trace::follow` と同じ）。
        self.travelled = end;
    }

    /// ひと続きの部分に点を足す。同じ所に重なった点は 1 つにする。
    fn show(&mut self, at: Point2, travelled: f64) {
        let at = self.anchor.offset(at);
        if !at.is_finite() {
            // 桁のあふれた点（`curve::add_open` と同じ）。
            return;
        }
        let run = self.runs.last_mut().expect("始めてある");
        if run.start == run.end || self.trace[run.end - 1].0 != at {
            self.trace.push((at, travelled));
            run.end += 1;
        }
    }

    /// 集めた曲線を並べる。`is_closed` なら、たどり終わった所は始点と同じ点。
    fn end(&mut self, is_closed: bool, pen: Pen) {
        let mut trace = std::mem::take(&mut self.trace);
        let mut runs = std::mem::take(&mut self.runs);
        // 閉じた曲線の始点が範囲の中なら、そこが前後の端になっている。つないで端を消す。模様のある線は、
        // 始点から始まるのでつながない。
        let starts_inside = runs.first().is_some_and(|r| trace[r.start].1 <= 0.0);
        if is_closed && pen.linetype == LineType::Continuous && starts_inside && self.is_connected {
            if runs.len() == 1 {
                self.closed(&mut trace, pen);
                runs.clear();
            } else {
                let first = runs.remove(0);
                let last = runs.last_mut().expect("2 つ以上あった");
                trace.extend_from_within(first.start + 1..first.end);
                last.end = trace.len();
            }
        }
        for run in &runs {
            self.open(&trace[run.clone()], pen);
        }
        self.trace = trace;
        self.runs = runs;
    }

    /// 一周して始点へ戻る線。`points` の最後は、最初と同じ点。
    fn closed(&mut self, points: &mut Vec<(egui::Pos2, f64)>, pen: Pen) {
        points.pop();
        let n = points.len();
        if n < 2 {
            return;
        }
        let at = |i: usize| points[i % n].0;
        let sharp = (0..n).find(|&i| is_sharp(at(i) - at(i + n - 1), at(i + 1) - at(i)));
        if let Some(corner) = sharp {
            // 鋭い角から始まって、同じ角で終わる線にする（`curve::add_loop` と同じ）。
            points.rotate_left(corner);
            points.push(points[0]);
            self.open(points, pen);
            return;
        }
        let color = pen.color;
        self.push_at(points[n - 1].0, color, STOP, NOTHING);
        for (at, travelled) in points.iter() {
            let (style, value) = self.along(pen, *travelled);
            self.push_at(*at, color, style | LOOP, value);
        }
        self.push_at(points[0].0, color, STOP, NOTHING);
        self.push_at(points[1].0, color, STOP, NOTHING);
    }

    /// 始点から `travelled` の所の点の、印と値。
    fn along(&self, pen: Pen, travelled: f64) -> (u32, [u8; 4]) {
        if pen.linetype == LineType::Continuous {
            return (pen.style(), pen.size.to_ne_bytes());
        }
        let [high, low] = halves(fixed(travelled, self.dash_bits));
        (pen.style() | (high << DASH_SHIFT), low.to_ne_bytes())
    }

    /// 端のある線。来た道をちょうど折り返す点では、2 本に分ける（`curve::add_open` と同じ）。
    fn open(&mut self, points: &[(egui::Pos2, f64)], pen: Pen) {
        let mut from = 0;
        for i in 1..points.len().saturating_sub(1) {
            let [a, b, c] = [i - 1, i, i + 1].map(|i| points[i].0);
            if turns_back(b - a, c - b) {
                self.strip(&points[from..=i], pen);
                from = i;
            }
        }
        self.strip(&points[from..], pen);
    }

    fn strip(&mut self, points: &[(egui::Pos2, f64)], pen: Pen) {
        let Some(last) = points.len().checked_sub(1).filter(|last| *last > 0) else {
            return;
        };
        let color = pen.color;
        for (i, (at, travelled)) in points.iter().enumerate() {
            let end = match i {
                0 => CAP,
                i if i == last => CAP | STOP,
                _ => 0,
            };
            let (style, value) = self.along(pen, *travelled);
            self.push_at(*at, color, style | end, value);
        }
        // 直角より鋭い角は、シェーダが切り落とす。その間を埋める。シェーダの丸めで分かれないように、直角を
        // 少し超えるものまで入れる（切り落とさない角なら、間は無い）。
        for around in points.windows(3) {
            let [a, b, c] = [around[0].0, around[1].0, around[2].0];
            let (before, after) = (b - a, c - b);
            let dot = before.dot(after);
            if dot <= 0.0 || dot < 0.001 * before.length() * after.length() {
                let (style, value) = self.along(pen, around[1].1);
                self.push_at(a, color, STOP, NOTHING);
                self.push_at(b, color, style | WEDGE, value);
                self.push_at(b, color, STOP, NOTHING);
                self.push_at(c, color, STOP, NOTHING);
            }
        }
    }

    fn push(&mut self, at: Point2, color: egui::Color32, style: u32, value: [u8; 4]) {
        self.push_at(self.anchor.offset(at), color, style, value);
    }

    fn push_at(&mut self, at: egui::Pos2, color: egui::Color32, style: u32, value: [u8; 4]) {
        let mut point = [0; BYTES];
        point[..4].copy_from_slice(&at.x.to_ne_bytes());
        point[4..8].copy_from_slice(&at.y.to_ne_bytes());
        point[8..12].copy_from_slice(&color.to_array());
        point[12..16].copy_from_slice(&style.to_ne_bytes());
        point[16..].copy_from_slice(&value);
        self.piece.bytes.extend_from_slice(&point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 小さな値では、ふつうの計算と同じ。あふれた桁だけが捨てられる。
    #[test]
    fn fixed_points_keep_the_lower_digits() {
        assert_eq!(fixed(0.0, 9), 0);
        assert_eq!(fixed(5.75, 0), 5);
        assert_eq!(fixed(5.75, 2), 23);
        assert_eq!(fixed(1024.0, -3), 128);
        assert_eq!(fixed(0.5, 64), 1 << 63);
        assert_eq!(
            fixed(3.5, 63),
            3 << 62 | 1 << 63,
            "3.5 の、1 の桁から下の半分"
        );
        assert_eq!(fixed(1.0, 64), 0);
        assert_eq!(fixed(1.0, -900), 0);
        assert_eq!(fixed(f64::INFINITY, 0), 0);
        assert_eq!(halves(0x0123_4567_89ab_cdef), [0x0123_4567, 0x89ab_cdef]);
    }

    #[test]
    fn shades_are_rounded_to_the_nearest_step() {
        let code = |percent, power| Shade { percent, power }.style();
        for (v, whole) in [
            (0.0, 0),
            (0.4, 0),
            (0.5, 1),
            (63.6, 64),
            (100.0, 100),
            (900.0, 127),
        ] {
            assert_eq!(code(v, 0.0), whole << SHADE_SHIFT, "{v}");
            let power = v / SHADE_POWER_STEPS;
            assert_eq!(code(0.0, power), whole << SHADE_POWER_SHIFT, "{v}");
        }
    }

    /// 長くなったら図形の切れ目で分け、点は 1 つも抜かさない。
    #[test]
    fn long_points_are_split_between_entities() {
        let area = Aabb::new(Point2::ORIGIN, Point2::new(100.0, 100.0));
        let mut points = Points::new(&Cover {
            area,
            sagitta: 0.1,
            anchor: Anchor::new(Point2::ORIGIN),
            scale: 1.0,
        });
        let line = Line::new(Point2::new(1.0, 2.0), Point2::new(30.0, 40.0));
        let pen = Pen::solid(egui::Color32::WHITE, Width::Normal);
        let (entities, lines) = (300, 1_000);
        for _ in 0..entities {
            points.next_entity(&area);
            (0..lines).for_each(|_| points.segment(&line, pen));
        }
        let pieces = points.take();
        let entity = 2 * BYTES * lines;
        let all: usize = pieces.iter().map(|p| p.bytes.len()).sum();
        assert_eq!(all, entity * entities);
        assert_eq!(pieces.len(), all.div_ceil(LONG));
        for piece in &pieces {
            assert!(piece.bytes.len() < LONG + entity && piece.bytes.len() % entity == 0);
            let mut end = 0;
            for block in &piece.blocks {
                assert_eq!(block.points.start, end);
                end = block.points.end;
            }
            assert_eq!(end * BYTES, piece.bytes.len());
        }
    }

    #[test]
    fn letters_change_at_the_same_height_as_in_the_core() {
        assert_eq!(
            [f64::from(READABLE), f64::from(COARSE)],
            [READABLE_PX, COARSE_PX]
        );
    }
}
