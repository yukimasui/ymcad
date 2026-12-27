//! 塗りの描画（ADR-0062）。
//!
//! 塗る台形と模様の線は、図形と拡大の段階ごとに覚えておく（[`HatchShapes`]）。輪の頂点が何千あっても、
//! 作り直すのは図面が変わったときと、2 倍以上に拡大・縮小したときだけになる。

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::dimension::clip_convex;
use super::gpu::{Cover, Pen, Points, Shade, When, Width};
use super::ink::Ink;
use super::{draw_clipped_segment, draw_polyline, PREVIEW_COLOR, REMOVED_COLOR, SELECTED_COLOR};
use crate::enclosed::TintKind;
use crate::hatch_patterns::HatchPattern;
use crate::viewport::{px_to_f32, Viewport};
use cad_core::geom::fill::{self, Trapezoid};
use cad_core::geom::{Aabb, Gap, Hatch, HatchFill, Line, Point2, Polyline, RegionShape};
use cad_core::layer::LineType;
use cad_core::EntityId;

/// 模様の繰り返しがこれより細かく見えるときは、線にしない [px]。
pub(super) const MIN_PATTERN_PX: f32 = 3.0;
/// 模様の線の幅 [px]。図形の線より細くして、縁の線を目立たせる。
pub(super) const PATTERN_STROKE_PX: f32 = 1.0;
/// 模様の点の半径 [px]。
pub(super) const DOT_RADIUS_PX: f32 = 1.0;
/// 覚えておく模様の線の数の合計の上限（およそ 64 MB）。
const MAX_KEPT_LINES: usize = 2_000_000;
/// 塗るために輪を簡単にするときの、もとの形からのずれ [px]。
const TOLERANCE_PX: f64 = 0.25;

/// 塗りを描くための形。
#[derive(Debug)]
enum Built {
    /// 模様の線。
    Lines {
        lines: Vec<Line>,
        /// 線を作った範囲。塗りの全体なら `None`。
        area: Option<Aabb>,
    },
    /// 塗りつぶしと、線にしない模様の下地。
    Fill {
        /// 台形を作った拡大の段階。
        level: i32,
        /// 塗る台形。輪が複雑すぎて割れなければ `None`（輪だけを描く）。
        pieces: Option<Vec<Trapezoid>>,
        /// 線が多すぎてあきらめた模様なら、そのとき見えていた範囲。
        gave_up: Option<Aabb>,
    },
}

/// 塗りを描くための形の控え。図面が変わったら捨てる。
#[derive(Debug, Default)]
pub struct HatchShapes {
    /// 図形と、その中の何番目の塗りか（コンポーネントの配置には、いくつも入る）。
    built: HashMap<(EntityId, usize), Kept>,
    /// 覚えている模様の線の数の合計。
    lines: usize,
    /// 図面にまだ無い塗りの、最後に描いたもの。
    loose: Option<(Hatch, Built)>,
    /// 何回目の描画か。
    frame: u64,
    /// 作った回数（テスト用）。
    #[cfg(test)]
    pub(crate) made: usize,
}

#[derive(Debug)]
struct Kept {
    built: Built,
    /// 最後に描いた回。
    seen: u64,
}

impl HatchShapes {
    pub fn clear(&mut self) {
        self.built.clear();
        self.lines = 0;
    }

    /// 次の 1 回の描画を始める。
    pub(super) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    fn get(&mut self, key: (EntityId, usize), hatch: &Hatch, vp: &Viewport) -> &Built {
        let kept = self.built.get(&key);
        if kept.is_none_or(|k| k.built.is_stale(hatch, vp)) {
            // 前に全体を作れなかったなら、見えている所だけを作る。
            let is_huge = kept.is_some_and(|k| k.built.is_partial());
            self.keep(key, Built::new(hatch, vp, is_huge), hatch, vp);
        }
        let kept = self.built.get_mut(&key).expect("いま入れた");
        kept.seen = self.frame;
        &kept.built
    }

