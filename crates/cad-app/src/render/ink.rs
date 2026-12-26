//! 図形を描く先。egui の [`egui::Painter`] か、描いたものを覚えておくための [`MeshInk`]。

use std::cell::RefCell;

use egui::emath::GuiRounding as _;
use egui::epaint::{TessellationOptions, Tessellator, Vertex, WHITE_UV};

/// 図形を描く先。
pub trait Ink {
    fn pixels_per_point(&self) -> f32;

    fn add(&self, shape: egui::Shape);

    fn extend(&self, shapes: Vec<egui::Shape>) {
        for shape in shapes {
            self.add(shape);
        }
    }

    fn line_segment(&self, ends: [egui::Pos2; 2], stroke: egui::Stroke) {
        self.add(egui::Shape::line_segment(ends, stroke));
    }

    fn circle_filled(&self, center: egui::Pos2, radius: f32, color: egui::Color32) {
        self.add(egui::Shape::circle_filled(center, radius, color));
    }
}

impl Ink for egui::Painter {
    fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point()
    }

    fn add(&self, shape: egui::Shape) {
        self.add(shape);
    }

    fn extend(&self, shapes: Vec<egui::Shape>) {
        self.extend(shapes);
    }
}

/// egui が線を三角形にするときの決まり。これが変わったら、[`MeshInk`] で作ったものは使えない。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InkOptions {
    pub pixels_per_point: f32,
    /// この外にしか掛からない図形は、描いても捨てられる。
    pub clip_rect: egui::Rect,
    tessellation: TessellationOptions,
}

impl InkOptions {
    /// `painter` に描いたものを、egui が三角形にするときの決まり。
    pub fn of(painter: &egui::Painter) -> Self {
        Self {
            pixels_per_point: painter.pixels_per_point(),
            clip_rect: painter.clip_rect(),
            tessellation: painter.ctx().tessellation_options(|options| *options),
        }
    }
}

/// 描いた図形を、その場で三角形にしてためる。同じものを何度も描くときは、ためたものを渡せば速い。
///
/// 三角形は、[`egui::Painter`] に描いて egui に任せたときと**同じ**になる。
pub struct MeshInk {
    options: InkOptions,
    made: RefCell<Made>,
}

struct Made {
    tessellator: Tessellator,
    /// 描き終えたもの。`open` より下。
    done: Vec<egui::Shape>,
    open: egui::Mesh,
}

impl MeshInk {
    pub fn new(options: InkOptions) -> Self {
        // 字と丸の絵の場所は、そのまま渡すもの（[`Ink::add`]）にしか要らない。
        let mut tessellator = Tessellator::new(
            options.pixels_per_point,
            options.tessellation,
            [1, 1],
            Vec::new(),
        );
        tessellator.set_clip_rect(options.clip_rect);
        Self {
            options,
            made: RefCell::new(Made {
                tessellator,
                done: Vec::new(),
                open: egui::Mesh::default(),
            }),
        }
    }

    /// 描いたもの。描いた順。
    pub fn finish(self) -> Vec<egui::Shape> {
        let mut made = self.made.into_inner();
        made.close();
        made.done
    }

    /// egui が画素に合わせた後の、線の両端。
    ///
    /// ちょうど縦か横の線だけは、にじまないように画素へ寄せられる。
    fn snapped(&self, [mut a, mut b]: [egui::Pos2; 2], stroke: egui::Stroke) -> [egui::Pos2; 2] {
        let options = &self.options;
        if !options.tessellation.round_line_segments_to_pixels {
            return [a, b];
        }
        let per_point = options.pixels_per_point;
        let quarter = 0.25 * self.feathering();
        let ends = |from: &mut f32, to: &mut f32| {
            let inward = if *from < *to { quarter } else { -quarter };
            *from = (*from + inward).round_to_pixel_center(per_point);
            *to = (*to - inward).round_to_pixel_center(per_point);
        };
        if a.x == b.x {
            stroke.round_center_to_pixel(per_point, &mut a.x);
            b.x = a.x;
            ends(&mut a.y, &mut b.y);
        }
        if a.y == b.y {
            stroke.round_center_to_pixel(per_point, &mut a.y);
            b.y = a.y;
            ends(&mut a.x, &mut b.x);
        }
        [a, b]
    }

    /// 線の縁のぼかしの幅。
    fn feathering(&self) -> f32 {
        let options = &self.options.tessellation;
        if options.feathering {
            options.feathering_size_in_pixels * (1.0 / self.options.pixels_per_point)
        } else {
            0.0
        }
    }
}

impl Made {
    fn close(&mut self) {
        if !self.open.is_empty() {
            let mesh = std::mem::take(&mut self.open);
            self.done.push(egui::Shape::mesh(mesh));
        }
    }
}

impl Ink for MeshInk {
    fn pixels_per_point(&self) -> f32 {
        self.options.pixels_per_point
    }

    /// 塗りつぶした丸などは、そのまま渡す。egui は小さな丸を、字の絵の並びにある丸の絵で描く。その場所は、
    /// 新しい字が出てくると変わるので、覚えておけない。
    fn add(&self, shape: egui::Shape) {
        let made = &mut *self.made.borrow_mut();
        match shape {
            egui::Shape::LineSegment { .. } | egui::Shape::Path(_) | egui::Shape::Mesh(_) => {
                made.tessellator.tessellate_shape(shape, &mut made.open);
            }
            other => {
                made.close();
                made.done.push(other);
            }
        }
    }

    /// 線分は 10 万本あることがあるので、egui を通さずに同じ三角形を作る。
    fn line_segment(&self, ends: [egui::Pos2; 2], stroke: egui::Stroke) {
        let feathering = self.feathering();
        if feathering <= 0.0 || stroke.width <= feathering || stroke.is_empty() {
            self.add(egui::Shape::line_segment(ends, stroke));
            return;
        }
        let touched = egui::Rect::from_two_pos(ends[0], ends[1]).expand(stroke.width);
        if !self.options.clip_rect.intersects(touched) {
            return;
        }
        let [a, b] = self.snapped(ends, stroke);
        if a == b {
            // 画素に寄せると点になる線。三角形も点に潰れて、どの画素にも掛からない。
            return;
        }
        let made = &mut *self.made.borrow_mut();
        let Ok(first) = u32::try_from(made.open.vertices.len()) else {
            return;
        };
        let side = (b - a).normalized().rot90();
        let inner = 0.5 * (stroke.width - feathering);
        let outer = 0.5 * (stroke.width + feathering);
        let out = side.rot90() * feathering;
        let clear = egui::Color32::TRANSPARENT;
        let vertex = |pos, color| Vertex {
            pos,
            uv: WHITE_UV,
            color,
        };
        made.open.vertices.extend_from_slice(&[
            vertex(a + side * outer + out, clear),
            vertex(a + side * inner, stroke.color),
            vertex(a - side * inner, stroke.color),
            vertex(a - side * outer + out, clear),
            vertex(b + side * outer - out, clear),
            vertex(b + side * inner, stroke.color),
            vertex(b - side * inner, stroke.color),
            vertex(b - side * outer - out, clear),
        ]);
        // 手前の端・線の 3 本の帯・先の端。
        const TRIANGLES: [u32; 30] = [
            0, 1, 2, 0, 2, 3, 0, 1, 4, 1, 4, 5, 1, 2, 5, 2, 5, 6, 2, 3, 6, 3, 6, 7, 4, 5, 6, 4, 6,
            7,
        ];
        made.open
            .indices
            .extend_from_slice(&TRIANGLES.map(|i| first + i));
    }
}
