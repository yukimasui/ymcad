//! 1 コマで GPU へ渡す三角形の量の上限（ADR-0092）。
//!
//! egui は、1 コマの全部の三角形を、頂点と番号の 2 つのバッファに入れる。GPU の上限を超える大きさを頼むと、wgpu は
//! アプリごと止める。上限を引き上げ、それでも入らない三角形は、間引いて渡す。

use std::sync::Arc;

use eframe::egui_wgpu::{wgpu, WgpuSetup};
use egui::epaint::Vertex;
use egui::{Mesh, Shape};

use super::layer::LARGE;

/// 使うバッファ 1 つの大きさの上限。GPU が許しても、これより大きくしない。確保できずに止まるおそれのほうが大きい。
const MOST_BUFFER: u64 = 1024 * 1024 * 1024;
/// 間引くときに、続けて残す三角形の頂点の数（egui が作る線の、弦 8 本分）。
const RUN: usize = 8 * 18;

/// バッファの大きさの上限を、GPU が許すところまで（[`MOST_BUFFER`] まで）引き上げる。
///
/// eframe の既定は、どの GPU でも 256MB。
pub fn raise(setup: &mut WgpuSetup) {
    if let WgpuSetup::CreateNew(setup) = setup {
        let usual = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut device = usual(adapter);
            device.required_limits.max_buffer_size =
                adapter.limits().max_buffer_size.min(MOST_BUFFER);
            device
        });
    }
}

/// 三角形の頂点と、頂点を指す番号の数。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Amount {
    vertices: usize,
    indices: usize,
}

impl Amount {
    fn new(vertices: usize, indices: usize) -> Self {
        Self { vertices, indices }
    }

    fn of_mesh(mesh: &Mesh) -> Self {
        Self::new(mesh.vertices.len(), mesh.indices.len())
    }

    /// 折れ線を、縁をぼかして塗り、縁取ったときの量。これより多くはならない。
    fn of_path(points: usize) -> Self {
        Self::new(6 * points, 30 * points)
    }

    /// egui が `shape` から作る量の見積もり。大きなかたまりは [`Shape::Mesh`] で渡しているので、ほかは
    /// おおまかでよい。
    fn of(shape: &Shape) -> Self {
        match shape {
            Shape::Noop | Shape::Callback(_) => Self::default(),
            Shape::Vec(shapes) => shapes.iter().map(Self::of).sum(),
            Shape::Mesh(mesh) => Self::of_mesh(mesh),
            Shape::Text(text) => Self::new(text.galley.num_vertices, text.galley.num_indices),
            Shape::LineSegment { .. } => Self::of_path(2),
            Shape::Path(path) => Self::of_path(path.points.len()),
            // 点の印。絵 1 枚で描かれる。
            Shape::Circle(circle) if circle.stroke.is_empty() => Self::new(4, 6),
            _ => Self::of_path(130),
        }
    }

    fn fits(self, most: Self) -> bool {
        self.vertices <= most.vertices && self.indices <= most.indices
    }
}

impl std::iter::Sum for Amount {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |a, b| {
            Self::new(a.vertices + b.vertices, a.indices + b.indices)
        })
    }
}

/// egui のプラグイン。描く形を渡す直前に、三角形の量を上限までにする。
#[derive(Debug)]
pub struct TriangleLimit {
    most: Amount,
    is_thinning: bool,
    /// 間引き始めたことを、まだ受け取っていない。
    has_begun: bool,
}

impl TriangleLimit {
    pub fn new(device: &wgpu::Device) -> Self {
        // egui は、バッファが足りなくなると、前の倍の大きさにする。半分までに抑えれば、倍にしても超えない。
        let most = usize::try_from(device.limits().max_buffer_size / 2).unwrap_or(usize::MAX);
        Self {
            most: Amount::new(most / size_of::<Vertex>(), most / size_of::<u32>()),
            is_thinning: false,
            has_begun: false,
        }
    }

    /// 前に受け取ってから、間引き始めたか。
    pub fn take_begun(&mut self) -> bool {
        std::mem::take(&mut self.has_begun)
    }

    #[cfg(test)]
    pub fn is_thinning(&self) -> bool {
        self.is_thinning
    }

    /// 上限を超えていれば、大きなかたまりを、同じ割合で間引く。画面の部品は小さいので変わらない。
    fn thin(&mut self, shapes: &mut [egui::epaint::ClippedShape]) {
        let total = |shapes: &[egui::epaint::ClippedShape]| -> Amount {
            shapes.iter().map(|s| Amount::of(&s.shape)).sum()
        };
        let before = total(shapes);
        self.is_thinning = !before.fits(self.most);
        if !self.is_thinning {
            return;
        }
        let mut large: Vec<&mut Arc<Mesh>> = Vec::new();
        for s in shapes {
            if let Shape::Mesh(mesh) = &mut s.shape {
                if mesh.vertices.len() >= LARGE {
                    large.push(mesh);
                }
            }
        }
        let of_large: Amount = large.iter().map(|m| Amount::of_mesh(m)).sum();
        let room = Amount::new(
            (self.most.vertices + of_large.vertices).saturating_sub(before.vertices),
            (self.most.indices + of_large.indices).saturating_sub(before.indices),
        );
        let mut step = (of_large.indices.div_ceil(room.indices.max(1))).max(2);
        // 残した所の切れ目では頂点を分け合えないので、頂点は割合ほどには減らない。入るまで粗くする。
        let thinned = loop {
            let thinned: Vec<_> = large.iter().map(|mesh| every(mesh, step)).collect();
            let is_coarsest = step > of_large.indices;
            if is_coarsest
                || thinned
                    .iter()
                    .map(Amount::of_mesh)
                    .sum::<Amount>()
                    .fits(room)
            {
                break thinned;
            }
            step += step.div_ceil(4);
        };
        for (mesh, thinned) in large.into_iter().zip(thinned) {
            *mesh = Arc::new(thinned);
        }
    }
}

/// `mesh` の三角形を、[`RUN`] ずつまとめて `step` 回に 1 回だけ残したもの。
///
/// 残すものは `mesh` と `step` だけで決まるので、同じ絵を描き続ける間は変わらない。
fn every(mesh: &Mesh, step: usize) -> Mesh {
    let mut thinned = Mesh::with_texture(mesh.texture_id);
    // 元の頂点が、新しい並びの何番か。
    let mut places = vec![u32::MAX; mesh.vertices.len()];
    for old in mesh.indices.chunks(RUN).step_by(step).flatten() {
        let Ok(at) = usize::try_from(*old) else {
            continue;
        };
        if places[at] == u32::MAX {
            places[at] = u32::try_from(thinned.vertices.len()).unwrap_or(0);
            thinned.vertices.push(mesh.vertices[at]);
        }
        thinned.indices.push(places[at]);
    }
    thinned
}

impl egui::Plugin for TriangleLimit {
    fn debug_name(&self) -> &'static str {
        "ymcad::TriangleLimit"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let before = self.is_thinning;
        self.thin(&mut output.shapes);
        if self.is_thinning && !before {
            self.has_begun = true;
            // 次のコマで知らせる（`CadApp::tell_thinned`）。
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests;