    fn keep(&mut self, key: (EntityId, usize), mut built: Built, hatch: &Hatch, vp: &Viewport) {
        #[cfg(test)]
        {
            self.made += 1;
        }
        let gone = self.built.remove(&key);
        self.lines -= gone.map_or(0, |k| k.built.line_count());
        if self.lines + built.line_count() > MAX_KEPT_LINES {
            // いま描いていないものから捨てる。それでも多ければ、この模様は線にしない。
            let frame = self.frame;
            self.built.retain(|_, k| k.seen + 1 >= frame);
            self.lines = self.built.values().map(|k| k.built.line_count()).sum();
            if self.lines + built.line_count() > MAX_KEPT_LINES {
                built = Built::fill(hatch, vp, Some(view_of(vp)));
            }
        }
        self.lines += built.line_count();
        let seen = self.frame;
        self.built.insert(key, Kept { built, seen });
    }
}

/// 模様を線で描くか。
fn shows_lines(hatch: &Hatch, vp: &Viewport) -> bool {
    hatch.fill != HatchFill::Solid && !is_fine(hatch, vp)
}

/// 描く範囲。画面の縁の線が欠けないように、少し広げる。
fn view_of(vp: &Viewport) -> Aabb {
    vp.visible_model_rect().expanded(vp.px_to_model_len(2.0))
}

/// 倍率を 2 のべき乗へ切り上げたときの、べき指数。
fn level_of(scale: f64) -> i32 {
    let mut level = 0;
    while 2.0_f64.powi(level) < scale {
        level += 1;
    }
    while 2.0_f64.powi(level - 1) >= scale && level > i32::from(i8::MIN) {
        level -= 1;
    }
    level
}

impl Built {
    /// `is_huge` なら、模様の線は、はじめから見えている所の近くだけを作る。
    fn new(hatch: &Hatch, vp: &Viewport, is_huge: bool) -> Self {
        if !shows_lines(hatch, vp) {
            return Self::fill(hatch, vp, None);
        }
        let whole = (!is_huge).then(|| hatch.pattern_lines()).flatten();
        if let Some(lines) = whole {
            return Self::Lines { lines, area: None };
        }
        // 少し動かすだけで作り直さないように、上下左右に画面の半分ずつ広く作る。
        let view = view_of(vp);
        let wide = view.expanded(view.width().max(view.height()) / 2.0);
        let made = [wide, view]
            .into_iter()
            .find_map(|area| Some((hatch.pattern_lines_in(area)?, area)));
        match made {
            Some((lines, area)) => Self::Lines {
                lines,
                area: Some(area),
            },
            None => Self::fill(hatch, vp, Some(view)),
        }
    }

    fn fill(hatch: &Hatch, vp: &Viewport, gave_up: Option<Aabb>) -> Self {
        let level = level_of(vp.scale());
        Self::Fill {
            level,
            pieces: trapezoids(hatch, tolerance_of(level)),
            gave_up,
        }
    }

    fn is_stale(&self, hatch: &Hatch, vp: &Viewport) -> bool {
        match self {
            Self::Lines { area, .. } => {
                !shows_lines(hatch, vp) || area.is_some_and(|a| !a.contains_aabb(&view_of(vp)))
            }
            Self::Fill { level, gave_up, .. } => {
                let is_worth_trying = || gave_up.is_none_or(|seen| has_moved_on(seen, view_of(vp)));
                *level != level_of(vp.scale()) || (shows_lines(hatch, vp) && is_worth_trying())
            }
        }
    }

    fn is_partial(&self) -> bool {
        matches!(self, Self::Lines { area: Some(_), .. })
    }

    fn line_count(&self) -> usize {
        match self {
            Self::Lines { lines, .. } => lines.len(),
            Self::Fill { .. } => 0,
        }
    }
}

/// GPU に置く塗りの、台形の控え。図面が変わったら捨てる。
///
/// 選択を変えたり、遠くまで動かしたりすると点は作り直すが、台形は拡大の段階が同じなら同じ。輪の頂点が何万もある
/// 塗りでは、割るのに何百 ms も掛かる。
#[derive(Debug, Default)]
pub struct Faces {
    /// 図形と、その中の何番目の塗りか → 台形。手分けして作るので、鍵を掛ける。
    built: Mutex<HashMap<(EntityId, usize), Face>>,
    /// 作った回数（テスト用）。
    #[cfg(test)]
    pub(crate) made: AtomicUsize,
}

