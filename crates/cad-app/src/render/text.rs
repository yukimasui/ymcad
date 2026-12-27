//! 文字の描画。線フォントの線を、つながった折れ線として描く。
//!
//! 線種は使わない。字の細かい線を破線にすると読めないため。

use super::curve::SolidLines;
use super::ink::Ink;
use crate::viewport::Viewport;
use cad_core::geom::{Aabb, Line, Point2};
use cad_core::Text;

/// 読めないほど小さい字の代わりに引く線の濃さ。字の線の隙間が無い分、そのままの色では濃く見える。
pub(super) const LINE_INSTEAD_OPACITY: f32 = 0.5;
/// 大文字の高さがこれより小さい字は、[`SmallLines`] で描く [px]。
const SMALL_LETTER_PX: f32 = 12.0;
/// 大文字の高さがこれより小さい字は、薄くする [px]。線の間が画素より狭く、そのままの色ではつぶれて見える。
pub(super) const FADED_PX: f32 = 8.0;
/// [`SmallLines`] で描く線の、いちばん太いもの [px]。乗せたときの太い帯は、角が欠けて見えるので入れない。
const THIN_STROKE_PX: f32 = 2.5;

/// 前後の線の向きの余弦がこれより小さい角は、[`SmallLines`] の帯を切り離す（100 度ほどより急に曲がる角）。
pub(super) const SHARP_TURN: f32 = -0.2;

/// 文字を描く。
pub(super) fn draw_text(painter: &impl Ink, vp: &Viewport, text: &Text, mut stroke: egui::Stroke) {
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
/// 変換に時間を取られる。ここでは線ごとに、真ん中が濃く、外へ向かって消える帯を置く。
struct SmallLines<'a> {
    vp: &'a Viewport,
    /// 見えている範囲（モデル空間）。線幅ぶん広げてある。
    view: Aabb,
    color: egui::Color32,
    /// 線の真ん中から、消える所までの幅。
    half: f32,
    /// 線の点を、続けて並べたもの。三角形は、数が決まってから [`Self::draw`] でまとめて作る
    /// （頂点は場所を取るので、作りながら入れ物を伸ばすと、そのたびの写しで遅くなる）。
    points: Vec<egui::Pos2>,
    /// 線ごとの、`points` での終わり。
    ends: Vec<usize>,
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
            points: Vec::new(),
            ends: Vec::new(),
        }
    }

    fn add(&mut self, points: &[Point2]) {
        if points.iter().all(|p| self.view.contains(*p)) {
            self.push(points);
            return;
        }
        for pair in points.windows(2) {
            if let Some(seen) = Line::new(pair[0], pair[1]).clip_to(self.view) {
                self.push(&[seen.a, seen.b]);
            }
        }
    }

    fn push(&mut self, points: &[Point2]) {
        let on_screen = points.iter().map(|p| self.vp.model_to_screen(*p));
        self.points.extend(on_screen);
        self.ends.push(self.points.len());
    }

    fn draw(self, painter: &impl Ink) {
        if self.points.is_empty() {
            return;
        }
        let mut mesh = egui::Mesh::default();
        mesh.reserve_vertices(3 * self.points.len());
        mesh.reserve_triangles(4 * (self.points.len() - self.ends.len()));
        let vertex = |pos, color| egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color,
        };
        let clear = egui::Color32::TRANSPARENT;
        // 帯の切れ目を置く。`side` は、線の真ん中から端への向き。次の切れ目とつなぐなら `goes_on`。
        // 1 つずつ足す `colored_vertex` と `add_triangle` より、まとめて足すほうが速い。
        let mut next = 0;
        let mut cut = |p: egui::Pos2, side: egui::Vec2, goes_on: bool| {
            let side = side * self.half;
            mesh.vertices.extend_from_slice(&[
                vertex(p - side, clear),
                vertex(p, self.color),
                vertex(p + side, clear),
            ]);
            if goes_on {
                let triangles = [0, 1, 3, 1, 4, 3, 1, 2, 4, 2, 5, 4];
                mesh.indices.extend_from_slice(&triangles.map(|i| next + i));
            }
            next += 3;
        };
        let mut start = 0;
        for end in self.ends {
            let line = &self.points[start..end];
            start = end;
            let mut before: Option<egui::Vec2> = None;
            for (i, p) in line.iter().enumerate() {
                let after = line.get(i + 1).map(|q| (*q - *p).normalized().rot90());
                match (before, after) {
                    // 緩い角は、前後の帯の端が交わる所でつなぐ。
                    (Some(a), Some(b)) if a.dot(b) > SHARP_TURN => {
                        cut(*p, (a + b) / (1.0 + a.dot(b)), true);
                    }
                    // 尖った角でつなぐと、「4」や「A」の先が伸びるか、細って消える。
                    (Some(a), Some(b)) => {
                        cut(*p, a, false);
                        cut(*p, b, true);
                    }
                    (Some(a), None) => cut(*p, a, false),
                    (None, Some(b)) => cut(*p, b, true),
                    (None, None) => {}
                }
                before = after;
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests;
