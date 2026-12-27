//! 編集コマンドとビュー操作コマンド。

use cad_core::command::{
    ArrayEntities, CopyEntities, CornerEntities, CornerKind, CornerTarget, CreateGroup, CutEdges,
    DeleteEntities, ExplodeEntities, ExtendEntities, MacroCommand, MirrorCopyEntities,
    MirrorEntities, MoveEntities, Picked, RotateCopyEntities, RotateEntities, ScaleCopyEntities,
    ScaleEntities, StretchEntities, TrimEntities, Ungroup,
};
use cad_core::geom::corner::{can_corner, picked_part, CornerChange};
use cad_core::geom::tolerance::{is_zero_len, wrap_signed};
use cad_core::geom::trim::{extend, trim};
use cad_core::geom::{Aabb, Line, Point2, Vec2};
use cad_core::{CadError, Command, Document, EntityId, Geometry};

use crate::cmdline::coord;
use crate::editing::EditSession;
use crate::properties::{fmt_compact, fmt_short};
use crate::selection;

use super::array::{all_outer, ghosts, spacing};
use super::draw::check_range;
use super::offset::reason;
use super::reference::{Measure, Reference, Referred};
use super::row::{Row, RowPlan};
use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};

/// 選択したオブジェクトを削除する。
#[derive(Debug, Default, Clone)]
pub struct EraseTool;

impl Tool for EraseTool {
    fn name(&self) -> &'static str {
        "ERASE"
    }

    fn prompt(&self) -> String {
        "オブジェクトを選択 (Enter で削除):".to_owned()
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                let kept = selection::kept_note(ctx.doc, ctx.selection);
                let count = targets.len();
                let delete = Box::new(DeleteEntities::new("ERASE", targets));
                if kept.is_empty() {
                    StepOutcome::Apply(delete)
                } else {
                    let note = format!("{count} 個のオブジェクトを消しました{kept}");
                    StepOutcome::ApplyAndTell(delete, note)
                }
            }
            _ => StepOutcome::Reject("Enter で削除を実行してください".to_owned()),
        }
    }
}

/// 選択したオブジェクトを平行移動する。
#[derive(Debug, Default, Clone)]
pub struct MoveTool {
    base: Option<Point2>,
}

impl Tool for MoveTool {
    fn name(&self) -> &'static str {
        "MOVE"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else {
            "目的点を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                StepOutcome::Apply(Box::new(MoveEntities::new("MOVE", targets, p - base)))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn moves_selection_by(&self, cursor: Point2) -> Option<Vec2> {
        Some(cursor - self.base?)
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        translated_selection(self.base, cursor, ctx)
    }
}

/// 選択したオブジェクトを複写する。目的点を指定するたびに複写し、続けて入力できる。
#[derive(Debug, Default, Clone)]
pub struct CopyTool {
    base: Option<Point2>,
    copies: usize,
    /// 等間隔に並べる途中（`A`）。
    row: Option<Row>,
}

impl CopyTool {
    /// 等間隔に並べて、続ける。
    fn put_row(&mut self, plan: &RowPlan, ctx: &ToolCtx<'_>) -> StepOutcome {
        let sources = ctx.selection.to_vec();
        if sources.is_empty() {
            return StepOutcome::Finish;
        }
        if let Some(why) = plan.refusal(ctx) {
            return StepOutcome::Reject(why);
        }
        let mut settings = ctx.settings;
        settings.array.in_a_row = plan.count;
        let places = plan.places();
        self.copies += places.len();
        self.row = None;
        let cmd = ArrayEntities::new("COPY", sources, places);
        StepOutcome::ApplyAndRemember(Box::new(cmd), settings)
    }

    /// 等間隔に並べる途中の入力。
    fn step_row(
        &mut self,
        mut row: Row,
        base: Point2,
        input: StepInput,
        ctx: &ToolCtx<'_>,
    ) -> StepOutcome {
        let plan = match input {
            StepInput::Word(w) if w == "F" => {
                row.turn_over();
                self.row = Some(row);
                return StepOutcome::Continue;
            }
            StepInput::Word(w) => return StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Point(p) if !row.is_counting() => {
                if let Err(why) = row.place(spacing(base, p, ctx)) {
                    return StepOutcome::Reject(why);
                }
                self.row = Some(row);
                return StepOutcome::Continue;
            }
            StepInput::Point(p) => row.plan(None, base, Some(p)),
            StepInput::Number(n) if row.is_counting() => row.plan(Some(n), base, None),
            StepInput::Enter => Ok(row.again(&ctx.settings)),
            StepInput::Number(_) | StepInput::Entity { .. } | StepInput::SelectionReady => {
                return StepOutcome::Reject("点を指定してください".to_owned());
            }
        };
        match plan {
            Ok(Some(plan)) => self.put_row(&plan, ctx),
            Ok(None) => StepOutcome::Finish,
            Err(why) => StepOutcome::Reject(why),
        }
    }
}

