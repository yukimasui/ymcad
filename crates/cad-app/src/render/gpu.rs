//! 図面の線を GPU の頂点バッファに置いて描く（Issue #161、ADR-0092）。
//!
//! 点の並び（[`points`]）は、図面と選択が変わったときと、見る所が大きく変わったときだけ作る。ふだんのズームと
//! パンでは、変換の値（[`Viewport::place`]）だけを渡す。線を太らせるのも、縁をぼかすのも、破線に切るのも
//! シェーダ（`gpu/lines.wgsl`）が画面の長さで行うので、拡大しても作り直さなくてよい。
//!
//! 今は線分・ポリライン・円・円弧だけ。ほかの図形のある図面は、[`super::draw_entities`] が今までどおり描く。

use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eframe::egui_wgpu::{self, wgpu};

use super::curve::TESSELLATION_SAGITTA_PX;
use super::ink::InkOptions;
use super::{ENTITY_STROKE_PX, SELECTED_STROKE_PX};
use crate::viewport::{px_to_f32, Anchor, Viewport};
use cad_core::geom::Aabb;
use cad_core::{EntityId, Geometry};

mod points;

pub use points::{Pen, Points};
use points::{BYTES, LEAD, STYLES, TRAIL};

/// 作ったときの倍率の、何倍まで拡大・縮小しても使い続けるか。曲線は、拡大しきったときの細かさで割っておく。
const ZOOM_ROOM: f64 = 2.0;
/// バッファ 1 つの大きさの上限。GPU の上限（ふつう 256MB）より小さくして、1 度に確保しやすくする。
const MOST_BYTES: u64 = 64 * 1024 * 1024;
/// シェーダに渡す値の、`f32` の数。`lines.wgsl` の `View`。
const VIEW_FLOATS: usize = 32;

/// 図面の線を描くための、GPU の側の用意。起動したときに 1 回作る。
#[derive(Debug)]
pub struct Gpu {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    view: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    most_bytes: u64,
    /// ふだんは [`ZOOM_ROOM`]。テストだけが変える。
    zoom_room: f64,
}

impl Gpu {
    /// 作れなければ `None`。今までの描き方で描けばよい。
    pub fn new(state: &egui_wgpu::RenderState) -> Option<Arc<Self>> {
        let device = &state.device;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let made = Self::build(device, state.target_format);
        if let Some(why) = now(scope.pop()) {
            log::warn!("図面の線を GPU で描けないので、今までの描き方で描く: {why}");
            return None;
        }
        Some(Arc::new(made))
    }

    /// 曲線の割り方を変えたもの。`room` が 1 なら、今までの描き方と同じ細かさ（テスト用）。
    #[cfg(test)]
    fn with_zoom_room(state: &egui_wgpu::RenderState, room: f64) -> Arc<Self> {
        let mut made = Self::build(&state.device, state.target_format);
        made.zoom_room = room;
        Arc::new(made)
    }

