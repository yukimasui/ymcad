//! 塗るコマンド（HATCH。Issue #127 段階 2、ADR-0062）。
//!
//! 囲まれた所の中をクリックするか、閉じた図形をクリックするたびに、塗りを 1 つ作る。模様・角度・間隔は
//! [`ToolCtx::hatch`] で受け取る（`Session` が覚え、作図領域の欄 `hatch_bar.rs` が書き換える）。

use cad_core::command::AddEntities;
use cad_core::geom::fill;
use cad_core::geom::{Hatch, Point2, PolyVertex, Polyline, Vec2};
use cad_core::{Entity, EntityId, Geometry};

use super::{LockedShapes, StepInput, StepOutcome, Tool, ToolCtx};

/// 囲まれた所か閉じた図形を指すたびに、塗りを 1 つ作る。
#[derive(Debug, Default, Clone)]
pub struct HatchTool {
    /// 囲まれた所ではなく、閉じた図形を指す（`S`）。
    by_shape: bool,
}

const NOT_CLOSED: &str =
    "閉じた図形（ポリライン・円）だけ塗れます。線で囲んだ所は、S で戻って中をクリックしてください";
const NO_CLOSED_IN_SELECTION: &str =
    "選んだ図形に閉じたものはありません。塗る所の中をクリックしてください";
const ALREADY: &str = "同じ模様で塗ってあります";
const NOT_A_POINT: &str =
    "塗る所の中をクリックしてください（角度と間隔は、作図領域の上の欄で変えられます）";

impl HatchTool {
    /// `loops` を、いまの模様で塗ったもの。
    fn filled(loops: Vec<Polyline>, ctx: &ToolCtx<'_>) -> Result<Hatch, String> {
        let fill = ctx.hatch.fill_now(ctx.px_len);
        Hatch::new(loops, fill).map_err(|e| super::offset::reason(&e))
    }

    /// 塗りを図面へ入れて、続ける。
    fn place(fills: Vec<Hatch>, ctx: &ToolCtx<'_>) -> StepOutcome {
        // ダブルクリックの 2 回目で、見分けのつかない塗りを重ねない。
        let fills = fills.into_iter().filter(|h| !is_drawn(h, ctx));
        let entities: Vec<_> = fills
            .map(|h| Entity::new(Geometry::Hatch(h), ctx.layer))
            .collect();
        if entities.is_empty() {
            return StepOutcome::Reject(ALREADY.to_owned());
        }
        StepOutcome::ApplyAndContinue(Box::new(AddEntities::many("HATCH", entities)))
    }

    fn fill_loops(loops: Vec<Polyline>, ctx: &ToolCtx<'_>) -> StepOutcome {
        match Self::filled(loops, ctx) {
            Ok(hatch) => Self::place(vec![hatch], ctx),
            Err(why) => StepOutcome::Reject(why),
        }
    }

    fn fill_region(at: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        match ctx.enclosed.find(at, ctx.doc) {
            Ok(region) => Self::fill_loops(region.loops().to_vec(), ctx),
            Err(why) => StepOutcome::Reject(why.to_string()),
        }
    }

    fn fill_shape(id: EntityId, ctx: &ToolCtx<'_>) -> StepOutcome {
        let shape = ctx.doc.entities().get(id);
        let Some(ring) = shape.and_then(|e| ring_of(&e.geom)) else {
            return StepOutcome::Reject(NOT_CLOSED.to_owned());
        };
        Self::fill_loops(vec![ring], ctx)
    }

    /// 始める前に選んであった図形を塗る。
    fn fill_selection(ctx: &ToolCtx<'_>) -> StepOutcome {
        let chosen = ctx.selection.iter();
        let shapes = chosen.filter_map(|id| ctx.doc.entities().get(id));
        let rings: Vec<_> = shapes.filter_map(|e| ring_of(&e.geom)).collect();
        // 面積の無いものは、塗れるものの邪魔をしない。
        let fills = nested(rings).into_iter();
        let fills: Vec<_> = fills.filter_map(|l| Self::filled(l, ctx).ok()).collect();
        if fills.is_empty() {
            return StepOutcome::ContinueAndTell(NO_CLOSED_IN_SELECTION.to_owned());
        }
        Self::place(fills, ctx)
    }
}

