use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use egui_kittest::wgpu::WgpuTestRenderer;
use egui_kittest::Harness;

use super::super::Gpu;
use crate::render::draw_entities;
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::drawings::{drawing, side, Contents};
use crate::test_util::Lcg;
use crate::viewport::Viewport;
use cad_core::command::{AddEntities, AddLayer, SetLayerProperties};
use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2};
use cad_core::layer::LineType;
use cad_core::{AciColor, Document, Entity, Geometry};

const SCREEN: egui::Vec2 = egui::vec2(900.0, 600.0);
/// 図を描く所。端数を付けて、画素の境い目からずらす。
const CANVAS: egui::Rect = egui::Rect {
    min: egui::pos2(20.0, 30.0),
    max: egui::pos2(880.0, 570.0),
};

/// 見る所と、選んだもの。
#[derive(Clone)]
struct Scene {
    vp: Viewport,
    selection: Selection,
    background: egui::Color32,
}

impl Scene {
    fn new(center: Point2, scale: f64) -> Self {
        let mut vp = Viewport::default();
        vp.set_rect(CANVAS);
        vp.look_at(center, scale);
        Self {
            vp,
            selection: Selection::new(),
            background: egui::Color32::from_gray(10),
        }
    }
}

struct Shared {
    doc: Document,
    scene: Scene,
    kept: ResolvedInstances,
}

/// 描いた絵。画素は左上から横に並ぶ。
struct Picture {
    size: [u32; 2],
    pixels: Vec<[u8; 4]>,
}

/// 同じものを 2 通りに描く画面。
struct Both {
    harness: Harness<'static>,
    shared: Rc<RefCell<Shared>>,
    gpu: std::sync::Arc<Gpu>,
    coarse: std::sync::Arc<Gpu>,
    fine: std::sync::Arc<Gpu>,
    way: Rc<Cell<Way>>,
}

/// 描き方。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Before,
    /// GPU。曲線は今までと同じ細かさ。
    Coarse,
    /// GPU。ふだんの細かさ。
    Real,
    /// GPU。目に見えない所まで細かく割った、正しい曲線。
    Fine,
}

/// 絵の違い。値は 0〜255。
#[derive(Debug, Clone, Copy)]
struct Difference {
    most: u8,
    /// 線のある画素（どちらかの絵が背景と違う所）での平均。
    mean: f64,
    /// 線のある画素のうち、`32`（255 段の 8 分の 1）を超えて違う割合。
    share: f64,
    /// 線のある画素の数。
    inked: f64,
}

impl Difference {
    /// 大きく違う画素が、ぽつんとしか無い。破線の角と、画素の境い目ちょうどの線（`f32` の丸めで 1 画素動く）に出る。
    fn is_only_specks(&self) -> bool {
        self.share < 0.01 || self.share * self.inked < 6.0
    }

    /// 曲線を同じ細かさで割ったとき。違うのはシェーダの描き方だけ。
    ///
    /// 図面が十数画素まで縮んだ絵では、鋭い角が 1 画素より小さくなり、縁の数画素が今までと違う。
    fn check_shader(&self, name: &str) {
        let is_same = if self.inked < 500.0 {
            self.mean < 6.0 && self.share < 0.05
        } else {
            self.mean < 1.5 && self.share < 0.01
        };
        assert!(is_same, "{name}: {self:?}");
    }

    /// ふだんの細かさのとき。`self` は正しい曲線との違い、`before` は今までの絵と正しい曲線との違い。
    ///
    /// 今までの絵とじかには比べない。拡大に備えて曲線を細かく割るので、正しい形に近づく分だけ違う。
    fn check_real(&self, before: &Self, name: &str) {
        let is_nearer = self.mean <= before.mean + 0.1;
        let is_no_rougher = self.is_only_specks() || self.share <= before.share;
        assert!(is_nearer && is_no_rougher, "{name}: {self:?} {before:?}");
    }
}

