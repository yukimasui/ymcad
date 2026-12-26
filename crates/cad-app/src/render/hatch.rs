//! 塗りの描画（ADR-0062）。
//!
//! 塗る台形と模様の線は、図形と拡大の段階ごとに覚えておく（[`HatchShapes`]）。輪の頂点が何千あっても、
//! 作り直すのは図面が変わったときと、2 倍以上に拡大・縮小したときだけになる。

use std::collections::HashMap;

use super::dimension::clip_convex;
use super::{draw_clipped_segment, draw_polyline};
use crate::viewport::Viewport;
use cad_core::geom::fill::{self, Trapezoid};
use cad_core::geom::{Aabb, Hatch, HatchFill, Line, Point2};
use cad_core::layer::LineType;
use cad_core::EntityId;

/// 塗りつぶしの濃さ。下の線や、同じ色の線が見えるように透かす。
const SOLID_ALPHA: f32 = 0.5;
/// 線にすると潰れる模様の代わりに敷く、塗りの濃さ。
const FINE_ALPHA: f32 = 0.25;
/// 模様の繰り返しがこれより細かく見えるときは、線にしない [px]。
const MIN_PATTERN_PX: f32 = 3.0;
/// 模様の線の幅 [px]。図形の線より細くして、縁の線を目立たせる。
const PATTERN_STROKE_PX: f32 = 1.0;
/// 模様の点の半径 [px]。
const DOT_RADIUS_PX: f32 = 1.0;
/// 塗るために輪を簡単にするときの、もとの形からのずれ [px]。
const TOLERANCE_PX: f64 = 0.25;

/// 塗りを描くための形。
#[derive(Debug)]
struct Built {
    /// 塗る台形を作った拡大の段階。模様を線で描くなら `None`（線は、どの拡大でも同じ）。
    level: Option<i32>,
    /// 塗りつぶしか、細かすぎる模様のときの台形。
    pieces: Vec<Trapezoid>,
    /// 模様の線。塗りつぶしなら空。全体では多すぎるときは `None`。
    lines: Option<Vec<Line>>,
}

/// 塗りを描くための形の控え。図面が変わったら捨てる。
#[derive(Debug, Default)]
pub struct HatchShapes {
    /// 図形と、その中の何番目の塗りか（コンポーネントの配置には、いくつも入る）。
    built: HashMap<(EntityId, usize), Built>,
    /// 作った回数（テスト用）。
    #[cfg(test)]
    pub(crate) made: usize,
}

impl HatchShapes {
    pub fn clear(&mut self) {
        self.built.clear();
    }

    fn get(&mut self, key: (EntityId, usize), hatch: &Hatch, vp: &Viewport) -> &Built {
        let level = level_for(hatch, vp);
        let is_stale = self.built.get(&key).is_none_or(|b| b.level != level);
        if is_stale {
            #[cfg(test)]
            {
                self.made += 1;
            }
            self.built.insert(key, Built::new(hatch, level));
        }
        &self.built[&key]
    }
}

/// 塗る台形を作るときの拡大の段階。模様を線で描けるなら `None`。
fn level_for(hatch: &Hatch, vp: &Viewport) -> Option<i32> {
    let shows_lines = hatch.fill != HatchFill::Solid && !is_fine(hatch, vp);
    (!shows_lines).then(|| level_of(vp.scale()))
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
    fn new(hatch: &Hatch, level: Option<i32>) -> Self {
        let Some(at) = level else {
            return Self {
                level,
                pieces: Vec::new(),
                lines: hatch.pattern_lines(),
            };
        };
        // 段階の中でいちばん拡大したときの細かさ。同じ段階の中では、必要より粗くならない。
        let tolerance = TOLERANCE_PX / 2.0_f64.powi(at);
        let rings = hatch.loops.iter().map(|l| {
            let points = l.tessellate(tolerance);
            simplified(&points, tolerance)
        });
        Self {
            level,
            pieces: fill::trapezoids(&rings.collect::<Vec<_>>()),
            lines: Some(Vec::new()),
        }
    }
}

/// 模様が細かすぎて、線に見えないか。
fn is_fine(hatch: &Hatch, vp: &Viewport) -> bool {
    let limit = vp.px_to_model_len(MIN_PATTERN_PX);
    hatch.min_spacing().is_some_and(|repeat| repeat < limit)
}

/// 塗り 1 つを描く。`part` は、同じ図形の中の何番目の塗りか。
pub(super) fn draw_cached(
    painter: &egui::Painter,
    vp: &Viewport,
    shapes: &mut HatchShapes,
    key: (EntityId, usize),
    hatch: &Hatch,
    color: egui::Color32,
) {
    draw_built(painter, vp, hatch, shapes.get(key, hatch, vp), color);
}

/// 図面にまだ無い塗り（仮の形）を描く。
pub(super) fn draw_loose(
    painter: &egui::Painter,
    vp: &Viewport,
    hatch: &Hatch,
    color: egui::Color32,
) {
    let built = Built::new(hatch, level_for(hatch, vp));
    draw_built(painter, vp, hatch, &built, color);
}

/// 塗りの輪だけを描く（縁取り・選択の印）。
pub(super) fn draw_outline(
    painter: &egui::Painter,
    vp: &Viewport,
    hatch: &Hatch,
    stroke: egui::Stroke,
) {
    for l in &hatch.loops {
        draw_polyline(painter, vp, l, stroke, LineType::Continuous);
    }
}

fn draw_built(
    painter: &egui::Painter,
    vp: &Viewport,
    hatch: &Hatch,
    built: &Built,
    color: egui::Color32,
) {
    let view = vp.visible_model_rect().expanded(vp.px_to_model_len(2.0));
    if !built.pieces.is_empty() {
        let alpha = if hatch.fill == HatchFill::Solid {
            SOLID_ALPHA
        } else {
            FINE_ALPHA
        };
        draw_pieces(
            painter,
            vp,
            &built.pieces,
            view,
            color.gamma_multiply(alpha),
        );
    }
    let seen;
    let lines = match &built.lines {
        Some(lines) => lines,
        // 拡大して、見えているのが一部だけのとき。
        None => {
            seen = hatch.pattern_lines_in(view).unwrap_or_default();
            &seen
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
    painter: &egui::Painter,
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
