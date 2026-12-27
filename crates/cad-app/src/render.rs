//! 図面の描画。
//!
//! ここでは `&Document` と [`Viewport`] を読むだけで、状態を変更しない。
//! モデル座標からスクリーン座標への変換は必ず [`Viewport`] を経由すること
//! （このモジュールに `as f32` を書かない）。

use crate::drafting::PolarHit;
use crate::editing::EditSession;
use crate::grips::{Grip, GripGroup};
use crate::resolved::{ResolvedInstances, Seen};
use crate::selection::{Selection, WindowMode};
use crate::session::shape_menu::Doomed;
use crate::tools::text::TextEntry;
use crate::tools::EntityPreview;
use crate::viewport::{px_to_f32, Viewport};
use cad_core::component::{self, Look};
use cad_core::geom::{Aabb, Hatch, Line, Point2, Polyline, Segment, Vec2};
use cad_core::layer::{AciColor, LayerTable, LineType};
use cad_core::snap::{SnapCandidate, SnapKind};
use cad_core::{Document, Entity, EntityId, Geometry};
use std::borrow::Cow;
use std::collections::BTreeMap;

mod curve;
mod dimension;
mod gpu;
mod hatch;
mod ink;
mod layer;
mod limit;
mod text;

pub use gpu::{is_wanted as wants_gpu, Drawing as GpuDrawing, Gpu};
use gpu::{Pen, Points, Width};
use ink::{Ink, InkOptions, MeshInk};
pub use layer::Layer;
use layer::LayerKey;
pub use limit::{raise as raise_limits, TriangleLimit};

pub use hatch::{
    draw_bridged_gap, draw_gap, draw_hatch_sample, draw_tint, Faces, HatchShapes, Tint,
};

/// 細グリッドの目標間隔 [px]。この値に最も近い 1/2/5 系列の刻みを選ぶ。
const MINOR_GRID_TARGET_PX: f32 = 12.0;
/// 太グリッドは細グリッドの何倍か。
const MAJOR_GRID_RATIO: f64 = 10.0;
/// これより密になった細グリッドは描かない（潰れて面になるため）。
const MIN_GRID_SPACING_PX: f32 = 4.0;
/// 1 方向あたりに描くグリッド線の上限。極端なズームで描画が止まるのを防ぐ。
const MAX_GRID_LINES: usize = 2000;

/// 原点マーカーの腕の長さ [px]。
const ORIGIN_MARKER_PX: f32 = 14.0;

/// `raw` 以上で最も小さい 1/2/5 × 10^k の値を返す。
///
/// グリッド間隔をズームに応じて段階的に変えるために使う。
#[must_use]
pub fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let exp = raw.log10().floor();
    let base = 10f64.powf(exp);
    let mantissa = raw / base;
    let mult = if mantissa <= 1.0 {
        1.0
    } else if mantissa <= 2.0 {
        2.0
    } else if mantissa <= 5.0 {
        5.0
    } else {
        10.0
    };
    mult * base
}

/// 細いグリッドの線の間隔。描くのも、吸い付く（`grid.rs`）のも、この間隔。
#[must_use]
pub fn grid_spacing(vp: &Viewport) -> f64 {
    nice_step(vp.px_to_model_len(MINOR_GRID_TARGET_PX))
}

/// グリッドと座標軸を描く。
pub fn draw_grid(painter: &egui::Painter, vp: &Viewport, visuals: &egui::Visuals) {
    let rect = vp.rect();
    let view = vp.visible_model_rect();
    if view.is_empty() {
        return;
    }

    let minor = grid_spacing(vp);
    let major = minor * MAJOR_GRID_RATIO;

    let bg = visuals.extreme_bg_color;
    let minor_color = blend(bg, visuals.text_color(), 0.10);
    let major_color = blend(bg, visuals.text_color(), 0.22);
    let axis_color = blend(bg, visuals.text_color(), 0.45);

    // 細グリッドは潰れる手前で打ち切る。太グリッドは常に描く。
    if vp.model_len_to_px(minor) >= MIN_GRID_SPACING_PX {
        draw_grid_lines(painter, vp, minor, minor_color, 1.0);
    }
    draw_grid_lines(painter, vp, major, major_color, 1.0);

    // 座標軸（モデル座標の x = 0 / y = 0）。
    let origin = vp.model_to_screen(Point2::ORIGIN);
    if rect.x_range().contains(origin.x) {
        painter.line_segment(
            [
                egui::pos2(origin.x, rect.top()),
                egui::pos2(origin.x, rect.bottom()),
            ],
            egui::Stroke::new(1.0, axis_color),
        );
    }
    if rect.y_range().contains(origin.y) {
        painter.line_segment(
            [
                egui::pos2(rect.left(), origin.y),
                egui::pos2(rect.right(), origin.y),
            ],
            egui::Stroke::new(1.0, axis_color),
        );
    }
}

/// `min`..=`max` の範囲を `step` 刻みで走るモデル座標を返す。
///
/// 本数は [`MAX_GRID_LINES`] で頭打ちにする。極端なズームや不正な刻みで
/// 描画が停止しないことを保証するのが目的で、この上限があるおかげで
/// グリッド描画のコストはズーム倍率によらず一定に抑えられる。
///
/// 添字を f64 で持って毎回 `i * step` を計算するのは、`x += step` の累積加算だと
/// 誤差が溜まって格子が歪むため。
fn grid_coords(min: f64, max: f64, step: f64) -> impl Iterator<Item = f64> {
    let valid = step.is_finite() && step > 0.0 && min.is_finite() && max.is_finite() && min <= max;
    let first = if valid { (min / step).ceil() } else { 0.0 };
    // 本数の見積もり。f64 → 整数のキャストを避けるため、上限まで数え上げて決める。
    // 上限が 2000 本なので数え上げのコストは無視できる。
    let count = if valid {
        let span = (max - min) / step;
        let mut n = 0u32;
        while f64::from(n) <= span && (n as usize) < MAX_GRID_LINES {
            n += 1;
        }
        n
    } else {
        0
    };

    (0..count)
        .map(move |k| (first + f64::from(k)) * step)
        .take_while(move |v| *v <= max)
}

/// 指定した刻みで縦横のグリッド線を引く。
fn draw_grid_lines(
    painter: &egui::Painter,
    vp: &Viewport,
    step: f64,
    color: egui::Color32,
    width: f32,
) {
    let rect = vp.rect();
    let view = vp.visible_model_rect();
    let stroke = egui::Stroke::new(width, color);

    // 垂直線（モデル空間の一定 x）
    for x in grid_coords(view.min.x, view.max.x, step) {
        let sx = vp.model_to_screen(Point2::new(x, view.min.y)).x;
        painter.line_segment(
            [egui::pos2(sx, rect.top()), egui::pos2(sx, rect.bottom())],
            stroke,
        );
    }

    // 水平線（モデル空間の一定 y）
    for y in grid_coords(view.min.y, view.max.y, step) {
        let sy = vp.model_to_screen(Point2::new(view.min.x, y)).y;
        painter.line_segment(
            [egui::pos2(rect.left(), sy), egui::pos2(rect.right(), sy)],
            stroke,
        );
    }
}

/// 原点マーカーを描く。
pub fn draw_origin_marker(painter: &egui::Painter, vp: &Viewport) {
    let o = vp.model_to_screen(Point2::ORIGIN);
    if !vp.rect().expand(ORIGIN_MARKER_PX).contains(o) {
        return;
    }

    // AutoCAD の UCS アイコンに倣い、X 軸を赤・Y 軸を緑にする。
    let x_axis = egui::Color32::from_rgb(0xd0, 0x45, 0x3c);
    let y_axis = egui::Color32::from_rgb(0x4c, 0xaf, 0x50);

    painter.line_segment(
        [o, egui::pos2(o.x + ORIGIN_MARKER_PX, o.y)],
        egui::Stroke::new(1.6, x_axis),
    );
    painter.line_segment(
        [o, egui::pos2(o.x, o.y - ORIGIN_MARKER_PX)],
        egui::Stroke::new(1.6, y_axis),
    );
    painter.circle_stroke(o, 3.0, egui::Stroke::new(1.2, x_axis));
}

/// 2 色を `t` の割合で混ぜる。グリッドの濃淡をテーマに追従させるために使う。
fn blend(from: egui::Color32, to: egui::Color32, t: f32) -> egui::Color32 {
    egui::Color32::from_rgb(
        lerp_u8(from.r(), to.r(), t),
        lerp_u8(from.g(), to.g(), t),
        lerp_u8(from.b(), to.b(), t),
    )
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "0..=255 に収まる色成分の補間。範囲は clamp で保証している"
)]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let a = f32::from(a);
    let b = f32::from(b);
    (a + (b - a) * t.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8
}

// ---------------------------------------------------------------------------
// エンティティの描画
// ---------------------------------------------------------------------------

/// 通常の線幅 [px]。
const ENTITY_STROKE_PX: f32 = 1.2;
/// 選択中の線幅 [px]。
const SELECTED_STROKE_PX: f32 = 2.2;

/// 線分 1 本（曲線では、折れ線に割った弦 1 本）あたりに描く破線の最大本数。
/// 極端なズームで線が長くなっても、描画が止まらないようにする。
const MAX_DASHES_PER_SEGMENT: usize = 2000;

/// 選択中のエンティティの色。
const SELECTED_COLOR: egui::Color32 = egui::Color32::from_rgb(0x4f, 0xc3, 0xf7);
/// ラバーバンド（確定前）の色。
pub const PREVIEW_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0xc1, 0x07);

/// コンポーネント編集中に、編集対象外を淡くする割合。
///
/// 消してしまうと位置関係が分からなくなるので、**見えるが目立たない**程度にする。
const DIMMED_ALPHA: f32 = 0.25;

/// 背景の上に出す色を、色の番号ごとに 1 回だけ求める。
///
/// 求めるのは重く、図面に出てくる番号は少ないので、出てきたものから覚えていく。
struct Palette {
    background: (u8, u8, u8),
    colors: [Option<egui::Color32>; 256],
}

impl Palette {
    fn on(background: egui::Color32) -> Self {
        Self {
            background: (background.r(), background.g(), background.b()),
            colors: [None; 256],
        }
    }

    fn color(&mut self, aci: AciColor) -> egui::Color32 {
        let background = self.background;
        *self.colors[usize::from(aci.0)].get_or_insert_with(|| {
            let (r, g, b) = aci.rgb_on(background);
            egui::Color32::from_rgb(r, g, b)
        })
    }
}