impl Both {
    fn new(doc: Document, pixels_per_point: f32) -> Self {
        let state = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            eframe::egui_wgpu::RendererOptions::PREDICTABLE,
        );
        let gpu = Gpu::new(&state).expect("用意できる");
        let coarse = Gpu::with_zoom_room(&state, 1.0);
        let fine = Gpu::with_zoom_room(&state, 64.0);
        let shared = Rc::new(RefCell::new(Shared {
            doc,
            scene: Scene::new(Point2::ORIGIN, 1.0),
            kept: ResolvedInstances::new(),
        }));
        let way = Rc::new(Cell::new(Way::Before));
        let inner = Rc::clone(&shared);
        let harness = Harness::builder()
            .with_size(SCREEN)
            .with_pixels_per_point(pixels_per_point)
            .renderer(WgpuTestRenderer::from_render_state(state))
            .build_ui(move |ui| {
                let Shared { doc, scene, kept } = &mut *inner.borrow_mut();
                let painter = ui.painter().with_clip_rect(CANVAS);
                painter.rect_filled(CANVAS, 0.0, scene.background);
                let background = scene.background;
                draw_entities(
                    &painter,
                    doc,
                    &scene.vp,
                    &scene.selection,
                    kept,
                    None,
                    background,
                );
            });
        Self {
            harness,
            shared,
            gpu,
            coarse,
            fine,
            way,
        }
    }

    fn picture(&mut self, way: Way) -> Picture {
        self.draw(way);
        let image = self.harness.render().expect("描ける");
        let (pixels, _) = image.as_raw().as_chunks::<4>();
        Picture {
            size: image.dimensions().into(),
            pixels: pixels.to_vec(),
        }
    }

    /// 画面を組み立てる（塗るのは `render`）。
    fn draw(&mut self, way: Way) {
        if self.way.replace(way) != way {
            let gpu = match way {
                Way::Before => None,
                Way::Coarse => Some(&self.coarse),
                Way::Real => Some(&self.gpu),
                Way::Fine => Some(&self.fine),
            };
            self.shared.borrow_mut().kept.use_gpu(gpu.cloned());
        }
        self.harness.step();
        assert_eq!(
            self.shared.borrow().kept.gpu_layer().is_some(),
            way != Way::Before,
            "頼んだ描き方で描いていない"
        );
    }

    /// `scene` を今までと GPU とで描いて比べ、絵を `name` に残す。
    fn compare(&mut self, scene: Scene, name: &str) {
        self.shared.borrow_mut().scene = scene;
        let [before, coarse, real, fine] =
            [Way::Before, Way::Coarse, Way::Real, Way::Fine].map(|way| self.picture(way));
        let background = self.shared.borrow().scene.background;
        save(&before, &real, name);
        let show = |what: &str, found: Difference| {
            println!(
                "{name} {what}: 最大 {} 平均 {:.3} 32 を超える画素 {:.3}%（線 {}）",
                found.most,
                found.mean,
                found.share * 100.0,
                found.inked
            );
            found
        };
        let between = |a, b| difference(a, b, background);
        show("今までと GPU", between(&before, &real));
        let shader = show("同じ割り方", between(&before, &coarse));
        let old = show("今までと正しい曲線", between(&before, &fine));
        let new = show("GPU と正しい曲線", between(&real, &fine));
        shader.check_shader(name);
        new.check_real(&old, name);
    }
}

fn apart(a: [u8; 4], b: [u8; 4]) -> u8 {
    let pairs = a.iter().zip(b);
    pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
}

fn difference(before: &Picture, after: &Picture, background: egui::Color32) -> Difference {
    assert_eq!(before.size, after.size);
    let ground = background.to_array();
    let outside = before.pixels[0];
    let (mut inked, mut sum, mut far, mut most) = (0_u32, 0.0, 0_u32, 0);
    for (a, b) in before.pixels.iter().zip(&after.pixels) {
        let d = apart(*a, *b);
        most = most.max(d);
        sum += f64::from(d);
        far += u32::from(d > 32);
        // 周りの、画面の地の色の所は数えない。
        inked += u32::from((*a != ground || *b != ground) && *a != outside);
    }
    let inked = f64::from(inked.max(1));
    Difference {
        most,
        mean: sum / inked,
        share: f64::from(far) / inked,
        inked,
    }
}