impl Tool for CopyTool {
    fn name(&self) -> &'static str {
        "COPY"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else if self.copies == 0 {
            // まだ 1 つも置いていないので、`Enter` で終えると何もしないのと同じになる。
            "目的点を指定 [等間隔に並べる(A)]:".to_owned()
        } else {
            let n = self.copies;
            format!("目的点を指定 [等間隔に並べる(A)] <Enter で終了> (複写 {n} 個):")
        }
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        match &self.row {
            Some(row) => row.prompt_with(settings),
            None => self.prompt(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
            .filter(|_| !self.row.is_some_and(|row| row.is_counting()))
    }

    /// 個数を決める段階のカーソルは、いちばん近い個数を選ぶだけなので、水平・垂直に寄せない（ARRAY と同じ）。
    fn tracking_base(&self) -> Option<Point2> {
        self.dimension_base()
    }

    fn click_confirms_typed(&self) -> bool {
        self.row.is_some_and(|row| row.is_counting())
    }

    fn asks_option(&self) -> bool {
        self.row.is_some()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let (Some(row), Some(base)) = (self.row, self.base) {
            return self.step_row(row, base, input, ctx);
        }
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let sources = ctx.selection.to_vec();
                if sources.is_empty() {
                    return StepOutcome::Finish;
                }
                self.copies += 1;
                // 基点は保持したまま、続けて複数回コピーできるようにする。
                StepOutcome::ApplyAndContinue(Box::new(CopyEntities::new(
                    "COPY",
                    sources,
                    p - base,
                )))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) if w == "A" && self.base.is_some() => {
                self.row = Some(Row::default());
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn moves_selection_by(&self, cursor: Point2) -> Option<Vec2> {
        Some(cursor - self.base.filter(|_| self.row.is_none())?)
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        if let (Some(row), Some(base)) = (self.row.filter(Row::is_counting), self.base) {
            let plan = row.plan(ctx.typed, base, Some(cursor)).ok().flatten();
            let plan = plan.filter(|plan| plan.refusal(ctx).is_none());
            return plan.map_or_else(Vec::new, |plan| ghosts(&all_outer(plan.places()), ctx));
        }
        let cursor = match (self.row, self.base) {
            (Some(_), Some(base)) => base + spacing(base, cursor, ctx),
            _ => cursor,
        };
        translated_selection(self.base, cursor, ctx)
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        self.row?.readout(self.base?, cursor, ctx)
    }
}

/// 選択中の図形を `base` → `cursor` の分だけずらしたラバーバンドを返す。
fn translated_selection(base: Option<Point2>, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
    let Some(base) = base else {
        return Vec::new();
    };
    let delta = cursor - base;
    ctx.selection
        .iter()
        .filter_map(|id| ctx.doc.entities().get(id))
        .map(|e| e.geom.translated(delta))
        .collect()
}

/// 図形 `id` を伸ばすときの範囲。交差窓で選んだものは窓、個別に選んだものは空（丸ごと動く）。
fn regions_of<'a>(id: EntityId, ctx: &ToolCtx<'a>) -> &'a [Aabb] {
    if ctx.crossed.contains(id) {
        ctx.crossing_rects
    } else {
        &[]
    }
}

/// 選択中の図形を `delta` だけ伸ばした形。
fn stretched_selection<'a>(
    delta: Vec2,
    ctx: &'a ToolCtx<'_>,
) -> impl Iterator<Item = (&'a Geometry, Geometry)> {
    ctx.selection.iter().filter_map(move |id| {
        let geom = &ctx.doc.entities().get(id)?.geom;
        Some((geom, geom.stretched(regions_of(id, ctx), delta)))
    })
}

/// 囲んだ窓の中に、動かせる点が無いときの断り。
const NOTHING_TO_STRETCH: &str = "囲んだ窓の中に、伸ばす端（頂点）が入っていません。\
                                  伸ばしたい端を右から左へ囲み足して、もう一度 S を打ってください";

/// 選択のどの図形も、動く点を持たないか。
fn stretches_nothing(ctx: &ToolCtx<'_>) -> bool {
    // 動く点があるかだけを知りたいので、動かす量は 0 でなければ何でもよい。
    let mut stretched = stretched_selection(Vec2::new(1.0, 1.0), ctx);
    stretched.all(|(before, after)| *before == after)
}

/// 選択したオブジェクトのうち、交差範囲に入っている定義点だけを移動する。
///
/// AutoCAD の STRETCH。範囲の外にある点は動かないので、
/// 図形の形そのものが変わる（線分が伸びる、矩形が変形する）。
///
/// 範囲は「選択のときに使われた交差窓」。クリックや窓選択だけで選んだ場合は
/// 範囲が無いので、MOVE と同じく丸ごと移動になる。これは AutoCAD と同じ挙動。
///
/// 窓の中に動かせる点が 1 つも無ければ、基点を聞く前に断る（Issue #139）。2 点を指定させてから
/// 何も起きないと、故障に見える。
#[derive(Debug, Default, Clone)]
pub struct StretchTool {
    base: Option<Point2>,
}

impl Tool for StretchTool {
    fn name(&self) -> &'static str {
        "STRETCH"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else {
            "目的点を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady if stretches_nothing(ctx) => {
                StepOutcome::Abort(NOTHING_TO_STRETCH.to_owned())
            }
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                let (crossed, whole): (Vec<_>, Vec<_>) = targets
                    .into_iter()
                    .partition(|id| ctx.crossed.contains(*id));
                let stretch = |targets: Vec<EntityId>, rects: &[Aabb]| -> Box<dyn Command> {
                    let regions = rects.to_vec();
                    Box::new(StretchEntities::new("STRETCH", targets, regions, p - base))
                };
                StepOutcome::Apply(Box::new(MacroCommand::new(
                    "STRETCH",
                    vec![stretch(crossed, ctx.crossing_rects), stretch(whole, &[])],
                )))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(base) = self.base else {
            return Vec::new();
        };
        let stretched = stretched_selection(cursor - base, ctx);
        stretched.map(|(_, after)| after).collect()
    }
}

// ---------------------------------------------------------------------------
// ROTATE / SCALE / MIRROR
// ---------------------------------------------------------------------------

/// 選択中の図形を変換したラバーバンドを返す。
///
/// `base` が未指定なら何も返さない（変換の基準が決まっていないため）。
pub(super) fn transformed_selection(
    ctx: &ToolCtx<'_>,
    transform: impl Fn(&Geometry) -> Geometry,
) -> Vec<Geometry> {
    ctx.selection
        .iter()
        .filter_map(|id| ctx.doc.entities().get(id))
        .map(|e| transform(&e.geom))
        .collect()
}

/// 基点から見たカーソルの角度 [rad]。基点と重なっていれば `None`。
fn angle_from(base: Point2, cursor: Point2) -> Option<f64> {
    (cursor - base).normalized().map(|d| d.angle())
}

/// 選択したオブジェクトを基点まわりに回転する。
///
/// AutoCAD の ROTATE。角度は**度**で入力する（座標入力の `@100<45` と同じ約束）。
/// 点で指定した場合は「基点から見たその点の方向」が角度になる。
#[derive(Debug, Default, Clone)]
pub struct RotateTool {
    base: Option<Point2>,
    /// `C` が指定されたら元図形を残す。
    copy: bool,
    /// 今の向きと比べて決める途中（`R`）。
    reference: Option<Reference>,
}

