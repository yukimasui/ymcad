//! 紙の見本。PDF と同じ線と塗りの列（[`Sheet`]）から描く。

use cad_core::geom::{Aabb, Point2};
use cad_core::pdf::{Mark, MarkKind, Paper, Sheet, Step};
use egui::epaint::{Mesh, TessellationOptions, Tessellator};
use egui::{Color32, Pos2, Shape, Stroke};

use crate::viewport::Viewport;

/// 見本の線の、いちばん細い太さ [px]。本当の太さ（A3 で 0.3px ほど）では、薄くて読めない。
const THINNEST_PX: f32 = 0.9;
/// 破線の切れ目がこれより短いなら、実線で描く [px]。
const SHORTEST_DASH_PX: f64 = 1.5;
/// 紙からはみ出した範囲を、紙の辺のこの割合まで見せる。
const BEYOND_PAPER: f64 = 0.35;
/// はみ出しの枠の色。
const OVER: Color32 = Color32::from_rgb(0xff, 0x45, 0x3a);

/// 見本の絵。作り直すのは、紙か場所が変わったときだけ。
#[derive(Debug)]
pub struct Picture {
    rect: egui::Rect,
    pixels_per_point: f32,
    shape: Shape,
}

/// 紙の座標 [mm] から画面への対応。範囲がはみ出していれば、はみ出した所も少し見えるように引く。
pub fn view(rect: egui::Rect, paper: Paper, area: Option<Aabb>) -> Viewport {
    let mut bounds = paper.rect();
    if let Some(area) = area {
        let limit = bounds.expanded(paper.width.max(paper.height) * BEYOND_PAPER);
        bounds = bounds.union(Aabb::new(
            clamped(area.min, limit),
            clamped(area.max, limit),
        ));
    }
    let mut view = Viewport::default();
    view.set_rect(rect);
    view.zoom_to_fit(bounds, 0.03);
    view
}

fn clamped(p: Point2, limit: Aabb) -> Point2 {
    Point2::new(
        p.x.clamp(limit.min.x, limit.max.x),
        p.y.clamp(limit.min.y, limit.max.y),
    )
}

fn to_screen(view: &Viewport, rect: Aabb) -> egui::Rect {
    egui::Rect::from_two_pos(
        view.model_to_screen(rect.min),
        view.model_to_screen(rect.max),
    )
}

/// 白い紙と、余白の線。
pub fn paint_paper(painter: &egui::Painter, view: &Viewport, paper: Paper, margin: f64) {
    let rect = to_screen(view, paper.rect());
    let shadow = Color32::from_black_alpha(90);
    painter.rect_filled(rect.translate(egui::vec2(3.0, 3.0)), 0.0, shadow);
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    if margin > 0.0 && 2.0 * margin < paper.width.min(paper.height) {
        let inside = to_screen(view, paper.rect().expanded(-margin));
        let line = Stroke::new(1.0, Color32::from_gray(0xdc));
        painter.rect_stroke(inside, 0.0, line, egui::StrokeKind::Middle);
    }
}

/// 範囲が紙からはみ出しているときの赤い枠。
pub fn paint_overflow(painter: &egui::Painter, view: &Viewport, sheet: &Sheet) {
    let rect = to_screen(view, sheet.placed.area_on_paper());
    // 遠くの角は画面の外。枠の線だけが見えればよいので、少し外で止める。
    let rect = rect.intersect(painter.clip_rect().expand(10.0));
    painter.rect_filled(rect, 0.0, OVER.gamma_multiply(0.12));
    let line = Stroke::new(2.0, OVER);
    painter.rect_stroke(rect, 0.0, line, egui::StrokeKind::Inside);
}