fn save(before: &Picture, after: &Picture, name: &str) {
    let [w, h] = before.size;
    let row = usize::try_from(w).expect("小さい");
    let mut bytes = Vec::with_capacity(3 * 4 * before.pixels.len());
    let rows = before.pixels.chunks(row).zip(after.pixels.chunks(row));
    for (a, b) in rows {
        bytes.extend_from_slice(a.as_flattened());
        bytes.extend_from_slice(b.as_flattened());
        for (a, b) in a.iter().zip(b) {
            let d = apart(*a, *b).saturating_mul(4);
            bytes.extend_from_slice(&[d, d, d, 255]);
        }
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/gpu-compare");
    std::fs::create_dir_all(&dir).expect("出力先を作れる");
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).expect("作れる");
    let mut encoder = png::Encoder::new(file, 3 * w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("書ける");
    writer.write_image_data(&bytes).expect("書ける");
}

/// 線種の違う 4 枚のレイヤに、いろいろな長さと向きの線と曲線を置いた図面。
fn all_linetypes(offset: Vec2, size: f64) -> Document {
    let mut doc = Document::new();
    let mut rng = Lcg::new(161);
    let mut entities = Vec::new();
    let kinds = [
        LineType::Continuous,
        LineType::Dashed,
        LineType::Center,
        LineType::Hidden,
    ];
    for (row, linetype) in (0_u8..).zip(kinds) {
        let color = AciColor(row + 1);
        doc.apply(Box::new(AddLayer::new(format!("L{row}"), color)))
            .expect("足せる");
        let layer = doc.layers().iter().last().expect("足した").0;
        doc.apply(Box::new(SetLayerProperties::new(layer).linetype(linetype)))
            .expect("変えられる");
        for geom in shapes(f64::from(row), &mut rng) {
            entities.push(Entity::new(moved(geom, offset, size), layer));
        }
    }
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("足せる");
    doc
}

/// 縦 100 の帯（`row` 段目）に並べた図形。横は 0〜800。
fn shapes(row: f64, rng: &mut Lcg) -> Vec<Geometry> {
    let y = row * 120.0;
    let at = |x: f64, dy: f64| Point2::new(x, y + dy);
    let mut shapes = vec![
        Geometry::Line(Line::new(at(5.0, 5.0), at(205.0, 5.0))),
        Geometry::Line(Line::new(at(205.3, 12.4), at(5.7, 12.4))),
        Geometry::Line(Line::new(at(10.0, 20.0), at(10.0, 100.0))),
        Geometry::Line(Line::new(at(20.6, 100.3), at(20.6, 20.2))),
        Geometry::Line(Line::new(at(30.0, 20.0), at(200.0, 95.0))),
        Geometry::Line(Line::new(at(30.0, 95.0), at(80.0, 20.0))),
        Geometry::Circle(Circle::new(at(260.0, 50.0), 45.0)),
        Geometry::Circle(Circle::new(at(260.0, 50.0), 12.0)),
        Geometry::Circle(Circle::new(at(260.0, 50.0), 2.0)),
        Geometry::Arc(Arc::new(at(360.0, 50.0), 40.0, 0.4, 5.0)),
        Geometry::Arc(Arc::new(at(360.0, 50.0), 25.0, 3.0, 4.2)),
    ];
    let rounded = Polyline::rounded_rectangle(at(420.0, 10.0), at(520.0, 90.0), 15.0);
    shapes.push(Geometry::Polyline(rounded.expect("丸められる")));
    // 直角と鋭い角と弧の混ざった線。閉じたものと開いたもの。
    for (x, closed) in [(540.0, true), (640.0, false)] {
        let vertex = |dx: f64, dy: f64, bulge: f64| PolyVertex {
            point: at(x + dx, dy),
            bulge,
        };
        let vertices = vec![
            vertex(0.0, 10.0, 0.0),
            vertex(80.0, 10.0, 0.5),
            vertex(80.0, 60.0, 0.0),
            vertex(10.0, 20.0, 0.0),
            vertex(70.0, 90.0, -0.3),
            vertex(0.0, 90.0, 0.0),
        ];
        shapes.push(Geometry::Polyline(Polyline::with_bulges(vertices, closed)));
    }
    for _ in 0..12 {
        let from = at(rng.next_f64(730.0, 790.0), rng.next_f64(5.0, 95.0));
        let to = from + Vec2::from_angle(rng.next_f64(0.0, TAU)) * rng.next_f64(0.1, 9.0);
        shapes.push(Geometry::Line(Line::new(from, to)));
    }
    shapes
}

const TAU: f64 = std::f64::consts::TAU;

fn moved(geom: Geometry, offset: Vec2, size: f64) -> Geometry {
    let place = |p: Point2| Point2::ORIGIN + offset + (p - Point2::ORIGIN) * size;
    match geom {
        Geometry::Line(l) => Geometry::Line(Line::new(place(l.a), place(l.b))),
        Geometry::Circle(c) => Geometry::Circle(Circle::new(place(c.center), c.radius * size)),
        Geometry::Arc(a) => {
            let center = place(a.center);
            Geometry::Arc(Arc::new(
                center,
                a.radius * size,
                a.start_angle,
                a.end_angle,
            ))
        }
        Geometry::Polyline(p) => {
            let vertices = p.vertices.iter().map(|v| PolyVertex {
                point: place(v.point),
                bulge: v.bulge,
            });
            Geometry::Polyline(Polyline::with_bulges(vertices.collect(), p.closed))
        }
        other => other,
    }
}

/// どの線種・どの倍率・どの画素の細かさでも、今までの絵と見分けがつかない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn lines_and_curves_on_the_gpu_look_the_same() {
    for pixels_per_point in [1.0, 1.25, 2.0] {
        let doc = all_linetypes(Vec2::new(0.0, 0.0), 1.0);
        let every_fifth: Vec<_> = doc.entities().ids().step_by(5).collect();
        let mut both = Both::new(doc, pixels_per_point);
        for (zoom, center) in [
            (1.0, Point2::new(400.3, 235.1)),
            (0.21, Point2::new(400.0, 235.0)),
            (0.013, Point2::new(400.0, 235.0)),
            (7.7, Point2::new(560.0, 60.0)),
            (7.7, Point2::new(560.0, 180.0)),
            (7.7, Point2::new(40.0, 280.0)),
            (300.0, Point2::new(540.4, 9.6)),
            // 何も無い所。
            (300.0, Point2::new(600.0, 110.0)),
        ] {
            let mut scene = Scene::new(center, zoom);
            for id in &every_fifth {
                scene.selection.insert(*id);
            }
            let name = format!("kinds_{pixels_per_point}_{zoom}_{}", center.y);
            both.compare(scene, &name);
        }
    }
}

