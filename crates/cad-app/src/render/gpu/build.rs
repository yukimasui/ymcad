//! 図面の点の並びを作って、描くときまで持っておく。
//!
//! 図面か選択が変わったときは、その場で全部作る（古い絵を見せない）。見る所が変わったときは、前の点で描き続け
//! ながら、次の点を何コマかに分けて作り、できたら差し替える。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use super::{Cover, Gpu, GpuKey, GpuLayer, Part, Piece, EARLY, HURRY, MOST_AHEAD, URGENT};
use crate::parallel;
use crate::render::ink::{InkOptions, MeshInk};
use crate::render::layer::{self, Layer, LayerKey};
use crate::render::{hatch, Sheet};
use crate::resolved::{HatchedOrLines, Place, ResolvedInstances, Seen};
use crate::viewport::Viewport;
use cad_core::{Document, EntityId, Geometry};

/// 何コマかに分けて作るときの、1 度に手分けする塗りの数。
const HATCHES_AT_ONCE: usize = 256;
/// 塗りは 1 つずつが重いので、少しずつ受け持つ。
const HATCH_CHUNK: usize = 64;
/// GPU に置く模様の線の数の合計の上限（40MB）。超えた塗りは、今までの描き方で描く。
const MOST_PATTERN_LINES: usize = 1_000_000;

/// GPU に置いた図面と、作っている途中の次のもの。図面が変わったら、持ち主が捨てる。
#[derive(Debug, Default)]
pub struct Drawing {
    key: Option<GpuKey>,
    shown: Option<GpuLayer>,
    next: Option<Unfinished>,
    /// 載りきらなかった。`key` が変わるまで、今までの描き方で描く。
    has_failed: bool,
    /// その場で全部作った回数と、分けて作り終えた回数（テスト用）。
    #[cfg(test)]
    pub(crate) made: (usize, usize),
}

/// 作っている途中のもの。
#[derive(Debug)]
struct Unfinished {
    layer: GpuLayer,
    /// 次に見る、塗りと、ほかの図形。
    hatched: Place,
    lines: Place,
    pattern_lines: usize,
    is_done: bool,
}

/// 続いた図形の点の並びか、GPU に置かない塗り。
enum Made {
    Piece(Piece),
    /// 今までの描き方で描く塗り。
    Painted(EntityId, usize),
}

/// 絵を作るのに要るもの。
#[derive(Clone, Copy)]
pub(in crate::render) struct Source<'a> {
    pub gpu: &'a Arc<Gpu>,
    pub sheet: &'a Sheet<'a>,
    pub doc: &'a Document,
}

impl Drawing {
    /// 図面を描く。GPU で描けなければ、何も描かずに `false`。
    pub(in crate::render) fn draw(
        &mut self,
        from: Source<'_>,
        resolved: &mut ResolvedInstances,
        painter: &egui::Painter,
        key: &LayerKey,
    ) -> bool {
        let Some(feathering) = key.ink.feathering_for_gpu() else {
            return false;
        };
        let gpu_key = GpuKey {
            selection: key.selection,
            is_editing: key.is_editing,
            hidden: key.hidden,
            background: key.background,
        };
        if self.key != Some(gpu_key) {
            self.key = Some(gpu_key);
            self.shown = None;
            self.next = None;
            self.has_failed = false;
        }
        if !self.has_failed && self.prepare(from, resolved, painter.ctx()).is_none() {
            log::warn!("図面が GPU に載りきらないので、今までの描き方で描く");
            self.has_failed = true;
            self.shown = None;
            self.next = None;
        }
        let Some(shown) = &mut self.shown else {
            return false;
        };
        shown.paint_kept(from, resolved, key);
        shown.draw(from, painter, &key.ink, feathering);
        true
    }

    /// いま描けるものを `shown` に用意する。載りきらなければ `None`。
    fn prepare(
        &mut self,
        from: Source<'_>,
        resolved: &ResolvedInstances,
        ctx: &egui::Context,
    ) -> Option<()> {
        let vp = from.sheet.vp;
        let has = |shown: &Option<GpuLayer>, room| {
            let cover = shown.as_ref().map(|s| &s.cover);
            cover.is_some_and(|c| c.has_room(vp, room))
        };
        let can_show = self.shown.as_ref().is_some_and(|s| s.cover.can_show(vp));
        if has(&self.shown, EARLY) && self.next.is_none() {
            return Some(());
        }
        let next = self.next.take().filter(|n| n.layer.cover.can_show(vp));
        let mut next = next.or_else(|| {
            // 拡大・縮小の途中なら、同じ向きに続くものとして、少し先に合わせる。
            let shown = self.shown.as_ref().filter(|_| can_show);
            let ahead = shown.map_or(1.0, |s| vp.scale() / s.cover.scale);
            let ahead = ahead.clamp(1.0 / MOST_AHEAD, MOST_AHEAD);
            Unfinished::new(from.gpu, vp, ahead)
        })?;
        // 前の点では描けなくなったら、残りを全部作る。
        let hurry = if has(&self.shown, URGENT) { 1 } else { HURRY };
        let until = can_show.then(|| Instant::now() + from.gpu.slice * hurry);
        next.go_on(from, resolved, until)?;
        if next.is_done {
            #[cfg(test)]
            {
                let count = if can_show {
                    &mut self.made.1
                } else {
                    &mut self.made.0
                };
                *count += 1;
            }
            self.shown = Some(next.layer);
        } else {
            self.next = Some(next);
        }
        // できたものにもう余裕が無ければ、次のコマでまた作り始める。
        let is_settled = self.next.is_none() && has(&self.shown, EARLY);
        if !is_settled {
            ctx.request_repaint();
        }
        Some(())
    }