/// 図面のエンティティを描く。
///
/// 見えていない図形と、画面外の図形は描かない。
///
/// 描いた結果は `resolved` に控える。図面・見ている所・選択が前と同じなら、控えを渡すだけになる。
///
/// `resolved` はコンポーネントインスタンスの、見えている中身のキャッシュ。
/// インスタンスは中身を持たないので、これを通さないと描けない。
/// `background` はキャンバスの背景色。沈む色を読める明るさへ寄せる（[`AciColor::rgb_on`]）。
pub fn draw_entities(
    painter: &egui::Painter,
    doc: &Document,
    vp: &Viewport,
    selection: &Selection,
    resolved: &mut ResolvedInstances,
    editing: Option<&EditSession>,
    background: egui::Color32,
) {
    if vp.visible_model_rect().is_empty() {
        return;
    }
    resolved.refresh(doc);
    let key = LayerKey {
        viewport: *vp,
        selection: selection.revision(),
        is_editing: editing.is_some(),
        hidden: resolved.hidden(),
        background,
        ink: InkOptions::of(painter),
    };
    let sheet = Sheet::new(doc, vp, selection, editing, background);
    if let Some(gpu) = resolved.gpu() {
        let source = gpu::Source {
            gpu: &gpu,
            sheet: &sheet,
            doc,
        };
        let mut drawing = resolved.take_on_gpu();
        let is_drawn = drawing.draw(source, resolved, painter, &key);
        resolved.put_on_gpu(drawing);
        if is_drawn {
            // 同じ絵の三角形は、もう要らない。
            resolved.drop_layer();
            return;
        }
    }
    let painter = layer::apart(painter, 1.0);
    if let Some(shapes) = resolved.layer().and_then(|layer| layer.shapes_for(&key)) {
        layer::extend_apart(&painter, shapes.iter().cloned());
        return;
    }
    // 三角形は何十 MB にもなる。作る間、前のものを持ち続けない。
    resolved.drop_layer();
    let ink = MeshInk::new(key.ink);
    sheet.draw_fills(&ink, doc, resolved);
    let mut shapes = ink.finish();
    let seen: Vec<_> = resolved.lines_in(&sheet.cull, doc).collect();
    let contents = &*resolved;
    shapes.extend(layer::draw_in_parallel(
        seen.len(),
        key.ink,
        |range, ink| {
            sheet.draw_lines(ink, contents, &seen[range]);
        },
    ));
    let layer = Layer::new(key, shapes);
    layer::extend_apart(&painter, layer.shapes().iter().cloned());
    resolved.keep_layer(layer);
}

/// 控えも手分けもせずに、[`draw_entities`] と同じものを 1 つずつ `painter` に描く。描いたものを調べる
/// テストと、控えを確かめるテストに使う。
#[cfg(test)]
pub fn draw_entities_directly(
    painter: &egui::Painter,
    doc: &Document,
    vp: &Viewport,
    selection: &Selection,
    resolved: &mut ResolvedInstances,
    editing: Option<&EditSession>,
    background: egui::Color32,
) {
    resolved.refresh(doc);
    let sheet = Sheet::new(doc, vp, selection, editing, background);
    sheet.draw_fills(painter, doc, resolved);
    let seen: Vec<_> = resolved.lines_in(&sheet.cull, doc).collect();
    sheet.draw_lines(painter, resolved, &seen);
}

/// 図面のエンティティを描くときの決まり。
///
/// `Document` は、やり直しの履歴があって別のスレッドに渡せないので、要るものだけを持つ。
struct Sheet<'a> {
    vp: &'a Viewport,
    /// 描く範囲。境界上の要素が消えないように、線幅ぶんだけ広げてある。
    cull: Aabb,
    layers: &'a LayerTable,
    selected: &'a BTreeMap<EntityId, u64>,
    editing: Option<&'a EditSession>,
    background: egui::Color32,
    /// 選んだ図形だけを、仮の形として描くか（[`draw_moving`]）。
    is_moving: bool,
}

impl<'a> Sheet<'a> {
    fn new(
        doc: &'a Document,
        vp: &'a Viewport,
        selection: &'a Selection,
        editing: Option<&'a EditSession>,
        background: egui::Color32,
    ) -> Self {
        Self {
            vp,
            cull: vp
                .visible_model_rect()
                .expanded(vp.px_to_model_len(SELECTED_STROKE_PX)),
            layers: doc.layers(),
            selected: selection.ids(),
            editing,
            background,
            is_moving: false,
        }
    }

    /// 描く図形か。
    fn shows(&self, id: EntityId) -> bool {
        !self.is_moving || self.selected.contains_key(&id)
    }

    /// `seen` の塗りのほかの全部を、GPU に渡す点の並びにする。
    fn place_lines(&self, points: &mut Points, resolved: &ResolvedInstances, seen: &[Seen<'_>]) {
        let mut palette = Palette::on(self.background);
        for seen in seen {
            let id = &seen.id;
            let width = self.width_of(*id);
            for (geom, look) in resolved.shown_of(seen, self.layers) {
                points.next_entity(&seen.bounds);
                let color = self.stroke_of(&mut palette, *id, look).color;
                let pen = Pen {
                    linetype: if self.is_moving {
                        LineType::Continuous
                    } else {
                        look.linetype
                    },
                    ..Pen::solid(color, width)
                };
                points.geometry(geom, pen);
            }
        }
    }

    fn width_of(&self, id: EntityId) -> Width {
        if self.selected.contains_key(&id) && !self.is_moving {
            Width::Selected
        } else {
            Width::Normal
        }
    }

    /// 選んだ塗りの縁の線。
    fn outline_of(&self, id: EntityId) -> Option<Pen> {
        let color = if self.is_moving {
            PREVIEW_COLOR
        } else {
            SELECTED_COLOR
        };
        let is_selected = self.selected.contains_key(&id);
        is_selected.then(|| Pen::solid(color, self.width_of(id)))
    }

    /// `seen` の中の塗りを、図形の中の番号・色と一緒に `f` へ渡す。
    fn for_each_hatch(
        &self,
        resolved: &ResolvedInstances,
        seen: &Seen<'_>,
        mut f: impl FnMut(usize, &Hatch, egui::Stroke),
    ) {
        let mut palette = Palette::on(self.background);
        let parts = resolved.shown_of(seen, self.layers);
        for (part, (geom, look)) in (seen.parts.start..).zip(parts) {
            if let Geometry::Hatch(h) = geom {
                f(part, h, self.stroke_of(&mut palette, seen.id, look));
            }
        }
    }

    /// 塗り 1 つを、選んだ印の縁と一緒に描く。
    fn draw_hatch(
        &self,
        ink: &impl Ink,
        shapes: &mut HatchShapes,
        key: (EntityId, usize),
        hatch: &Hatch,
        stroke: egui::Stroke,
    ) {
        hatch::draw_cached(ink, self.vp, shapes, key, hatch, stroke.color);
        if self.selected.contains_key(&key.0) {
            hatch::draw_outline(ink, self.vp, hatch, stroke);
        }
    }

    fn stroke_of(&self, palette: &mut Palette, id: EntityId, look: Look) -> egui::Stroke {
        if self.is_moving {
            return egui::Stroke::new(ENTITY_STROKE_PX, PREVIEW_COLOR);
        }
        if self.selected.contains_key(&id) {
            return egui::Stroke::new(SELECTED_STROKE_PX, SELECTED_COLOR);
        }
        let base = palette.color(look.color);
        // コンポーネントを編集している間は、**編集の対象外を淡くする**。
        // モーダルにせずに「いまどこを触っているか」を示すための唯一の手がかり。
        let dimmed = self.editing.is_some_and(|s| !s.contains(id));
        let color = if dimmed {
            base.gamma_multiply(DIMMED_ALPHA)
        } else {
            base
        };
        egui::Stroke::new(ENTITY_STROKE_PX, color)
    }

    /// 塗り。いつもほかの図形の下に敷くので、[`Self::draw_lines`] より先に描く。
    fn draw_fills(&self, ink: &impl Ink, doc: &Document, resolved: &mut ResolvedInstances) {
        let mut palette = Palette::on(self.background);
        let mut shapes = resolved.take_hatch_shapes();
        shapes.begin_frame();
        for (id, entity) in resolved.hatched_in(&self.cull, doc) {
            let parts = resolved.shown(id, entity, self.layers);
            for (part, (geom, look)) in parts.enumerate() {
                if let Geometry::Hatch(h) = geom {
                    let stroke = self.stroke_of(&mut palette, id, look);
                    self.draw_hatch(ink, &mut shapes, (id, part), h, stroke);
                }
            }
        }
        resolved.put_hatch_shapes(shapes);
    }

    /// `seen` の、塗りのほかの全部。
    fn draw_lines(
        &self,
        ink: &impl Ink,
        resolved: &ResolvedInstances,
        seen: &[(EntityId, &Entity)],
    ) {
        let mut palette = Palette::on(self.background);
        for &(id, entity) in seen {
            for (geom, look) in resolved.shown(id, entity, self.layers) {
                if !matches!(geom, Geometry::Hatch(_)) {
                    let stroke = self.stroke_of(&mut palette, id, look);
                    draw_plain(ink, self.vp, geom, stroke, look.linetype);
                }
            }
        }
    }
}

/// ホバーの強調の線幅 [px]。選択中の線（[`SELECTED_STROKE_PX`]）より太くして、縁取りに見せる。
const HOVER_STROKE_PX: f32 = 7.0;
/// ホバーの強調の色。図形の下に敷くので、線そのものの色（選択色・レイヤ色）は変わらない。
///
/// 選択色（水色）・ラバーバンド（琥珀）・スナップ（黄緑）のどれとも違う紫系にする。
/// 「乗せている（まだ選んでいない）」と「選んである」を色で見分けられるように。
fn hover_color() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(0xe0, 0x40, 0xfb, 0x90)
}

/// クリックしたら拾われる図形（ホバーの強調、Issue #34）に、半透明の太い縁取りを敷く。
///
/// [`draw_entities`] の**前**に呼ぶ（縁取りを線の下に敷き、線の色を変えない）。
/// `ids` は `hover::Hover::highlighted` で、非表示レイヤの図形は含まない（拾われないので）。
/// インスタンスは、見えている中身を縁取る。
/// 線種は問わず実線で縁取る（破線の隙間で強調が途切れると、どれを指しているか読みにくい）。
pub fn draw_hover(
    painter: &egui::Painter,
    doc: &Document,
    vp: &Viewport,
    ids: &[EntityId],
    resolved: &mut ResolvedInstances,
) {
    if ids.is_empty() {
        return;
    }
    resolved.refresh(doc);
    let stroke = egui::Stroke::new(HOVER_STROKE_PX, hover_color());
    for &id in ids {
        let Some(entity) = doc.entities().get(id) else {
            continue;
        };
        for (geom, _) in resolved.shown(id, entity, doc.layers()) {
            draw_geometry(painter, vp, doc, geom, stroke, LineType::Continuous);
        }
    }
}

/// 1 本目に指した所の印の色。選択色と同じ水色にして、「もう選んだ」と「乗せているだけ」（紫）を分ける。
const HELD_COLOR: egui::Color32 = SELECTED_COLOR;

/// 実行中のコマンドが覚えている部分（FILLET の 1 本目に指した辺）に、縁取りを敷く。
///
/// [`draw_hover`] の**後**、[`draw_entities`] の**前**に呼ぶ。同じ図形に乗せていても隠れず、線の色は変わらない。
pub fn draw_held(painter: &egui::Painter, vp: &Viewport, doc: &Document, held: &[Geometry]) {
    for geom in held {
        let stroke = egui::Stroke::new(HOVER_STROKE_PX, HELD_COLOR);
        draw_geometry(painter, vp, doc, geom, stroke, LineType::Continuous);
    }
}

