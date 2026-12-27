//! 図形を、GPU に渡す点の並びにする。
//!
//! 点は、線ごとに続けて並べる。シェーダは、続いた 4 点（前・ここから・ここまで・次）を 1 組として、真ん中の 2 点の
//! 間を描く。[`STOP`] の点から先は描かない。

use super::super::curve::{is_sharp, turns_back};
use crate::viewport::{px_to_f32, Anchor};
use cad_core::geom::{Aabb, Arc, Circle, Line, Point2, Polyline, Segment};
use cad_core::layer::LineType;
use std::f64::consts::TAU;
use std::ops::Range;

/// 点 1 つの大きさ。位置（`f32` 2 つ）・色・印・曲線の始点からの長さ（`f32`）。
pub const BYTES: usize = 20;

/// この点から次の点までは描かない。
const STOP: u32 = 1;
/// 線の端。
const CAP: u32 = 2;
/// 1 本だけの線分。縦か横なら、画素に寄せる。
const SEGMENT: u32 = 4;
/// 切り落とした鋭い角の、2 本の弦の間を埋める。
const WEDGE: u32 = 8;
/// 一周する線。鋭い角は無いことを確かめてあるので、直角のあたりの角を切り落とさない（egui と同じ）。
const LOOP: u32 = 256;
const WIDTH_SHIFT: u32 = 4;
const LINETYPE_SHIFT: u32 = 6;

/// 上と同じ値を、シェーダの頭に足す。
pub const STYLES: &str = "
const STOP = 1u;
const CAP = 2u;
const SEGMENT = 4u;
const WEDGE = 8u;
const LOOP = 256u;
const WIDTH_SHIFT = 4u;
const LINETYPE_SHIFT = 6u;
";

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

/// 線の見た目。
#[derive(Debug, Clone, Copy)]
pub struct Pen {
    pub color: egui::Color32,
    pub is_selected: bool,
    pub linetype: LineType,
}

impl Pen {
    fn style(self) -> u32 {
        let linetype = match self.linetype {
            LineType::Continuous => 0,
            LineType::Dashed => 1,
            LineType::Center => 2,
            LineType::Hidden => 3,
        };
        (linetype << LINETYPE_SHIFT) | (u32::from(self.is_selected) << WIDTH_SHIFT)
    }
}

/// 図形の線を、GPU に渡す点の並びにして集める。
#[derive(Debug)]
pub struct Points {
    anchor: Anchor,
    /// この外は集めない。
    area: Aabb,
    sagitta: f64,
    bytes: Vec<u8>,
    /// いま集めている曲線の点と、曲線の始点からの長さ。
    trace: Vec<(egui::Pos2, f32)>,
    /// `trace` の中の、ひと続きの部分。最後のものは、まだ続くことがある。
    runs: Vec<Range<usize>>,
    travelled: f64,
    is_connected: bool,
}

impl Points {
    pub fn new(anchor: Anchor, area: Aabb, sagitta: f64) -> Self {
        Self {
            anchor,
            area,
            sagitta,
            bytes: Vec::new(),
            trace: Vec::new(),
            runs: Vec::new(),
            travelled: 0.0,
            is_connected: false,
        }
    }

    /// 集めた点の並び。
    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }

    pub fn segment(&mut self, line: &Line, pen: Pen) {
        let Some(line) = line.clip_to(self.area) else {
            return;
        };
        let style = pen.style() | SEGMENT;
        self.push(self.anchor.offset(line.a), pen.color, style, 0.0);
        let end = pen.style() | STOP;
        self.push(self.anchor.offset(line.b), pen.color, end, 0.0);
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
        let run = self.runs.last_mut().expect("始めてある");
        if run.start == run.end || self.trace[run.end - 1].0 != at {
            self.trace.push((at, px_to_f32(travelled)));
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
    fn closed(&mut self, points: &mut Vec<(egui::Pos2, f32)>, pen: Pen) {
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
        let (style, color) = (pen.style() | LOOP, pen.color);
        self.push(points[n - 1].0, color, style | STOP, 0.0);
        for (at, _) in points.iter() {
            self.push(*at, color, style, 0.0);
        }
        self.push(points[0].0, color, style | STOP, 0.0);
        self.push(points[1].0, color, style | STOP, 0.0);
    }

    /// 端のある線。来た道をちょうど折り返す点では、2 本に分ける（`curve::add_open` と同じ）。
    fn open(&mut self, points: &[(egui::Pos2, f32)], pen: Pen) {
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

    fn strip(&mut self, points: &[(egui::Pos2, f32)], pen: Pen) {
        let Some(last) = points.len().checked_sub(1).filter(|last| *last > 0) else {
            return;
        };
        let (style, color) = (pen.style(), pen.color);
        for (i, (at, travelled)) in points.iter().enumerate() {
            let end = match i {
                0 => CAP,
                i if i == last => CAP | STOP,
                _ => 0,
            };
            self.push(*at, color, style | end, *travelled);
        }
        // 直角より鋭い角は、シェーダが切り落とす。その間を埋める。シェーダの丸めで分かれないように、直角を
        // 少し超えるものまで入れる（切り落とさない角なら、間は無い）。
        for around in points.windows(3) {
            let [a, b, c] = [around[0].0, around[1].0, around[2].0];
            let (before, after) = (b - a, c - b);
            let dot = before.dot(after);
            if dot <= 0.0 || dot < 0.001 * before.length() * after.length() {
                self.push(a, color, style | STOP, 0.0);
                self.push(b, color, style | WEDGE, around[1].1);
                self.push(b, color, style | STOP, 0.0);
                self.push(c, color, style | STOP, 0.0);
            }
        }
    }

    fn push(&mut self, at: egui::Pos2, color: egui::Color32, style: u32, travelled: f32) {
        let mut point = [0; BYTES];
        point[..4].copy_from_slice(&at.x.to_ne_bytes());
        point[4..8].copy_from_slice(&at.y.to_ne_bytes());
        point[8..12].copy_from_slice(&color.to_array());
        point[12..16].copy_from_slice(&style.to_ne_bytes());
        point[16..].copy_from_slice(&travelled.to_ne_bytes());
        self.bytes.extend_from_slice(&point);
    }
}