/// 原点からとても遠い図面を、とても大きく拡大しても、線の位置がずれない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_faraway_drawing_on_the_gpu_does_not_shift() {
    for (far, size) in [(1e7, 1.0), (1e7, 0.001), (-3e8, 0.01)] {
        let offset = Vec2::new(far, -far / 3.0);
        let mut both = Both::new(all_linetypes(offset, size), 1.0);
        for zoom in [1.0, 7.7] {
            let center = Point2::ORIGIN + offset + Vec2::new(400.3, 235.1) * size;
            let name = format!("far_{far}_{size}_{zoom}");
            both.compare(Scene::new(center, zoom / size), &name);
        }
    }
}

/// 図形の多い図面で、置いた点を使い回したまま拡大・縮小・移動しても、同じ絵になる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_large_drawing_on_the_gpu_looks_the_same_while_zooming() {
    let count = 4_000;
    let sheet = side(count);
    for contents in [Contents::Curves, Contents::Instances] {
        let count = if contents == Contents::Instances {
            count / 10
        } else {
            count
        };
        let mut both = Both::new(drawing(contents, count, 161), 1.0);
        let whole = 540.0 / sheet;
        let mut scene = Scene::new(Point2::new(sheet / 2.0, sheet / 2.0), whole);
        for (step, (factor, pan)) in [
            (1.0, 0.0),
            (1.9, 0.0),
            (0.4, 90.0),
            (3.0, -200.0),
            (6.0, 30.0),
        ]
        .into_iter()
        .enumerate()
        {
            scene.vp.zoom_about(egui::pos2(300.0, 200.0), factor);
            scene.vp.pan_px(egui::vec2(pan, pan / 2.0));
            let name = format!("many_{contents:?}_{step}");
            both.compare(scene.clone(), &name);
        }
    }
}

/// 絵にするまで（三角形・GPU への受け渡し・塗り・読み戻し）の、経過した時間。lavapipe は CPU で塗るので、
/// 本物の GPU の時間ではない。
#[test]
#[ignore = "測るためのもの。--release で明示実行する"]
fn how_long_to_paint_on_the_gpu() {
    let count = 100_000;
    let sheet = side(count);
    for contents in [Contents::Lines, Contents::Curves] {
        let mut both = Both::new(drawing(contents, count, 161), 1.0);
        for zoom in [1.0, 8.0] {
            let middle = Point2::new(sheet / 2.0, sheet / 2.0);
            both.shared.borrow_mut().scene = Scene::new(middle, 540.0 / sheet * zoom);
            for way in [Way::Before, Way::Real] {
                let times = (0..4).map(|_| {
                    // 同じコマの 2 回目からは、`render` が前の絵を返す。
                    both.draw(way);
                    let from = std::time::Instant::now();
                    both.harness.render().expect("描ける");
                    from.elapsed()
                });
                let least = times.min().expect("4 回");
                println!("{contents:?} {zoom} 倍 {way:?}: {least:.1?}");
            }
        }
    }
}