    fn build(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let source = format!("{STYLES}{}", include_str!("gpu/lines.wgsl"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ymcad lines"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ymcad view"),
            size: byte_len(4 * VIEW_FLOATS),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ymcad view"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ymcad view"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view.as_entire_binding(),
            }],
        });
        // 同じ点の列を、1 つずつずらして 4 回渡す。
        let slot = |attributes| {
            Some(wgpu::VertexBufferLayout {
                array_stride: byte_len(BYTES),
                step_mode: wgpu::VertexStepMode::Instance,
                attributes,
            })
        };
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ymcad lines"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        // 混ぜ方・重ね方は、egui の `Renderer` と同じ。
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ymcad lines"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[
                    slot(&wgpu::vertex_attr_array![0 => Float32x2]),
                    slot(
                        &wgpu::vertex_attr_array![1 => Float32x2, 2 => Unorm8x4, 3 => Uint32, 4 => Float32],
                    ),
                    slot(&[
                        attribute(wgpu::VertexFormat::Float32x2, 0, 5),
                        attribute(wgpu::VertexFormat::Uint32, 12, 6),
                    ]),
                    slot(&wgpu::vertex_attr_array![7 => Float32x2]),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(if format.is_srgb() {
                    "fs_linear"
                } else {
                    "fs_gamma"
                }),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            device: device.clone(),
            pipeline,
            view,
            bind_group,
            most_bytes: MOST_BYTES.min(device.limits().max_buffer_size),
            zoom_room: ZOOM_ROOM,
        }
    }

    /// 点の並びを GPU に置く。`pieces` は描く順。載りきらなければ `None`。
    fn upload(&self, pieces: &[Vec<u8>]) -> Option<Vec<Stored>> {
        let ends = LEAD.len() + TRAIL.len();
        let mut stored = Vec::new();
        let mut rest = pieces;
        while !rest.is_empty() {
            let mut size = byte_len(ends);
            let fits = |piece: &&Vec<u8>| {
                size += byte_len(piece.len());
                size <= self.most_bytes
            };
            let count = rest.iter().take_while(fits).count();
            if count == 0 {
                return None;
            }
            let (these, others) = rest.split_at(count);
            rest = others;
            // 何も見えていない。頭と終わりだけのバッファは、4 つにずらして渡せない（wgpu が止まる）。
            if these.iter().all(Vec::is_empty) {
                continue;
            }
            let parts = || {
                let middle = these.iter().map(Vec::as_slice);
                std::iter::once(&LEAD[..])
                    .chain(middle)
                    .chain(std::iter::once(&TRAIL[..]))
            };
            let bytes: usize = parts().map(<[u8]>::len).sum();
            let points = u32::try_from(bytes / BYTES).ok()?;
            stored.push(Stored {
                buffer: self.filled(bytes, parts())?,
                points,
            });
        }
        Some(stored)
    }

    /// `parts` を続けて並べたバッファ。
    fn filled<'a>(
        &self,
        bytes: usize,
        parts: impl Iterator<Item = &'a [u8]>,
    ) -> Option<wgpu::Buffer> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ymcad lines"),
            size: byte_len(bytes),
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: true,
        });
        if now(scope.pop()).is_some() {
            return None;
        }
        {
            let mut target = buffer.get_mapped_range_mut(..).ok()?;
            let mut at = 0;
            for part in parts {
                target.slice(at..at + part.len()).copy_from_slice(part);
                at += part.len();
            }
        }
        buffer.unmap();
        Some(buffer)
    }
}

fn attribute(
    format: wgpu::VertexFormat,
    offset: wgpu::BufferAddress,
    shader_location: u32,
) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute {
        format,
        offset,
        shader_location,
    }
}

fn byte_len(bytes: usize) -> u64 {
    u64::try_from(bytes).expect("usize は 64 ビットまで")
}

/// もう答えの出ている `future` の答え。Linux の wgpu は、エラーをその場で返す。
fn now<T>(future: impl Future<Output = Option<T>>) -> Option<T> {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(answer) => answer,
        Poll::Pending => None,
    }
}

/// この図形を GPU で描けるか。インスタンスは、中身を 1 つずつ調べる。
pub fn can_draw(geom: &Geometry) -> bool {
    match geom {
        Geometry::Line(_) | Geometry::Polyline(_) | Geometry::Circle(_) | Geometry::Arc(_) => true,
        Geometry::Instance(_)
        | Geometry::Xline(_)
        | Geometry::Text(_)
        | Geometry::Dimension(_)
        | Geometry::Hatch(_) => false,
    }
}

/// GPU に置いた点の並び。
#[derive(Debug, Clone)]
struct Stored {
    buffer: wgpu::Buffer,
    points: u32,
}

/// 点の並びを決めるもの。図面そのもの（版番号）は、控えの持ち主が見る。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuKey {
    /// 選択の版番号。
    pub selection: u64,
    pub is_editing: bool,
    pub hidden: Option<EntityId>,
    pub background: egui::Color32,
}

/// 点の並びを作る範囲と細かさ。
#[derive(Debug, Clone, Copy)]
pub struct Cover {
    pub area: Aabb,
    /// 曲線を折れ線に割るときの、許すずれ（図面の長さ）。
    pub sagitta: f64,
    anchor: Anchor,
    /// 使える倍率。
    scales: (f64, f64),
}

impl Cover {
    /// いま見えている所と、その上下左右に画面 1 つ分ずつ。
    pub fn around(vp: &Viewport, gpu: &Gpu) -> Self {
        let view = vp.visible_model_rect();
        let scales = (vp.scale() / gpu.zoom_room, vp.scale() * gpu.zoom_room);
        Self {
            area: view.expanded(view.width().max(view.height())),
            sagitta: f64::from(TESSELLATION_SAGITTA_PX) / scales.1,
            anchor: Anchor::new(vp.center()),
            scales,
        }
    }

    fn holds(&self, vp: &Viewport) -> bool {
        let seen = vp
            .visible_model_rect()
            .expanded(vp.px_to_model_len(2.0 * SELECTED_STROKE_PX));
        (self.scales.0..=self.scales.1).contains(&vp.scale()) && self.area.contains_aabb(&seen)
    }

