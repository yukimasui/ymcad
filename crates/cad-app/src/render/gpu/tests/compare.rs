use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use egui_kittest::wgpu::WgpuTestRenderer;
use egui_kittest::Harness;

use super::super::Gpu;
use crate::editing::EditSession;
use crate::render::{draw_entities, draw_moving, draw_preview};
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::drawings::{drawing, side, Contents};
use crate::test_util::Lcg;
use crate::viewport::Viewport;
use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::{Instance, Placement};
use cad_core::dimension::{ArrowShape, DimShape, DimStyle, Dimension};
use cad_core::geom::{
    Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2, Xline,
};
use cad_core::layer::LineType;
use cad_core::{AciColor, Document, Entity, Geometry, LayerId, Text};

const SCREEN: egui::Vec2 = egui::vec2(900.0, 600.0);
/// 図を描く所。端数を付けて、画素の境い目からずらす。
const CANVAS: egui::Rect = egui::Rect {
    min: egui::pos2(20.0, 30.0),
    max: egui::pos2(880.0, 570.0),
};

/// 見る所と、選んだもの。
#[derive(Clone)]
pub struct Scene {
    pub vp: Viewport,
    pub selection: Selection,
    pub background: egui::Color32,
    editing: Option<EditSession>,
    /// 選んだ図形を動かしている途中の、動かした量。
    pub moved_by: Option<Vec2>,
}

impl Scene {
    pub fn new(center: Point2, scale: f64) -> Self {
        let mut vp = Viewport::default();
        vp.set_rect(CANVAS);
        vp.look_at(center, scale);
        Self {
            vp,
            selection: Selection::new(),
            background: egui::Color32::from_gray(10),
            editing: None,
            moved_by: None,
        }
    }
}

pub struct Shared {
    pub doc: Document,
    pub scene: Scene,
    pub kept: ResolvedInstances,
}

/// 描いた絵。画素は左上から横に並ぶ。
pub struct Picture {
    size: [u32; 2],
    pub pixels: Vec<[u8; 4]>,
}

/// 同じものを 2 通りに描く画面。
pub struct Both {
    pub harness: Harness<'static>,
    pub shared: Rc<RefCell<Shared>>,
    pub gpu: std::sync::Arc<Gpu>,
    coarse: std::sync::Arc<Gpu>,
    fine: std::sync::Arc<Gpu>,
    way: Rc<Cell<Way>>,
}

/// 描き方。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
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
pub struct Difference {
    pub most: u8,
    /// 線のある画素（どちらかの絵が背景と違う所）での平均。
    mean: f64,
    /// 線のある画素のうち、`32`（255 段の 8 分の 1）を超えて違う割合。
    pub share: f64,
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
    fn is_same_shader(&self) -> bool {
        if self.inked < 500.0 {
            self.mean < 6.0 && self.share < 0.05
        } else {
            self.mean < 1.5 && self.share < 0.01
        }
    }

    /// ふだんの細かさのとき。`self` は正しい曲線との違い、`before` は今までの絵と正しい曲線との違い。
    ///
    /// 今までの絵とじかには比べない。拡大に備えて曲線を細かく割るので、正しい形に近づく分だけ違う。
    fn is_as_good_as(&self, before: &Self) -> bool {
        let is_nearer = self.mean <= before.mean + 0.1;
        let is_no_rougher = self.is_only_specks() || self.share <= before.share;
        is_nearer && is_no_rougher
    }
}

/// アダプタの用意。
pub fn render_state() -> eframe::egui_wgpu::RenderState {
    egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        eframe::egui_wgpu::RendererOptions::PREDICTABLE,
    )
}

impl Both {
    pub fn new(doc: Document, pixels_per_point: f32) -> Self {
        Self::tuned(doc, pixels_per_point, |_| {})
    }