/// 同じ所が、もう同じ模様で塗ってあるか。
fn is_drawn(hatch: &Hatch, ctx: &ToolCtx<'_>) -> bool {
    let mut drawn = ctx.doc.entities().iter();
    drawn.any(|(_, e)| matches!(&e.geom, Geometry::Hatch(h) if h == hatch))
}

/// 塗れる閉じた図形なら、その輪。
fn ring_of(geom: &Geometry) -> Option<Polyline> {
    match geom {
        Geometry::Polyline(p) if p.closed && p.can_close() => Some(p.clone()),
        Geometry::Circle(c) => {
            let east = Vec2::new(c.radius, 0.0);
            let half = |p| PolyVertex::new(p, 1.0);
            let ends = vec![half(c.center + east), half(c.center - east)];
            Some(Polyline::with_bulges(ends, true))
        }
        _ => None,
    }
}

/// 輪を、いちばん外側のものごとにまとめる。中の輪は穴になる（偶奇）。
fn nested(mut rings: Vec<Polyline>) -> Vec<Vec<Polyline>> {
    let size = |l: &Polyline| l.area().abs();
    rings.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let mut groups: Vec<Vec<Polyline>> = Vec::new();
    for ring in rings {
        let is_around = |group: &&mut Vec<Polyline>| {
            let outer = &group[0];
            let mut corners = ring.points();
            outer.bbox().contains_aabb(&ring.bbox())
                && corners.all(|p| fill::is_inside(std::slice::from_ref(outer), p))
        };
        match groups.iter_mut().find(is_around) {
            Some(group) => group.push(ring),
            None => groups.push(vec![ring]),
        }
    }
    groups
}

impl Tool for HatchTool {
    fn name(&self) -> &'static str {
        "HATCH"
    }

    fn prompt(&self) -> String {
        if self.by_shape {
            "塗る図形をクリック [囲まれた所に戻る(S)] <Enter で終了>:".to_owned()
        } else {
            "塗る所の中をクリック [図形を選んで塗る(S)] <Enter で終了>:".to_owned()
        }
    }

    fn wants_entity(&self) -> bool {
        self.by_shape
    }

    /// 縁の図形は変えないので、ロックしてあっても塗れる。
    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Also
    }

    fn aims_at_region(&self) -> bool {
        !self.by_shape
    }

    fn uses_hatch_pattern(&self) -> bool {
        true
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        (!ctx.selection.is_empty()).then_some(StepInput::SelectionReady)
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(_) if self.by_shape => StepOutcome::Reject(NOT_CLOSED.to_owned()),
            StepInput::Point(at) => Self::fill_region(at, ctx),
            StepInput::Entity { id, .. } => Self::fill_shape(id, ctx),
            StepInput::SelectionReady => Self::fill_selection(ctx),
            StepInput::Word(w) if w == "S" => {
                self.by_shape = !self.by_shape;
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject(NOT_A_POINT.to_owned()),
            StepInput::Enter => StepOutcome::Finish,
        }
    }

    /// カーソルの所を、クリックした後の形で見せる。もう塗ってある所には出さない（塗れたことが分かるように）。
    fn preview(&self, _cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let loops = if self.by_shape {
            let pointed = ctx.pointed.and_then(|(id, _)| ctx.doc.entities().get(id));
            pointed.and_then(|e| ring_of(&e.geom)).map(|l| vec![l])
        } else {
            let region = ctx.enclosed.under_cursor();
            region.map(|region| region.loops().to_vec())
        };
        let hatch = loops.and_then(|loops| Self::filled(loops, ctx).ok());
        let hatch = hatch.filter(|h| !is_drawn(h, ctx));
        hatch.map(Geometry::Hatch).into_iter().collect()
    }
}
