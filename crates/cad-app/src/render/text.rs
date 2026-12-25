//! 文字の描画。線フォントの線を、つながった折れ線として描く。
//!
//! 線種は使わない。字の細かい線を破線にすると読めないため。

use super::curve::SolidLines;
use crate::viewport::Viewport;
use cad_core::Text;

/// 読めないほど小さい字の代わりに引く線の濃さ。字の線の隙間が無い分、そのままの色では濃く見える。
const LINE_INSTEAD_OPACITY: f32 = 0.5;

/// 文字を描く。
pub(super) fn draw_text(
    painter: &egui::Painter,
    vp: &Viewport,
    text: &Text,
    mut stroke: egui::Stroke,
) {
    let px = vp.px_to_model_len(1.0);
    if !text.is_readable_at(px) {
        stroke.color = stroke.color.gamma_multiply(LINE_INSTEAD_OPACITY);
    }
    let mut lines = SolidLines::new(vp, stroke);
    text.for_each_visible_stroke(px, |points| lines.add(points));
    lines.draw(painter);
}

#[cfg(test)]
mod tests;