/// 確定前のラバーバンドを描く。
///
/// `doc` が必要なのは、**ラバーバンドにコンポーネントのインスタンスが
/// 含まれうる**から（`MOVE` や `INSERT` の最中など）。インスタンスの中身は `resolved` から取る。
pub fn draw_preview(
    painter: &egui::Painter,
    vp: &Viewport,
    doc: &Document,
    geoms: &[Geometry],
    resolved: &mut ResolvedInstances,
) {
    // 図面が変わっていたら、取り出す前に捨てる。
    resolved.refresh(doc);
    // 図面は、1 つめと 2 つめの範囲を使う。
    let painter = &layer::apart(painter, 3.0);
    let mut shapes = resolved.take_hatch_shapes();
    // まだ描いていないもの。何万個も動かしている間は、まとめて手分けして描く。
    let mut waiting: Vec<Cow<'_, Geometry>> = Vec::new();
    for g in geoms {
        let parts: Vec<_> = match g {
            Geometry::Instance(inst) => resolved.placed(inst, doc).map(Cow::Owned).collect(),
            g => vec![Cow::Borrowed(g)],
        };
        for part in parts {
            if let Geometry::Hatch(h) = &*part {
                draw_loose_lines(painter, vp, &waiting);
                waiting.clear();
                hatch::draw_loose(painter, vp, &mut shapes, h, PREVIEW_COLOR);
            }
            waiting.push(part);
        }
    }
    draw_loose_lines(painter, vp, &waiting);
    resolved.put_hatch_shapes(shapes);
}

/// 選んだ図形を `by` だけ動かした仮の形を、GPU に置いて描く。何万個でも、動かす間は変換の値を渡すだけ。
///
/// 絵は、動かした図形を [`draw_preview`] に渡したものと同じ。図形が少ないか、GPU で描けなければ、何も描かずに
/// `false`。
pub fn draw_moving(
    painter: &egui::Painter,
    vp: &Viewport,
    doc: &Document,
    selection: &Selection,
    by: Vec2,
    resolved: &mut ResolvedInstances,
) -> bool {
    let gpu = resolved
        .gpu()
        .filter(|gpu| selection.len() >= gpu.many_moving);
    let Some(gpu) = gpu.filter(|_| !vp.visible_model_rect().is_empty()) else {
        resolved.drop_moving();
        return false;
    };
    resolved.refresh(doc);
    // 図形を動かす代わりに、見る所を逆に動かす。
    let mut vp = *vp;
    vp.look_at(vp.center() - by, vp.scale());
    let background = egui::Color32::TRANSPARENT;
    let key = LayerKey {
        viewport: vp,
        selection: selection.revision(),
        is_editing: false,
        hidden: resolved.hidden(),
        background,
        ink: InkOptions::of(painter),
    };
    let sheet = Sheet {
        is_moving: true,
        ..Sheet::new(doc, &vp, selection, None, background)
    };
    let source = gpu::Source {
        gpu: &gpu,
        sheet: &sheet,
        doc,
    };
    let mut drawing = resolved.take_moving();
    let is_drawn = drawing.draw(source, resolved, painter, &key);
    resolved.put_moving(drawing);
    is_drawn
}