impl Tool for RotateTool {
    fn name(&self) -> &'static str {
        "ROTATE"
    }

    fn prompt(&self) -> String {
        if let Some(reference) = self.reference {
            return reference.prompt();
        }
        match (self.base, self.copy) {
            (None, _) => "基点を指定:".to_owned(),
            (Some(_), false) => "回転角度を指定 [今の向きから(R)/コピー(C)]:".to_owned(),
            (Some(_), true) => "回転角度を指定 [今の向きから(R)] <コピー>:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        let base = self.base?;
        Some(self.reference.map_or(base, |r| r.last_point(base)))
    }

    fn tracking_base(&self) -> Option<Point2> {
        self.last_point()
            .filter(|_| self.reference.is_none_or(|r| r.tracks()))
    }

    fn click_confirms_typed(&self) -> bool {
        self.base.is_some() && self.reference.is_none_or(|r| r.takes_number())
    }

    fn asks_option(&self) -> bool {
        self.reference.is_some()
    }

    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let line = self.reference.and_then(|r| r.guide(cursor));
        line.into_iter().collect()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let (Some(base), Some(reference)) = (self.base, self.reference.as_mut()) {
            if matches!(&input, StepInput::Word(w) if w == "C") {
                self.copy = true;
                reference.keep_original();
                return StepOutcome::Continue;
            }
            return match reference.step(&input, base) {
                Referred::Asking => StepOutcome::Continue,
                Referred::Done(angle) => self.commit(base, angle, ctx),
                Referred::Refused(why) => StepOutcome::Reject(why),
                Referred::Finish => StepOutcome::Finish,
            };
        }
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,

            // 基点の指定。
            StepInput::Point(p) if self.base.is_none() => {
                self.base = Some(p);
                StepOutcome::Continue
            }
            // 角度を点で示した場合。
            StepInput::Point(p) => {
                let base = self.base.expect("直前の腕で None は除外済み");
                match angle_from(base, p) {
                    Some(angle) => self.commit(base, angle, ctx),
                    None => StepOutcome::Reject("基点と同じ点です".to_owned()),
                }
            }
            // 角度を数値（度）で入力した場合。
            StepInput::Number(deg) => match self.base {
                Some(base) => self.commit(base, deg.to_radians(), ctx),
                None => StepOutcome::Reject("先に基点を指定してください".to_owned()),
            },

            StepInput::Word(w) if w == "C" => {
                if self.base.is_none() {
                    return StepOutcome::Reject("先に基点を指定してください".to_owned());
                }
                self.copy = true;
                StepOutcome::Continue
            }
            StepInput::Word(w) if w == "R" && self.base.is_some() => {
                self.reference = Some(Reference::new(Measure::Angle, self.copy));
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let (Some(base), Some(angle)) = (self.base, self.angle_now(cursor, ctx)) else {
            return Vec::new();
        };
        transformed_selection(ctx, |g| g.rotated(base, angle))
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let angle = self.angle_now(cursor, ctx)?;
        let degrees = fmt_compact(wrap_signed(angle).to_degrees());
        Some(format!("回転角 {degrees}°"))
    }
}

impl RotateTool {
    /// いま決めたら回る角度 [rad]。
    fn angle_now(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<f64> {
        let base = self.base?;
        match (self.reference, ctx.typed) {
            (Some(reference), typed) => reference.result(typed, base, cursor),
            (None, Some(degrees)) => Some(degrees.to_radians()),
            (None, None) => angle_from(base, cursor),
        }
    }

    fn commit(&self, base: Point2, angle: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if self.copy {
            StepOutcome::Apply(Box::new(RotateCopyEntities::new(
                "ROTATE", targets, base, angle,
            )))
        } else {
            StepOutcome::Apply(Box::new(RotateEntities::new(
                "ROTATE", targets, base, angle,
            )))
        }
    }
}

/// 選択したオブジェクトを基点を中心に拡大縮小する。
///
/// AutoCAD の SCALE。倍率は数値で入力する。
/// 点で指定した場合は「基点からの距離」が倍率になる。
#[derive(Debug, Default, Clone)]
pub struct ScaleTool {
    base: Option<Point2>,
    /// `C` が指定されたら元図形を残す。
    copy: bool,
    /// 今の長さと比べて決める途中（`R`）。
    reference: Option<Reference>,
}

impl Tool for ScaleTool {
    fn name(&self) -> &'static str {
        "SCALE"
    }

    fn prompt(&self) -> String {
        if let Some(reference) = self.reference {
            return reference.prompt();
        }
        match (self.base, self.copy) {
            (None, _) => "基点を指定:".to_owned(),
            (Some(_), false) => "尺度を指定 [今の長さから(R)/コピー(C)]:".to_owned(),
            (Some(_), true) => "尺度を指定 [今の長さから(R)] <コピー>:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        let base = self.base?;
        Some(self.reference.map_or(base, |r| r.last_point(base)))
    }

    fn tracking_base(&self) -> Option<Point2> {
        self.last_point()
            .filter(|_| self.reference.is_none_or(|r| r.tracks()))
    }

    fn click_confirms_typed(&self) -> bool {
        self.base.is_some() && self.reference.is_none_or(|r| r.takes_number())
    }

    fn asks_option(&self) -> bool {
        self.reference.is_some()
    }

    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let line = self.reference.and_then(|r| r.guide(cursor));
        line.into_iter().collect()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let (Some(base), Some(reference)) = (self.base, self.reference.as_mut()) {
            if matches!(&input, StepInput::Word(w) if w == "C") {
                self.copy = true;
                reference.keep_original();
                return StepOutcome::Continue;
            }
            return match reference.step(&input, base) {
                Referred::Asking => StepOutcome::Continue,
                Referred::Done(factor) => self.commit(base, factor, ctx),
                Referred::Refused(why) => StepOutcome::Reject(why),
                Referred::Finish => StepOutcome::Finish,
            };
        }
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,

            StepInput::Point(p) if self.base.is_none() => {
                self.base = Some(p);
                StepOutcome::Continue
            }
            // 基点からの距離を倍率とみなす。
            StepInput::Point(p) => {
                let base = self.base.expect("直前の腕で None は除外済み");
                self.commit(base, base.dist(p), ctx)
            }
            StepInput::Number(factor) => match self.base {
                Some(base) => self.commit(base, factor, ctx),
                None => StepOutcome::Reject("先に基点を指定してください".to_owned()),
            },

            StepInput::Word(w) if w == "C" => {
                if self.base.is_none() {
                    return StepOutcome::Reject("先に基点を指定してください".to_owned());
                }
                self.copy = true;
                StepOutcome::Continue
            }
            StepInput::Word(w) if w == "R" && self.base.is_some() => {
                self.reference = Some(Reference::new(Measure::Length, self.copy));
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let (Some(base), Some(factor)) = (self.base, self.factor_now(cursor, ctx)) else {
            return Vec::new();
        };
        if !is_valid_factor(factor) {
            return Vec::new();
        }
        transformed_selection(ctx, |g| g.scaled(base, factor))
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let factor = self.factor_now(cursor, ctx)?;
        Some(format!("尺度 {}", fmt_compact(factor)))
    }
}

/// 使える倍率か。
///
/// 0 は図形が点に潰れ、負値は鏡像になってしまう。どちらも SCALE の意図ではないので拒否する
/// （鏡像が欲しいなら MIRROR を使う）。
pub(super) fn is_valid_factor(factor: f64) -> bool {
    factor.is_finite() && !is_zero_len(factor) && factor > 0.0
}

impl ScaleTool {
    /// いま決めたら掛かる倍率。
    fn factor_now(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<f64> {
        let base = self.base?;
        match (self.reference, ctx.typed) {
            (Some(reference), typed) => reference.result(typed, base, cursor),
            (None, typed) => Some(typed.unwrap_or_else(|| base.dist(cursor))),
        }
    }

    fn commit(&self, base: Point2, factor: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !is_valid_factor(factor) {
            return StepOutcome::Reject(
                "尺度は 0 より大きい値を指定してください（反転は MIRROR を使います）".to_owned(),
            );
        }
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if self.copy {
            StepOutcome::Apply(Box::new(ScaleCopyEntities::new(
                "SCALE", targets, base, factor,
            )))
        } else {
            StepOutcome::Apply(Box::new(ScaleEntities::new("SCALE", targets, base, factor)))
        }
    }
}

/// 選択したオブジェクトを鏡像反転する。
///
/// AutoCAD の MIRROR。鏡像軸を 2 点で指定し、最後に元図形を消すか聞く（既定は残す）。
#[derive(Debug, Default, Clone)]
pub struct MirrorTool {
    first: Option<Point2>,
    /// 軸が確定した状態。元を消すかの返事待ち。
    axis: Option<Line>,
}

impl Tool for MirrorTool {
    fn name(&self) -> &'static str {
        "MIRROR"
    }

