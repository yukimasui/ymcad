//! 塗るコマンド（HATCH。Issue #127 段階 2、ADR-0062）。
//!
//! 囲まれた所の中をクリックするか、閉じた図形をクリックするたびに、塗りを 1 つ作る。模様・角度・間隔は
//! [`ToolCtx::hatch`] で受け取る（`Session` が覚え、作図領域の欄 `hatch_bar.rs` が書き換える）。

use cad_core::command::{AddEntities, Command, MacroCommand, ReplaceGeometries};
use cad_core::geom::fill;
use cad_core::geom::{Aabb, Hatch, Point2, Polyline};
use cad_core::{Entity, EntityId, Geometry};

use super::{LockedShapes, StepInput, StepOutcome, Tool, ToolCtx};
use crate::enclosed::{self, closed_ring};

mod place;

use place::{is_same_ring, Drawn, Place, Swap};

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
const LOCKED: &str = "ロックしたレイヤの塗りなので、差し替えられません";
const SWAPPED: &str = "塗りの模様を差し替えました";
const SWAPPED_KIND: &str =
    "塗りの模様を差し替えました（塗りつぶしと模様を重ねるなら、別のレイヤで塗ってください）";
const RESHAPED: &str = "前の塗りを、いまの形に合わせて差し替えました";
const LAID_OVER: &str = "別のレイヤの塗りに重ねました";
const NOT_A_POINT: &str =
    "塗る所の中をクリックしてください（角度と間隔は、作図領域の上の欄で変えられます）";

impl HatchTool {
    /// `loops` を、いまの模様で塗ったもの。
    fn filled(loops: Vec<Polyline>, ctx: &ToolCtx<'_>) -> Result<Hatch, String> {
        let fill = ctx.hatch.fill_now(ctx.px_len);
        Hatch::new(loops, fill).map_err(|e| super::offset::reason(&e))
    }

    /// 塗りを図面へ入れて、続ける。もう塗ってある所は、その塗りを差し替える。
    fn place(fills: Vec<Hatch>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let drawn = Drawn::new(ctx);
        let mut added = Vec::new();
        let mut swapped: Vec<(EntityId, Geometry)> = Vec::new();
        let mut why_not = ALREADY;
        let mut note = None;
        for hatch in fills {
            match drawn.place_of(&hatch, ctx) {
                Place::Empty => added.push(Entity::new(Geometry::Hatch(hatch), ctx.layer)),
                Place::Over => {
                    note = Some(LAID_OVER);
                    added.push(Entity::new(Geometry::Hatch(hatch), ctx.layer));
                }
                Place::Filled(id, after, swap) => {
                    if swapped.iter().all(|(known, _)| *known != id) {
                        note = Some(match swap {
                            Swap::Pattern => SWAPPED,
                            Swap::Kind => SWAPPED_KIND,
                            Swap::Shape => RESHAPED,
                        });
                        swapped.push((id, Geometry::Hatch(after)));
                    }
                }
                // ダブルクリックの 2 回目で、見分けのつかない塗りを重ねない。
                Place::Same => {}
                Place::Locked => why_not = LOCKED,
            }
        }
        let count = swapped.len();
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        if !swapped.is_empty() {
            commands.push(Box::new(ReplaceGeometries::new("HATCH", swapped)));
        }
        if !added.is_empty() {
            commands.push(Box::new(AddEntities::many("HATCH", added)));
        }
        if commands.is_empty() {
            return StepOutcome::Reject(why_not.to_owned());
        }
        let command = Box::new(MacroCommand::new("HATCH", commands));
        match note {
            None => StepOutcome::ApplyAndContinue(command),
            Some(note) if count < 2 => StepOutcome::ApplyContinueAndTell(command, note.to_owned()),
            Some(_) => {
                let note = format!("{count} 個の塗りを差し替えました");
                StepOutcome::ApplyContinueAndTell(command, note)
            }
        }
    }

    fn fill_loops(loops: Vec<Polyline>, ctx: &ToolCtx<'_>) -> StepOutcome {
        match Self::filled(loops, ctx) {
            Ok(hatch) => Self::place(vec![hatch], ctx),
            Err(why) => StepOutcome::Reject(why),
        }
    }

