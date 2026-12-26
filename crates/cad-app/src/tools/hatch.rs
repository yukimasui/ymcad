//! 塗るコマンド（HATCH。Issue #127 段階 2、ADR-0062）。
//!
//! 囲まれた所の中をクリックするか、閉じた図形をクリックするたびに、塗りを 1 つ作る。模様・角度・間隔は
//! [`ToolCtx::hatch`] で受け取る（`Session` が覚え、作図領域の欄 `hatch_bar.rs` が書き換える）。

use cad_core::command::{AddEntities, Command, MacroCommand, ReplaceGeometries};
use cad_core::geom::fill;
use cad_core::geom::tolerance::{eq_len, CURVE_FIT_RATIO, EPS_LEN};
use cad_core::geom::{Aabb, Hatch, Point2, PolyVertex, Polyline, Vec2};
use cad_core::{Entity, EntityId, Geometry};

use super::{LockedShapes, StepInput, StepOutcome, Tool, ToolCtx};
use crate::enclosed;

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
const LOCKED: &str = "ロックしたレイヤの塗りなので、模様を差し替えられません";
const SWAPPED: &str = "塗りの模様を差し替えました";
const NOT_A_POINT: &str =
    "塗る所の中をクリックしてください（角度と間隔は、作図領域の上の欄で変えられます）";

impl HatchTool {
    /// `loops` を、いまの模様で塗ったもの。
    fn filled(loops: Vec<Polyline>, ctx: &ToolCtx<'_>) -> Result<Hatch, String> {
        let fill = ctx.hatch.fill_now(ctx.px_len);
        Hatch::new(loops, fill).map_err(|e| super::offset::reason(&e))
    }

    /// 塗りを図面へ入れて、続ける。もう塗ってある所は、その塗りの模様を差し替える。
    fn place(fills: Vec<Hatch>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let mut added = Vec::new();
        let mut swapped: Vec<(EntityId, Geometry)> = Vec::new();
        let mut why_not = ALREADY;
        for hatch in fills {
            match Place::of(&hatch, ctx) {
                Place::Empty => added.push(Entity::new(Geometry::Hatch(hatch), ctx.layer)),
                Place::Filled(id, old) => {
                    let loops = old.loops.clone();
                    let fill = hatch.fill;
                    if swapped.iter().all(|(known, _)| *known != id) {
                        swapped.push((id, Geometry::Hatch(Hatch { loops, fill })));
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
        match count {
            0 => StepOutcome::ApplyAndContinue(command),
            1 => StepOutcome::ApplyContinueAndTell(command, SWAPPED.to_owned()),
            n => StepOutcome::ApplyContinueAndTell(command, format!("{n} 個の{SWAPPED}")),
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
            vec![ring_of(&ctx.doc.entities().get(id)?.geom)?]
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

/// 塗ろうとしている所の、いまの様子。
enum Place<'a> {
    /// まだ塗っていない。
    Empty,
    /// 別の模様で塗ってある。
    Filled(EntityId, &'a Hatch),
    /// もう同じ模様で塗ってある。
    Same,
    /// 別の模様で塗ってあるが、ロックしたレイヤにある。
    Locked,
}

impl<'a> Place<'a> {
    /// 見えない塗りと、コンポーネントの編集中はその中身でない塗りは、数えない。
    fn of(hatch: &Hatch, ctx: &ToolCtx<'a>) -> Self {
        let bounds = hatch.bbox();
        let near = bounds.expanded(EPS_LEN);
        let layers = ctx.doc.layers();
        let mut place = Self::Empty;
        for (id, e) in ctx.doc.entities().iter() {
            let Geometry::Hatch(drawn) = &e.geom else {
                continue;
            };
            // 塗りが何千あっても軽いように、頂点 1 つで分かるものを先に外す。
            let first = drawn.loops.first().and_then(|l| l.points().next());
            if !first.is_some_and(|p| near.contains(p))
                || !layers.is_entity_visible(e)
                || ctx.editing.is_some_and(|session| !session.contains(id))
                || !is_same_place(drawn, hatch, bounds)
            {
                continue;
            }
            if drawn.fill == hatch.fill {
                return Self::Same;
            }
            // 重なっていたら、上に見えているもの。
            place = if layers.is_entity_editable(e) {
                Self::Filled(id, drawn)
            } else {
                Self::Locked
            };
        }
        place
    }
}

/// 2 つの塗りが、同じ所か。`bounds` は `b` の範囲。
///
/// 輪は比べない。囲まれた所の輪は、どこから入ったかで、始まりの点・島の順・区間の切れ目が変わる。
fn is_same_place(a: &Hatch, b: &Hatch, bounds: Aabb) -> bool {
    let other = a.bbox();
    let is_near = |p: Point2, q: Point2| eq_len(p.x, q.x) && eq_len(p.y, q.y);
    if !is_near(other.min, bounds.min)
        || !is_near(other.max, bounds.max)
        || !eq_len(a.perimeter(), b.perimeter())
    {
        return false;
    }
    let (Some(x), Some(y)) = (a.area(), b.area()) else {
        // 複雑すぎて面積の分からない輪。
        return a == b;
    };
    // 円弧が交わると、面積は 100 万分の 1 ほどずれる（`fill::area`）。
    (x - y).abs() <= CURVE_FIT_RATIO * x.max(y)
        // 対角線で分けた 2 つの三角形は、範囲も周の長さも面積も同じ。
        && point_inside(b, bounds).is_none_or(|p| a.is_inside(p))
}

/// 塗りの中の点。縁から遠いように、いちばん大きい三角形の真ん中を取る。
fn point_inside(hatch: &Hatch, bounds: Aabb) -> Option<Point2> {
    let triangles = hatch.triangles(bounds.size().len() * CURVE_FIT_RATIO)?;
    let size = |[a, b, c]: &[Point2; 3]| (*b - *a).cross(*c - *a).abs();
    let largest = triangles
        .into_iter()
        .max_by(|s, t| size(s).total_cmp(&size(t)));
    largest.map(|[a, b, c]| a.lerp(b, 0.5).lerp(c, 1.0 / 3.0))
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
fn nested(rings: Vec<Polyline>) -> Vec<Vec<Polyline>> {
    // 比べるたびに計算すると、離れた図形を何千個も選んだときに止まって見える。
    let sized = rings.into_iter().map(|l| (l.area().abs(), l.bbox(), l));
    let mut sized: Vec<_> = sized.collect();
    sized.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut groups: Vec<(Aabb, Vec<Polyline>)> = Vec::new();
    for (_, bounds, ring) in sized {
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

    /// カーソルの所を、クリックした後の形で見せる。変わらない所には出さない（塗れたことが分かるように）。
    fn preview(&self, _cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let hatch = self.aimed(ctx);
        let hatch = hatch.filter(|h| matches!(Place::of(h, ctx), Place::Empty | Place::Filled(..)));
        hatch.map(Geometry::Hatch).into_iter().collect()
    }

    fn replaced(&self, ctx: &ToolCtx<'_>) -> Option<EntityId> {
        match Place::of(&self.aimed(ctx)?, ctx) {
            Place::Filled(id, _) => Some(id),
            _ => None,
        }
    }
}