    fn prompt(&self) -> String {
        if self.axis.is_some() {
            "元のオブジェクトを消去しますか? [はい(Y)/いいえ(N)] <N>:".to_owned()
        } else if self.first.is_none() {
            "対称軸の 1 点目を指定:".to_owned()
        } else {
            "対称軸の 2 点目を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn takes_point(&self) -> bool {
        self.axis.is_none()
    }

    fn last_point(&self) -> Option<Point2> {
        self.first
    }

    /// 軸が決まった後は Y / N の返事を待つだけで点を指さないので、直交・極トラッキングを
    /// 外す（補助線が出ると点を指せと言われているように見える。ADR-0038）。
    fn tracking_base(&self) -> Option<Point2> {
        if self.axis.is_some() {
            None
        } else {
            self.first
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        // 軸が決まった後は Y / N の返事だけを受ける。
        if let Some(axis) = self.axis {
            return match input {
                // 既定は「残す」。AutoCAD と同じ。
                StepInput::Enter => self.commit(axis, false, ctx),
                StepInput::Word(w) if w == "N" || w == "NO" => self.commit(axis, false, ctx),
                StepInput::Word(w) if w == "Y" || w == "YES" => self.commit(axis, true, ctx),
                _ => StepOutcome::Reject("はい(Y) または いいえ(N) を指定してください".to_owned()),
            };
        }

        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(first) = self.first else {
                    self.first = Some(p);
                    return StepOutcome::Continue;
                };
                let axis = Line::new(first, p);
                if axis.is_degenerate() {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                }
                // 置けないなら、元を消すか聞く前に言う。
                if let Err(why) = check_range(&self.preview(p, ctx), ctx.doc) {
                    return StepOutcome::Reject(why);
                }
                self.axis = Some(axis);
                StepOutcome::Continue
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        // 軸が決まる前は、1 点目とカーソルを結ぶ仮の軸で鏡像を見せる。
        let axis = match (self.axis, self.first) {
            (Some(axis), _) => axis,
            (None, Some(first)) => Line::new(first, cursor),
            (None, None) => return Vec::new(),
        };
        if axis.is_degenerate() {
            return Vec::new();
        }
        transformed_selection(ctx, |g| g.mirrored_readable(&axis))
    }
}

impl MirrorTool {
    fn commit(&self, axis: Line, erase_source: bool, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if erase_source {
            StepOutcome::Apply(Box::new(MirrorEntities::new("MIRROR", targets, axis)))
        } else {
            StepOutcome::Apply(Box::new(MirrorCopyEntities::new("MIRROR", targets, axis)))
        }
    }
}

// ---------------------------------------------------------------------------
// GROUP / UNGROUP / EXPLODE
// ---------------------------------------------------------------------------

/// 選択した要素を 1 つのグループにまとめる。
///
/// AutoCAD の GROUP。名前を省略すると連番の既定名が付く。
/// グループの一員をクリックすると全体が選択されるようになる。
#[derive(Debug, Default, Clone)]
pub struct GroupTool {
    /// 選択が終わり、名前の入力待ちか。
    naming: bool,
}

impl Tool for GroupTool {
    fn name(&self) -> &'static str {
        "GROUP"
    }

    fn prompt(&self) -> String {
        if self.naming {
            "グループ名を入力 <Enter で既定名>:".to_owned()
        } else {
            "オブジェクトを選択 (Enter で確定):".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    /// 名前は打ったまま受ける（長音を `-` に直さない。大文字にもしない）。
    fn wants_raw_text(&self) -> bool {
        self.naming
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => {
                self.naming = true;
                StepOutcome::Continue
            }
            // 既定名で作る。
            StepInput::Enter => self.commit(ctx.doc.groups().next_default_name(), ctx),
            // 打った文字列をそのまま名前にする。生の文字列で届くので、座標は断る。
            StepInput::Word(w) => match coord::parse(&w) {
                Some(_) => StepOutcome::Reject(super::component::coordinate_is_not_a_name(&w)),
                None => self.commit(w.trim().to_owned(), ctx),
            },
            StepInput::Number(_) | StepInput::Point(_) => {
                StepOutcome::Reject("グループ名を入力してください".to_owned())
            }
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }
}

/// 数値を定義名の形にする。整数なら小数点を付けない。
///
/// 定義名の照合で、`1.50` と打って `1.5` を引くのに使う。
pub(super) fn format_number_name(n: f64) -> String {
    if n.fract() == 0.0 && n.is_finite() {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

impl GroupTool {
    fn commit(&self, group_name: String, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if ctx.doc.groups().by_name(&group_name).is_some() {
            return StepOutcome::Reject(format!("同じ名前のグループがあります: {group_name}"));
        }
        StepOutcome::Apply(Box::new(CreateGroup::new("GROUP", group_name, targets)))
    }
}

/// グループを解除する。
///
/// AutoCAD の UNGROUP。選択した要素が属するグループを解除する。
/// 要素そのものは残る。
#[derive(Debug, Default, Clone)]
pub struct UngroupTool;

impl Tool for UngroupTool {
    fn name(&self) -> &'static str {
        "UNGROUP"
    }

    fn prompt(&self) -> String {
        "解除するグループの要素を選択 (Enter で確定):".to_owned()
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                // 選択されている要素が属するグループを集める。
                let mut groups: Vec<_> = ctx
                    .selection
                    .iter()
                    .filter_map(|id| ctx.doc.entities().get(id))
                    .filter_map(|e| e.group)
                    .collect();
                groups.sort_unstable();
                groups.dedup();

                match groups.len() {
                    0 => StepOutcome::Reject("選択した要素はグループに属していません".to_owned()),
                    // 複数のグループにまたがる場合は、まとめて解除する。
                    _ => StepOutcome::Apply(Box::new(Ungroup::many("UNGROUP", groups))),
                }
            }
            _ => StepOutcome::Reject("Enter で解除を実行してください".to_owned()),
        }
    }
}

/// 選択した要素を分解する。
///
/// AutoCAD の EXPLODE。ポリラインを線分と円弧にする。
#[derive(Debug, Default, Clone)]
pub struct ExplodeTool;

impl Tool for ExplodeTool {
    fn name(&self) -> &'static str {
        "EXPLODE"
    }

    fn prompt(&self) -> String {
        "分解するオブジェクトを選択 (Enter で確定):".to_owned()
    }

    fn note_for_groups(&self) -> Option<&'static str> {
        Some("グループはまとまったままです。まとまりを解くには UNGROUP")
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                StepOutcome::Apply(Box::new(ExplodeEntities::new("EXPLODE", targets)))
            }
            _ => StepOutcome::Reject("Enter で分解を実行してください".to_owned()),
        }
    }
}