/// 線と塗り。`cache` に、前と同じ場所の絵があれば使う（呼ぶ側は、紙が変わったら空にする）。
pub fn paint_marks(
    painter: &egui::Painter,
    view: &Viewport,
    sheet: &Sheet,
    cache: &mut Option<Picture>,
) {
    let pixels_per_point = painter.ctx().pixels_per_point();
    let same = |picture: &&mut Picture| {
        picture.rect == view.rect()
            && picture.pixels_per_point.to_bits() == pixels_per_point.to_bits()
    };
    let shape = match cache.as_mut().filter(same) {
        Some(picture) => picture.shape.clone(),
        None => {
            let shape = Shape::mesh(mesh(sheet, view, pixels_per_point));
            *cache = Some(Picture {
                rect: view.rect(),
                pixels_per_point,
                shape: shape.clone(),
            });
            shape
        }
    };
    let clip = to_screen(view, sheet.clip).intersect(painter.clip_rect());
    painter.with_clip_rect(clip).add(shape);
}

/// 全部の線と塗りを 1 つの網にする。毎フレーム作り直すと、図形の多い図面で窓が重くなる。
fn mesh(sheet: &Sheet, view: &Viewport, pixels_per_point: f32) -> Mesh {
    let mut out = Mesh::default();
    let mut tessellator = Tessellator::new(
        pixels_per_point,
        TessellationOptions::default(),
        [1, 1],
        Vec::new(),
    );
    let width = view.model_len_to_px(sheet.line_width).max(THINNEST_PX);
    for mark in &sheet.marks {
        let (r, g, b) = mark.rgb;
        let color = Color32::from_rgb(r, g, b);
        match mark.kind {
            MarkKind::Line(dashes) => {
                let stroke = Stroke::new(width, color);
                for points in subpaths(mark, view) {
                    let points: Vec<Pos2> =
                        points.iter().map(|p| view.model_to_screen(*p)).collect();
                    for shape in line(points, stroke, dashes, view) {
                        tessellator.tessellate_shape(shape, &mut out);
                    }
                }
            }
            MarkKind::Fill => fill(&subpaths(mark, view), color, view, &mut out),
        }
    }
    out
}

/// 線 1 本。破線は、紙の mm を画面の長さに直す。
fn line(points: Vec<Pos2>, stroke: Stroke, dashes: &[f64], view: &Viewport) -> Vec<Shape> {
    let is_visible = |d: &f64| d * view.scale() >= SHORTEST_DASH_PX;
    if dashes.is_empty() || !dashes.iter().all(is_visible) {
        return vec![Shape::line(points, stroke)];
    }
    let px = |i: usize| {
        let lengths = dashes.iter().skip(i).step_by(2);
        lengths
            .map(|d| view.model_len_to_px(*d))
            .collect::<Vec<f32>>()
    };
    Shape::dashed_line_with_offset(&points, stroke, &px(0), &px(1), 0.0)
}

/// 道のりを、つながった折れ線に分ける（紙の座標）。
fn subpaths(mark: &Mark, view: &Viewport) -> Vec<Vec<Point2>> {
    let mut out: Vec<Vec<Point2>> = Vec::new();
    for step in &mark.path {
        if let Step::Move(p) = step {
            out.push(vec![*p]);
            continue;
        }
        let Some(path) = out.last_mut() else {
            continue;
        };
        let (first, at) = (path[0], path[path.len() - 1]);
        match *step {
            Step::Move(_) => {}
            Step::Line(p) => path.push(p),
            Step::Curve(a, b, end) => {
                let length = at.dist(end) * view.scale();
                let mut pieces = 1_u32;
                while f64::from(pieces * pieces) < length && pieces < 64 {
                    pieces += 1;
                }
                path.extend((1..=pieces).map(|i| {
                    let t = f64::from(i) / f64::from(pieces);
                    let (ab, bc, cd) = (at.lerp(a, t), a.lerp(b, t), b.lerp(end, t));
                    ab.lerp(bc, t).lerp(bc.lerp(cd, t), t)
                }));
            }
            Step::Close => path.push(first),
        }
    }
    out
}

