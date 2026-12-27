//! 図面を GPU の頂点バッファに置いて描く（Issue #161、ADR-0092）。
//!
//! 点の並び（[`points`]）は、図面と選択が変わったときと、見る所が大きく変わったときだけ作る。ふだんのズームと
//! パンでは、変換の値（[`Viewport::place`]）だけを渡す。線を太らせるのも、縁をぼかすのも、破線に切るのも
//! シェーダ（`gpu/lines.wgsl`）が画面の長さで行うので、拡大しても作り直さなくてよい。
//!
//! 見る所が変わったための作り直しは、前の点で描き続けながら、何コマかに分けて進める（[`build`]）。

use std::future::Future;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eframe::egui_wgpu::{self, wgpu};

use super::curve::TESSELLATION_SAGITTA_PX;
use super::hatch::PATTERN_STROKE_PX;
use super::ink::InkOptions;
use super::layer::Layer;
use super::{ENTITY_STROKE_PX, SELECTED_STROKE_PX};
use crate::viewport::{px_to_f32, Anchor, Viewport};
use cad_core::geom::Aabb;
use cad_core::EntityId;

mod build;
mod points;

pub use build::Drawing;
pub(super) use build::Source;
use points::{Block, Piece, BYTES, LEAD, TRAIL};
pub use points::{Pen, Points, Shade, When, Width};

/// 次の点を作るのに、1 コマで使う時間の目安。
const SLICE: Duration = Duration::from_millis(4);
/// 1 度に手分けする図形の重さ（線 1 本が 1）。4 コアで 4〜6ms ほど。小さいと、手分けの割に進まず、次の点が
/// 間に合わない。
const LINES_AT_ONCE: usize = 32_000;
/// 動かしている図形がこれより少なければ、GPU に置かない。置く手間のほうが高くつく（`render::draw_moving`）。
const MANY_MOVING: usize = 2_000;
/// 曲線を、作ったときの倍率の何倍の細かさで割っておくか。
const ZOOM_ROOM: f64 = 2.0;
/// 作ったときの倍率の、この倍まで拡大・縮小しても描ける。[`ZOOM_ROOM`] を超えると、曲線が少し粗く見える。
const ZOOM_LIMIT: f64 = 3.0;
/// 描ける範囲に、どれだけ余裕があるか。
#[derive(Debug, Clone, Copy)]
struct Room {
    /// 作ったときの倍率の、何倍までか。
    zoom: f64,
    /// 余白が、画面の何倍あるか。
    margin: f64,
}

/// これより余裕が無くなったら、次の点を作り始める。
const EARLY: Room = Room {
    zoom: 1.4,
    margin: 0.5,
};
/// これより余裕が無くなったら、作るのを急ぐ。足りなくなると、残りを 1 コマで作ることになる。
const URGENT: Room = Room {
    zoom: 2.0,
    margin: 0.25,
};
/// 次の点を、いまの倍率から何倍まで先に合わせるか。[`EARLY`] より小さくして、できた後に拡大をやめても、作り直しが
/// 続かないようにする。
const MOST_AHEAD: f64 = 1.3;
/// 急ぐときに、1 コマで使う時間（ふだんの何倍か）。
const HURRY: u32 = 3;
/// バッファ 1 つの大きさの上限。GPU の上限（ふつう 256MB）より小さくして、1 度に確保しやすくする。
const MOST_BYTES: u64 = 64 * 1024 * 1024;
/// シェーダに渡す値の、`f32` の数と、その後に続く整数の数。`lines.wgsl` の `View`。
const VIEW_FLOATS: usize = 32;
const VIEW_TURNS: usize = 16;
/// 破線の、曲線の始点からの長さの目盛り。1 画素の 2 の何乗分の 1 か。
const DASH_PX_BITS: i32 = 6;

/// 図面の線を描くための、GPU の側の用意。起動したときに 1 回作る。
#[derive(Debug)]
pub struct Gpu {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    most_bytes: u64,
    /// ふだんは [`ZOOM_ROOM`]。テストだけが変える。
    zoom_room: f64,
    slice: Duration,
    at_once: usize,
    pub many_moving: usize,
}

impl Gpu {
    /// 作れなければ `None`。今までの描き方で描けばよい。
    pub fn new(state: &egui_wgpu::RenderState) -> Option<Arc<Self>> {
        Self::with_shader(state, include_str!("gpu/lines.wgsl"))
    }