// ---------------------------------------------------------------------------
// TRIM / EXTEND / FILLET / CHAMFER
// ---------------------------------------------------------------------------

/// 切り取る（TRIM）・伸ばす（EXTEND）。
///
/// **切る相手は選ばない。** 見えている図形ぜんぶを相手にして、いきなり「切る部分をクリック」で始める
/// （近年の AutoCAD のクイックモード相当）。続けて何本でも切れる。`Enter` か `Esc` で終わる。
///
/// `Shift` を押している間は、もう片方になる。切りすぎた線を伸ばして直すのに、コマンドを替えなくてよい。
#[derive(Debug, Clone)]
pub struct CutTool {
    /// 伸ばすコマンドとして始めたか。
    is_extend: bool,
}

impl CutTool {
    /// TRIM。
    #[must_use]
    pub fn trim() -> Self {
        Self { is_extend: false }
    }

    /// EXTEND。
    #[must_use]
    pub fn extend() -> Self {
        Self { is_extend: true }
    }

    /// いま、伸ばすほうか。
    fn extends(&self, shift: bool) -> bool {
        self.is_extend != shift
    }

    /// まとめて指した図形のうち、変えられないものの数と理由。実行と同じ関数・同じ相手で求める。
    /// 理由が 1 つにそろわなければ、数だけにする。
    fn left(&self, picked: &[Picked], ctx: &ToolCtx<'_>) -> Option<(usize, Option<String>)> {
        let edges = CutEdges::of(ctx.doc);
        let why = |(id, at): &Picked| {
            let geom = &ctx.doc.entities().get(*id)?.geom;
            let refused = if self.extends(ctx.shift) {
                match extend(geom, edges.except(*id), at) {
                    Ok(r) if !keeps_bindings(*id, geom, &r.geom, ctx.editing, ctx.doc) => {
                        return Some(BOUND_END.to_owned());
                    }
                    made => made.err(),
                }
            } else {
                trim(geom, edges.except(*id), at).err()
            };
            refused.map(|e| reason(&e))
        };
        let reasons: Vec<String> = picked.iter().filter_map(why).collect();
        let first = reasons.first()?;
        let shared = reasons.iter().all(|r| r == first).then(|| first.clone());
        Some((reasons.len(), shared))
    }

    /// 図面へ渡す手。1 つも変えられないと分かっていれば断る。
    fn apply(&self, mut picked: Vec<Picked>, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !self.extends(ctx.shift) {
            let renewed = outgrown(&picked, ctx);
            let cut = TrimEntities::new("TRIM", picked).with_new_ids(renewed);
            return StepOutcome::ApplyAndContinue(Box::new(cut));
        }
        if ctx.editing.is_some() {
            let edges = CutEdges::of(ctx.doc);
            picked.retain(|(id, at)| {
                let entity = ctx.doc.entities().get(*id);
                let grown = entity.map(|e| (e, extend(&e.geom, edges.except(*id), at)));
                // 伸ばせないものは残す。断る理由は、図面へ渡したときに出る。
                !matches!(grown, Some((e, Ok(r))) if !keeps_bindings(*id, &e.geom, &r.geom, ctx.editing, ctx.doc))
            });
            if picked.is_empty() {
                return StepOutcome::Reject(BOUND_END.to_owned());
            }
        }
        StepOutcome::ApplyAndContinue(Box::new(ExtendEntities::new("EXTEND", picked)))
    }