/// 仮の形の線を描く。
///
/// ラバーバンドは常に実線。確定前だと分かればよく、線種は関係ない。
fn draw_loose_lines(painter: &egui::Painter, vp: &Viewport, geoms: &[Cow<'_, Geometry>]) {
    fn draw(ink: &impl Ink, vp: &Viewport, geoms: &[Cow<'_, Geometry>]) {
        let stroke = egui::Stroke::new(ENTITY_STROKE_PX, PREVIEW_COLOR);
        for g in geoms {
            draw_plain(ink, vp, g, stroke, LineType::Continuous);
        }
    }
    if geoms.len() < crate::parallel::CHUNK {
        draw(painter, vp, geoms);
        return;
    }
    let options = InkOptions::of(painter);
    let shapes = layer::draw_in_parallel(geoms.len(), options, |range, ink| {
        draw(ink, vp, &geoms[range]);
    });
    layer::extend_apart(painter, shapes);
}

/// 打っている途中の文字の枠の濃さ。
const TYPING_FRAME_ALPHA: f32 = 0.35;

/// 打っている途中の文字を、置いたときの形で描く。枠を薄く敷くので、まだ 1 文字も打っていないときも、
/// どこに・どの大きさで置かれるかが見える。
pub fn draw_typing(painter: &egui::Painter, vp: &Viewport, doc: &Document, entry: &TextEntry) {
    let corners = entry.frame();
    if !corners.iter().all(|p| vp.model_to_screen(*p).is_finite()) {
        // 桁があふれる高さを打った。egui は NaN の入った形で落ちる。
        return;
    }
    let frame = Polyline::new(corners.to_vec(), true);
    let stroke = egui::Stroke::new(
        ENTITY_STROKE_PX,
        PREVIEW_COLOR.gamma_multiply(TYPING_FRAME_ALPHA),
    );
    let frame = Geometry::Polyline(frame);
    draw_geometry(painter, vp, doc, &frame, stroke, LineType::Continuous);
    let stroke = egui::Stroke::new(ENTITY_STROKE_PX, PREVIEW_COLOR);
    let text = Geometry::Text(entry.text.clone());
    draw_geometry(painter, vp, doc, &text, stroke, LineType::Continuous);
}

/// 結果プレビューの破線の線幅 [px]。通常の線（[`ENTITY_STROKE_PX`]）より少し太くして目立たせる。
const RESULT_PREVIEW_STROKE_PX: f32 = 2.0;
/// TRIM で消える部分を下の線ごと消すときの線幅 [px]。選択中の線（[`SELECTED_STROKE_PX`]）の
/// 縁のにじみまで覆う。ホバーの縁取り（[`HOVER_STROKE_PX`]）より細いので、縁取りの両脇は残る。
const RESULT_ERASE_STROKE_PX: f32 = SELECTED_STROKE_PX + 1.0;
/// TRIM で消える部分の色（赤）。選択色・ラバーバンド・スナップ・ホバーのどれとも違う。
const REMOVED_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0x52, 0x52);

/// 図形を指す段階の結果プレビュー（Issue #34 段階 2）を描く。
///
/// - 消える部分（TRIM）… 下の実線を背景色で消してから、赤の破線を重ねる。
///   消さずに重ねると、破線の隙間に元の実線が見えて「消える」ように見えない
/// - 増える部分（EXTEND）… ラバーバンドと同じ琥珀色の破線
/// - 今の線に代わって残る形（JOIN）… 下の実線を消してから、琥珀色の実線
///
/// [`draw_entities`] の**後**に呼ぶ（下の線を消すため）。`background` はキャンバスの背景色。
pub fn draw_entity_preview(
    painter: &egui::Painter,
    vp: &Viewport,
    doc: &Document,
    preview: Option<&EntityPreview>,
    background: egui::Color32,
) {
    let Some(preview) = preview else {
        return;
    };
    let erase = egui::Stroke::new(RESULT_ERASE_STROKE_PX, background);
    let removed = egui::Stroke::new(RESULT_PREVIEW_STROKE_PX, REMOVED_COLOR);
    for g in &preview.made {
        draw_geometry(painter, vp, doc, g, erase, LineType::Continuous);
    }
    let made = egui::Stroke::new(RESULT_PREVIEW_STROKE_PX, PREVIEW_COLOR);
    for g in &preview.made {
        draw_geometry(painter, vp, doc, g, made, LineType::Continuous);
    }
    for g in &preview.removed {
        draw_geometry(painter, vp, doc, g, erase, LineType::Continuous);
        draw_geometry(painter, vp, doc, g, removed, LineType::Dashed);
    }
    let added = egui::Stroke::new(RESULT_PREVIEW_STROKE_PX, PREVIEW_COLOR);
    for g in &preview.added {
        draw_geometry(painter, vp, doc, g, added, LineType::Dashed);
    }
}

/// 消す頂点を囲む丸の半径と線幅 [px]。グリップの四角より大きくする。
const DOOMED_VERTEX_RADIUS_PX: f32 = 9.0;
const DOOMED_VERTEX_STROKE_PX: f32 = 2.5;

/// 右クリックのメニューで乗せている項目を押したら、無くなる辺か頂点。
pub fn draw_doomed(
    painter: &egui::Painter,
    vp: &Viewport,
    doc: &Document,
    doomed: Doomed,
    background: egui::Color32,
) {
    match doomed {
        Doomed::Edge(geom) => {
            let preview = EntityPreview {
                removed: vec![geom],
                ..EntityPreview::default()
            };
            draw_entity_preview(painter, vp, doc, Some(&preview), background);
        }
        Doomed::Vertex(at) => {
            let stroke = egui::Stroke::new(DOOMED_VERTEX_STROKE_PX, REMOVED_COLOR);
            painter.circle_stroke(vp.model_to_screen(at), DOOMED_VERTEX_RADIUS_PX, stroke);
        }
    }
}

/// なぞった跡の線幅 [px]。
const TRACE_STROKE_PX: f32 = 1.0;

/// なぞって指している間に、通った跡を描く。仮の線なので、ラバーバンドと同じ色。
pub fn draw_trace(painter: &egui::Painter, vp: &Viewport, path: &[Point2]) {
    let points = path.iter().map(|p| vp.model_to_screen(*p)).collect();
    let stroke = egui::Stroke::new(TRACE_STROKE_PX, PREVIEW_COLOR);
    painter.add(egui::Shape::line(points, stroke));
}

/// 図形 1 つを、`stroke` と `linetype` で描く。インスタンスは、見えている中身を全部その 1 色で描く。
///
/// インスタンス 1 つごとに、枠だけにするか（ADR-0093）を決めるために図面全部を数える。いくつも描く所では、
/// [`ResolvedInstances`](crate::resolved::ResolvedInstances) が控えた中身を渡す。
pub fn draw_geometry(
    painter: &impl Ink,
    vp: &Viewport,
    doc: &Document,
    geom: &Geometry,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    // インスタンスは中身を持たないので、定義を引いて展開する。
    //
    // **ここを省くと「何も描かれない」形で静かに壊れる。**
    // 2026-08-13 に実際に踏んだ: 「`draw_entities` が展開してから渡すので
    // ここには来ない」と思い込んで空にしたが、`draw_preview` も同じ関数を
    // 通るため、インスタンスの `MOVE` でラバーバンドが消えていた。
    // `Aabb::EMPTY` で逃げてはいけないのと同じ話（ADR-0030）。
    let Geometry::Instance(i) = geom else {
        draw_plain(painter, vp, geom, stroke, linetype);
        return;
    };
    // 形だけを受け取るので、どのレイヤに置いたかは分からない。見えているものとして扱う。
    let outer = Look {
        color: AciColor::WHITE,
        linetype,
    };
    let limit = doc.frame_limit();
    for part in component::shown_contents(i, outer, doc.definitions(), doc.layers(), &limit) {
        draw_plain(painter, vp, &part.geom, stroke, linetype);
    }
}

/// [`draw_geometry`] のうち、図面を見なくても描けるもの。インスタンスは、展開してから渡す。
fn draw_plain(
    painter: &impl Ink,
    vp: &Viewport,
    geom: &Geometry,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    match geom {
        Geometry::Line(l) => draw_clipped_segment(painter, vp, l, stroke, linetype),
        Geometry::Instance(_) => debug_assert!(false, "展開してから渡す"),
        // 作図線は無限に伸びるので、表示範囲へクリップした線分として描く。
        // 長さは表示範囲から導かれるので、どれだけズームしても巨大座標にならない。
        Geometry::Xline(x) => {
            let margin = vp.px_to_model_len(stroke.width);
            if let Some(seg) = x.clip_to(vp.visible_model_rect().expanded(margin)) {
                draw_patterned_segment(
                    painter,
                    vp.model_to_screen(seg.a),
                    vp.model_to_screen(seg.b),
                    stroke,
                    linetype.dash_pattern_px(),
                );
            }
        }
        Geometry::Polyline(p) => draw_polyline(painter, vp, p, stroke, linetype),
        Geometry::Circle(c) => curve::draw_circle(painter, vp, c, stroke, linetype),
        Geometry::Arc(a) => curve::draw_arc(painter, vp, a, stroke, linetype),
        Geometry::Text(t) => text::draw_text(painter, vp, t, stroke),
        Geometry::Dimension(d) => dimension::draw_parts(painter, vp, &d.parts(), stroke),
        // 縁取りや仮の形の線。中は [`draw_entities`] と [`draw_preview`] が塗る。
        Geometry::Hatch(h) => hatch::draw_outline(painter, vp, h, stroke),
    }
}

/// ポリラインを描く。
///
/// 円弧の区間があるときは、全体を折れ線に割って**つながった 1 本の線**で描く。区間ごとに
/// 描くと、水平・垂直な直線だけを egui が画素へ寄せるので、弧とのつなぎ目に段差ができる
/// （[`curve`]）。直線だけのときは、画素に寄せたはっきりした線のまま 1 区間ずつ描く。
fn draw_polyline(
    painter: &impl Ink,
    vp: &Viewport,
    polyline: &Polyline,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    let mut lines = Vec::with_capacity(polyline.segment_count());
    for segment in polyline.segments() {
        match segment {
            Segment::Line(l) => lines.push(l),
            Segment::Arc(_) => {
                curve::draw_polyline(painter, vp, polyline, stroke, linetype);
                return;
            }
        }
    }
    for l in &lines {
        draw_clipped_segment(painter, vp, l, stroke, linetype);
    }
}

/// 破線パターンに従って線分を描く。パターンが空なら実線 1 本。
///
/// パターンは **画面上の px** で与えられるので、ズームしても破線のピッチが
/// 一定に見える（図面単位で与えると拡大したとき破線が伸びてしまう）。
fn draw_patterned_segment(
    painter: &impl Ink,
    a: egui::Pos2,
    b: egui::Pos2,
    stroke: egui::Stroke,
    pattern: &[f64],
) {
    // 縮小して点になった線には、模様が無い。
    if pattern.is_empty() || a == b {
        painter.line_segment([a, b], stroke);
        return;
    }

    let total = (b - a).length();
    let dir = (b - a) / total;

    let mut pos = 0.0_f32;
    let mut index = 0usize;
    let mut drawing = true;
    let mut guard = 0usize;

    while pos < total && guard < MAX_DASHES_PER_SEGMENT {
        let step = px_to_f32(pattern[index % pattern.len()]);
        if step <= 0.0 {
            break;
        }
        let end = (pos + step).min(total);
        if drawing {
            painter.line_segment([a + dir * pos, a + dir * end], stroke);
        }
        pos = end;
        index += 1;
        drawing = !drawing;
        guard += 1;
    }
}

/// 線分を、見えている範囲へモデル空間でクリップしてから描く。
///
/// クリップしないと、極端にズームしたときに画面外の遠い端点が
/// 巨大なスクリーン座標になり、tessellator が破綻する。
fn draw_clipped_segment(
    painter: &impl Ink,
    vp: &Viewport,
    line: &Line,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    let margin = vp.px_to_model_len(stroke.width);
    let Some(clipped) = line.clip_to(vp.visible_model_rect().expanded(margin)) else {
        return;
    };
    draw_patterned_segment(
        painter,
        vp.model_to_screen(clipped.a),
        vp.model_to_screen(clipped.b),
        stroke,
        linetype.dash_pattern_px(),
    );
}

/// 窓選択・交差選択の矩形を描く。
///
/// AutoCAD に倣い、窓選択は青系、交差選択は緑系。交差選択は破線にする。
pub fn draw_selection_rect(painter: &egui::Painter, rect: egui::Rect, mode: WindowMode) {
    let (fill, edge) = match mode {
        WindowMode::Window => (
            egui::Color32::from_rgba_unmultiplied(0x21, 0x96, 0xf3, 0x30),
            egui::Color32::from_rgb(0x64, 0xb5, 0xf6),
        ),
        WindowMode::Crossing => (
            egui::Color32::from_rgba_unmultiplied(0x4c, 0xaf, 0x50, 0x30),
            egui::Color32::from_rgb(0x81, 0xc7, 0x84),
        ),
    };

    painter.rect_filled(rect, 0.0, fill);

    let stroke = egui::Stroke::new(1.0, edge);
    match mode {
        // 窓選択は実線。
        WindowMode::Window => {
            painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
        }
        // 交差選択は破線。
        WindowMode::Crossing => {
            let corners = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ];
            for i in 0..4 {
                painter.add(egui::Shape::dashed_line(
                    &[corners[i], corners[(i + 1) % 4]],
                    stroke,
                    6.0,
                    4.0,
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// グリップ（Issue #30、ADR-0045）
// ---------------------------------------------------------------------------

/// グリップの一辺 [px]。画面上で一定（ズームに左右されない）。
pub const GRIP_PX: f32 = 8.0;
/// 乗せているグリップの一辺 [px]。大きくして「掴める」ことを示す。
pub const GRIP_HOVER_PX: f32 = 12.0;
/// グリップの色（青）。選択色（水色）の線の上でも見分けられる濃さ。
pub const GRIP_COLOR: egui::Color32 = egui::Color32::from_rgb(0x29, 0x62, 0xff);
/// 乗せているグリップの色。ホバーの縁取り（紫）と同じ系統にして「乗せている」をそろえる。
pub const GRIP_HOVER_COLOR: egui::Color32 = egui::Color32::from_rgb(0xe0, 0x40, 0xfb);
/// 掴んでいる（ホット）グリップの色（赤）。
pub const GRIP_HOT_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0x3d, 0x3d);
/// グリップの縁の色。明るい線や背景の上でも四角の輪郭が読めるように。
pub const GRIP_BORDER_COLOR: egui::Color32 = egui::Color32::from_rgb(0x10, 0x10, 0x10);

/// 選択した図形のグリップを描く。乗せているもの（`hovered`）は大きく紫、掴んでいるもの（`hot`）は赤。
///
/// 図形・仮の形の**後**に描く（線に隠れないように）。重なったグリップ（段階 2）は同じ位置に
/// 同じ四角を描くので 1 つに見える。乗せている束・掴んでいる束に入ったものは普通の青では描かず、
/// 束を 1 つの四角として最後に描く（青い小さな四角が紫・赤の上に重なって見えないように）。
pub fn draw_grips(
    painter: &egui::Painter,
    vp: &Viewport,
    grips: &[Grip],
    hovered: Option<&GripGroup>,
    hot: &[Grip],
) {
    let same = |a: &Grip, b: &Grip| a.id == b.id && a.handle == b.handle;
    let in_hovered = |g: &Grip| hovered.is_some_and(|h| h.grips().iter().any(|o| same(o, g)));
    let clip = vp.rect().expand(GRIP_HOVER_PX);
    for g in grips {
        if hot.iter().any(|h| same(h, g)) || in_hovered(g) {
            continue;
        }
        draw_grip_square(painter, vp.model_to_screen(g.at), GRIP_PX, GRIP_COLOR, clip);
    }
    if let Some(h) = hovered {
        let at = h.representative().at;
        draw_grip_square(
            painter,
            vp.model_to_screen(at),
            GRIP_HOVER_PX,
            GRIP_HOVER_COLOR,
            clip,
        );
    }
    if let Some(g) = hot.first() {
        // 掴んだ束はどれも掴んだ点にある。
        draw_grip_square(
            painter,
            vp.model_to_screen(g.at),
            GRIP_PX,
            GRIP_HOT_COLOR,
            clip,
        );
    }
}

fn draw_grip_square(
    painter: &egui::Painter,
    c: egui::Pos2,
    size: f32,
    color: egui::Color32,
    clip: egui::Rect,
) {
    if !clip.contains(c) {
        return;
    }
    let rect = egui::Rect::from_center_size(c, egui::vec2(size, size));
    painter.rect_filled(rect, 0.0, color);
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, GRIP_BORDER_COLOR),
        egui::StrokeKind::Outside,
    );
}

/// 乗せているグリップの横に、掴んで動かしたら何が起きるか（「端点を動かす」など）を出す。
///
/// グリップの右上に出す。右下はカーソル横の入力欄（ADR-0034）なので避ける。
pub fn draw_grip_label(painter: &egui::Painter, vp: &Viewport, group: &GripGroup) {
    let at = vp.model_to_screen(group.representative().at);
    let galley = painter.layout_no_wrap(
        group.label(),
        egui::FontId::proportional(13.0),
        egui::Color32::WHITE,
    );
    let pos = at + egui::vec2(GRIP_HOVER_PX, -GRIP_HOVER_PX - galley.size().y);
    painter.rect_filled(
        egui::Rect::from_min_size(pos, galley.size()).expand(3.0),
        3.0,
        egui::Color32::from_black_alpha(0xc0),
    );
    painter.galley(pos, galley, egui::Color32::WHITE);
}

// ---------------------------------------------------------------------------
// スナップマーカー
// ---------------------------------------------------------------------------

/// スナップマーカーの一辺 [px]。
const SNAP_MARKER_PX: f32 = 9.0;
/// スナップの名前の 1 行の高さ [px]（少し余らせる）。
const SNAP_NAME_LINE_PX: f32 = 18.0;
/// スナップの名前が届く、点からの幅 [px]（いちばん長い「四半円点」に、少し余らせる）。
const SNAP_NAME_REACH_PX: f32 = 90.0;
/// マーカーの線幅 [px]。
const SNAP_MARKER_STROKE_PX: f32 = 1.6;
/// 「効いている」ことを示す色（黄緑）。スナップマーカーと、ステータスバーの
/// `OSNAP` / `ORTHO` / `POLAR` / `DYN` の ON 表示で共有する。AutoCAD に倣った色。
pub const ON_COLOR: egui::Color32 = egui::Color32::from_rgb(0xc6, 0xff, 0x00);
/// マーカーの色。
const SNAP_MARKER_COLOR: egui::Color32 = ON_COLOR;

/// スナップマーカーとツールチップを描く。
///
/// 記号の形は AutoCAD の慣習に合わせる。形だけで種類が分かることが操作感に効く。
///
/// | 種類 | 記号 |
/// |---|---|
/// | 端点 | 四角 |
/// | 中点 | 三角 |
/// | 中心 | 円 |
/// | 図心 | 円に十字 |
/// | 四半円点 | ひし形 |
/// | 交点 | ✕ |
/// | 挿入点 | 斜めにずれた 2 つの四角 |
/// | 垂線 | 直角記号 |
/// | 接点 | 円と、その上に接する線 |
/// | 最近点 | 砂時計 |
pub fn draw_snap_marker(
    painter: &egui::Painter,
    vp: &Viewport,
    candidate: &SnapCandidate,
    show_tooltip: bool,
) {
    let c = vp.model_to_screen(candidate.point);
    draw_snap_symbol(painter, c, candidate.kind, SNAP_MARKER_COLOR);
    if show_tooltip {
        painter.text(
            egui::pos2(c.x + SNAP_MARKER_PX, c.y - SNAP_MARKER_PX),
            egui::Align2::LEFT_BOTTOM,
            candidate.kind.label(),
            egui::FontId::monospace(12.0),
            SNAP_MARKER_COLOR,
        );
    }
}

/// カーソルから離れた点へ吸い付いているときの、カーソルと印をつなぐ点線。
///
/// 印が画面の外なら、つながりが見えないので、名前をカーソルの左上に出す（右上は値の表示、右下は入力欄）。
pub fn draw_snap_reach(
    painter: &egui::Painter,
    vp: &Viewport,
    cursor: egui::Pos2,
    candidate: &SnapCandidate,
) {
    let marker = vp.model_to_screen(candidate.point);
    let rect = painter.clip_rect();
    // 画面のはるか外まで点線にすると、点の数が距離に比例して増える。
    let is_visible = rect.contains(marker);
    let end = if is_visible {
        Some(marker)
    } else {
        clip_ray(cursor, marker - cursor, rect).map(|(_, end)| end)
    };
    if let Some(end) = end {
        let stroke = egui::Stroke::new(1.0, SNAP_MARKER_COLOR.gamma_multiply(0.6));
        painter.add(egui::Shape::dashed_line(&[cursor, end], stroke, 4.0, 4.0));
    }
    if !is_visible {
        painter.text(
            cursor + egui::vec2(-SNAP_MARKER_PX, -SNAP_MARKER_PX),
            egui::Align2::RIGHT_BOTTOM,
            format!("{}（画面の外）", candidate.kind.label()),
            egui::FontId::monospace(12.0),
            SNAP_MARKER_COLOR,
        );
    }
}

/// 2 点の中点の、いま決まる点の印。スナップの中点と同じ形で描く。
pub fn draw_middle(painter: &egui::Painter, vp: &Viewport, at: Point2) {
    let c = vp.model_to_screen(at);
    draw_snap_symbol(painter, c, SnapKind::Midpoint, SNAP_MARKER_COLOR);
}

/// スナップの種類の記号だけを描く。形は [`draw_snap_marker`] の表。
pub fn draw_snap_symbol(
    painter: &egui::Painter,
    c: egui::Pos2,
    kind: SnapKind,
    color: egui::Color32,
) {
    let h = SNAP_MARKER_PX / 2.0;
    let stroke = egui::Stroke::new(SNAP_MARKER_STROKE_PX, color);

    match kind {
        SnapKind::Endpoint => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(SNAP_MARKER_PX, SNAP_MARKER_PX)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        SnapKind::Midpoint => {
            closed_path(
                painter,
                &[
                    egui::pos2(c.x, c.y - h),
                    egui::pos2(c.x + h, c.y + h),
                    egui::pos2(c.x - h, c.y + h),
                ],
                stroke,
            );
        }
        SnapKind::Center => {
            painter.circle_stroke(c, h, stroke);
        }
        SnapKind::Centroid => {
            painter.circle_stroke(c, h, stroke);
            // 円の外まで伸ばす。中心の印と、引いて見ても違って見える。
            let arm = h + 3.0;
            for along in [egui::vec2(arm, 0.0), egui::vec2(0.0, arm)] {
                painter.line_segment([c - along, c + along], stroke);
            }
        }
        SnapKind::Quadrant => {
            // 四角より小さく見えるので、少し大きくする。
            let h = h + 1.5;
            closed_path(
                painter,
                &[
                    egui::pos2(c.x, c.y - h),
                    egui::pos2(c.x + h, c.y),
                    egui::pos2(c.x, c.y + h),
                    egui::pos2(c.x - h, c.y),
                ],
                stroke,
            );
        }
        SnapKind::Intersection => {
            painter.line_segment(
                [egui::pos2(c.x - h, c.y - h), egui::pos2(c.x + h, c.y + h)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(c.x + h, c.y - h), egui::pos2(c.x - h, c.y + h)],
                stroke,
            );
        }
        SnapKind::Perpendicular => {
            // 直角記号（左と下の辺 + 内側の小さな角）。
            painter.line_segment(
                [egui::pos2(c.x - h, c.y - h), egui::pos2(c.x - h, c.y + h)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(c.x - h, c.y + h), egui::pos2(c.x + h, c.y + h)],
                stroke,
            );
            painter.line_segment([egui::pos2(c.x - h, c.y), egui::pos2(c.x, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x, c.y), egui::pos2(c.x, c.y + h)], stroke);
        }
        SnapKind::Insertion => {
            for offset in [egui::vec2(-h / 2.0, h / 2.0), egui::vec2(h / 2.0, -h / 2.0)] {
                painter.rect_stroke(
                    egui::Rect::from_center_size(c + offset, egui::Vec2::splat(h + 2.0)),
                    0.0,
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
        }
        SnapKind::Tangent => {
            painter.circle_stroke(c, h - 1.0, stroke);
            let y = c.y - h + 1.0;
            painter.line_segment(
                [egui::pos2(c.x - h - 1.5, y), egui::pos2(c.x + h + 1.5, y)],
                stroke,
            );
        }
        SnapKind::Nearest => {
            // 砂時計。
            closed_path(
                painter,
                &[
                    egui::pos2(c.x - h, c.y - h),
                    egui::pos2(c.x + h, c.y - h),
                    egui::pos2(c.x - h, c.y + h),
                    egui::pos2(c.x + h, c.y + h),
                ],
                stroke,
            );
        }
    }
}

/// 点列を順に結んで閉じる。
fn closed_path(painter: &egui::Painter, points: &[egui::Pos2], stroke: egui::Stroke) {
    for i in 0..points.len() {
        painter.line_segment([points[i], points[(i + 1) % points.len()]], stroke);
    }
}

// ---------------------------------------------------------------------------
// 極トラッキングの補助線（ADR-0038）
// ---------------------------------------------------------------------------

/// 補助線と角度表示の色。スナップマーカー（黄緑）と区別できる水色。
const POLAR_GUIDE_COLOR: egui::Color32 = egui::Color32::from_rgb(0x4f, 0xc3, 0xf7);

/// 極トラッキングで吸い付いているときの補助線（基準点からの点線）を描く。
///
/// 吸い付いた点から、その角度の向きへキャンバスの端まで伸ばす。
pub fn draw_polar_guide(painter: &egui::Painter, vp: &Viewport, hit: &PolarHit) {
    let from = vp.model_to_screen(hit.base);
    let at = vp.model_to_screen(hit.point);
    // 吸い付いた点より先だけに引く。基準点から引くとラバーバンド（確定する区間）の上に
    // 点が乗って縞模様に見え、「ここまで引く」と「この向きに延びる」が見分けにくい（PR #35）。
    if let Some((a, b)) = clip_ray(at, at - from, vp.rect()) {
        painter.extend(egui::Shape::dotted_line(
            &[a, b],
            POLAR_GUIDE_COLOR,
            5.0,
            1.0,
        ));
    }
}

/// ほかの図形にそろえていることを示す点線を描く。
pub fn draw_guide(painter: &egui::Painter, vp: &Viewport, line: &Line) {
    let Some(shown) = line.clip_to(vp.visible_model_rect()) else {
        return;
    };
    let ends = [vp.model_to_screen(shown.a), vp.model_to_screen(shown.b)];
    painter.extend(egui::Shape::dotted_line(&ends, POLAR_GUIDE_COLOR, 5.0, 1.0));
}

/// 極トラッキングで吸い付いた角度を、吸い付いた点（カーソルの近く）に描く。
///
/// `input_box` … 避ける、カーソル横の入力欄の枠。描いた矩形を返す。
pub fn draw_polar_label(
    painter: &egui::Painter,
    vp: &Viewport,
    hit: &PolarHit,
    input_box: Option<egui::Rect>,
) -> egui::Rect {
    let at = vp.model_to_screen(hit.point);
    let font = egui::FontId::monospace(12.0);
    let galley = (hit.label(), font, POLAR_GUIDE_COLOR);
    draw_cursor_label(painter, at, 0.0, galley, input_box, &[])
}

/// ラバーバンドの形を決めている値（`回転角 45°`）を、カーソルのそばに描く。
///
/// `named` … スナップの名前を出している点。名前と重ならないように、その 1 行上に描く。
/// `input_box` … 避ける、カーソル横の入力欄の枠。`shapes` … 避ける、仮の形の枠（[`shape_boxes`]）。
/// 描いた矩形を返す。
pub fn draw_readout(
    painter: &egui::Painter,
    at: egui::Pos2,
    text: String,
    named: Option<egui::Pos2>,
    input_box: Option<egui::Rect>,
    shapes: &[egui::Rect],
) -> egui::Rect {
    let lift = named.map_or(0.0, |point| (at.y - point.y).max(0.0) + SNAP_NAME_LINE_PX);
    // 日本語が入るので、幅のそろった字体にはしない。
    let font = egui::FontId::proportional(13.0);
    draw_cursor_label(
        painter,
        at,
        lift,
        (text, font, PREVIEW_COLOR),
        input_box,
        shapes,
    )
}

/// カーソルのそばの字と、カーソルの間 [px]。
const CURSOR_LABEL_GAP_PX: f32 = 12.0;

/// カーソル `at` のそばの字の左上。ふだんは右上で、`area` の右へはみ出すなら左上へ回す。
///
/// どちらにも入らない幅なら、右端にそろえる（[`draw_cursor_label`] が、`area` の幅で折り返す）。
///
/// 上に置くと、入力欄の枠（`input_box`。下の端では、カーソルの上へ回る）やカーソルに重なるなら、
/// カーソルの下へ、それも重なるなら反対の横へ逃がす。`lift` … 上に置くとき、余分に空ける高さ
/// （スナップの名前の分）。
fn cursor_label_pos(
    at: egui::Pos2,
    lift: f32,
    size: egui::Vec2,
    area: egui::Rect,
    input_box: Option<egui::Rect>,
) -> egui::Pos2 {
    let gap = CURSOR_LABEL_GAP_PX;
    let (right, left) = (at.x + gap, at.x - gap - size.x);
    let x = if right + size.x <= area.right() {
        right
    } else if left >= area.left() {
        left
    } else {
        (area.right() - size.x).max(area.left())
    };
    let over = at.y - lift - gap - size.y;
    let above = over.max(area.top());
    let below = (at.y + gap).min(area.bottom() - size.y).max(area.top());
    let is_readable = |pos: &&egui::Pos2| {
        let label = egui::Rect::from_min_size(**pos, size);
        let hidden = input_box.is_some_and(|b| b.intersect(label).is_positive());
        !hidden && !label.contains(at)
    };
    // 名前は右上に出る。端で押し戻された字は、その上に重なる。
    let is_off_name = |pos: &&egui::Pos2| {
        let near = at.x..at.x + SNAP_NAME_REACH_PX;
        let on_name = lift > 0.0 && pos.y > over && pos.y < at.y && near.contains(&pos.x);
        !on_name
    };
    let mut places = vec![egui::pos2(x, above), egui::pos2(x, below)];
    if left >= area.left() {
        places.extend([egui::pos2(left, above), egui::pos2(left, below)]);
    }
    if let Some(b) = input_box {
        // 左下の隅では、枠がカーソルの上へ回り、名前もその手前に出る。枠の上にはヒントが出るので、枠の横へ。
        let beside = b.right() + 4.0;
        if beside + size.x <= area.right() && b.bottom() < at.y {
            places.push(egui::pos2(beside, b.bottom() - size.y));
        }
    }
    // 画面の隅で全部は避けられなければ、名前より値を読めるようにする。
    let readable = || places.iter().filter(is_readable);
    let best = readable().find(is_off_name).or_else(|| readable().next());
    *best.unwrap_or(&places[0])
}

/// 字を避けさせる仮の形の数の上限。毎フレーム枠を求めるので、文字が何千個もあると重い。
const MAX_DODGED: usize = 300;

/// 仮の形の、画面での枠。限りなく伸びるものと、画面の座標に収まらないものは入れない。
///
/// 数が [`MAX_DODGED`] を超えたら 1 つずつは見ず、どこにでもあるものとみなす（字は動かさず、下地を濃くする）。
pub fn shape_boxes<'a>(
    vp: &Viewport,
    doc: &Document,
    shapes: impl IntoIterator<Item = &'a Geometry>,
) -> Vec<egui::Rect> {
    let defs = doc.definitions();
    let mut boxes = Vec::new();
    for (i, geom) in shapes.into_iter().enumerate() {
        if i == MAX_DODGED {
            return vec![egui::Rect::EVERYTHING];
        }
        let b = geom.bbox(defs);
        let (min, max) = (vp.model_to_screen(b.min), vp.model_to_screen(b.max));
        if !b.is_empty() && !b.is_unbounded() && min.is_finite() && max.is_finite() {
            boxes.push(egui::Rect::from_two_pos(min, max));
        }
    }
    boxes
}

/// カーソルのそばの字を、仮の形を避けて上げる高さの上限 [px]。これより離れると、カーソルの値に見えない。
const CURSOR_LABEL_LIFT_PX: f32 = 80.0;

/// `label` を、`shapes` に重ならない所まで上げたもの。
///
/// カーソルより下に置いた字と、上限までに空いた所が無いとき（大きな仮の形の中など）は `None`。
fn lifted_label(
    label: egui::Rect,
    at: egui::Pos2,
    area: egui::Rect,
    input_box: Option<egui::Rect>,
    shapes: &[egui::Rect],
) -> Option<egui::Rect> {
    if label.bottom() > at.y {
        return None;
    }
    let mut lifted = label;
    // 1 回で 1 つの枠の上へ出て、その枠には戻らない。枠の数だけ試せば足りる。
    for _ in shapes {
        let mut boxes = shapes.iter().map(|b| b.expand(2.0));
        let Some(hit) = boxes.find(|b| b.intersect(lifted).is_positive()) else {
            break;
        };
        let up = lifted.bottom() - hit.top() + 1.0;
        lifted = lifted.translate(egui::vec2(0.0, -up));
        // 比べられない値（非数）でも、ここで終わる。
        let is_close = label.top() - lifted.top() <= CURSOR_LABEL_LIFT_PX;
        if !is_close {
            return None;
        }
    }
    let is_clear = !input_box.is_some_and(|b| b.intersect(lifted).is_positive());
    (is_clear && lifted.top() >= area.top()).then_some(lifted)
}

/// カーソル `at` の右上に、`text` を暗い下地つきで描く。右下はカーソル横の入力欄（ADR-0034）が使う。
/// 下地の矩形を返す。
fn draw_cursor_label(
    painter: &egui::Painter,
    at: egui::Pos2,
    lift: f32,
    (text, font, color): (String, egui::FontId, egui::Color32),
    input_box: Option<egui::Rect>,
    shapes: &[egui::Rect],
) -> egui::Rect {
    // 下地が端で切れないだけ、内側に収める。
    let area = painter.clip_rect().shrink(4.0);
    let galley = painter.layout(text, font, color, area.width());
    let pos = cursor_label_pos(at, lift, galley.size(), area, input_box);
    let usual = egui::Rect::from_min_size(pos, galley.size());
    let lifted = lifted_label(usual, at, area, input_box, shapes);
    let label = lifted.unwrap_or(usual);
    // 避けきれなければ、下の仮の形（同じ色）が透けて字と混ざらないように、下地を濃くする。
    let is_over = shapes.iter().any(|b| b.intersect(label).is_positive());
    let alpha = if is_over { 0xf0 } else { 0xb0 };
    let back = label.expand(2.0);
    painter.rect_filled(back, 2.0, egui::Color32::from_black_alpha(alpha));
    painter.galley(label.min, galley, color);
    back
}

/// 半直線 `from + dir·t`（t ≥ 0）のうち `rect` の中にある部分。無ければ `None`。
///
/// 基準点が画面のはるか外にあっても、見えている部分だけを点線にする
/// （そのまま点線にすると点の数が距離に比例して増える）。
fn clip_ray(
    from: egui::Pos2,
    dir: egui::Vec2,
    rect: egui::Rect,
) -> Option<(egui::Pos2, egui::Pos2)> {
    let mut t0 = 0.0_f32;
    let mut t1 = f32::INFINITY;
    for (p, d, lo, hi) in [
        (from.x, dir.x, rect.min.x, rect.max.x),
        (from.y, dir.y, rect.min.y, rect.max.y),
    ] {
        if d == 0.0 {
            if p < lo || p > hi {
                return None;
            }
        } else {
            let (a, b) = ((lo - p) / d, (hi - p) / d);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    (t0 < t1 && t1.is_finite()).then(|| (from + dir * t0, from + dir * t1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::{eq_len, is_zero_len};

    /// カーソルのそばの字は、右の端では左へ、上の端では下げて、いつも `area` の中に入る。
    #[test]
    fn a_label_near_the_cursor_stays_inside() {
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(1000.0, 700.0));
        let size = egui::vec2(300.0, 16.0);
        let at = |x: f32, y: f32| cursor_label_pos(egui::pos2(x, y), 0.0, size, area, None);
        assert_eq!(at(100.0, 200.0), egui::pos2(112.0, 172.0), "ふだんは右上");
        assert_eq!(at(950.0, 200.0), egui::pos2(638.0, 172.0), "左上へ回す");
        assert_eq!(at(100.0, 40.0).y, 30.0);
        let wide = egui::vec2(1000.0, 32.0);
        assert_eq!(
            cursor_label_pos(egui::pos2(500.0, 200.0), 0.0, wide, area, None).x,
            0.0
        );
        for x in [0.0_f32, 250.0, 500.0, 700.0, 1000.0] {
            let shown = egui::Rect::from_min_size(at(x, 31.0), size);
            assert!(area.contains_rect(shown), "{x}: {shown:?}");
        }
    }

    /// どこを指していても、値は、入力欄の枠にもカーソルにも重ならず、作図領域の中に
    /// 出る。端から離れていれば、いつも右上（スナップの名前があれば、その 1 行上）。
    #[test]
    fn a_label_dodges_the_input_box_at_every_edge() {
        use crate::cmdline::dynamic::{place, Bounds, Point, Size};
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 100.0), egui::pos2(800.0, 500.0));
        let bounds = Bounds {
            left: 0.0,
            top: 100.0,
            right: 800.0,
            bottom: 500.0,
        };
        let area = canvas.shrink(4.0);
        let (label, input) = (egui::vec2(370.0, 16.0), egui::vec2(320.0, 52.0));
        for x in (0_u16..=800).step_by(10) {
            for y in (100_u16..=500).step_by(5) {
                for lift in [0.0, SNAP_NAME_LINE_PX] {
                    let at = egui::pos2(f32::from(x), f32::from(y));
                    let (cursor, size) = (Point { x: at.x, y: at.y }, Size { w: 320.0, h: 52.0 });
                    let p = place(cursor, size, bounds);
                    let input_box = egui::Rect::from_min_size(egui::pos2(p.x, p.y), input);
                    let pos = cursor_label_pos(at, lift, label, area, Some(input_box));
                    let shown = egui::Rect::from_min_size(pos, label);
                    let what = format!("{at:?} {lift} {shown:?} {input_box:?}");
                    assert!(area.contains_rect(shown), "{what}");
                    assert!(!shown.contains(at), "{what}");
                    assert!(!shown.intersect(input_box).is_positive(), "{what}");
                    // スナップの名前は、指した点の右上に出る。
                    let from = at + egui::vec2(9.0, -9.0 - SNAP_NAME_LINE_PX);
                    let name = egui::Rect::from_min_size(from, egui::vec2(30.0, 14.0));
                    // 左下の隅では、枠の横へ逃がす。
                    if lift > 0.0 && x <= 80 && y > 450 {
                        assert!(!shown.intersect(name).is_positive(), "{what}");
                    }
                    if (150..=420).contains(&y) {
                        assert!((pos.y - (at.y - lift - 28.0)).abs() < 0.01, "{what}");
                    }
                }
            }
        }
    }

    /// カーソルのそばの字は、仮の形の上へ上がる。遠くなりすぎるとき・画面の外へ出るときは、いつもの所。
    #[test]
    fn a_label_rises_above_the_ghosts() {
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0));
        let at = egui::pos2(100.0, 300.0);
        let label = egui::Rect::from_min_size(egui::pos2(112.0, 272.0), egui::vec2(120.0, 16.0));
        let ghost = |top: f32, bottom: f32| {
            egui::Rect::from_min_max(egui::pos2(90.0, top), egui::pos2(140.0, bottom))
        };
        let rise = |shapes: &[egui::Rect]| lifted_label(label, at, area, None, shapes);
        assert_eq!(rise(&[]), Some(label));
        assert_eq!(rise(&[ghost(400.0, 450.0)]), Some(label), "離れている");
        // すぐ上の形を避けた先にも形があれば、それも避ける。
        let two = [ghost(265.0, 310.0), ghost(240.0, 255.0)];
        let up = rise(&two).expect("上がる");
        assert!(up.bottom() < 240.0 && up.left() == label.left(), "{up:?}");
        assert_eq!(rise(&[ghost(100.0, 310.0)]), None, "遠くなりすぎる");
        let low = egui::Rect::from_min_max(egui::pos2(0.0, 260.0), area.max);
        assert_eq!(lifted_label(label, at, low, None, &two), None, "画面の外");
        let input = Some(egui::Rect::from_min_size(
            egui::pos2(100.0, 200.0),
            egui::vec2(300.0, 40.0),
        ));
        assert_eq!(lifted_label(label, at, area, input, &two), None, "入力欄");
    }

    /// 枠の端が非数や無限大でも、字を上げる処理は必ず終わる。数が多ければ、1 つずつは避けない。
    #[test]
    fn a_label_never_climbs_forever() {
        use cad_core::geom::{Line, Point2};
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0));
        let at = egui::pos2(100.0, 300.0);
        let label = egui::Rect::from_min_size(egui::pos2(112.0, 272.0), egui::vec2(120.0, 16.0));
        for bad in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
            for (top, bottom) in [(bad, 310.0), (265.0, bad), (bad, bad)] {
                let ghost =
                    egui::Rect::from_min_max(egui::pos2(90.0, top), egui::pos2(140.0, bottom));
                let _ = lifted_label(label, at, area, None, &[ghost, ghost]);
            }
        }

        let (vp, doc) = (Viewport::default(), Document::new());
        let line = |far: f64| Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(10.0, far)));
        let shown = shape_boxes(&vp, &doc, &[line(10.0), line(1e307), line(f64::INFINITY)]);
        assert_eq!(shown.len(), 1, "画面の座標に収まるものだけ");
        let many = vec![line(10.0); MAX_DODGED + 1];
        assert_eq!(shape_boxes(&vp, &doc, &many[1..]).len(), MAX_DODGED);
        let boxes = shape_boxes(&vp, &doc, &many);
        assert_eq!(boxes, [egui::Rect::EVERYTHING]);
        assert_eq!(lifted_label(label, at, area, None, &boxes), None);
    }

    #[test]
    fn nice_step_returns_1_2_5_series() {
        assert!(eq_len(nice_step(1.0), 1.0));
        assert!(eq_len(nice_step(1.5), 2.0));
        assert!(eq_len(nice_step(3.0), 5.0));
        assert!(eq_len(nice_step(7.0), 10.0));
        assert!(eq_len(nice_step(0.03), 0.05));
        assert!(eq_len(nice_step(23_000.0), 50_000.0));
    }

    /// 返り値は必ず入力以上（グリッドが目標間隔より細かくならない）。
    #[test]
    fn nice_step_is_never_smaller_than_input() {
        // 十分小さい値から十分大きい値まで、間隔を 1.37 倍ずつ広げて確かめる。
        let mut x = 1.0 / 1_000_000_000.0;
        while x < 1e9 {
            let s = nice_step(x);
            assert!(s >= x, "nice_step({x:e}) = {s:e} が入力より小さい");
            x *= 1.37;
        }
    }

    /// 全ズーム域で 1/2/5 × 10^k の形を保つこと。
    #[test]
    fn nice_step_keeps_mantissa_in_series() {
        for exp in -9..=9 {
            for m in [1.0, 1.3, 2.7, 4.9, 6.1, 9.9] {
                let s = nice_step(m * 10f64.powi(exp));
                let mantissa = s / 10f64.powf(s.log10().floor());
                let ok = [1.0, 2.0, 5.0].iter().any(|v: &f64| eq_len(mantissa, *v));
                assert!(ok, "nice_step の仮数 {mantissa} が 1/2/5 系列でない");
            }
        }
    }

    #[test]
    fn grid_coords_covers_range_and_is_aligned() {
        let v: Vec<f64> = grid_coords(-3.0, 7.0, 2.0).collect();
        assert_eq!(v, vec![-2.0, 0.0, 2.0, 4.0, 6.0]);
        // すべて step の整数倍であること（格子が歪んでいない）。
        for x in v {
            assert!(is_zero_len((x / 2.0).fract()));
        }
    }

    #[test]
    fn grid_coords_handles_empty_and_invalid() {
        assert_eq!(grid_coords(5.0, 1.0, 1.0).count(), 0, "min > max");
        assert_eq!(grid_coords(0.0, 10.0, 0.0).count(), 0, "step = 0");
        assert_eq!(grid_coords(0.0, 10.0, -1.0).count(), 0, "step < 0");
        assert_eq!(grid_coords(0.0, 10.0, f64::NAN).count(), 0, "step = NaN");
        assert_eq!(grid_coords(f64::NEG_INFINITY, 10.0, 1.0).count(), 0);
    }

    /// 本数は必ず上限で頭打ちになること。これが無いと極端なズームで描画が停止する。
    #[test]
    fn grid_coords_is_bounded() {
        let v: Vec<f64> = grid_coords(0.0, 1e12, 1.0).collect();
        assert_eq!(v.len(), MAX_GRID_LINES);
    }

    /// ズーム倍率 1e-6〜1e6、原点近傍と 1e6 の両方で、
    /// グリッド線の本数が実用的な範囲に収まること（Phase 2 の受け入れ基準）。
    #[test]
    fn grid_line_count_stays_sane_across_zoom_range() {
        // 800x600 の画面を想定。
        for exp in -6..=6 {
            let scale = 10f64.powi(exp);
            let view_w = 800.0 / scale;
            let minor = nice_step(12.0 / scale);
            let major = minor * MAJOR_GRID_RATIO;

            for origin in [0.0, 1e6, -1e6] {
                let n_minor = grid_coords(origin, origin + view_w, minor).count();
                let n_major = grid_coords(origin, origin + view_w, major).count();

                assert!(
                    n_minor <= MAX_GRID_LINES && n_major <= MAX_GRID_LINES,
                    "scale=1e{exp} origin={origin:e}: 上限を超えた (minor={n_minor}, major={n_major})"
                );
                // 目標間隔 12px なので 800px の画面には 70 本前後が妥当。
                assert!(
                    n_minor <= 200,
                    "scale=1e{exp} origin={origin:e}: 細グリッドが多すぎる ({n_minor} 本)"
                );
            }
        }
    }

    #[test]
    fn nice_step_rejects_invalid_input() {
        assert!(eq_len(nice_step(0.0), 1.0));
        assert!(eq_len(nice_step(-5.0), 1.0));
        assert!(eq_len(nice_step(f64::NAN), 1.0));
        assert!(eq_len(nice_step(f64::INFINITY), 1.0));
    }

    // ---- インスタンスの描画 -----------------------------------------------
    //
    // 2026-08-13 の不具合の回帰テスト。
    // `draw_geometry` の `Instance` の腕を空実装にしていたため、
    // インスタンスを `MOVE` している最中のラバーバンドが消えていた。
    // 「`draw_entities` が展開してから渡すのでここには来ない」という思い込みが原因で、
    // 実際は `draw_preview` も同じ関数を通る。
    //
    // **`Painter` が実際に線を積んだかを数える**ことで、
    // 空実装に戻したら必ず落ちるようにしてある。

    use cad_core::command::{AddLayer, DefineComponent, InsertInstance, SetLayerProperties};
    use cad_core::component::Placement;
    use cad_core::geom::{Line, Point2, PolyVertex};
    use cad_core::{Document, Entity, LayerId};

    /// 描画を捨てずに拾える `Painter` と、その内容を取り出すための文脈。
    fn painter_for_test() -> (egui::Context, egui::Painter) {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = egui::Painter::new(
            ctx.clone(),
            egui::LayerId::new(egui::Order::Background, egui::Id::new("test")),
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)),
        );
        (ctx, painter)
    }

    /// 描いた内容を確定させ、積まれた図形の数を返す。
    ///
    /// `GraphicLayers` の中身は非公開なので、`end_pass` でクリップ済みの
    /// 図形列として受け取って数える。**1 回しか呼べない**（パスを閉じるため）。
    fn finish_and_count(ctx: &egui::Context) -> usize {
        let mut output = ctx.end_pass();
        // `TexturesDelta` は未適用のまま drop すると panic する
        // （epaint の意図的な検査）。テストでは描画しないので明示的に捨てる。
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| count_shape(&clipped.shape))
            .sum()
    }

    /// 入れ子（`Shape::Vec`）を数え落とさないよう再帰する。
    fn count_shape(shape: &egui::Shape) -> usize {
        match shape {
            egui::Shape::Noop => 0,
            egui::Shape::Vec(v) => v.iter().map(count_shape).sum(),
            _ => 1,
        }
    }

    /// アプリの暗い背景。
    const BACKGROUND: egui::Color32 = egui::Color32::from_gray(10);

    fn test_viewport() -> Viewport {
        let mut vp = Viewport::default();
        vp.set_rect(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        ));
        vp
    }

    /// 線分 1 本を含む定義と、その配置を持つ図面。
    fn doc_with_instance() -> Document {
        let mut doc = Document::new();
        let contents = vec![Entity::new(
            cad_core::Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(50.0, 0.0))),
            LayerId::ZERO,
        )];
        doc.apply(Box::new(DefineComponent::new(
            "COMPONENT",
            "部品",
            Point2::ORIGIN,
            contents,
        )))
        .expect("定義を作れるはず");
        let def = doc.definitions().by_name("部品").expect("あるはず");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::new(10.0, 10.0)),
            LayerId::ZERO,
        )))
        .expect("配置できるはず");
        doc
    }

    /// **インスタンスを `draw_geometry` に渡すと線が積まれること。**
    ///
    /// これが 0 なら「何も描かれない」= 2026-08-13 の不具合そのもの。
    #[test]
    fn draw_geometry_draws_the_contents_of_an_instance() {
        let doc = doc_with_instance();
        let (_, instance_geom) = doc
            .entities()
            .iter()
            .find(|(_, e)| matches!(e.geom, Geometry::Instance(_)))
            .expect("インスタンスがあるはず");

        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();

        draw_geometry(
            &painter,
            &vp,
            &doc,
            &instance_geom.geom,
            egui::Stroke::new(1.0, egui::Color32::WHITE),
            LineType::Continuous,
        );

        assert!(
            finish_and_count(&ctx) > 0,
            "インスタンスの中身が 1 本も描かれていない（空実装に戻っている）"
        );
    }

    /// 比較用。単発の線分は当然描かれる。
    #[test]
    fn draw_geometry_draws_a_plain_line() {
        let doc = Document::new();
        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();

        let line = Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(50.0, 0.0)));
        draw_geometry(
            &painter,
            &vp,
            &doc,
            &line,
            egui::Stroke::new(1.0, egui::Color32::WHITE),
            LineType::Continuous,
        );

        assert!(finish_and_count(&ctx) > 0);
    }

    /// `geom` を実線で描いて、積まれた図形を返す。
    fn drawn_shapes(geom: &Geometry) -> Vec<egui::Shape> {
        let (ctx, painter) = painter_for_test();
        draw_geometry(
            &painter,
            &test_viewport(),
            &Document::new(),
            geom,
            egui::Stroke::new(1.0, egui::Color32::WHITE),
            LineType::Continuous,
        );
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect()
    }

    /// 円弧の区間があるポリラインは、弧に沿った切れ目の無い 1 本の線になる。
    ///
    /// 右は半円、左（閉じる区間）は内側へくぼんだ浅い弧。弦で描く・閉じる区間を忘れると落ちる。
    #[test]
    fn a_polyline_with_arcs_is_one_line_along_the_arcs() {
        let vp = test_viewport();
        let closed_shape = Polyline::with_bulges(
            vec![
                PolyVertex::new(Point2::new(-100.0, -50.0), 0.0),
                PolyVertex::new(Point2::new(100.0, -50.0), 1.0),
                PolyVertex::new(Point2::new(100.0, 50.0), 0.0),
                PolyVertex::new(Point2::new(-100.0, 50.0), -0.4),
            ],
            true,
        );
        for shape in [closed_shape.clone(), closed_shape.with_closed(false)] {
            let shapes = drawn_shapes(&Geometry::Polyline(shape.clone()));
            let [egui::Shape::Path(path)] = shapes.as_slice() else {
                panic!("1 本の線で描くはず: {shapes:?}")
            };
            // この形は左上の角が鋭いので、閉じた形は、角から始めて同じ角へ戻る線になる。
            let returns = path.closed || path.points.first() == path.points.last();
            assert_eq!(returns, shape.closed, "始点と終点がつながっているか");
            let mut points: Vec<Point2> =
                path.points.iter().map(|p| vp.screen_to_model(*p)).collect();
            if path.closed {
                points.push(points[0]);
            }
            let mut length = 0.0;
            for pair in points.windows(2) {
                let off = shape.dist_to(pair[0].lerp(pair[1], 0.5));
                assert!(off < 0.11, "{pair:?} が形から {off} 離れている");
                length += pair[0].dist(pair[1]);
            }
            let expected = shape.length();
            assert!(
                (length - expected).abs() < expected / 100.0,
                "描いた長さ {length}、形の長さ {expected}"
            );
        }
    }

    /// 直線だけのポリラインは 1 辺ずつの線分のまま。水平・垂直な辺を egui が画素へ寄せるので、
    /// はっきりした線で見える（1 本の線にまとめると寄せられず、にじむ）。
    #[test]
    fn a_straight_polyline_is_drawn_edge_by_edge() {
        let rectangle = Polyline::rectangle(Point2::new(-100.0, -50.0), Point2::new(100.0, 50.0));
        let shapes = drawn_shapes(&Geometry::Polyline(rectangle));
        assert_eq!(shapes.len(), 4, "{shapes:?}");
        assert!(
            shapes
                .iter()
                .all(|s| matches!(s, egui::Shape::LineSegment { .. })),
            "{shapes:?}"
        );
    }

    /// **ラバーバンドにインスタンスが含まれていても描かれること。**
    ///
    /// 不具合の再現経路そのもの。インスタンスは、中身を展開しないと何も描けない。
    #[test]
    fn draw_preview_draws_an_instance_rubber_band() {
        let doc = doc_with_instance();
        // インスタンスを平行移動したもの＝ MOVE 中のラバーバンド。
        let moved: Vec<Geometry> = doc
            .entities()
            .iter()
            .map(|(_, e)| e.geom.translated(cad_core::geom::Vec2::new(30.0, 20.0)))
            .collect();
        assert!(
            matches!(moved[0], Geometry::Instance(_)),
            "ラバーバンドはインスタンスのまま返る（描画側が展開する責務）"
        );

        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();

        draw_preview(&painter, &vp, &doc, &moved, &mut ResolvedInstances::new());

        assert!(
            finish_and_count(&ctx) > 0,
            "インスタンスの MOVE でラバーバンドが描かれない"
        );
    }

    /// 定義が見つからないインスタンスでも panic しないこと。
    #[test]
    fn draw_geometry_survives_a_dangling_instance() {
        let doc = doc_with_instance();
        let (_, entity) = doc
            .entities()
            .iter()
            .find(|(_, e)| matches!(e.geom, Geometry::Instance(_)))
            .expect("あるはず");

        // 定義を持たない別の図面のテーブルで描かせる。
        let empty = Document::new();
        let (_, painter) = painter_for_test();
        let vp = test_viewport();

        draw_geometry(
            &painter,
            &vp,
            &empty,
            &entity.geom,
            egui::Stroke::new(1.0, egui::Color32::WHITE),
            LineType::Continuous,
        );
    }

    /// 図面全体の描画でもインスタンスが線として積まれること。
    #[test]
    fn draw_entities_draws_instances() {
        let doc = doc_with_instance();
        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();
        let mut resolved = crate::resolved::ResolvedInstances::new();

        draw_entities_directly(
            &painter,
            &doc,
            &vp,
            &crate::selection::Selection::new(),
            &mut resolved,
            None,
            BACKGROUND,
        );

        assert!(finish_and_count(&ctx) > 0, "インスタンスが描かれていない");
    }

    /// 何も無い図面では何も積まれないこと（数え方が正しいことの確認）。
    #[test]
    fn an_empty_drawing_draws_nothing() {
        let doc = Document::new();
        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();
        let mut resolved = crate::resolved::ResolvedInstances::new();

        draw_entities_directly(
            &painter,
            &doc,
            &vp,
            &crate::selection::Selection::new(),
            &mut resolved,
            None,
            BACKGROUND,
        );

        assert_eq!(finish_and_count(&ctx), 0, "空の図面では何も描かない");
    }

    // ---- 中身ごとの色と線種（Issue #147） ----

    /// 描いた水平な線の、高さ（モデル座標）・色・線分の数。破線は、1 本の線がいくつもの線分になる。
    fn drawn_lines(
        draw: impl FnOnce(&egui::Painter, &Viewport),
    ) -> Vec<(f64, egui::Color32, usize)> {
        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();
        draw(&painter, &vp);
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        let mut lines: Vec<(f64, egui::Color32, usize)> = Vec::new();
        for clipped in output.shapes {
            let (at, color) = match clipped.shape {
                egui::Shape::LineSegment { points, stroke } => (points[0], stroke.color),
                // 破線の終わりの、1 画素より短い残り。点になる。太さにより、画素の中心か境目へ寄る。
                egui::Shape::Mesh(dot) => {
                    let near = dot.calc_bounds().center() - egui::Vec2::splat(0.25);
                    (near, dot.vertices[0].color)
                }
                other => panic!("線分か点のはず: {other:?}"),
            };
            let y = vp.screen_to_model(at).y.round();
            match lines.last_mut() {
                Some((last, before, count)) if eq_len(*last, y) && *before == color => {
                    *count += 1;
                }
                _ => lines.push((y, color, 1)),
            }
        }
        lines
    }

    /// 高さ 0・10・20 の線を中身に持つ部品を、赤い一点鎖線のレイヤに置いた図面。線はそれぞれ、
    /// レイヤ 0・「壁」（暗い赤、隠れ線）・「寸法」（緑、実線）にある。「寸法」と部品の ID も返す。
    fn doc_with_a_colorful_instance() -> (Document, LayerId, EntityId) {
        let mut doc = Document::new();
        let layers = [
            ("家具", 1, LineType::Center),
            ("壁", 16, LineType::Hidden),
            ("寸法", 3, LineType::Continuous),
        ];
        for (name, color, linetype) in layers {
            doc.apply(Box::new(AddLayer::new(name, AciColor(color))))
                .expect("レイヤを作れるはず");
            let id = doc.layers().by_name(name).expect("作ったはず");
            doc.apply(Box::new(SetLayerProperties::new(id).linetype(linetype)))
                .expect("線種を変えられるはず");
        }
        let layer = |name| doc.layers().by_name(name).expect("作ったはず");
        let (furniture, walls, notes) = (layer("家具"), layer("壁"), layer("寸法"));
        let line = |y, layer| {
            let line = Line::new(Point2::new(0.0, y), Point2::new(100.0, y));
            Entity::new(Geometry::Line(line), layer)
        };
        let contents = vec![
            line(0.0, LayerId::ZERO),
            line(10.0, walls),
            line(20.0, notes),
        ];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義を作れるはず");
        let def = doc.definitions().by_name("部品").expect("作ったはず");
        let at = Placement::at(Point2::ORIGIN);
        doc.apply(Box::new(InsertInstance::new("INSERT", def, at, furniture)))
            .expect("配置できるはず");
        let id = doc.entities().ids().next().expect("置いたはず");
        (doc, notes, id)
    }

    fn draw_all(doc: &Document, selection: &Selection) -> Vec<(f64, egui::Color32, usize)> {
        drawn_lines(|painter, vp| {
            let mut resolved = ResolvedInstances::new();
            draw_entities_directly(painter, doc, vp, selection, &mut resolved, None, BACKGROUND);
        })
    }

    /// 中身は、レイヤ 0 のものだけが置いた側の色と線種に従い、ほかは自分のレイヤの色と線種で描く。
    /// 選択中は 1 色だが、線種は中身のまま。
    #[test]
    fn each_part_of_an_instance_has_its_own_color_and_linetype() {
        let (doc, _, id) = doc_with_a_colorful_instance();
        let mut selection = Selection::new();
        let lines = draw_all(&doc, &selection);
        let [(y0, c0, center), (y1, c1, hidden), (y2, c2, continuous)] = lines[..] else {
            panic!("3 本の線のはず: {lines:?}");
        };
        assert_eq!([y0, y1, y2], [0.0, 10.0, 20.0]);
        assert_eq!(c0, egui::Color32::from_rgb(255, 0, 0));
        let (r, g, b) = AciColor(16).rgb_on((10, 10, 10));
        assert_eq!(
            c1,
            egui::Color32::from_rgb(r, g, b),
            "暗い赤は明るくして出す"
        );
        assert_eq!(c2, egui::Color32::from_rgb(0, 255, 0));
        assert!(
            hidden > center && center > 1 && continuous == 1,
            "{lines:?}"
        );

        selection.insert(id);
        let one_color = lines
            .iter()
            .map(|&(y, _, count)| (y, SELECTED_COLOR, count));
        assert_eq!(draw_all(&doc, &selection), one_color.collect::<Vec<_>>());
    }

    /// 隠したレイヤの中身は、図面にも、ホバーの縁取りにも、ラバーバンドにも出ない。
    #[test]
    fn hidden_parts_of_an_instance_are_not_drawn_anywhere() {
        let (mut doc, notes, id) = doc_with_a_colorful_instance();
        for (hide, expected) in [(false, vec![0.0, 10.0, 20.0]), (true, vec![0.0, 10.0])] {
            doc.apply(Box::new(SetLayerProperties::new(notes).visible(!hide)))
                .expect("表示を変えられるはず");
            let heights = |lines: Vec<(f64, _, _)>| -> Vec<f64> {
                lines.into_iter().map(|(y, _, _)| y).collect()
            };
            assert_eq!(heights(draw_all(&doc, &Selection::new())), expected);
            let hovered = drawn_lines(|painter, vp| {
                draw_hover(painter, &doc, vp, &[id], &mut ResolvedInstances::new());
            });
            assert_eq!(heights(hovered), expected, "縁取り");
            let geom = doc.entities().get(id).expect("あるはず").geom.clone();
            let preview = drawn_lines(|painter, vp| {
                draw_preview(painter, vp, &doc, &[geom], &mut ResolvedInstances::new());
            });
            assert_eq!(heights(preview), expected, "ラバーバンド");
        }
    }

    // ---- 極トラッキングの補助線 ----

    fn canvas_rect() -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 100.0))
    }

    /// 中から出る半直線は、起点から端まで。
    #[test]
    fn clip_ray_from_inside_runs_to_the_edge() {
        let (a, b) = clip_ray(egui::pos2(50.0, 50.0), egui::vec2(1.0, 0.0), canvas_rect())
            .expect("見えている");
        assert_eq!(a, egui::pos2(50.0, 50.0));
        assert_eq!(b, egui::pos2(200.0, 50.0));
    }

    /// 起点が画面のはるか外でも、見えている区間だけになる（点の数が距離に比例しない）。
    #[test]
    fn clip_ray_from_far_outside_is_cut_to_the_canvas() {
        let (a, b) = clip_ray(
            egui::pos2(-1.0e6, 50.0),
            egui::vec2(1.0, 0.0),
            canvas_rect(),
        )
        .expect("見えている");
        assert_eq!(a, egui::pos2(0.0, 50.0));
        assert_eq!(b, egui::pos2(200.0, 50.0));
    }

    /// 画面から離れていく半直線・画面に掛からない半直線は描かない。
    #[test]
    fn clip_ray_outside_draws_nothing() {
        let r = canvas_rect();
        assert_eq!(
            clip_ray(egui::pos2(300.0, 50.0), egui::vec2(1.0, 0.0), r),
            None
        );
        assert_eq!(
            clip_ray(egui::pos2(50.0, 150.0), egui::vec2(1.0, 0.0), r),
            None
        );
        assert_eq!(
            clip_ray(egui::pos2(50.0, 50.0), egui::vec2(0.0, 0.0), r),
            None
        );
    }

    /// 吸い付いているときは補助線（点線）と角度の表示が積まれる。
    #[test]
    fn polar_guide_draws_dots_and_a_label() {
        let (ctx, painter) = painter_for_test();
        let vp = test_viewport();
        let base = vp.screen_to_model(vp.rect().center());
        let hit = PolarHit {
            base,
            point: base + cad_core::geom::Vec2::new(10.0, 10.0),
            angle_deg: 45.0,
        };
        draw_polar_guide(&painter, &vp, &hit);
        draw_polar_label(&painter, &vp, &hit, None);
        assert!(finish_and_count(&ctx) > 10, "点線の点と角度の表示");
    }

    /// カーソルが右の端にあっても、値は画面の中に出る。カーソルの上にあり、指す所は隠さない。
    #[test]
    fn a_long_readout_stays_inside_the_canvas() {
        let (ctx, painter) = painter_for_test();
        let at = egui::pos2(790.0, 300.0);
        draw_readout(&painter, at, "0123456789".repeat(4), None, None, &[]);
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        let boxes = output.shapes.iter().map(|s| s.shape.visual_bounding_rect());
        let drawn = boxes.reduce(egui::Rect::union).expect("描いた");
        assert!(drawn.width() > 100.0, "前提: 長い");
        assert!(painter.clip_rect().contains_rect(drawn), "{drawn:?}");
        assert!(drawn.bottom() < at.y, "{drawn:?}");
    }
}