#[derive(Debug)]
struct Face {
    /// 作った拡大の段階。
    level: i32,
    pieces: Option<Pieces>,
}

type Pieces = Arc<[Trapezoid]>;

impl Faces {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `scale` まで拡大してよい細かさの台形。
    fn get(&self, key: (EntityId, usize), hatch: &Hatch, scale: f64) -> Option<Pieces> {
        let level = level_of(scale);
        let built = || self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(face) = built().get(&key).filter(|face| face.level == level) {
            return face.pieces.clone();
        }
        // 割っている間は、ほかのスレッドを待たせない。
        let pieces = trapezoids(hatch, tolerance_of(level)).map(Pieces::from);
        #[cfg(test)]
        self.made.fetch_add(1, Ordering::Relaxed);
        let face = Face {
            level,
            pieces: pieces.clone(),
        };
        built().insert(key, face);
        pieces
    }
}

/// 拡大の段階の中でいちばん拡大したときの細かさ。同じ段階の中では、必要より粗くならない。
fn tolerance_of(level: i32) -> f64 {
    TOLERANCE_PX / 2.0_f64.powi(level)
}

/// 塗る台形。輪が複雑すぎて割れなければ `None`。
fn trapezoids(hatch: &Hatch, tolerance: f64) -> Option<Vec<Trapezoid>> {
    let rings = hatch.loops.iter().map(|l| {
        let points = l.tessellate(tolerance);
        simplified(&points, tolerance)
    });
    fill::trapezoids(&rings.collect::<Vec<_>>())
}

/// あきらめた模様を、もう一度線にしてみるほど、見える範囲が変わったか。
///
/// 毎フレーム試すと、あきらめるまでの計算（最大 20 万本）を繰り返す。
fn has_moved_on(before: Aabb, now: Aabb) -> bool {
    let zoom = now.width() / before.width();
    !(1.0 / 1.2..=1.2).contains(&zoom) || before.center().dist(now.center()) > before.width() / 4.0
}

/// 模様が細かすぎて、線に見えないか。
fn is_fine(hatch: &Hatch, vp: &Viewport) -> bool {
    let limit = vp.px_to_model_len(MIN_PATTERN_PX);
    hatch.min_spacing().is_some_and(|repeat| repeat < limit)
}

/// 塗り 1 つを描く。`part` は、同じ図形の中の何番目の塗りか。
pub(super) fn draw_cached(
    painter: &impl Ink,
    vp: &Viewport,
    shapes: &mut HatchShapes,
    key: (EntityId, usize),
    hatch: &Hatch,
    color: egui::Color32,
) {
    draw_built(painter, vp, hatch, shapes.get(key, hatch, vp), color);
}

/// 図面にまだ無い塗り（仮の形）を描く。同じものを続けて描く間は、作った形を使い回す。
///
/// 覚えるのは 1 つだけ。HATCH の仮の塗りのように止まっているものは 1 つで、いくつも動かしている間は、
/// どれも毎フレーム変わる。
pub(super) fn draw_loose(
    painter: &impl Ink,
    vp: &Viewport,
    shapes: &mut HatchShapes,
    hatch: &Hatch,
    color: egui::Color32,
) {
    let kept = shapes.loose.take().filter(|(h, _)| h == hatch);
    let is_huge = kept.as_ref().is_some_and(|(_, b)| b.is_partial());
    let kept = kept.filter(|(h, b)| !b.is_stale(h, vp)).unwrap_or_else(|| {
        #[cfg(test)]
        {
            shapes.made += 1;
        }
        (hatch.clone(), Built::new(hatch, vp, is_huge))
    });
    draw_built(painter, vp, hatch, &kept.1, color);
    shapes.loose = Some(kept);
}

/// 囲まれた所を薄く塗る濃さ。図形の線の色が分かるように、塗りの図形より薄くする。
const TINT_ALPHA: f32 = 0.2;

