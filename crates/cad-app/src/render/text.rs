//! 文字の描画。線フォントの線を、つながった折れ線として描く。
//!
//! 線種は使わない。字の細かい線を破線にすると読めないため。

use super::curve::SolidLines;
use crate::viewport::Viewport;
use cad_core::geom::{Aabb, Line, Point2};
use cad_core::Text;

/// 読めないほど小さい字の代わりに引く線の濃さ。字の線の隙間が無い分、そのままの色では濃く見える。
const LINE_INSTEAD_OPACITY: f32 = 0.5;
/// 大文字の高さがこれより小さい字は、[`SmallLines`] で描く [px]。
const SMALL_LETTER_PX: f32 = 12.0;
/// 大文字の高さがこれより小さい字は、薄くする [px]。線の間が画素より狭く、そのままの色ではつぶれて見える。
const FADED_PX: f32 = 8.0;
/// [`SmallLines`] で描く線の、いちばん太いもの [px]。乗せたときの太い帯は、角が欠けて見えるので入れない。
const THIN_STROKE_PX: f32 = 2.5;

/// 文字を描く。
pub(super) fn draw_text(
    painter: &egui::Painter,
    vp: &Viewport,
    text: &Text,
    mut stroke: egui::Stroke,
) {
    let px = vp.px_to_model_len(1.0);
    let height = vp.model_len_to_px(text.height);
    if !text.is_readable_at(px) {
        stroke.color = stroke.color.gamma_multiply(LINE_INSTEAD_OPACITY);
    } else if height < SMALL_LETTER_PX && stroke.width <= THIN_STROKE_PX {
        stroke.color = stroke.color.gamma_multiply((height / FADED_PX).min(1.0));
        let mut lines = SmallLines::new(vp, stroke, 1.0 / painter.pixels_per_point());
        text.for_each_visible_stroke(px, |points| lines.add(points));
        lines.draw(painter);
        return;
    }
    let mut lines = SolidLines::new(vp, stroke);
    text.for_each_visible_stroke(px, |points| lines.add(points));
    lines.draw(painter);
}

/// 小さい字の線。三角形を直接並べて、1 つの文字を 1 つの図形にまとめる。
///
/// 折れ線を 1 本ずつ egui に渡すと、小さい字の何千個もある図面では、線の数だけの入れ物と三角形への
/// 変換に時間を取られる。ここでは区間ごとに、真ん中が濃く、外へ向かって消える帯を置く。角のつなぎ目は
/// 作らない（小さい字では見えない）。
struct SmallLines<'a> {
    vp: &'a Viewport,
    /// 見えている範囲（モデル空間）。線幅ぶん広げてある。
    view: Aabb,
    color: egui::Color32,
    /// 線の真ん中から、消える所までの幅。
    half: f32,
    mesh: egui::Mesh,
    /// `mesh` の頂点の数。
    vertices: u32,
}

impl<'a> SmallLines<'a> {
    /// `pixel` は、画面の 1 画素の幅。
    fn new(vp: &'a Viewport, stroke: egui::Stroke, pixel: f32) -> Self {
        let margin = vp.px_to_model_len(stroke.width);
        Self {
            vp,
            view: vp.visible_model_rect().expanded(margin),
            color: stroke.color,
            half: 0.5 * (stroke.width + pixel),
            mesh: egui::Mesh::default(),
            vertices: 0,
        }
    }

    fn add(&mut self, points: &[Point2]) {
        let is_inside = points.iter().all(|p| self.view.contains(*p));
        for pair in points.windows(2) {
            let line = Line::new(pair[0], pair[1]);
            let seen = if is_inside {
                Some(line)
            } else {
                line.clip_to(self.view)
            };
            if let Some(seen) = seen {
                let (a, b) = (seen.a, seen.b);
                self.band(self.vp.model_to_screen(a), self.vp.model_to_screen(b));
            }
        }
    }

    /// `a` から `b` への帯。
    fn band(&mut self, a: egui::Pos2, b: egui::Pos2) {
        let side = (b - a).normalized().rot90() * self.half;
        if side == egui::Vec2::ZERO {
            return;
        }
        let clear = egui::Color32::TRANSPARENT;
        for (offset, color) in [
            (-side, clear),
            (egui::Vec2::ZERO, self.color),
            (side, clear),
        ] {
            self.mesh.colored_vertex(a + offset, color);
            self.mesh.colored_vertex(b + offset, color);
        }
        let first = self.vertices;
        for i in [first, first + 2] {
            self.mesh.add_triangle(i, i + 1, i + 2);
            self.mesh.add_triangle(i + 1, i + 3, i + 2);
        }
        self.vertices += 6;
    }

    fn draw(self, painter: &egui::Painter) {
        if !self.mesh.is_empty() {
            painter.add(egui::Shape::mesh(self.mesh));
        }
    }
}

#[cfg(test)]
mod tests;