    /// ふだんの描き方の決まりを `change` で変えたもの。
    pub fn tuned(doc: Document, pixels_per_point: f32, change: impl FnOnce(&mut Gpu)) -> Self {
        let state = render_state();
        let gpu = Gpu::tuned(&state, change);
        let coarse = Gpu::tuned(&state, |gpu| {
            gpu.zoom_room = 1.0;
            gpu.many_moving = 1;
        });
        let fine = Gpu::tuned(&state, |gpu| {
            gpu.zoom_room = 64.0;
            gpu.many_moving = 1;
        });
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
                    scene.editing.as_ref(),
                    background,
                );
                let selection = &scene.selection;
                let Some(by) = scene.moved_by else {
                    kept.drop_moving();
                    return;
                };
                if !draw_moving(&painter, &scene.vp, doc, selection, by, kept) {
                    let moved = selection.iter().filter_map(|id| doc.entities().get(id));
                    let moved: Vec<_> = moved.map(|e| e.geom.translated(by)).collect();
                    draw_preview(&painter, &scene.vp, doc, &moved, kept);
                }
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

    pub fn picture(&mut self, way: Way) -> Picture {
        self.draw(way);
        let image = self.harness.render().expect("描ける");
        let (pixels, _) = image.as_raw().as_chunks::<4>();
        Picture {
            size: image.dimensions().into(),
            pixels: pixels.to_vec(),
        }
    }

    /// 画面を組み立てる（塗るのは `render`）。
    pub fn draw(&mut self, way: Way) {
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
            self.shared.borrow().kept.on_gpu().is_shown(),
            way != Way::Before,
            "頼んだ描き方で描いていない"
        );
    }

    /// `scene` を今までと GPU とで描いて比べる。
    pub fn compare(&mut self, scene: Scene, name: &str) {
        self.shared.borrow_mut().scene = scene;
        let [before, coarse, real, fine] =
            [Way::Before, Way::Coarse, Way::Real, Way::Fine].map(|way| self.picture(way));
        let background = self.shared.borrow().scene.background;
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
        let is_good = shader.is_same_shader() && new.is_as_good_as(&old);
        save_unless(is_good, &before, &real, name);
        assert!(is_good, "{name}: {shader:?} {new:?} {old:?}");
    }
}

fn apart(a: [u8; 4], b: [u8; 4]) -> u8 {
    let pairs = a.iter().zip(b);
    pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
}