/// 塗りつぶしの濃さ（[`Hatch::face_percent`] の 50%）。薄く塗るときは、このぶんを割り戻す。
const SOLID_ALPHA: f32 = 0.5;
/// すき間の印と、すき間の端の間 [px]。
const GAP_MARGIN_PX: f32 = 8.0;
/// すき間の印の線の幅 [px]。
const GAP_STROKE_PX: f32 = 2.0;

/// 薄く塗って見せる所（囲まれた所・測っている所）。図面には入らない。
///
/// 塗るための形は、ここに覚えておく。
#[derive(Debug)]
pub struct Tint {
    hatch: Hatch,
    built: RefCell<Option<Built>>,
    /// 面積。頂点が多いと重いので、1 回だけ求める。
    area: OnceCell<Option<f64>>,
    /// 中の、相手のすぐ手前で切れている線の端（[`RegionShape::near_misses`]）。
    near_misses: Vec<Gap>,
}

impl Tint {
    pub fn new(loops: Vec<Polyline>) -> Self {
        let fill = HatchFill::Solid;
        Self {
            hatch: Hatch { loops, fill },
            built: RefCell::default(),
            area: OnceCell::new(),
            near_misses: Vec::new(),
        }
    }

    /// 囲まれた所。面積は `region` のものを使う（輪が互いに触れていると、輪から求め直した値はわずかにずれる）。
    pub fn of_region(mut region: RegionShape) -> Self {
        let area = OnceCell::from(Some(region.area()));
        let near_misses = std::mem::take(&mut region.near_misses);
        Self {
            area,
            near_misses,
            ..Self::new(region.into_loops())
        }
    }

    pub fn loops(&self) -> &[Polyline] {
        &self.hatch.loops
    }

    pub fn near_misses(&self) -> &[Gap] {
        &self.near_misses
    }

    /// 面積。輪が複雑すぎれば `None`。
    pub fn area(&self) -> Option<f64> {
        *self.area.get_or_init(|| self.hatch.area())
    }

    /// 輪の長さの合計（穴の縁も入る）。
    pub fn perimeter(&self) -> f64 {
        self.hatch.perimeter()
    }
}

/// 薄く塗る。
pub fn draw_tint(painter: &egui::Painter, vp: &Viewport, tint: &Tint, kind: TintKind) {
    let color = match kind {
        TintKind::Pointed => PREVIEW_COLOR,
        TintKind::Added => SELECTED_COLOR,
        TintKind::Removed => REMOVED_COLOR,
    };
    let Tint { hatch, built, .. } = tint;
    let mut built = built.borrow_mut();
    let built = match &mut *built {
        Some(built) if !built.is_stale(hatch, vp) => built,
        stale => stale.insert(Built::new(hatch, vp, false)),
    };
    // 塗りつぶしは、色をさらに薄めて描かれる。
    let color = color.gamma_multiply(TINT_ALPHA / SOLID_ALPHA);
    draw_built(painter, vp, hatch, built, color);
}

/// 線が届いていない所に印を付ける。狭いすき間も見つけられるように、すき間より大きな丸で囲む。
pub fn draw_gap(painter: &egui::Painter, vp: &Viewport, gap: &Gap) {
    draw_gap_in(painter, vp, gap, REMOVED_COLOR);
}

/// 離れていた端のうち、決めたら埋まる所の印。できあがる線と同じ琥珀色。
pub fn draw_bridged_gap(painter: &egui::Painter, vp: &Viewport, gap: &Gap) {
    draw_gap_in(painter, vp, gap, PREVIEW_COLOR);
}

fn draw_gap_in(painter: &egui::Painter, vp: &Viewport, gap: &Gap, color: egui::Color32) {
    // 画面のはるか外の座標を egui に渡さない。
    let Some(shown) = Line::new(gap.from, gap.to).clip_to(view_of(vp)) else {
        return;
    };
    let (a, b) = (vp.model_to_screen(shown.a), vp.model_to_screen(shown.b));
    let stroke = egui::Stroke::new(GAP_STROKE_PX, color);
    painter.line_segment([a, b], stroke);
    let radius = a.distance(b) / 2.0 + GAP_MARGIN_PX;
    painter.circle_stroke(a.lerp(b, 0.5), radius, stroke);
}

