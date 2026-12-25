//! 文字の描画。線フォントの線を、つながった折れ線として描く。
//!
//! 線種は使わない。字の細かい線を破線にすると読めないため。

use super::curve;
use crate::viewport::Viewport;
use cad_core::geom::{Line, Vec2};
use cad_core::layer::LineType;
use cad_core::Text;

/// 画面での大文字の高さがこれより小さい文字は、字の代わりに行ごとの線 1 本で描く [px]。
///
/// これより小さいと字は読めない。図面全体を表示すると、読めない字の線が何百万本にもなる。
const READABLE_PX: f32 = 3.0;
/// 字の代わりの線の濃さ。字の線の隙間が見えない分、そのままの色では濃く見える。
const LINE_INSTEAD_OPACITY: f32 = 0.5;

/// 文字を描く。
pub(super) fn draw_text(painter: &egui::Painter, vp: &Viewport, text: &Text, stroke: egui::Stroke) {
    if vp.model_len_to_px(text.height) < READABLE_PX {
        draw_lines_instead(painter, vp, text, stroke);
        return;
    }
    text.for_each_stroke(&mut Vec::new(), |points| {
        curve::draw_open(painter, vp, points, stroke);
    });
}

/// 行ごとに、大文字の高さの真ん中を通る線を 1 本引く。
fn draw_lines_instead(painter: &egui::Painter, vp: &Viewport, text: &Text, stroke: egui::Stroke) {
    let stroke = egui::Stroke::new(
        stroke.width,
        stroke.color.gamma_multiply(LINE_INSTEAD_OPACITY),
    );
    let middle = Vec2::new(0.0, 0.5 * text.height);
    for line in text.layout().lines.iter().filter(|l| l.width > 0.0) {
        let from = line.origin + middle;
        let to = from + Vec2::new(line.width, 0.0);
        let line = Line::new(text.to_model(from), text.to_model(to));
        super::draw_clipped_segment(painter, vp, &line, stroke, LineType::Continuous);
    }
}

#[cfg(test)]
mod tests;