    fn with_shader(state: &egui_wgpu::RenderState, shader: &str) -> Option<Arc<Self>> {
        let device = &state.device;
        guarded(device, || Self::build(device, state.target_format, shader)).map(Arc::new)
    }

    /// 決まりを `change` で変えたもの（テスト用）。
    #[cfg(test)]
    fn tuned(state: &egui_wgpu::RenderState, change: impl FnOnce(&mut Self)) -> Arc<Self> {
        let shader = include_str!("gpu/lines.wgsl");
        let mut made = Self::build(&state.device, state.target_format, shader);
        change(&mut made);
        Arc::new(made)
    }

    fn build(device: &wgpu::Device, format: wgpu::TextureFormat, shader: &str) -> Self {
        let source = points::styles() + shader;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ymcad lines"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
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
                    slot(&[
                        attribute(wgpu::VertexFormat::Float32x2, 0, 1),
                        attribute(wgpu::VertexFormat::Unorm8x4, 8, 2),
                        attribute(wgpu::VertexFormat::Uint32, 12, 3),
                        // 値は、小数としても整数としても読む。
                        attribute(wgpu::VertexFormat::Float32, 16, 4),
                        attribute(wgpu::VertexFormat::Uint32, 16, 8),
                    ]),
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
            layout,
            most_bytes: MOST_BYTES.min(device.limits().max_buffer_size),
            zoom_room: ZOOM_ROOM,
            slice: SLICE,
            at_once: LINES_AT_ONCE,
            many_moving: MANY_MOVING,
        }
    }

    /// シェーダに渡す値の置き場所。用意できなければ `None`。
    fn slot(&self) -> Option<Slot> {
        guarded(&self.device, || self.build_slot())
    }

    fn build_slot(&self) -> Slot {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ymcad view"),
            size: byte_len(4 * (VIEW_FLOATS + VIEW_TURNS)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ymcad view"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Slot { buffer, bind_group }
    }

    /// 点の並びを GPU に置く。`pieces` は描く順。載りきらなければ `None`。
    fn upload(&self, pieces: &[Piece]) -> Option<Vec<Stored>> {
        let ends = LEAD.len() + TRAIL.len();
        let mut stored = Vec::new();
        let mut rest = pieces;
        while !rest.is_empty() {
            let mut size = byte_len(ends);
            let fits = |piece: &&Piece| {
                size += byte_len(piece.bytes.len());
                size <= self.most_bytes
            };
            let count = rest.iter().take_while(fits).count();
            if count == 0 {
                return None;
            }
            let (these, others) = rest.split_at(count);
            rest = others;
            // 何も見えていない。頭と終わりだけのバッファは、4 つにずらして渡せない（wgpu が止まる）。
            if these.iter().all(|piece| piece.bytes.is_empty()) {
                continue;
            }
            let parts = || {
                let middle = these.iter().map(|piece| &piece.bytes[..]);
                std::iter::once(&LEAD[..])
                    .chain(middle)
                    .chain(std::iter::once(&TRAIL[..]))
            };
            let bytes: usize = parts().map(<[u8]>::len).sum();
            let mut before = LEAD.len() / BYTES;
            let mut blocks = Vec::new();
            for piece in these {
                for Block { points, area } in &piece.blocks {
                    // 点 `i` から始まるものは、1 つ前の点から読む組。
                    let from = u32::try_from(before + points.start - 1).ok()?;
                    let to = u32::try_from(before + points.end - 1).ok()?;
                    blocks.push((from..to, *area));
                }
                before += piece.bytes.len() / BYTES;
            }
            stored.push(Stored {
                buffer: self.filled(bytes, parts())?,
                blocks: blocks.into(),
            });
        }
        Some(stored)
    }

    /// `parts` を続けて並べたバッファ。確保できなければ `None`。
    fn filled<'a>(
        &self,
        bytes: usize,
        parts: impl Iterator<Item = &'a [u8]>,
    ) -> Option<wgpu::Buffer> {
        let buffer = guarded(&self.device, || {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ymcad lines"),
                size: byte_len(bytes),
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: true,
            })
        })?;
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