/// 模様の間隔を決めたときの、見本の幅 [px]。
const SAMPLE_WIDTH: f64 = 40.0;

/// 模様の見本を、`rect` いっぱいに描く。図面の塗りと同じ計算で描くので、絵と結果がずれない。
///
/// 小さい見本は、同じ絵を縮めたもの。
pub fn draw_hatch_sample(
    painter: &egui::Painter,
    rect: egui::Rect,
    pattern: HatchPattern,
    color: egui::Color32,
) {
    let mut vp = Viewport::default();
    vp.set_rect(rect);
    vp.look_at(Point2::ORIGIN, f64::from(rect.width()) / SAMPLE_WIDTH);
    let area = vp.visible_model_rect();
    let sample = Hatch {
        loops: vec![Polyline::rectangle(area.min, area.max)],
        fill: pattern.fill(pattern.first_angle(), pattern.spacing_px()),
    };
    let built = Built::new(&sample, &vp, false);
    draw_built(&painter.with_clip_rect(rect), &vp, &sample, &built, color);
}

/// 塗り 1 つを、GPU に渡す点の並びにする。答えは、並べた模様の線の数。
///
/// 線が `most` 本を超えるか、細かすぎて全部は作れない模様は `None`。見えている所の線だけを作るので、[`draw_cached`]
/// で描く。`key` は、図形と、その中の何番目の塗りか。
pub(super) fn place(
    points: &mut Points,
    cover: &Cover,
    faces: &Faces,
    key: (EntityId, usize),
    hatch: &Hatch,
    color: egui::Color32,
    most: usize,
) -> Option<usize> {
    let mut count = 0;
    let spacing = hatch.min_spacing();
    if let Some(spacing) = spacing.filter(|s| points.may_show(When::Coarse, *s)) {
        let lines = hatch.pattern_lines_in(cover.area)?;
        count = lines.len();
        if count > most {
            return None;
        }
        let pen = Pen::solid(color, Width::Pattern).shown(When::Coarse, spacing);
        for line in &lines {
            points.pattern_line(line, pen);
        }
    }
    // 模様を面で塗るのは、間隔が見えないときだけ。
    let (when, spacing) = spacing.map_or((When::Always, 0.0), |s| (When::Fine, s));
    if points.may_show(when, spacing) {
        let shade = shade_of(hatch);
        let (_, most_scale) = cover.shown_scales();
        match faces.get(key, hatch, most_scale) {
            Some(pieces) => {
                points.expect_faces(pieces.len());
                for piece in pieces.iter() {
                    points.face(piece, color, when, spacing, shade);
                }
            }
            None => {
                let color = color.gamma_multiply(px_to_f32(shade.percent) / 100.0);
                let pen = Pen::solid(color, Width::Pattern).shown(when, spacing);
                for l in &hatch.loops {
                    points.polyline(l, pen);
                }
            }
        }
    }
    Some(count)
}

/// 面で塗るときの濃さの変わり方。
fn shade_of(hatch: &Hatch) -> Shade {
    let shade = hatch.min_spacing().and_then(|spacing| {
        // 線に見えなくなる所での線の太さと、そこから 2 倍に縮小した所での太さ。
        let width = spacing * f64::from(PATTERN_STROKE_PX / MIN_PATTERN_PX);
        let (from, to) = (hatch.line_share(width)?, hatch.line_share(2.0 * width)?);
        Some(Shade {
            percent: (100.0 * from).min(127.0),
            power: (to / from).log2(),
        })
    });
    shade.unwrap_or(Shade {
        percent: f64::from(hatch.face_percent(0.0)),
        power: 0.0,
    })
}

/// 塗りの輪だけを描く（縁取り・選択の印）。
pub(super) fn draw_outline(painter: &impl Ink, vp: &Viewport, hatch: &Hatch, stroke: egui::Stroke) {
    for l in &hatch.loops {
        draw_polyline(painter, vp, l, stroke, LineType::Continuous);
    }
}