    /// 次の点を作っている途中か（テスト用）。
    #[cfg(test)]
    pub fn is_building(&self) -> bool {
        self.next.is_some()
    }

    /// GPU で描いているか（テスト用）。
    #[cfg(test)]
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// GPU に置いたバイト数（テスト用）。
    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        let parts = self.shown.iter().flat_map(|layer| &layer.parts);
        parts
            .map(|part| match part {
                Part::Points(stored) => stored.buffer.size(),
                Part::Painted { .. } => 0,
            })
            .sum()
    }

    /// 今までの描き方で描いている塗りの数（テスト用）。
    #[cfg(test)]
    pub fn painted(&self) -> usize {
        let parts = self.shown.iter().flat_map(|layer| &layer.parts);
        parts
            .filter(|part| matches!(part, Part::Painted { .. }))
            .count()
    }
}

impl Unfinished {
    /// 用意できなければ `None`。
    fn new(gpu: &Gpu, vp: &Viewport, ahead: f64) -> Option<Self> {
        Some(Self {
            layer: GpuLayer::new(gpu, Cover::around(vp, gpu, ahead))?,
            hatched: Place::default(),
            lines: Place::default(),
            pattern_lines: 0,
            is_done: false,
        })
    }

    /// `until` のころまで（`None` なら終わりまで）続きを作る。載りきらなければ `None`。
    fn go_on(
        &mut self,
        from: Source<'_>,
        resolved: &ResolvedInstances,
        until: Option<Instant>,
    ) -> Option<()> {
        let area = self.layer.cover.area;
        // その場で全部作るなら、1 度に渡す。小分けにすると、そのたびにスレッドを起こすことになる。
        let at_once = |most: usize| until.map_or(usize::MAX, |_| most);
        while !self.is_done {
            let from_here = Instant::now();
            // 塗りは、いつもほかの図形の下に敷く。
            let hatched = resolved.seen_from(
                HatchedOrLines::Hatched,
                &mut self.hatched,
                &area,
                at_once(HATCHES_AT_ONCE),
                from.doc,
                |id| from.sheet.shows(id),
            );
            let made = if hatched.is_empty() {
                let most = at_once(from.gpu.at_once);
                let kind = HatchedOrLines::Lines;
                let seen = resolved.seen_from(kind, &mut self.lines, &area, most, from.doc, |id| {
                    from.sheet.shows(id)
                });
                self.is_done = resolved.is_at_end(kind, self.lines);
                self.place_lines(from.sheet, resolved, &seen)
            } else {
                self.place_hatches(from.sheet, resolved, &hatched)
            };
            self.keep(from.gpu, made)?;
            // もう 1 度分を作ると半分より多くはみ出すなら、次のコマにする。
            let now = Instant::now();
            if until.is_some_and(|until| now + (now - from_here) / 2 >= until) {
                break;
            }
        }
        Some(())
    }

