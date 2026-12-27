//! ポリラインの辺の途中のグリップを、辺に沿った横長の四角で描く（Issue #87）。
//!
//! 線分 4 本の矩形とポリラインの矩形は、どちらも四角が 8 個で同じに見えるのに、辺の途中を引いたときの動きが
//! 違う（線分は丸ごと動き、ポリラインはその辺だけが動く）。形を変えて、引く前に見分けられるようにする。

use cad_core::{Document, Geometry};

use super::{Grip, GripGroup, Handle};
use crate::render::{
    GRIP_BORDER_COLOR, GRIP_COLOR, GRIP_HOT_COLOR, GRIP_HOVER_COLOR, GRIP_HOVER_PX, GRIP_PX,
};
use crate::viewport::Viewport;

/// 長さと太さの、四角のグリップの一辺に対する倍率。
const LONG: f32 = 1.75;
const THICK: f32 = 0.7;

/// 横長の四角で描くグリップか。
#[must_use]
pub fn is_edge(handle: Handle) -> bool {
    matches!(handle, Handle::Edge(_) | Handle::Bulge(_))
}

/// `grips` のうちの辺の途中のグリップを描く。`hovered` は乗せている束、`hot` は掴んでいる束。
pub fn draw(
    painter: &egui::Painter,
    vp: &Viewport,
    doc: &Document,
    grips: &[Grip],
    hovered: Option<&GripGroup>,
    hot: &[Grip],
) {
    let same = |a: &Grip, b: &Grip| a.id == b.id && a.handle == b.handle;
    let in_hovered = |g: &Grip| hovered.is_some_and(|h| h.grips().iter().any(|o| same(o, g)));
    let mark = |g: &Grip, size: f32, color| {
        if let Some(corners) = corners(vp, doc, g, size) {
            let border = egui::Stroke::new(1.0, GRIP_BORDER_COLOR);
            painter.add(egui::Shape::convex_polygon(corners.to_vec(), color, border));
        }
    };
    for g in grips.iter().filter(|g| is_edge(g.handle)) {
        if !hot.iter().any(|h| same(h, g)) && !in_hovered(g) {
            mark(g, GRIP_PX, GRIP_COLOR);
        }
    }
    let hovered = hovered.map(GripGroup::representative);
    if let Some(g) = hovered.filter(|g| is_edge(g.handle)) {
        mark(&g, GRIP_HOVER_PX, GRIP_HOVER_COLOR);
    }
    if let Some(g) = hot.first().filter(|g| is_edge(g.handle)) {
        mark(g, GRIP_PX, GRIP_HOT_COLOR);
    }
}

/// 辺（円弧の区間では弦）に沿った四角の、画面上の 4 つの角。画面の外なら `None`。
fn corners(vp: &Viewport, doc: &Document, grip: &Grip, size: f32) -> Option<[egui::Pos2; 4]> {
    let (Handle::Edge(i) | Handle::Bulge(i)) = grip.handle else {
        return None;
    };
    let Geometry::Polyline(p) = &doc.entities().get(grip.id)?.geom else {
        return None;
    };
    let ends = [i, (i + 1) % p.vertices.len()].map(|i| p.vertices.get(i));
    let [from, to] = [ends[0]?, ends[1]?].map(|v| vp.model_to_screen(v.point));
    let at = vp.model_to_screen(grip.at);
    if !vp.rect().expand(GRIP_HOVER_PX * LONG).contains(at) {
        return None;
    }
    let along = (to - from).normalized() * (size * LONG / 2.0);
    let across = (to - from).normalized().rot90() * (size * THICK / 2.0);
    Some([
        at - along - across,
        at + along - across,
        at + along + across,
        at - along + across,
    ])
}