fn draw_built(
    painter: &impl Ink,
    vp: &Viewport,
    hatch: &Hatch,
    built: &Built,
    color: egui::Color32,
) {
    let view = view_of(vp);
    let lines = match built {
        Built::Lines { lines, .. } => lines,
        Built::Fill { pieces, .. } => {
            // 下の線や、同じ色の線が見えるように透かす。
            let percent = hatch.face_percent(vp.px_to_model_len(PATTERN_STROKE_PX));
            let color = color.gamma_multiply(f32::from(percent) / 100.0);
            match pieces {
                Some(pieces) => draw_pieces(painter, vp, pieces, view, color),
                None => draw_outline(
                    painter,
                    vp,
                    hatch,
                    egui::Stroke::new(PATTERN_STROKE_PX, color),
                ),
            }
            return;
        }
    };
    let stroke = egui::Stroke::new(PATTERN_STROKE_PX, color);
    for l in lines {
        if l.a == l.b {
            if view.contains(l.a) {
                painter.circle_filled(vp.model_to_screen(l.a), DOT_RADIUS_PX, color);
            }
        } else {
            draw_clipped_segment(painter, vp, l, stroke, LineType::Continuous);
        }
    }
}

fn draw_pieces(
    painter: &impl Ink,
    vp: &Viewport,
    pieces: &[Trapezoid],
    view: Aabb,
    color: egui::Color32,
) {
    let mut mesh = egui::Mesh::default();
    mesh.reserve_vertices(4 * pieces.len());
    mesh.reserve_triangles(2 * pieces.len());
    for piece in pieces {
        let [a, b, c, d] = *piece;
        let is_away = a.y > view.max.y
            || d.y < view.min.y
            || a.x.min(d.x) > view.max.x
            || b.x.max(c.x) < view.min.x;
        if is_away {
            continue;
        }
        if piece.iter().all(|p| view.contains(*p)) {
            push_convex(&mut mesh, vp, piece, color);
        } else {
            // 拡大すると画面のはるか外まで出る。その座標を egui に渡すと、形が崩れる。
            push_convex(&mut mesh, vp, &clip_convex(piece.to_vec(), view), color);
        }
    }
    if !mesh.is_empty() {
        painter.add(egui::Shape::mesh(mesh));
    }
}

fn push_convex(mesh: &mut egui::Mesh, vp: &Viewport, points: &[Point2], color: egui::Color32) {
    let Ok(first) = u32::try_from(mesh.vertices.len()) else {
        return;
    };
    let mut count = 0;
    for p in points {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: vp.model_to_screen(*p),
            uv: egui::epaint::WHITE_UV,
            color,
        });
        count += 1;
    }
    for i in 2..count {
        mesh.add_triangle(first, first + i - 1, first + i);
    }
}

/// 閉じた輪の点を、もとの線から `tolerance` より離れない範囲で減らす（Douglas–Peucker）。
fn simplified(points: &[Point2], tolerance: f64) -> Vec<Point2> {
    if points.len() < 4 {
        return points.to_vec();
    }
    // いちばん遠い点で 2 つの折れ線に分ける。
    let far = |from: Point2| {
        let distances = points.iter().map(|p| p.dist_sq(from)).enumerate();
        distances
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |d| d.0)
    };
    let half = far(points[0]);
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[half] = true;
    let at = |i: usize| points[i % points.len()];
    let mut stack = vec![(0, half), (half, points.len())];
    while let Some((from, to)) = stack.pop() {
        if to <= from + 1 {
            continue;
        }
        let chord = Line::new(at(from), at(to));
        let distances = (from + 1..to).map(|i| (i, chord.dist_to(at(i))));
        let Some((i, d)) = distances.max_by(|a, b| a.1.total_cmp(&b.1)) else {
            continue;
        };
        if d > tolerance {
            keep[i] = true;
            stack.push((from, i));
            stack.push((i, to));
        }
    }
    let kept = points.iter().zip(keep).filter(|(_, k)| *k);
    kept.map(|(p, _)| *p).collect()
}

#[cfg(test)]
mod tests;
