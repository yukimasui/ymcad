//! 図形を平行にずらした複写を作る（OFFSET。Issue #122、ADR-0061）。

use std::cell::RefCell;

use cad_core::command::OffsetEntities;
use cad_core::geom::offset::{
    can_offset, distance_through, offset, workload, MAX_DISTANCE, TOO_FAR,
};
use cad_core::geom::trim::NO_CROSSING;
use cad_core::geom::{OffsetCorner, Point2, Side};
use cad_core::{CadError, EntityId, Geometry};

use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::dimension::{DimKind, NEEDS_CURSOR};
use crate::properties::fmt_short;

/// 図形を選ぶ → 置く側を指す、を繰り返す。
///
/// 距離は前の回のものを使う（[`ToolSettings::offset_distance`]）。まだ無い最初の 1 回だけは、
/// カーソルを通る距離にして、それを覚える。
#[derive(Debug, Default, Clone)]
pub struct OffsetTool {
    /// 元の図形。空なら、選ぶのを待っている。
    sources: Vec<EntityId>,
    /// 覚えている距離ではなく、指した点を通るようにする（`T`）。
    through: bool,
    /// 置いた図形を次の元にして続ける（`M`）。
    repeat: bool,
    /// 続けて置くときの、元の図形ごとの側。
    ///
    /// 置いた線はカーソルより先へ出ることがあるので、カーソルのある側で決め直すと戻ってしまう。
    sides: Vec<Side>,
}

/// これから置くもの。
struct Plan {
    distance: f64,
    sources: Vec<(EntityId, Side)>,
    /// 元の図形ごとの、ずらした形。
    made: Vec<Vec<Geometry>>,
    /// この距離では形が残らず、置かない元の図形。
    left: Vec<EntityId>,
}

/// 元の図形ごとの、ずらした形。形が残らないものは空。
#[derive(Debug, Clone, Default)]
struct Made {
    shapes: Vec<Vec<Geometry>>,
    /// 最初に形が残らなかったものの理由。
    why: Option<String>,
}

impl Plan {
    /// 置かないものがあれば、その数。
    fn left_note(&self) -> Option<String> {
        let left = self.left.len();
        let all = left + self.sources.len();
        (left > 0).then(|| format!("{all} 個のうち {left} 個は、この距離では形が残りません"))
    }
}

/// 最後に求めた形。カーソルが動いても、距離と側が同じなら結果は変わらない。
#[derive(Debug, Default)]
pub struct OffsetCache {
    last: RefCell<Option<Cached>>,
    /// 計算した回数。
    #[cfg(test)]
    pub(crate) runs: std::cell::Cell<u32>,
}

#[derive(Debug)]
struct Cached {
    sources: Vec<(Geometry, Side)>,
    distance: f64,
    corner: OffsetCorner,
    made: Made,
}

impl OffsetCache {
    fn get(&self, sources: &[(&Geometry, Side)], distance: f64, corner: OffsetCorner) -> Made {
        let mut last = self.last.borrow_mut();
        let is_same = |c: &&mut Cached| {
            c.distance.to_bits() == distance.to_bits()
                && c.corner == corner
                && c.sources.len() == sources.len()
                && c.sources
                    .iter()
                    .zip(sources)
                    .all(|((g, s), (geom, side))| s == side && g == *geom)
        };
        if let Some(c) = last.as_mut().filter(is_same) {
            return c.made.clone();
        }
        #[cfg(test)]
        self.runs.set(self.runs.get() + 1);
        let mut made = Made::default();
        for (g, side) in sources {
            let shapes = offset(g, distance, *side, corner).unwrap_or_else(|e| {
                made.why.get_or_insert_with(|| reason(&e));
                Vec::new()
            });
            made.shapes.push(shapes);
        }
        *last = Some(Cached {
            sources: sources.iter().map(|(g, s)| ((*g).clone(), *s)).collect(),
            distance,
            corner,
            made: made.clone(),
        });
        made
    }
}

/// 断る理由。「編集できません:」などの前置きは、カーソルのそばに出すには長いので付けない。
///
/// TRIM で切れない線は、消す手を足す。コマンドの途中では `E` を受け付けないので、先に終える所から書く。
pub(crate) fn reason(e: &CadError) -> String {
    match e {
        CadError::NotEditable(why) if *e == NO_CROSSING => {
            format!("{why}（丸ごと消すなら Enter で終えてから E）")
        }
        CadError::DegenerateGeometry(why) | CadError::NotEditable(why) => (*why).to_owned(),
        other => other.to_string(),
    }
}