/// 輪の中を塗る（偶奇）。頂点の高さで横に切り、帯ごとに、辺と辺の間を台形にする。
///
/// へこんだ形や穴でも正しく塗れる（egui が塗れるのは、へこみの無い多角形だけ）。
fn fill(loops: &[Vec<Point2>], color: Color32, view: &Viewport, out: &mut Mesh) {
    let mut heights: Vec<f64> = loops.iter().flatten().map(|p| p.y).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup();
    for band in heights.windows(2) {
        let (low, high) = (band[0], band[1]);
        // 帯の下・上の縁での、辺の横の位置。
        let mut sides: Vec<(f64, f64)> = Vec::new();
        for edge in loops.iter().flat_map(|points| points.windows(2)) {
            let (a, b) = if edge[0].y <= edge[1].y {
                (edge[0], edge[1])
            } else {
                (edge[1], edge[0])
            };
            if a.y <= low && high <= b.y {
                let x = |y: f64| a.lerp(b, (y - a.y) / (b.y - a.y)).x;
                sides.push((x(low), x(high)));
            }
        }
        sides.sort_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
        for pair in sides.as_chunks::<2>().0 {
            let corners = [
                Point2::new(pair[0].0, low),
                Point2::new(pair[1].0, low),
                Point2::new(pair[1].1, high),
                Point2::new(pair[0].1, high),
            ];
            let first = u32::try_from(out.vertices.len()).unwrap_or(u32::MAX);
            for p in corners {
                out.colored_vertex(view.model_to_screen(p), color);
            }
            out.add_triangle(first, first + 1, first + 2);
            out.add_triangle(first, first + 2, first + 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn square(x: f64, y: f64, side: f64) -> Vec<Point2> {
        vec![
            p(x, y),
            p(x + side, y),
            p(x + side, y + side),
            p(x, y + side),
            p(x, y),
        ]
    }

    /// 1mm が 1px の見え方。
    fn one_to_one() -> Viewport {
        let mut view = Viewport::default();
        view.set_rect(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(100.0, 100.0),
        ));
        view
    }

    fn area(mesh: &Mesh) -> f32 {
        let at = |i: u32| mesh.vertices[usize::try_from(i).expect("小さい")].pos;
        let triangles = mesh.indices.as_chunks::<3>().0.iter();
        triangles
            .map(|t| {
                let (u, v) = (at(t[1]) - at(t[0]), at(t[2]) - at(t[0]));
                (u.x * v.y - u.y * v.x).abs() / 2.0
            })
            .sum()
    }

    /// 穴とへこみは塗らない。
    #[test]
    fn a_fill_leaves_holes_and_dents() {
        let filled = |loops: &[Vec<Point2>]| {
            let mut mesh = Mesh::default();
            fill(loops, Color32::BLACK, &one_to_one(), &mut mesh);
            area(&mesh)
        };
        assert!((filled(&[square(0.0, 0.0, 10.0)]) - 100.0).abs() < 0.01);
        let with_hole = [square(0.0, 0.0, 10.0), square(3.0, 3.0, 4.0)];
        assert!((filled(&with_hole) - 84.0).abs() < 0.01);
        let dented = vec![
            p(0.0, 0.0),
            p(10.0, 0.0),
            p(5.0, 5.0),
            p(10.0, 10.0),
            p(0.0, 10.0),
            p(0.0, 0.0),
        ];
        assert!((filled(&[dented]) - 75.0).abs() < 0.01);
    }

    /// はみ出した範囲は見えるが、どんなに大きくても紙が見えなくならない。
    #[test]
    fn a_huge_overflow_keeps_the_paper_in_sight() {
        let rect = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0));
        let paper = Paper::new(420.0, 297.0);
        let huge = Aabb::new(p(-1.0e9, -1.0e9), p(1.0e9, 1.0e9));
        let plain = view(rect, paper, None);
        let over = view(rect, paper, Some(huge));
        assert!(over.scale() < plain.scale());
        assert!(over.model_len_to_px(paper.width) > 150.0);
    }
}
