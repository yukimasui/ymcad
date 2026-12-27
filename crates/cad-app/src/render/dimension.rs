//! 寸法の描画。
//!
//! 寸法線と補助線は細い実線で描くもの（JIS B 0001）なので、線種は使わない。

use super::ink::Ink;
use super::{curve, draw_clipped_segment, text};
use crate::viewport::Viewport;
use cad_core::dimension::DimParts;
use cad_core::geom::{Aabb, Point2};
use cad_core::layer::LineType;

/// 矢印がこれより小さく見えるときは描かない [px]。
pub(super) const MIN_FILL_PX: f32 = 1.5;
/// 黒丸を多角形に割るときの、弧と弦の離れ [px]。
const DISC_SAGITTA_PX: f32 = 0.2;

/// 展開した寸法を描く。
pub(super) fn draw_parts(
    painter: &impl Ink,
    vp: &Viewport,
    parts: &DimParts,
    stroke: egui::Stroke,
) {
    for l in &parts.lines {
        draw_clipped_segment(painter, vp, l, stroke, LineType::Continuous);
    }
    for a in &parts.arcs {
        curve::draw_arc(painter, vp, a, stroke, LineType::Continuous);
    }
    let view = vp.visible_model_rect().expanded(vp.px_to_model_len(1.0));
    for fill in &parts.fills {
        let outline = fill.outline(vp.px_to_model_len(DISC_SAGITTA_PX));
        let size = Aabb::from_points(outline.iter().copied()).size();
        if vp.model_len_to_px(size.len()) < MIN_FILL_PX {
            continue;
        }
        // 拡大すると画面のはるか外まで出る。その座標を egui に渡すと、形が崩れる。
        let seen = clip_convex(outline, view);
        if seen.len() >= 3 {
            let points = seen.into_iter().map(|p| vp.model_to_screen(p)).collect();
            let shape = egui::Shape::convex_polygon(points, stroke.color, egui::Stroke::NONE);
            painter.add(shape);
        }
    }
    text::draw_text(painter, vp, &parts.text, stroke);
}

/// 凸な多角形の、`rect` に入っている所。
pub(super) fn clip_convex(mut points: Vec<Point2>, rect: Aabb) -> Vec<Point2> {
    if points.iter().all(|p| rect.contains(*p)) {
        return points;
    }
    // 4 つの辺の、内側までの距離（内側が正）。
    let sides: [fn(Point2, Aabb) -> f64; 4] = [
        |p, r| p.x - r.min.x,
        |p, r| r.max.x - p.x,
        |p, r| p.y - r.min.y,
        |p, r| r.max.y - p.y,
    ];
    for inside in sides {
        let mut kept = Vec::with_capacity(points.len() + 1);
        for (i, &p) in points.iter().enumerate() {
            let q = points[(i + 1) % points.len()];
            let (from, to) = (inside(p, rect), inside(q, rect));
            if from >= 0.0 {
                kept.push(p);
            }
            if (from >= 0.0) != (to >= 0.0) {
                kept.push(p.lerp(q, from / (from - to)));
            }
        }
        points = kept;
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_arrow_is_cut_to_the_view() {
        let view = Aabb::new(Point2::new(0.0, 0.0), Point2::new(10.0, 10.0));
        let p = Point2::new;
        let cut = clip_convex(vec![p(5.0, 5.0), p(1.0e6, 1.0e5), p(1.0e6, -1.0e5)], view);
        assert!(cut.len() >= 3);
        assert!(cut.iter().all(|q| view.expanded(0.001).contains(*q)));
        assert!(cut.contains(&p(5.0, 5.0)));
        assert!(clip_convex(vec![p(20.0, 0.0), p(30.0, 1.0), p(30.0, 0.0)], view).is_empty());
    }
}