impl OffsetTool {
    /// 図形を選ぶのを待っているか。
    fn is_picking(&self) -> bool {
        self.sources.is_empty()
    }

    /// カーソルを通る距離にするか。
    fn passes_cursor(&self, settings: &ToolSettings) -> bool {
        self.through || settings.offset_distance <= 0.0
    }

    /// 元の図形。
    fn shapes<'a>(&self, ctx: &ToolCtx<'a>) -> Vec<&'a Geometry> {
        self.sources
            .iter()
            .filter_map(|id| Some(&ctx.doc.entities().get(*id)?.geom))
            .collect()
    }

    /// 使う距離。`typed` は打った距離。カーソルを通る距離がまだ決まらなければ `None`。
    fn distance(
        &self,
        typed: Option<f64>,
        cursor: Option<Point2>,
        ctx: &ToolCtx<'_>,
    ) -> Option<f64> {
        if typed.is_some() || !self.passes_cursor(&ctx.settings) {
            return Some(typed.unwrap_or(ctx.settings.offset_distance));
        }
        // 元の図形がいくつもあるときは、カーソルにいちばん近いものが通る。
        let through = |g| distance_through(g, cursor?, ctx.settings.offset_corner);
        self.shapes(ctx)
            .into_iter()
            .filter_map(through)
            .min_by(f64::total_cmp)
    }

    /// カーソルを通る形にするのに、カーソルが元の図形に近すぎるか。
    ///
    /// 図形を選ぶクリックがダブルクリックになると、2 回目がここへ来る。通すと、元の線と重なって見える複写が
    /// できて、その距離も覚えてしまう。
    fn is_too_close(&self, typed: Option<f64>, cursor: Point2, ctx: &ToolCtx<'_>) -> bool {
        let near = |d: f64| d <= MIN_REACH_PX * ctx.px_len;
        !self.is_picking()
            && typed.is_none()
            && self.passes_cursor(&ctx.settings)
            && self.distance(None, Some(cursor), ctx).is_none_or(near)
    }

    /// カーソルが `cursor` のときに置くもの。置けなければ、その理由。
    fn plan(
        &self,
        typed: Option<f64>,
        cursor: Option<Point2>,
        ctx: &ToolCtx<'_>,
    ) -> Result<Plan, String> {
        let shapes = self.shapes(ctx);
        let fixed = !self.sides.is_empty() && !self.passes_cursor(&ctx.settings);
        let sides: Vec<Side> = if fixed {
            self.sides.clone()
        } else {
            let p =
                cursor.ok_or_else(|| format!("{NEEDS_CURSOR}に置いて、置く側を決めてください"))?;
            shapes
                .iter()
                .map(|g| Side::toward(g, p))
                .collect::<Option<_>>()
                .ok_or("カーソルが元の図形の上にあり、置く側が決まりません")?
        };
        let distance = self
            .distance(typed, cursor, ctx)
            .ok_or("距離が決まりません")?;
        if distance > MAX_DISTANCE {
            return Err(TOO_FAR.to_owned());
        }
        let work: f64 = shapes.iter().map(|g| workload(g, distance)).sum();
        if work > MAX_WORK {
            return Err(TOO_HEAVY.to_owned());
        }
        let sided: Vec<(&Geometry, Side)> = shapes.into_iter().zip(sides.iter().copied()).collect();
        let made = ctx
            .offsets
            .get(&sided, distance, ctx.settings.offset_corner);
        let mut plan = Plan {
            distance,
            sources: Vec::new(),
            made: Vec::new(),
            left: Vec::new(),
        };
        for ((id, side), shapes) in self.sources.iter().zip(sides).zip(made.shapes) {
            if shapes.is_empty() {
                plan.left.push(*id);
            } else {
                plan.sources.push((*id, side));
                plan.made.push(shapes);
            }
        }
        match made.why {
            Some(why) if plan.sources.is_empty() => Err(match plan.left.len() {
                1 => why,
                n => format!("選んだ {n} 個とも、この距離では形が残りません"),
            }),
            _ => Ok(plan),
        }
    }

    /// 置いて、次の図形を待つ（`M` なら、置いた図形を次の元にする）。
    fn place(
        &mut self,
        typed: Option<f64>,
        cursor: Option<Point2>,
        ctx: &ToolCtx<'_>,
    ) -> StepOutcome {
        let plan = match self.plan(typed, cursor, ctx) {
            Ok(plan) => plan,
            Err(why) => return StepOutcome::Reject(why),
        };
        let mut settings = ctx.settings;
        if typed.is_some() || (!self.through && settings.offset_distance <= 0.0) {
            settings.offset_distance = plan.distance;
        }
        self.sides = plan
            .sources
            .iter()
            .zip(&plan.made)
            .flat_map(|((_, side), made)| made.iter().map(|_| *side))
            .collect();
        // 次の元は、置けた後に `placed` で受け取る。
        self.sources.clear();
        let corner = settings.offset_corner;
        let note = plan.left_note();
        let cmd = OffsetEntities::new("OFFSET", plan.sources, plan.distance, corner);
        match note {
            None => StepOutcome::ApplyAndRemember(Box::new(cmd), settings),
            Some(note) => {
                // 続けて置いている途中（`M`）の元は、選んだ図形ではない。
                let was_selected = plan.left.iter().all(|id| ctx.selection.contains(*id));
                let (left, more) = if was_selected {
                    (plan.left, "（選んだままです）")
                } else {
                    (Vec::new(), "")
                };
                StepOutcome::ApplyRememberAndLeave {
                    command: Box::new(cmd),
                    settings,
                    left,
                    note: note + more,
                }
            }
        }
    }

    fn option(&mut self, word: &str, ctx: &ToolCtx<'_>) -> StepOutcome {
        match word {
            "T" => {
                self.through = !self.through;
                StepOutcome::Continue
            }
            "M" => {
                self.repeat = !self.repeat;
                if !self.sides.is_empty() {
                    // 続けて置いている途中でやめたら、次の図形を選ぶ段階へ戻る。
                    self.sources.clear();
                    self.sides.clear();
                }
                StepOutcome::Continue
            }
            "G" => {
                let mut settings = ctx.settings;
                settings.offset_corner = match settings.offset_corner {
                    OffsetCorner::Sharp => OffsetCorner::Round,
                    OffsetCorner::Round => OffsetCorner::Sharp,
                };
                StepOutcome::Setting(settings)
            }
            other => StepOutcome::Reject(format!("不明なオプションです: {other}")),
        }
    }

    /// 先に選んであった図形を元にする。
    fn take_selection(&mut self, ctx: &ToolCtx<'_>) -> StepOutcome {
        let mut refused = 0;
        let mut why = None;
        for id in ctx.selection.iter() {
            let Some(e) = ctx.doc.entities().get(id) else {
                continue;
            };
            match can_offset(&e.geom) {
                Ok(()) => self.sources.push(id),
                Err(e) => {
                    refused += 1;
                    why.get_or_insert(reason(&e));
                }
            }
        }
        match why {
            Some(why) if self.sources.is_empty() => StepOutcome::Reject(why),
            Some(why) => StepOutcome::ContinueAndTell(format!(
                "選んだ図形のうち {refused} 個は使いません。{why}"
            )),
            None => StepOutcome::Continue,
        }
    }
}

