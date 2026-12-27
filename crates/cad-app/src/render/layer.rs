//! 図面の図形を描いた結果の控え。
//!
//! 図形を画面の座標へ移して三角形にするのは、図面と見ている所と選択が変わったときだけでよい。
//! マウスを動かすだけのコマは、控えを渡して済ませる。

use std::ops::Range;

use super::ink::{InkOptions, MeshInk};
use crate::parallel;
use crate::viewport::Viewport;
use cad_core::EntityId;

/// 描いた結果を決めるもの。図面そのもの（版番号）は、控えの持ち主が見る。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerKey {
    pub viewport: Viewport,
    /// 選択の版番号。
    pub selection: u64,
    /// コンポーネントを編集しているか。
    pub is_editing: bool,
    /// 描かない図形。
    pub hidden: Option<EntityId>,
    pub background: egui::Color32,
    pub ink: InkOptions,
}

/// 描いた結果。
#[derive(Debug)]
pub struct Layer {
    key: LayerKey,
    shapes: Vec<egui::Shape>,
}

impl Layer {
    pub fn new(key: LayerKey, shapes: Vec<egui::Shape>) -> Self {
        let shapes = joined(shapes);
        Self { key, shapes }
    }

    pub fn shapes(&self) -> &[egui::Shape] {
        &self.shapes
    }

    /// `key` で描いたものなら、それを返す。
    pub fn shapes_for(&self, key: &LayerKey) -> Option<&[egui::Shape]> {
        (self.key == *key).then_some(&self.shapes)
    }
}

/// [`apart`] で切り取る範囲を広げる幅 [px]。画素に丸めると、広げないのと同じ範囲になる
/// （縮めると、画素の半分に掛かった端が 1 画素減る）。
const APART_PX: f32 = 1.0 / 256.0;

/// ほかの図形と 1 つにまとめられない、同じ所を描く `painter`。`step`（1 から）が違うものどうしも、まとめられない。
///
/// egui は、切り取る範囲が同じ図形を 1 つのかたまりにまとめる。何百万もの頂点の後ろに線を 1 本足すだけで、
/// 入れ物を広げるための写し直しに、描くのと同じくらいの時間が掛かる。
pub fn apart(painter: &egui::Painter, step: f32) -> egui::Painter {
    let mut clip = painter.clip_rect();
    clip.max.x += step * APART_PX;
    let mut painter = painter.clone();
    painter.set_clip_rect(clip);
    painter
}

/// `shapes` を描く。大きなかたまりは、隣どうしがまとめられないように、切り取る範囲を交互に変える。
///
/// egui は、別のかたまりの 1 つめなら、写さずにそのまま受け取る。
pub fn extend_apart(painter: &egui::Painter, shapes: impl IntoIterator<Item = egui::Shape>) {
    let painters = [painter.clone(), apart(painter, 1.0)];
    let mut turn = 0;
    for shape in shapes {
        if matches!(&shape, egui::Shape::Mesh(mesh) if mesh.vertices.len() >= LARGE) {
            turn = 1 - turn;
        }
        painters[turn].add(shape);
    }
}

/// 描く回数が増えても、写すのを省くほうが得になる頂点の数。
pub(super) const LARGE: usize = 4_000;
/// 1 つにまとめる頂点の数の上限（20MB）。32MB を超える入れ物は、毎コマ OS から取り直すことになり、写すのが倍遅い。
const MOST: usize = 1_000_000;

/// 続いている三角形のかたまりを、[`MOST`] までずつまとめる。
///
/// 控えたものは、毎コマ、かたまりごとに写される。何十個もあると、描く回数が増える。
fn joined(shapes: Vec<egui::Shape>) -> Vec<egui::Shape> {
    let mut joined = Vec::with_capacity(shapes.len());
    let mut shapes = shapes.into_iter().peekable();
    while let Some(shape) = shapes.next() {
        let egui::Shape::Mesh(first) = shape else {
            joined.push(shape);
            continue;
        };
        let mut count = first.vertices.len();
        let fits = |next: &egui::Mesh, first: &egui::Mesh, count: usize| {
            next.texture_id == first.texture_id && count + next.vertices.len() <= MOST
        };
        let mut run = vec![first];
        while let Some(egui::Shape::Mesh(next)) =
            shapes.next_if(|s| matches!(s, egui::Shape::Mesh(m) if fits(m, &run[0], count)))
        {
            count += next.vertices.len();
            run.push(next);
        }
        if run.len() > 1 {
            let mut all = egui::Mesh::with_texture(run[0].texture_id);
            all.reserve_vertices(run.iter().map(|m| m.vertices.len()).sum());
            all.reserve_triangles(run.iter().map(|m| m.indices.len() / 3).sum());
            // 写したものから捨てる。
            run.drain(..).for_each(|m| all.append_ref(&m));
            run.push(all.into());
        }
        joined.extend(run.into_iter().map(egui::Shape::Mesh));
    }
    joined
}

/// `count` 個の図形を `draw` で描いた結果。並びは、1 つずつ順に描いたときと同じ。
///
/// 多ければ手分けする。`draw` は、受け持つ番号と描く先を受け取る。
pub fn draw_in_parallel(
    count: usize,
    options: InkOptions,
    draw: impl Fn(Range<usize>, &MeshInk) + Sync,
) -> Vec<egui::Shape> {
    let drawn = parallel::in_chunks(count, |range| {
        let ink = MeshInk::new(options);
        draw(range, &ink);
        ink.finish()
    });
    drawn.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests;