    /// 指した所で図面がどう変わるか。実行と同じ関数・同じ相手で求める。1 つも変わらなければ、はじめの理由。
    fn effect(
        &self,
        picked: &[Picked],
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<EntityPreview, CadError> {
        let (doc, editing) = (ctx.tool.doc, ctx.tool.editing);
        let extends = self.extends(ctx.tool.shift);
        let edges = ctx.edges();
        let mut preview = EntityPreview::default();
        let mut refused = None;
        for (id, at) in picked {
            let entity = doc.entities().get(*id).ok_or(CadError::EntityNotFound)?;
            let result = if extends {
                extend(&entity.geom, edges.except(*id), at).and_then(|r| {
                    if !keeps_bindings(*id, &entity.geom, &r.geom, editing, doc) {
                        return Err(CadError::NotEditable(BOUND_END));
                    }
                    preview.added.extend(r.added);
                    Ok(())
                })
            } else {
                trim(&entity.geom, edges.except(*id), at).map(|r| preview.removed.extend(r.removed))
            };
            if let Err(e) = result {
                refused.get_or_insert(e);
            }
        }
        match refused {
            Some(e) if preview == EntityPreview::default() => Err(e),
            _ => Ok(preview),
        }
    }
}

/// 伸ばす端が式で決まっているときの理由。伸ばしても、編集を終えたときに式の値へ戻る。
const BOUND_END: &str = "この端は式で決まっているので、伸ばせません";

/// `id` の形を `before` から `after` に変えても、付いている式の指す所の値が変わらないか。
pub(super) fn keeps_bindings(
    id: EntityId,
    before: &Geometry,
    after: &Geometry,
    editing: Option<&EditSession>,
    doc: &Document,
) -> bool {
    editing.is_none_or(|editing| {
        let bindings = editing.bindings(doc, id);
        bindings.iter().all(|b| b.slot.is_untouched(before, after))
    })
}

/// コンポーネントの中身のうち、切ると、式の指す所が変わる図形。
///
/// 元の ID を引き継ぐと、編集を終えたときに式の値が当てはまり、切った線が元へ戻る。
fn outgrown(picked: &[Picked], ctx: &ToolCtx<'_>) -> Vec<EntityId> {
    if ctx.editing.is_none() {
        return Vec::new();
    }
    let edges = CutEdges::of(ctx.doc);
    let is_outgrown = |(id, at): &&Picked| {
        let Some(entity) = ctx.doc.entities().get(*id) else {
            return false;
        };
        let cut = trim(&entity.geom, edges.except(*id), at);
        let Ok([first, ..]) = cut.as_ref().map(|r| &r.kept[..]) else {
            return false;
        };
        !keeps_bindings(*id, &entity.geom, first, ctx.editing, ctx.doc)
    };
    picked
        .iter()
        .filter(is_outgrown)
        .map(|(id, _)| *id)
        .collect()
}

impl Tool for CutTool {
    fn name(&self) -> &'static str {
        self.name_now(false)
    }

    fn name_now(&self, shift: bool) -> &'static str {
        if self.extends(shift) {
            "EXTEND"
        } else {
            "TRIM"
        }
    }

    fn prompt(&self) -> String {
        if self.is_extend {
            "伸ばす側の端をクリック <Enter で終了>:".to_owned()
        } else {
            "切り取る部分をクリック <Enter で終了>:".to_owned()
        }
    }

    fn prompt_while_shift(&self) -> Option<String> {
        let other = Self {
            is_extend: !self.is_extend,
        };
        Some(other.prompt())
    }

    fn wants_entity(&self) -> bool {
        true
    }

    fn wants_trace(&self) -> bool {
        true
    }

    fn trace(&mut self, picked: Vec<Picked>, ctx: &ToolCtx<'_>) -> StepOutcome {
        if picked.is_empty() {
            let missed = if self.extends(ctx.shift) {
                "なぞった線が、伸ばす図形を横切っていません"
            } else {
                "なぞった線が、切る図形を横切っていません"
            };
            return StepOutcome::Reject(missed.to_owned());
        }
        // 1 つも変わらないなら、断る理由のほうで分かる。
        let all = picked.len();
        let left = self.left(&picked, ctx).filter(|(n, _)| *n < all);
        match (self.apply(picked, ctx), left) {
            (StepOutcome::ApplyAndContinue(cmd), Some((n, why))) => {
                let done = if self.extends(ctx.shift) {
                    "伸ばせません"
                } else {
                    "切れません"
                };
                let why = why.map_or_else(String::new, |why| format!("。{why}"));
                let note = format!("{n} つは{done}でした{why}");
                StepOutcome::ApplyContinueAndWarn(cmd, note)
            }
            (outcome, _) => outcome,
        }
    }

    fn pointer_hints(&self, shift: bool) -> &'static [(&'static str, &'static str)] {
        match (self.extends(shift), shift) {
            (false, false) => &[("ドラッグ", "なぞって切る"), ("Shift", "伸ばす")],
            (true, false) => &[("ドラッグ", "なぞって伸ばす"), ("Shift", "切り取る")],
            (false, true) => &[("ドラッグ", "なぞって切る"), ("Shift を離す", "伸ばす")],
            (true, true) => &[("ドラッグ", "なぞって伸ばす"), ("Shift を離す", "切り取る")],
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Entity { id, at } => self.apply(vec![(id, vec![at])], ctx),
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            // 図形を拾えなかったクリック。外したことを伝えて続行する。
            StepInput::Point(_) | StepInput::Number(_) => {
                StepOutcome::Reject("図形の上をクリックしてください".to_owned())
            }
        }
    }

    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let preview = self.effect(&[(id, vec![at])], ctx);
        preview.map(Some).map_err(|e| reason(&e))
    }

    fn trace_preview(&self, picked: &[Picked], ctx: &mut PreviewCtx<'_>) -> Option<EntityPreview> {
        self.effect(picked, ctx).ok()
    }
}

/// 式で動くポリラインの角を断る理由。
const BOUND: &str =
    "式で動くポリラインの角は変えられません（頂点の番号が変わり、式が別の頂点に効くため）";

/// 角丸めと面取りの共通のツール。
///
/// どちらも「値を決める → 角をはさむ 2 本をクリック」という同じ流れなので 1 つにまとめる。
/// 値は AutoCAD と同じくコマンド間で記憶される。続けて何か所でもでき、`Enter` で終わる。
#[derive(Debug, Clone)]
pub struct CornerTool {
    /// 角丸めか面取りか。
    fillet: bool,
    /// 1 本目のクリック。2 本目待ちなら `Some`。
    first: Option<(EntityId, Point2)>,
    /// 値の入力待ちか（`R` / `D` オプション）。
    editing: Option<CornerSetting>,
    /// ポリラインの角をまとめて処理するか（`P` オプション）。
    whole: bool,
    /// 始める前に選んであったポリライン。クリックせずに、`Enter` で全部の角を処理する。
    chosen: Option<EntityId>,
}

/// 値の入力待ちの内訳。
#[derive(Debug, Clone, Copy, PartialEq)]
enum CornerSetting {
    Radius,
    Distance1,
    Distance2 { d1: f64 },
}