/// 1 回で求める手間（[`workload`]）の上限。リリースビルドで 1 秒ほど。
///
/// 仮の形は画面を描く間に求めるので、これより長いと、固まったように見える。区間が 1000 個までの線 1 本なら、
/// どんな距離でも超えない。頂点が 1 万個の線も、間隔に近い距離なら超えない。
const MAX_WORK: f64 = 1.1e6;

const TOO_HEAVY: &str =
    "頂点が多く、この距離では計算に時間がかかりすぎます。距離を小さくするか、線を分けてください";

/// カーソルを通る形にするとき、元の図形から離れていなければならない長さ [px]。
const MIN_REACH_PX: f64 = 5.0;

const TOO_CLOSE: &str = "元の線に近すぎます。置く側へカーソルを動かしてください";

const BAD_DISTANCE: &str = "距離は 0 より大きい値を指定してください";

impl Tool for OffsetTool {
    fn name(&self) -> &'static str {
        "OFFSET"
    }

    fn enter_needs_cursor(&self) -> bool {
        self.repeat && !self.is_picking()
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let on = |on: bool| if on { "オン" } else { "オフ" };
        let (t, m) = (on(self.through), on(self.repeat));
        let g = match settings.offset_corner {
            OffsetCorner::Sharp => "尖らせる",
            OffsetCorner::Round => "丸める",
        };
        if self.is_picking() {
            return format!(
                "オフセットする図形をクリック [通過点(T)={t}/続けて(M)={m}/角(G)={g}] <Enter で終了>:"
            );
        }
        let d = fmt_short(settings.offset_distance);
        match (self.through, settings.offset_distance > 0.0, self.repeat) {
            (true, _, false) => {
                format!("通過点を指定 [通過点(T)={t}/続けて(M)={m}/角(G)={g}]:")
            }
            (true, _, true) => {
                format!("通過点を指定 [通過点(T)={t}/続けて(M)={m}/角(G)={g}] <Enter で 1 本置く>:")
            }
            (false, false, false) => {
                format!("通過点か距離を指定 [通過点(T)={t}/続けて(M)={m}/角(G)={g}]:")
            }
            (false, false, true) => {
                format!("通過点か距離を指定 [通過点(T)={t}/続けて(M)={m}/角(G)={g}] <Enter で 1 本置く>:")
            }
            (false, true, false) => {
                format!("置く側を指定（距離 {d}） [通過点(T)={t}/続けて(M)={m}/角(G)={g}]:")
            }
            (false, true, true) => {
                format!("置く側を指定（距離 {d}） [通過点(T)={t}/続けて(M)={m}/角(G)={g}] <Enter で 1 本置く>:")
            }
        }
    }

    fn wants_entity(&self) -> bool {
        self.is_picking()
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        (!ctx.selection.is_empty()).then_some(StepInput::SelectionReady)
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.sources.clone()
    }

    fn takes_distance(&self) -> bool {
        true
    }

    fn dimension_kind(&self) -> DimKind {
        DimKind::Distance
    }

    fn click_refusal(&self, p: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        self.is_too_close(ctx.typed, p, ctx)
            .then(|| TOO_CLOSE.to_owned())
    }

    fn takes_side(&self, settings: &ToolSettings, typed: Option<f64>) -> bool {
        !self.is_picking() && (typed.is_some() || !self.passes_cursor(settings))
    }

    fn click_confirms_typed(&self) -> bool {
        !self.is_picking()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Word(w) => self.option(&w, ctx),
            StepInput::Number(d) if !d.is_finite() || d <= 0.0 => {
                StepOutcome::Reject(BAD_DISTANCE.to_owned())
            }
            StepInput::Number(d) if d > MAX_DISTANCE => StepOutcome::Reject(TOO_FAR.to_owned()),
            StepInput::SelectionReady => self.take_selection(ctx),

            // ---- 図形を選ぶ ----
            StepInput::Entity { id, .. } => {
                let Some(e) = ctx.doc.entities().get(id) else {
                    return StepOutcome::Reject("図形が見つかりません".to_owned());
                };
                if let Err(e) = can_offset(&e.geom) {
                    return StepOutcome::Reject(reason(&e));
                }
                self.sources = vec![id];
                self.sides.clear();
                StepOutcome::Continue
            }
            // 図形より先に距離を打つ（AutoCAD の順）。
            StepInput::Number(d) if self.is_picking() => {
                self.through = false;
                let mut settings = ctx.settings;
                settings.offset_distance = d;
                StepOutcome::Setting(settings)
            }
            StepInput::Point(_) if self.is_picking() => {
                StepOutcome::Reject("図形の上をクリックしてください".to_owned())
            }

            // ---- 置く側を指す ----
            StepInput::Number(d) => self.place(Some(d), ctx.cursor, ctx),
            StepInput::Point(p) => self.place(ctx.typed, Some(p), ctx),
            StepInput::Enter if self.repeat && !self.is_picking() => {
                match ctx.cursor.and_then(|c| self.click_refusal(c, ctx)) {
                    Some(why) => StepOutcome::Reject(why),
                    None => self.place(ctx.typed, ctx.cursor, ctx),
                }
            }
            StepInput::Enter => StepOutcome::Finish,
        }
    }

    fn placed(&mut self, new: &[EntityId]) {
        if self.repeat {
            self.sources = new.to_vec();
        } else {
            self.sides.clear();
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        if self.is_picking() || self.is_too_close(ctx.typed, cursor, ctx) {
            return Vec::new();
        }
        self.plan(ctx.typed, Some(cursor), ctx)
            .map(|plan| plan.made.into_iter().flatten().collect())
            .unwrap_or_default()
    }

    /// 何も見えないときの理由。置かないものがあれば、その数。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        if self.is_picking() {
            return None;
        }
        self.click_refusal(cursor, ctx)
            .or_else(|| match self.plan(ctx.typed, Some(cursor), ctx) {
                Ok(plan) => plan.left_note(),
                Err(why) => Some(why),
            })
    }

    fn distance_now(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<f64> {
        self.distance(ctx.typed, cursor, ctx)
    }

    /// 形は、距離と側が決まるまで無い。相手にできない図形だけ、理由を出す。
    fn entity_preview(
        &self,
        id: EntityId,
        _at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let entity = ctx.tool.doc.entities().get(id);
        entity.map_or(Ok(()), |e| can_offset(&e.geom).map_err(|e| reason(&e)))?;
        Ok(None)
    }
}