pub fn difference(before: &Picture, after: &Picture, background: egui::Color32) -> Difference {
    assert_eq!(before.size, after.size);
    let ground = background.to_array();
    let outside = before.pixels[0];
    let (mut inked, mut sum, mut far, mut most) = (0_u32, 0.0, 0_u32, 0);
    for (a, b) in before.pixels.iter().zip(&after.pixels) {
        // ほとんどの画素は、地の色のまま。最適化しないテストでも、数えるのに時間を掛けない。
        if a == b {
            inked += u32::from(*a != ground && *a != outside);
            continue;
        }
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

/// 絵が `is_good` でないか、頼まれていれば、`name` に残す。
fn save_unless(is_good: bool, before: &Picture, after: &Picture, name: &str) {
    if is_good && std::env::var_os("YMCAD_PICTURES").is_none() {
        return;
    }
    let [w, h] = before.size;
    let row = usize::try_from(w).expect("小さい");
    let mut bytes = Vec::with_capacity(3 * 4 * before.pixels.len());
    let mut apart_by = vec![[0, 0, 0, 255]; row];
    let rows = before.pixels.chunks(row).zip(after.pixels.chunks(row));
    for (a, b) in rows {
        bytes.extend_from_slice(a.as_flattened());
        bytes.extend_from_slice(b.as_flattened());
        apart_by.fill([0, 0, 0, 255]);
        if a != b {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                if a != b {
                    let d = apart(*a, *b).saturating_mul(4);
                    apart_by[i] = [d, d, d, 255];
                }
            }
        }
        bytes.extend_from_slice(apart_by.as_flattened());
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

fn add_layer(doc: &mut Document, row: u8, linetype: LineType) -> LayerId {
    let color = AciColor(row + 1);
    doc.apply(Box::new(AddLayer::new(format!("L{row}"), color)))
        .expect("足せる");
    let layer = doc.layers().iter().last().expect("足した").0;
    doc.apply(Box::new(SetLayerProperties::new(layer).linetype(linetype)))
        .expect("変えられる");
    layer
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
        let layer = add_layer(&mut doc, row, linetype);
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

/// 始点からとても長い破線の曲線を、大きく拡大しても、模様が欠けない。パンの途中で点を作り直しても、模様が飛ばない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn dashes_far_along_a_curve_on_the_gpu_stay_in_place() {
    for (radius, zoom) in [(1e4, 1.0), (1e6, 1.0), (1e6, 100.0), (1e8, 10.0)] {
        // 真ん中の少し上を、線種ごとに 1 本ずつ通る。
        let mut doc = Document::new();
        for (row, linetype) in (0_u8..).zip([LineType::Dashed, LineType::Center, LineType::Hidden])
        {
            let layer = add_layer(&mut doc, row, linetype);
            let center = Point2::new(0.0, f64::from(row) * 40.0 / zoom - radius);
            // いちばん上は、始点から 4 分の 3 周した所。
            let arc = Arc::new(center, radius, TAU / 2.0, TAU * 0.4);
            doc.apply(Box::new(AddEntities::many(
                "TEST",
                vec![Entity::new(Geometry::Arc(arc), layer)],
            )))
            .expect("足せる");
        }
        let mut both = Both::new(doc, 1.0);
        let mut scene = Scene::new(Point2::new(0.0, 40.0 / zoom), zoom);
        let background = scene.background;
        both.shared.borrow_mut().scene = scene.clone();
        let name = format!("long_dashes_{radius}_{zoom}");
        let before = both.picture(Way::Before);
        let real = both.picture(Way::Real);
        let found = difference(&before, &real, background);
        save_unless(found.share < 0.01, &before, &real, &name);
        assert!(found.share < 0.01, "{name}: {found:?}");
        // 作り直さずに済む分ずつ動かし、そこで作り直したものと比べる。
        for step in 1..4 {
            scene.vp.look_at(
                Point2::new(f64::from(step) * 380.3 / zoom, 40.0 / zoom),
                zoom,
            );
            both.shared.borrow_mut().scene = scene.clone();
            let count = |both: &Both| both.shared.borrow().kept.on_gpu().made;
            let made = count(&both);
            let kept = both.picture(Way::Real);
            assert_eq!(count(&both), made, "作り直してしまった");
            both.picture(Way::Before);
            let fresh = both.picture(Way::Real);
            let found = difference(&kept, &fresh, background);
            assert!(found.share < 0.01, "{name}、{step} 回目: {found:?}");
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
    for contents in [Contents::Curves, Contents::Instances, Contents::Mixed] {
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

/// 文字（字の高さと向きがいろいろ）・寸法（矢印と黒丸）・塗りと模様・作図線・部品の入れ子。
pub fn all_annotations() -> Document {
    let mut doc = Document::new();
    let at = Point2::new;
    let mut entities = Vec::new();
    for (i, height) in (0_u8..).zip([1.5, 3.0, 5.0, 8.0, 13.0, 30.0]) {
        let y = 20.0 + f64::from(i) * 22.0;
        let mut text = Text::new(at(10.0, y), height, "A4 φ20 部屋 GL+100");
        entities.push(Geometry::Text(text.clone()));
        text.position = at(300.0, y);
        text.rotation = 0.3;
        entities.push(Geometry::Text(text));
    }
    let dimension =
        |shape| Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())));
    for (i, arrow) in (0_u8..).zip(ArrowShape::ALL) {
        let y = 170.0 + 45.0 * f64::from(i);
        for (x, angle) in [(10.0, Some(0.0)), (190.0, None)] {
            let shape = DimShape::Linear {
                a: at(x, y),
                b: at(x + 120.0, y + 12.0),
                angle,
                line_at: at(x + 20.0, y + 28.0),
            };
            let style = DimStyle {
                arrow,
                ..DimStyle::default()
            };
            entities.push(Geometry::Dimension(Box::new(Dimension::new(shape, style))));
        }
    }
    entities.push(dimension(DimShape::Angular {
        vertex: at(360.0, 180.0),
        a: at(440.0, 180.0),
        b: at(420.0, 240.0),
        arc_at: at(420.0, 200.0),
    }));
    let ring = |x: f64, y: f64| {
        Polyline::rounded_rectangle(at(x, y), at(x + 90.0, y + 60.0), 15.0).expect("丸められる")
    };
    let hole =
        |x: f64, y: f64| Polyline::new(vec![at(x, y), at(x + 25.0, y), at(x, y + 25.0)], true);
    let lines = |spacing: f64| HatchLine::parallel(Point2::ORIGIN, 0.7, spacing);
    let dots = HatchLine {
        dashes: vec![0.0, -7.0],
        ..HatchLine::parallel(Point2::ORIGIN, 0.0, 7.0)
    };
    let fills = [
        HatchFill::Solid,
        HatchFill::Lines(vec![lines(6.0)]),
        HatchFill::Lines(vec![
            lines(1.5),
            HatchLine::parallel(Point2::ORIGIN, 2.3, 1.5),
        ]),
        HatchFill::Lines(vec![dots]),
        HatchFill::Lines(vec![lines(0.02)]),
    ];
    for (i, fill) in (0_u8..).zip(fills) {
        let y = 10.0 + 75.0 * f64::from(i);
        let loops = vec![ring(520.0, y), hole(550.0, y + 15.0)];
        let hatch = Hatch::new(loops, fill).expect("塗れる");
        entities.push(Geometry::Hatch(hatch));
        // 塗りの上に乗る線。
        entities.push(Geometry::Line(Line::new(
            at(500.0, y + 40.0),
            at(640.0, y + 20.0),
        )));
    }
    let entities = entities.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let mut entities: Vec<_> = entities.collect();
    doc.apply(Box::new(AddLayer::new("CENTER", AciColor(1))))
        .expect("足せる");
    let layer = doc.layers().iter().last().expect("足した").0;
    let linetype = SetLayerProperties::new(layer).linetype(LineType::Center);
    doc.apply(Box::new(linetype)).expect("変えられる");
    for angle in [0.0, 0.9] {
        let xline = Xline::new(at(330.0, 260.0), Vec2::from_angle(angle));
        entities.push(Entity::new(Geometry::Xline(xline.expect("引ける")), layer));
    }
    // 入れ子の部品。
    let part = entities[0..3]
        .iter()
        .chain(&entities[12..14])
        .chain(&entities[20..24]);
    define(&mut doc, "内", part.cloned().collect());
    let inner = doc.definitions().by_name("内").expect("作った");
    let mut nested = Instance::new(
        inner,
        Placement::new(at(5.0, 5.0), 0.4, 0.3, false).expect("置ける"),
    );
    let mut parts = vec![entities[4].clone()];
    for x in [0.0, 120.0] {
        nested.placement.origin = at(x, 5.0);
        parts.push(Entity::new(
            Geometry::Instance(nested.clone()),
            LayerId::ZERO,
        ));
    }
    define(&mut doc, "外", parts);
    let outer = doc.definitions().by_name("外").expect("作った");
    for (x, mirrored) in [(700.0, false), (980.0, true)] {
        let placement = Placement::new(at(x, 100.0), 0.2, 1.0, mirrored).expect("置ける");
        let inst = Instance::new(outer, placement);
        entities.push(Entity::new(Geometry::Instance(inst), LayerId::ZERO));
    }
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("足せる");
    doc
}

pub fn define(doc: &mut Document, name: &str, parts: Vec<Entity>) {
    let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, parts);
    doc.apply(Box::new(define)).expect("定義できる");
}

/// 文字・寸法・塗り・作図線・部品の入れ子が、選択中も編集中も、今までと同じに見える。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn annotations_on_the_gpu_look_the_same() {
    for pixels_per_point in [1.0, 1.25, 2.0] {
        let doc = all_annotations();
        let every_third: Vec<_> = doc.entities().ids().step_by(3).collect();
        let mut both = Both::new(doc, pixels_per_point);
        for (zoom, center) in [
            (0.7, Point2::new(560.3, 235.1)),
            (0.25, Point2::new(560.0, 235.0)),
            (0.03, Point2::new(560.0, 235.0)),
            (1.6, Point2::new(280.0, 200.0)),
            (3.3, Point2::new(560.0, 150.0)),
            (4.0, Point2::new(130.0, 60.0)),
            (30.0, Point2::new(135.0, 200.0)),
            (300.0, Point2::new(550.0, 100.0)),
        ] {
            for is_selecting in [false, true] {
                let mut scene = Scene::new(center, zoom);
                if is_selecting {
                    every_third.iter().for_each(|id| {
                        scene.selection.insert(*id);
                    });
                }
                let name = format!(
                    "notes_{pixels_per_point}_{zoom}_{}_{is_selecting}",
                    center.x
                );
                both.compare(scene, &name);
            }
        }
        let instance = {
            let doc = &both.shared.borrow().doc;
            let mut instances = doc.entities().iter();
            let found = instances.find(|(_, e)| matches!(e.geom, Geometry::Instance(_)));
            found.expect("置いた").0
        };
        let session = EditSession::enter(&mut both.shared.borrow_mut().doc, instance);
        let mut scene = Scene::new(Point2::new(560.3, 235.1), 0.7);
        scene.editing = Some(session.expect("入れる"));
        both.compare(scene, &format!("editing_{pixels_per_point}"));
    }
}

/// 選んだ図形を動かしている間の仮の形も、写しを 1 つずつ描いたものと同じに見える。動かす間は、点を作り直さない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn moving_shapes_on_the_gpu_look_the_same() {
    for pixels_per_point in [1.0, 1.25] {
        let doc = all_annotations();
        let every_other: Vec<_> = doc.entities().ids().step_by(2).collect();
        let mut both = Both::tuned(doc, pixels_per_point, |gpu| gpu.many_moving = 1);
        let mut scene = Scene::new(Point2::new(560.3, 235.1), 0.7);
        every_other.iter().for_each(|id| {
            scene.selection.insert(*id);
        });
        for by in [
            Vec2::new(0.0, 0.0),
            Vec2::new(33.4, -21.7),
            Vec2::new(-400.2, 90.0),
        ] {
            scene.moved_by = Some(by);
            both.compare(
                scene.clone(),
                &format!("moving_{pixels_per_point}_{}", by.x),
            );
        }
        both.draw(Way::Real);
        for step in 0..5_u8 {
            let by = Vec2::new(f64::from(step) * 20.0, 5.0);
            both.shared.borrow_mut().scene.moved_by = Some(by);
            both.draw(Way::Real);
        }
        let mut shared = both.shared.borrow_mut();
        let moving = shared.kept.take_moving();
        assert!(moving.is_shown());
        assert_eq!(moving.made, (1, 0));
    }
}

/// 絵にするまで（三角形・GPU への受け渡し・塗り・読み戻し）の、経過した時間。lavapipe は CPU で塗るので、
/// 本物の GPU の時間ではない。
#[test]
#[ignore = "測るためのもの。--release で明示実行する"]
fn how_long_to_paint_on_the_gpu() {
    let count = 100_000;
    let sheet = side(count);
    for contents in [Contents::Lines, Contents::Curves, Contents::Mixed] {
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