impl CornerTool {
    /// 角丸め用。
    #[must_use]
    pub fn fillet() -> Self {
        Self {
            fillet: true,
            first: None,
            editing: None,
            whole: false,
            chosen: None,
        }
    }

    /// 面取り用。
    #[must_use]
    pub fn chamfer() -> Self {
        Self {
            fillet: false,
            ..Self::fillet()
        }
    }

    /// 使う値。2 本目を `Shift` を押しながら指すと、覚えた値はそのままで、角でつなぐ。
    fn kind(&self, ctx: &ToolCtx<'_>) -> CornerKind {
        let sharp = ctx.shift && self.first.is_some();
        let value = |v: f64| if sharp { 0.0 } else { v };
        let s = &ctx.settings;
        if self.fillet {
            CornerKind::Fillet {
                radius: value(s.fillet_radius),
            }
        } else {
            CornerKind::Chamfer {
                d1: value(s.chamfer_d1),
                d2: value(s.chamfer_d2),
            }
        }
    }

    /// `id` の `at` を指すと、どの角がどう変わるか。1 本目なら `None`。できなければ理由。
    ///
    /// クリックと、乗せたときの見え方・理由の 3 つが、ここだけを通る（ADR-0043 と同じ考え方）。
    fn plan(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &ToolCtx<'_>,
    ) -> Result<Option<(CornerTarget, CornerChange)>, String> {
        let entities = ctx.doc.entities();
        let polyline = matches!(
            entities.get(id).map(|e| &e.geom),
            Some(Geometry::Polyline(_))
        );
        // 端の辺とほかの図形の角でも断る。重なった頂点がまとまって、番号がずれることがある。
        if polyline && ctx.editing.is_some_and(|s| s.is_bound(ctx.doc, id)) {
            return Err(BOUND.to_owned());
        }
        let target = match self.first {
            _ if self.whole => CornerTarget::Whole(id),
            Some(first) => CornerTarget::Picked([first, (id, at)]),
            None => {
                let entity = entities.get(id).ok_or("図形が見つかりません")?;
                can_corner(&entity.geom, at, self.kind(ctx)).map_err(|e| reason(&e))?;
                return Ok(None);
            }
        };
        let inside = self.whole || self.first.is_some_and(|(first, _)| first == id);
        if inside && !polyline && !self.whole {
            return Err("別の線をクリックしてください".to_owned());
        }
        let change = target
            .change(entities, self.kind(ctx))
            .map_err(|e| reason(&e))?;
        Ok(Some((target, change)))
    }

    /// `id` のポリラインの角を全部処理したときの変わり方。できなければ理由。
    fn plan_whole(
        &self,
        id: EntityId,
        ctx: &ToolCtx<'_>,
    ) -> Result<(CornerTarget, CornerChange), String> {
        let plan = self.plan(id, Point2::ORIGIN, ctx)?;
        plan.ok_or_else(|| "図形が見つかりません".to_owned())
    }

    /// クリックや `Enter` の前に言っておくこと。収まらない角の数と、指定した半径にならないこと。
    fn warning(&self, change: &CornerChange) -> Option<String> {
        let (made, skipped) = (change.changed, change.skipped);
        if skipped > 0 {
            return Some(if self.fillet {
                format!("{made} か所だけ丸めます（{skipped} か所は半径が大きすぎます）")
            } else {
                format!("{made} か所だけ面取りします（{skipped} か所は距離が大きすぎます）")
            });
        }
        let radius = fmt_short(change.half_circle?);
        Some(format!("平行なので、半円でつなぎます（半径 {radius}）"))
    }

    /// 収まらずに飛ばした角があれば、その知らせ。
    fn left_out(&self, change: &CornerChange) -> Option<String> {
        let n = change.skipped;
        (n > 0).then(|| {
            if self.fillet {
                format!("{n} か所は、半径が大きすぎて丸められませんでした")
            } else {
                format!("{n} か所は、距離が大きすぎて面取りできませんでした")
            }
        })
    }

    /// 値の入力待ちに数値が来た。
    fn set_value(&mut self, pending: CornerSetting, v: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !v.is_finite() || v < 0.0 {
            return StepOutcome::Reject("0 以上の値を指定してください".to_owned());
        }
        let mut s = ctx.settings;
        self.editing = None;
        match pending {
            CornerSetting::Radius => s.fillet_radius = v,
            CornerSetting::Distance1 => {
                s.chamfer_d1 = v;
                // 片方だけ 0 の面取りは無い。0 なら 2 本目は聞かず、0 からほかの値にするときは
                // 2 本目も同じ値から始める（空の Enter で「そのまま」にできる）。
                if v > 0.0 {
                    self.editing = Some(CornerSetting::Distance2 { d1: v });
                }
                if v <= 0.0 || s.chamfer_d2 <= 0.0 {
                    s.chamfer_d2 = v;
                }
            }
            CornerSetting::Distance2 { d1 } => {
                if v <= 0.0 {
                    self.editing = Some(pending);
                    return StepOutcome::Reject("0 より大きい値を指定してください".to_owned());
                }
                s.chamfer_d1 = d1;
                s.chamfer_d2 = v;
            }
        }
        StepOutcome::Setting(s)
    }
}