    /// この範囲の点を集める入れ物。
    pub fn points(&self) -> Points {
        Points::new(self.anchor, self.area, self.sagitta)
    }
}

/// GPU に置いた図面の線の控え。
#[derive(Debug)]
pub struct GpuLayer {
    key: GpuKey,
    cover: Cover,
    /// 載りきらなかったら `None`。同じものを何度も試さない。
    stored: Option<Vec<Stored>>,
}

impl GpuLayer {
    /// `pieces` は、描く順に並べた [`Points::finish`]。
    pub fn new(gpu: &Gpu, key: GpuKey, cover: Cover, pieces: &[Vec<u8>]) -> Self {
        Self {
            key,
            cover,
            stored: gpu.upload(pieces),
        }
    }

    /// GPU に置いたバイト数（テスト用）。
    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        let stored = self.stored.iter().flatten();
        stored.map(|s| u64::from(s.points) * byte_len(BYTES)).sum()
    }

    /// `key` の図面の、`vp` で見えている所を描けるか。
    pub fn is_good_for(&self, key: &GpuKey, vp: &Viewport) -> bool {
        self.key == *key && self.cover.holds(vp)
    }

    /// 置いた線を描く図形。GPU に載っていなければ `None`。
    pub fn shape(&self, gpu: &Arc<Gpu>, vp: &Viewport, ink: &InkOptions) -> Option<egui::Shape> {
        let stored = self.stored.clone()?;
        let feathering = ink.feathering_for_gpu()?;
        let lines = Lines {
            gpu: Arc::clone(gpu),
            stored,
            view: view_floats(vp, self.cover.anchor, ink.pixels_per_point, feathering),
        };
        let callback = egui_wgpu::Callback::new_paint_callback(vp.rect(), lines);
        Some(egui::Shape::Callback(callback))
    }
}

/// `lines.wgsl` の `View` の中身。先頭の画面の大きさは、描くときに入れる。
fn view_floats(
    vp: &Viewport,
    anchor: Anchor,
    pixels_per_point: f32,
    feathering: f32,
) -> [f32; VIEW_FLOATS] {
    let placed = vp.place(anchor);
    let seen = vp.rect();
    let mut floats = [0.0; VIEW_FLOATS];
    let head = [
        [0.0, 0.0, placed.pivot.x, placed.pivot.y],
        [
            placed.at.x,
            placed.at.y,
            placed.scale,
            1.0 / pixels_per_point,
        ],
        [seen.min.x, seen.min.y, seen.max.x, seen.max.y],
        [ENTITY_STROKE_PX, SELECTED_STROKE_PX, 0.0, feathering],
    ];
    floats[..16].copy_from_slice(head.as_flattened());
    for linetype in points::LINETYPES {
        let pattern = linetype.dash_pattern_px();
        // 2 つ 1 組の模様は、2 回繰り返して 4 つにそろえる。
        let lengths = pattern
            .iter()
            .cycle()
            .take(if pattern.is_empty() { 0 } else { 4 });
        let first = 16 + 4 * points::linetype_index(linetype);
        for (to, length) in floats[first..].iter_mut().zip(lengths) {
            *to = px_to_f32(*length);
        }
    }
    floats
}

/// egui の描く順の中に差し込む、図面の線。
struct Lines {
    gpu: Arc<Gpu>,
    stored: Vec<Stored>,
    view: [f32; VIEW_FLOATS],
}

impl egui_wgpu::CallbackTrait for Lines {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let mut view = self.view;
        for (to, pixels) in view.iter_mut().zip(screen.size_in_pixels) {
            *to = px_to_f32(f64::from(pixels)) / screen.pixels_per_point;
        }
        let bytes = view.map(f32::to_ne_bytes);
        queue.write_buffer(&self.gpu.view, 0, bytes.as_flattened());
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        // egui と同じく、画面の全体の座標で描く。切り取る範囲は、egui が決めてある。
        let [width, height] = info.screen_size_px.map(|v| px_to_f32(f64::from(v)));
        pass.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
        pass.set_pipeline(&self.gpu.pipeline);
        pass.set_bind_group(0, &self.gpu.bind_group, &[]);
        for Stored { buffer, points } in &self.stored {
            for slot in 0..4 {
                let from = u64::from(slot) * byte_len(BYTES);
                pass.set_vertex_buffer(slot, buffer.slice(from..));
            }
            pass.draw(0..8, 0..points - 3);
        }
    }
}

#[cfg(test)]
mod tests;