    fn place_lines(
        &self,
        sheet: &Sheet<'_>,
        resolved: &ResolvedInstances,
        seen: &[Seen<'_>],
    ) -> Vec<Made> {
        let cover = &self.layer.cover;
        let made = parallel::in_heavy_chunks(
            parallel::CHUNK,
            seen,
            |s| s.weight,
            |seen| {
                let mut points = super::Points::new(cover);
                sheet.place_lines(&mut points, resolved, seen);
                points.take()
            },
        );
        made.into_iter().flatten().map(Made::Piece).collect()
    }

    fn place_hatches(
        &mut self,
        sheet: &Sheet<'_>,
        resolved: &ResolvedInstances,
        seen: &[Seen<'_>],
    ) -> Vec<Made> {
        let cover = &self.layer.cover;
        let count = AtomicUsize::new(self.pattern_lines);
        let made = parallel::in_heavy_chunks(
            HATCH_CHUNK,
            seen,
            |s| s.weight,
            |seen| {
                let mut made = Vec::new();
                let mut points = super::Points::new(cover);
                for hatched in seen {
                    sheet.for_each_hatch(resolved, hatched, |part, shape, stroke| {
                        points.next_entity(&hatched.bounds);
                        let left = MOST_PATTERN_LINES.saturating_sub(count.load(Ordering::Relaxed));
                        let key = (hatched.id, part);
                        let color = stroke.color;
                        let Some(lines) = hatch::place(
                            &mut points,
                            cover,
                            resolved.faces(),
                            key,
                            shape,
                            color,
                            left,
                        ) else {
                            // ここまでと、この先とで分ける。
                            made.extend(points.take().into_iter().map(Made::Piece));
                            made.push(Made::Painted(hatched.id, part));
                            return;
                        };
                        count.fetch_add(lines, Ordering::Relaxed);
                        if let Some(pen) = sheet.outline_of(hatched.id) {
                            shape.loops.iter().for_each(|l| points.polyline(l, pen));
                        }
                    });
                }
                made.extend(points.take().into_iter().map(Made::Piece));
                made
            },
        );
        self.pattern_lines = count.into_inner();
        made.into_iter().flatten().collect()
    }

    /// 作ったものを、描く順に並べる。
    fn keep(&mut self, gpu: &Gpu, made: Vec<Made>) -> Option<()> {
        let mut pieces = Vec::new();
        for made in made {
            match made {
                Made::Piece(piece) => pieces.push(piece),
                Made::Painted(id, part) => {
                    self.store(gpu, &std::mem::take(&mut pieces))?;
                    self.layer.parts.push(Part::Painted {
                        id,
                        part,
                        kept: None,
                    });
                }
            }
        }
        self.store(gpu, &pieces)
    }

    fn store(&mut self, gpu: &Gpu, pieces: &[Piece]) -> Option<()> {
        let stored = gpu.upload(pieces)?;
        self.layer
            .parts
            .extend(stored.into_iter().map(Part::Points));
        Some(())
    }
}

impl GpuLayer {
    /// 今までの描き方で描く塗りの、三角形を用意する。同じ所を見ている間は使い回す。
    fn paint_kept(&mut self, from: Source<'_>, resolved: &mut ResolvedInstances, key: &LayerKey) {
        let is_painted = |part: &Part| matches!(part, Part::Painted { .. });
        if !self.parts.iter().any(is_painted) {
            return;
        }
        let mut shapes = resolved.take_hatch_shapes();
        shapes.begin_frame();
        for part in &mut self.parts {
            let Part::Painted { id, part, kept } = part else {
                continue;
            };
            if kept.as_ref().is_some_and(|k| k.shapes_for(key).is_some()) {
                continue;
            }
            let ink = MeshInk::new(key.ink);
            if let Some(seen) = resolved.seen_one(*id, *part, from.doc) {
                from.sheet
                    .for_each_hatch(resolved, &seen, |at, shape, stroke| {
                        if at == *part {
                            from.sheet
                                .draw_hatch(&ink, &mut shapes, (*id, at), shape, stroke);
                        }
                    });
            }
            *kept = Some(Layer::new(*key, ink.finish()));
        }
        resolved.put_hatch_shapes(shapes);
    }

    fn draw(&self, from: Source<'_>, painter: &egui::Painter, ink: &InkOptions, feathering: f32) {
        let painter = layer::apart(painter, 1.0);
        let mut stored = Vec::new();
        let flush = |stored: &mut Vec<super::Stored>| {
            if !stored.is_empty() {
                let stored = std::mem::take(stored);
                painter.add(self.shape(from.gpu, stored, from.sheet.vp, ink, feathering));
            }
        };
        for part in &self.parts {
            match part {
                Part::Points(points) => stored.push(points.clone()),
                Part::Painted { kept, .. } => {
                    flush(&mut stored);
                    let shapes = kept.iter().flat_map(Layer::shapes).cloned();
                    layer::extend_apart(&painter, shapes);
                }
            }
        }
        flush(&mut stored);
    }
}

/// 図形が GPU の点になるもの（インスタンスは、中身を 1 つずつ渡す）。
impl super::Points {
    pub fn geometry(&mut self, geom: &Geometry, pen: super::Pen) {
        match geom {
            Geometry::Line(l) => self.segment(l, pen),
            Geometry::Polyline(p) => self.polyline(p, pen),
            Geometry::Circle(c) => self.circle(c, pen),
            Geometry::Arc(a) => self.arc(a, pen),
            Geometry::Xline(x) => {
                if let Some(seen) = x.clip_to(self.area()) {
                    self.segment(&seen, pen);
                }
            }
            Geometry::Text(t) => self.text(t, super::Pen::solid(pen.color, pen.width)),
            Geometry::Dimension(d) => self.dimension(&d.parts(), pen),
            Geometry::Instance(_) => debug_assert!(false, "展開してから渡す"),
            // 塗りは、下に敷くものとして別に並べる。
            Geometry::Hatch(_) => {}
        }
    }
}