impl Tool for CornerTool {
    fn name(&self) -> &'static str {
        if self.fillet {
            "FILLET"
        } else {
            "CHAMFER"
        }
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    /// 使われる値は、始めたときから 2 本目を指すまで出す（RECTANGLE の角丸と同じ）。次の起動まで
    /// 残るので、忘れていると、丸めた後の形で初めて気づくことになる。
    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let radius = fmt_short(settings.fillet_radius);
        let d1 = fmt_short(settings.chamfer_d1);
        let d2 = fmt_short(settings.chamfer_d2);
        // 1 本目の値を聞かれて空の Enter を打つと、2 本目も聞かずに両方そのままにする。
        let both = if d1 == d2 { d1 } else { format!("{d1}, {d2}") };
        match (self.editing, self.fillet) {
            (Some(CornerSetting::Radius), _) => {
                format!("半径を指定（0 で角をつなぐ） <Enter で {radius} のまま>:")
            }
            (Some(CornerSetting::Distance1), _) => {
                format!("1 本目の距離を指定（0 で角をつなぐ） <Enter で {both} のまま>:")
            }
            (Some(CornerSetting::Distance2 { .. }), _) => {
                format!("2 本目の距離を指定 <Enter で {d2} のまま>:")
            }
            (None, true) if self.chosen.is_some() => {
                format!("全部丸める図形をクリック [半径(R)={radius}/1 か所ずつ(P)] <Enter で選んだ図形>:")
            }
            (None, false) if self.chosen.is_some() => {
                format!("全部面取りする図形をクリック [距離(D)={both}/1 か所ずつ(P)] <Enter で選んだ図形>:")
            }
            (None, true) if self.whole => {
                format!("全部丸める図形をクリック [半径(R)={radius}/1 か所ずつ(P)] <Enter で終了>:")
            }
            (None, false) if self.whole => {
                format!(
                    "全部面取りする図形をクリック [距離(D)={both}/1 か所ずつ(P)] <Enter で終了>:"
                )
            }
            (None, true) if self.first.is_none() => {
                format!("1 本目の線をクリック [半径(R)={radius}/ポリライン全体(P)] <Enter で終了>:")
            }
            (None, false) if self.first.is_none() => {
                format!("1 本目の線をクリック [距離(D)={both}/ポリライン全体(P)] <Enter で終了>:")
            }
            (None, true) => {
                format!("2 本目の線をクリック [半径(R)={radius}]:")
            }
            (None, false) => {
                format!("2 本目の線をクリック [距離(D)={both}]:")
            }
        }
    }

    fn wants_entity(&self) -> bool {
        // 値の入力待ちのあいだは図形を拾わない。
        self.editing.is_none()
    }

    /// 線を指すか、値を打つかのどちらか。
    fn takes_point(&self) -> bool {
        false
    }

    /// 1 本目に拾った図形（ADR-0039）と、始める前に選んであった図形。
    fn held_entities(&self) -> Vec<EntityId> {
        let first = self.first.map(|(id, _)| id);
        first.or(self.chosen).into_iter().collect()
    }

    /// ポリラインを 1 つだけ選んで始めたら、その角を全部処理する。
    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        let mut selected = ctx.selection.iter();
        let (id, None) = (selected.next()?, selected.next()) else {
            return None;
        };
        let geom = &ctx.doc.entities().get(id)?.geom;
        let is_bound = ctx.editing.is_some_and(|s| s.is_bound(ctx.doc, id));
        let has_corners = matches!(geom, Geometry::Polyline(p) if p.segment_count() > 1);
        (has_corners && !is_bound).then_some(StepInput::SelectionReady)
    }

    fn pointer_hints(&self, shift: bool) -> &'static [(&'static str, &'static str)] {
        match (self.first.is_some(), shift, self.fillet) {
            (false, ..) => &[],
            (true, false, _) => &[("Shift", "角をつなぐ")],
            (true, true, true) => &[("Shift を離す", "丸める")],
            (true, true, false) => &[("Shift を離す", "面取り")],
        }
    }

    fn readout(&self, _cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        match self.plan_whole(self.chosen?, ctx) {
            Ok((_, change)) => self.warning(&change),
            Err(why) => Some(why),
        }
    }

    /// 選んで始めたときは、クリックを待たずに、全部の角を処理した形を見せる。
    fn preview(&self, _cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let plan = self.chosen.map(|id| self.plan_whole(id, ctx));
        let change = plan.and_then(Result::ok).map(|(_, change)| change);
        change.map(|c| c.first).into_iter().collect()
    }

    fn held_parts(&self, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let part = |(id, at)| picked_part(&ctx.doc.entities().get(id)?.geom, at);
        self.first.and_then(part).into_iter().collect()
    }

    /// 収まらない角があるとき、クリックする前に数を言う。
    fn entity_note(&self, id: EntityId, at: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let (_, change) = self.plan(id, at, ctx).ok()??;
        self.warning(&change)
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let Some(pending) = self.editing {
            return match input {
                StepInput::Number(v) => self.set_value(pending, v, ctx),
                StepInput::Enter => {
                    self.editing = None;
                    StepOutcome::Continue
                }
                _ => StepOutcome::Reject("数値を指定してください".to_owned()),
            };
        }

        match input {
            StepInput::Word(w) if self.fillet && w == "R" => {
                self.editing = Some(CornerSetting::Radius);
                StepOutcome::Continue
            }
            StepInput::Word(w) if !self.fillet && w == "D" => {
                self.editing = Some(CornerSetting::Distance1);
                StepOutcome::Continue
            }
            StepInput::Word(w) if w == "P" => {
                self.whole = !self.whole;
                self.first = None;
                self.chosen = None;
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),

            StepInput::Entity { id, at } => match self.plan(id, at, ctx) {
                // 1 本目は覚えたまま。別の線を指すか、R / D で値を変えて指し直せる。
                Err(why) => StepOutcome::Reject(why),
                Ok(None) => {
                    self.first = Some((id, at));
                    StepOutcome::Continue
                }
                Ok(Some((target, change))) => {
                    let cmd = Box::new(CornerEntities::at(self.name(), target, self.kind(ctx)));
                    self.first = None;
                    self.chosen = None;
                    match self.left_out(&change) {
                        None => StepOutcome::ApplyAndContinue(cmd),
                        Some(note) => StepOutcome::ApplyContinueAndWarn(cmd, note),
                    }
                }
            },

            StepInput::Point(_) => StepOutcome::Reject("線の上をクリックしてください".to_owned()),
            StepInput::SelectionReady => {
                self.chosen = ctx.selection.iter().next();
                self.whole = self.chosen.is_some();
                StepOutcome::Continue
            }
            StepInput::Enter => match self.chosen {
                None => StepOutcome::Finish,
                Some(id) => match self.plan_whole(id, ctx) {
                    Err(why) => StepOutcome::Reject(why),
                    Ok((target, change)) => {
                        let cmd = Box::new(CornerEntities::at(self.name(), target, self.kind(ctx)));
                        match self.left_out(&change) {
                            None => StepOutcome::Apply(cmd),
                            Some(note) => StepOutcome::ApplyAndWarn(cmd, note),
                        }
                    }
                },
            },
            StepInput::Number(_) => StepOutcome::Reject(
                "先に R（半径）または D（距離）で値を指定してください".to_owned(),
            ),
        }
    }

    /// 丸めた（面取りした・つないだ）後の形。
    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let plan = self.plan(id, at, &ctx.tool)?;
        Ok(plan.map(|(_, change)| EntityPreview {
            removed: change.removed,
            added: change.added,
            made: Vec::new(),
        }))
    }
}