    /// いまクリックしたらできる塗り。
    fn aimed(&self, ctx: &ToolCtx<'_>) -> Option<Hatch> {
        let loops = if self.by_shape {
            let (id, _) = ctx.pointed?;
            vec![closed_ring(&ctx.doc.entities().get(id)?.geom)?]
        } else {
            ctx.enclosed.under_cursor()?.loops().to_vec()
        };
        Self::filled(loops, ctx).ok()
    }

    fn fill_region(at: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        match ctx.enclosed.find(at, ctx.doc) {
            Ok(region) => Self::fill_loops(region.loops().to_vec(), ctx),
            Err(why) => StepOutcome::Reject(enclosed::refusal(&why)),
        }
    }

    fn fill_shape(id: EntityId, ctx: &ToolCtx<'_>) -> StepOutcome {
        let shape = ctx.doc.entities().get(id);
        let Some(ring) = shape.and_then(|e| closed_ring(&e.geom)) else {
            return StepOutcome::Reject(NOT_CLOSED.to_owned());
        };
        Self::fill_loops(vec![ring], ctx)
    }

    /// 始める前に選んであった図形を塗る。
    fn fill_selection(ctx: &ToolCtx<'_>) -> StepOutcome {
        let chosen = ctx.selection.iter();
        let shapes = chosen.filter_map(|id| ctx.doc.entities().get(id));
        let rings: Vec<_> = shapes.filter_map(|e| closed_ring(&e.geom)).collect();
        // 面積の無いものは、塗れるものの邪魔をしない。
        let fills = nested(rings).into_iter();
        let fills: Vec<_> = fills.filter_map(|l| Self::filled(l, ctx).ok()).collect();
        if fills.is_empty() {
            return StepOutcome::ContinueAndTell(NO_CLOSED_IN_SELECTION.to_owned());
        }
        Self::place(fills, ctx)
    }
}

/// 輪を、いちばん外側のものごとにまとめる。中の輪は穴になる（偶奇）。
fn nested(rings: Vec<Polyline>) -> Vec<Vec<Polyline>> {
    // 比べるたびに計算すると、離れた図形を何千個も選んだときに止まって見える。
    let sized = rings.into_iter().map(|l| (l.area().abs(), l.bbox(), l));
    let mut sized: Vec<_> = sized.collect();
    sized.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut groups: Vec<(Aabb, Vec<Polyline>)> = Vec::new();
    // 二重に描かれた図形は 1 つとみなす。穴に数えると、打ち消し合って塗れない。
    let mut kept: Vec<(Polyline, Aabb)> = Vec::new();
    for (_, bounds, ring) in sized {
        if kept
            .iter()
            .any(|(l, b)| is_same_ring((l, *b), (&ring, bounds)))
        {
            continue;
        }
        kept.push((ring.clone(), bounds));
        let is_around = |(outside, group): &&mut (Aabb, Vec<Polyline>)| {
            let mut corners = ring.points();
            outside.contains_aabb(&bounds)
                && corners.all(|p| fill::is_inside(std::slice::from_ref(&group[0]), p))
        };
        match groups.iter_mut().find(is_around) {
            Some((_, group)) => group.push(ring),
            None => groups.push((bounds, vec![ring])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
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

    fn region_asked(&self) -> Option<&'static str> {
        (!self.by_shape).then_some("塗る所")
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

    /// カーソルの所を、クリックした後の形で見せる。変わらない所には出さない（塗れたことが分かるように）。
    fn preview(&self, _cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let hatch = self.aimed(ctx).and_then(|hatch| {
            let place = Drawn::new(ctx).place_of(&hatch, ctx);
            match place {
                Place::Empty | Place::Over => Some(hatch),
                Place::Filled(_, after, _) => Some(after),
                Place::Same | Place::Locked => None,
            }
        });
        hatch.map(Geometry::Hatch).into_iter().collect()
    }

    fn replaced(&self, ctx: &ToolCtx<'_>) -> Option<EntityId> {
        match Drawn::new(ctx).place_of(&self.aimed(ctx)?, ctx) {
            Place::Filled(id, ..) => Some(id),
            _ => None,
        }
    }
}