/// GPU の側のものを `make` で作る。誤りが出たら `None`。
///
/// 受け取らなかった誤りは、wgpu がアプリごと止める。どの種類でも、今までの描き方へ移ればよい。シェーダの誤りと
/// GPU の状態が無くなったこと・メモリ不足・ドライバの中の失敗（シェーダのコンパイルなど）の 3 つに分かれている。
fn guarded<T>(device: &wgpu::Device, make: impl FnOnce() -> T) -> Option<T> {
    use wgpu::ErrorFilter::{Internal, OutOfMemory, Validation};
    let scopes = [Validation, OutOfMemory, Internal].map(|kind| device.push_error_scope(kind));
    let made = make();
    // 作った順の逆に、全部を閉じる。
    let mut errors = Vec::new();
    for scope in scopes.into_iter().rev() {
        errors.extend(now(scope.pop()));
    }
    if let Some(why) = errors.first() {
        log::warn!("図面を GPU に置けないので、今までの描き方で描く: {why}");
        return None;
    }
    Some(made)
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

/// どちらの描き方にするか。`setting` は環境変数 `YMCAD_GPU`（`1` なら GPU、`0` なら今までの描き方）。
///
/// 決めていなければ、本物の GPU があるときだけ GPU で描く。CPU が GPU のまねをする環境では、図形を画面へ移す
/// 計算をどちらにしても CPU がするので、速くならない。
pub fn is_wanted(setting: Option<&str>, device: wgpu::DeviceType) -> bool {
    match setting {
        Some("1") => true,
        Some("0") => false,
        _ => device != wgpu::DeviceType::Cpu,
    }
}

/// シェーダに渡す値の置き場所。
#[derive(Debug, Clone)]
struct Slot {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// GPU に置いた点の並び。
#[derive(Debug, Clone)]
struct Stored {
    buffer: wgpu::Buffer,
    /// かたまりごとの、描く組の番号と範囲。
    blocks: Arc<[(Range<u32>, Aabb)]>,
}

impl Stored {
    /// `seen` に掛かるかたまりの、描く組。続いたものは 1 つにする。
    fn seen_in(&self, seen: &Aabb) -> Vec<Range<u32>> {
        let mut ranges: Vec<Range<u32>> = Vec::new();
        for (range, area) in self.blocks.iter() {
            if range.is_empty() || !area.intersects(seen) {
                continue;
            }
            match ranges.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => ranges.push(range.clone()),
            }
        }
        ranges
    }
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
    /// 作ったときの倍率。
    scale: f64,
}

impl Cover {
    /// 倍率が `ahead` 倍になったときに見える所と、その上下左右に画面 1 つ分ずつ。いま見えている所も入る。
    pub fn around(vp: &Viewport, gpu: &Gpu, ahead: f64) -> Self {
        let view = vp.visible_model_rect();
        let scale = vp.scale() * ahead;
        let margin = (1.5 / ahead - 0.5).max(1.0);
        Self {
            area: view.expanded(margin * view.width().max(view.height())),
            sagitta: f64::from(TESSELLATION_SAGITTA_PX) / (scale * gpu.zoom_room),
            anchor: Anchor::new(vp.center()),
            scale,
        }
    }

    /// 描ける倍率の範囲。
    pub fn shown_scales(&self) -> (f64, f64) {
        (self.scale / ZOOM_LIMIT, self.scale * ZOOM_LIMIT)
    }

    /// 破線の、曲線の始点からの長さを数える目盛り。図面の長さ 1 の、2 の何乗分の 1 か。
    ///
    /// どの倍率で描いても、目盛り 1 つは 1 画素の 64 分の 1 より小さい。48 桁で数えるので、始点から 4 兆画素まで
    /// 正しい。
    pub fn dash_bits(&self) -> i32 {
        let (_, most) = self.shown_scales();
        // `most` は 2 の `exponent` + 1 乗より小さい。
        let exponent = i32::try_from((most.to_bits() >> 52) & 0x7ff).unwrap_or(0) - 1023;
        exponent + 1 + DASH_PX_BITS
    }

    /// `vp` で見えている所を、欠けずに描けるか。
    fn can_show(&self, vp: &Viewport) -> bool {
        let (least, most) = self.shown_scales();
        (least..=most).contains(&vp.scale()) && self.area.contains_aabb(&seen_in(vp))
    }

    /// 描けるうえに、まだ `room` の余裕があるか。
    fn has_room(&self, vp: &Viewport, room: Room) -> bool {
        let view = vp.visible_model_rect();
        let margin = room.margin * view.width().max(view.height());
        let zoomed = vp.scale() / self.scale;
        (1.0 / room.zoom..=room.zoom).contains(&zoomed)
            && self.area.contains_aabb(&view.expanded(margin))
    }
}

/// 見えている所。線の幅と縁のぼかしの分だけ広い。
fn seen_in(vp: &Viewport) -> Aabb {
    let margin = vp.px_to_model_len(2.0 * SELECTED_STROKE_PX);
    vp.visible_model_rect().expanded(margin)
}

/// 描く順に並べた、図面の一部。
#[derive(Debug)]
enum Part {
    Points(Stored),
    /// 線が多すぎて、見えている所の線だけを作る模様。今までの描き方で描く。
    Painted {
        id: EntityId,
        /// 図形の中の何番目か。
        part: usize,
        kept: Option<Layer>,
    },
}

/// GPU に置いた図面。
#[derive(Debug)]
struct GpuLayer {
    cover: Cover,
    slot: Slot,
    parts: Vec<Part>,
}

impl GpuLayer {
    /// 用意できなければ `None`。
    fn new(gpu: &Gpu, cover: Cover) -> Option<Self> {
        Some(Self {
            cover,
            slot: gpu.slot()?,
            parts: Vec::new(),
        })
    }

    /// 続いた点の並びを描く図形。
    fn shape(
        &self,
        gpu: &Arc<Gpu>,
        stored: Vec<Stored>,
        vp: &Viewport,
        ink: &InkOptions,
        feathering: f32,
    ) -> egui::Shape {
        let seen = seen_in(vp);
        let lines = Lines {
            gpu: Arc::clone(gpu),
            slot: self.slot.clone(),
            ranges: stored.iter().map(|s| s.seen_in(&seen)).collect(),
            stored,
            view: view_floats(vp, self.cover.anchor, ink.pixels_per_point, feathering),
            turns: turns(vp, self.cover.dash_bits()),
        };
        egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(vp.rect(), lines))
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
    let widths = Width::ALL.map(|width| match width {
        Width::Normal => ENTITY_STROKE_PX,
        Width::Selected => SELECTED_STROKE_PX,
        Width::Pattern => PATTERN_STROKE_PX,
    });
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
        [widths[0], widths[1], widths[2], feathering],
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

/// 目盛り 1 つが模様の何周期にあたるかを、線種ごとに。小数点より下 64 桁の、上と下の 32 桁。
///
/// 長さ（整数）に掛けると、あふれた桁が何周目か、残りが 1 周の中のどこかになる。
fn turns(vp: &Viewport, dash_bits: i32) -> [u32; VIEW_TURNS] {
    let mut turns = [0; VIEW_TURNS];
    for linetype in points::LINETYPES {
        let pattern = linetype.dash_pattern_px();
        let repeats = if pattern.len() == 2 { 2.0 } else { 1.0 };
        let period = repeats * pattern.iter().sum::<f64>();
        if period > 0.0 {
            let turn = points::fixed(vp.scale() / period, 64 - dash_bits);
            let first = 4 * points::linetype_index(linetype);
            turns[first..first + 2].copy_from_slice(&points::halves(turn));
        }
    }
    turns
}

/// egui の描く順の中に差し込む、図面の線。
struct Lines {
    gpu: Arc<Gpu>,
    slot: Slot,
    stored: Vec<Stored>,
    /// `stored` ごとの、描く組。
    ranges: Vec<Vec<Range<u32>>>,
    view: [f32; VIEW_FLOATS],
    turns: [u32; VIEW_TURNS],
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
        let mut bytes = view.map(f32::to_ne_bytes).as_flattened().to_vec();
        bytes.extend_from_slice(self.turns.map(u32::to_ne_bytes).as_flattened());
        queue.write_buffer(&self.slot.buffer, 0, &bytes);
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
        pass.set_bind_group(0, &self.slot.bind_group, &[]);
        for (Stored { buffer, .. }, ranges) in self.stored.iter().zip(&self.ranges) {
            for slot in 0..4 {
                let from = u64::from(slot) * byte_len(BYTES);
                pass.set_vertex_buffer(slot, buffer.slice(from..));
            }
            for range in ranges {
                pass.draw(0..8, range.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests;
