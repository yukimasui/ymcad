//! 等間隔に並べて複写する（ARRAY。Issue #129、ADR-0088）。
//!
//! 個数は、どれも**元の図形も入れて**数える。

use std::f64::consts::TAU;

use cad_core::command::{paste::weight_of, ArrayEntities, Motion};
use cad_core::geom::tolerance::{eq_angle, is_zero_len, wrap_2pi};
use cad_core::geom::{Aabb, Line, Point2, Polyline, Vec2};
use cad_core::Geometry;

use super::draw::check_range;
use super::edit::transformed_selection;
use super::{StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::properties::{fmt_compact, fmt_short};

/// ARRAY と、COPY の等間隔で覚えておく値。間隔と個数の 0 は、まだ決めていない。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArraySettings {
    /// 円形に並べるか。
    pub polar: bool,
    /// 横の間隔。左へ並べるなら負。
    pub spacing_x: f64,
    /// 縦の間隔。下へ並べるなら負。
    pub spacing_y: f64,
    /// 列の数。
    pub columns: u32,
    /// 行の数。
    pub rows: u32,
    /// 円形の個数。
    pub around: u32,
    /// 円形に並べる全体の角度 [度]。時計回りなら負。
    pub sweep_deg: f64,
    /// 円形に並べるとき、図形も回すか。
    pub turns: bool,
    /// COPY の等間隔の個数。
    pub in_a_row: u32,
}

impl Default for ArraySettings {
    fn default() -> Self {
        Self {
            polar: false,
            spacing_x: 0.0,
            spacing_y: 0.0,
            columns: 0,
            rows: 0,
            around: 0,
            sweep_deg: FULL_TURN,
            turns: true,
            in_a_row: 0,
        }
    }
}

/// 全体の角度の上限 [度]。
pub const FULL_TURN: f64 = 360.0;

/// 1 回で作れる図形の重さ（[`weight_of`]。頂点や、部品の中身も数える）。
const MAX_WEIGHT: usize = 50_000;

/// 仮の形を、本物の形のまま見せる重さ。毎フレーム作って描くので、これより多ければ 1 個ずつの枠にする。
const MAX_SHOWN: usize = 3_000;

/// 仮の形で見せる枠の数。
const MAX_BOXES: usize = 1_000;

/// 片方の向きだけに並べるとみなす、カーソルのずれ [px]。
const STRAIGHT_PX: f64 = 4.0;

pub(super) const TOO_FEW: &str = "並べる個数は 2 以上を指定してください";

const NOT_WHOLE: &str = "個数は 1 以上の整数を指定してください";

// ---- 個数と置き場所 ------------------------------------------------------------

/// 打った個数。
///
/// # Errors
///
/// 1 以上の整数でないとき。
pub(super) fn typed_count(v: f64) -> Result<u32, String> {
    if v.is_finite() && v.fract() == 0.0 && v >= 1.0 {
        Ok(to_count(v))
    } else {
        Err(NOT_WHOLE.to_owned())
    }
}

/// いちばん近い個数。負の数と数でないものは 0、大きすぎる数は `u32` の上限にする。
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "範囲の外は端の値になる"
)]
pub(super) fn to_count(v: f64) -> u32 {
    v.round() as u32
}

/// 作る図形が多すぎるなら、その理由。`total` … 元も入れた個数。
pub(super) fn refusal(total: u64, ctx: &ToolCtx<'_>) -> Option<String> {
    let ids = ctx.selection.to_vec();
    let Some(weight) = weight_of(ctx.doc, &ids, MAX_WEIGHT) else {
        let why = if ids.len() == 1 {
            "この図形は、中身が多すぎて並べられません"
        } else {
            "選んだ図形が多すぎて並べられません。分けて選んでください"
        };
        return Some(why.to_owned());
    };
    let most = 1 + MAX_WEIGHT / weight.max(1);
    let is_too_many = usize::try_from(total).map_or(true, |total| total > most);
    is_too_many.then(|| format!("多すぎます（この図形は {most} 個まで並べられます）"))
}

/// 縦横に並べる形。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    step: Vec2,
    columns: u32,
    rows: u32,
}

impl Grid {
    fn total(&self) -> u64 {
        u64::from(self.columns) * u64::from(self.rows)
    }

    /// 置き場所と、いちばん外側か。元の位置は入れない。
    fn places(&self) -> Vec<(Motion, bool)> {
        let cells = (0..self.rows).flat_map(|r| (0..self.columns).map(move |c| (c, r)));
        let place = |(c, r): (u32, u32)| {
            let by = Vec2::new(self.step.x * f64::from(c), self.step.y * f64::from(r));
            let is_edge = c == 0 || r == 0 || c + 1 == self.columns || r + 1 == self.rows;
            (Motion::shift(by), is_edge)
        };
        cells.skip(1).map(place).collect()
    }

    fn label(&self) -> String {
        if self.columns == 1 || self.rows == 1 {
            return format!("{} 個", self.total());
        }
        format!(
            "{} 列 × {} 行（{} 個）",
            self.columns,
            self.rows,
            self.total()
        )
    }
}

/// `from` から `to` まで、間隔 `step` で何個ぶんか。並べる向きは `to` の側にする。間隔が 0 なら 1 個。
pub(super) fn along(from: f64, to: f64, step: f64) -> (f64, u32) {
    if is_zero_len(step) {
        return (0.0, 1);
    }
    let steps = ((to - from) / step).round();
    let step = if steps < 0.0 { -step } else { step };
    (step, to_count(steps.abs()).saturating_add(1))
}

/// 円形に並べる形。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ring {
    center: Point2,
    count: u32,
    /// 全体の角度 [rad]。1 周なら、最後の 1 個は元の位置に重ねず、その手前に置く。
    sweep: f64,
    /// 図形も回すか。
    turns: bool,
    /// 回さないときに、円の上に乗せる点。
    pivot: Point2,
}

impl Ring {
    fn step(&self) -> f64 {
        let is_full = self.sweep.abs() >= TAU;
        let gaps = if is_full { self.count } else { self.count - 1 };
        self.sweep / f64::from(gaps.max(1))
    }

    fn places(&self) -> Vec<Motion> {
        let step = self.step();
        let place = |i: u32| {
            let angle = step * f64::from(i);
            if self.turns {
                return Motion::turn(self.center, angle);
            }
            let arm = self.pivot - self.center;
            Motion::shift(arm.rotated(angle) - arm)
        };
        (1..self.count).map(place).collect()
    }
}

/// 図形の範囲。作図線など、限りなく伸びるものは入れない。1 つも無ければ `None`。
fn extent(ctx: &ToolCtx<'_>) -> Option<Aabb> {
    let shapes = ctx
        .selection
        .iter()
        .filter_map(|id| ctx.doc.entities().get(id));
    let boxes = shapes.map(|e| e.bbox(ctx.doc.definitions()));
    let all = boxes
        .filter(|b| !b.is_unbounded())
        .fold(Aabb::EMPTY, Aabb::union);
    (!all.is_empty()).then_some(all)
}

/// 仮の形。多ければ 1 個ずつの枠にし、それでも多ければ `outer`（いちばん外側）だけにして、間も引く。
pub(super) fn ghosts(places: &[(Motion, bool)], ctx: &ToolCtx<'_>) -> Vec<Geometry> {
    let ids = ctx.selection.to_vec();
    let shape = |id| ctx.doc.entities().get(id).map(|e| &e.geom);
    let is_light = weight_of(ctx.doc, &ids, MAX_SHOWN)
        .is_some_and(|w| w.saturating_mul(places.len()) <= MAX_SHOWN);
    if is_light {
        let shapes: Vec<&Geometry> = ids.iter().filter_map(|id| shape(*id)).collect();
        let at = |(place, _): &(Motion, bool)| shapes.iter().map(|g| place.apply(g)).collect();
        return places.iter().flat_map::<Vec<_>, _>(at).collect();
    }
    let is_crowded = places.len() > MAX_BOXES;
    let shown: Vec<&Motion> = places
        .iter()
        .filter(|(_, outer)| *outer || !is_crowded)
        .map(|(place, _)| place)
        .collect();
    let every = shown.len().div_ceil(MAX_BOXES).max(1);
    // 作図線だけなら枠が無いので、はじめの 1 つを見せる。
    let mark = extent(ctx).map_or_else(
        || ids.first().and_then(|id| shape(*id)).cloned(),
        |b| Some(Geometry::Polyline(Polyline::rectangle(b.min, b.max))),
    );
    let last = shown.last().copied();
    let shown = shown.iter().copied().step_by(every).chain(last);
    mark.map_or_else(Vec::new, |mark| shown.map(|p| p.apply(&mark)).collect())
}

/// どれも外側とみなした置き場所。
pub(super) fn all_outer(places: Vec<Motion>) -> Vec<(Motion, bool)> {
    places.into_iter().map(|place| (place, true)).collect()
}

/// 基点から隣の位置まで。横か縦へまっすぐ動かしたつもりの、わずかなずれは 0 にする。
///
/// 1 列に並べるつもりのクリックが 1px ずれただけで、ごく狭い間隔の縦横になるのを防ぐ。打った座標と、
/// 図形の点に吸い付いた点は、そのまま使う。
fn spacing(base: Point2, p: Point2, ctx: &ToolCtx<'_>) -> Vec2 {
    let v = p - base;
    let Some(toward) = ctx.cursor.filter(|_| ctx.snapped.is_none()) else {
        return v;
    };
    let toward = toward - base;
    // 長さだけを打った点は、カーソルの向きにある。
    if !is_zero_len(v.normalized().map_or(0.0, |d| d.cross(toward))) {
        return v;
    }
    let near = STRAIGHT_PX * ctx.px_len;
    if toward.y.abs() <= near && toward.x.abs() > near {
        Vec2::new(v.len().copysign(v.x), 0.0)
    } else if toward.x.abs() <= near && toward.y.abs() > near {
        Vec2::new(0.0, v.len().copysign(v.y))
    } else {
        v
    }
}

// ---- ARRAY --------------------------------------------------------------------

/// 選んだ図形を、縦横か円形に並べる。
#[derive(Debug, Default, Clone)]
pub struct ArrayTool {
    /// 円形か。`None` なら、前の回と同じ。
    polar: Option<bool>,
    /// 円形で、図形も回すか。`None` なら、前の回と同じ。
    turns: Option<bool>,
    /// 円形の全体の角度 [度]。`None` なら、前の回と同じ。
    sweep_deg: Option<f64>,
    stage: Stage,
}

#[derive(Debug, Default, Clone, Copy)]
enum Stage {
    /// 基点か中心を待っている。
    #[default]
    Anchor,
    /// 隣の位置を待っている。
    Spacing { base: Point2 },
    /// 列の数（片方の向きだけなら個数）を待っている。
    Columns { base: Point2, step: Vec2 },
    /// 行の数を待っている。
    Rows {
        base: Point2,
        step: Vec2,
        columns: u32,
    },
    /// 円形の個数を待っている。
    Around { center: Point2 },
    /// 円形の全体の角度を待っている。
    Sweep { center: Point2 },
}

/// 並べた結果になる形。
enum Plan {
    Grid(Grid),
    Ring(Ring),
}

impl Plan {
    fn total(&self) -> u64 {
        match self {
            Self::Grid(grid) => grid.total(),
            Self::Ring(ring) => u64::from(ring.count),
        }
    }

    fn places(&self) -> Vec<(Motion, bool)> {
        match self {
            Self::Grid(grid) => grid.places(),
            Self::Ring(ring) => all_outer(ring.places()),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Grid(grid) => grid.label(),
            Self::Ring(ring) => format!("{} 個", ring.count),
        }
    }

    /// 並べられない理由。
    fn refusal(&self, ctx: &ToolCtx<'_>) -> Option<String> {
        if self.total() < 2 {
            return Some(TOO_FEW.to_owned());
        }
        match self {
            Self::Ring(r) if !r.turns && (r.pivot - r.center).is_zero() => {
                Some(ON_ITS_CENTER.to_owned())
            }
            _ => refusal(self.total(), ctx),
        }
    }
}

const SAME_DIRECTION: &str = "元の図形と同じ向きです。離れた向きを指定してください";

/// 打った、円形に並べる全体の角度 [度]。
///
/// # Errors
///
/// 使えない角度のとき。
fn whole_angle(deg: f64) -> Result<f64, String> {
    if !deg.is_finite() || deg.abs() > FULL_TURN {
        return Err(
            "全体の角度は 360 までを指定してください（時計回りは -90 のように負）".to_owned(),
        );
    }
    if !eq_angle(deg.to_radians(), 0.0) {
        return Ok(deg);
    }
    if deg.abs() < FULL_TURN / 2.0 {
        return Err(SAME_DIRECTION.to_owned());
    }
    // わずかに足りない 1 周は、最後の 1 個が元に重なる。
    Ok(FULL_TURN.copysign(deg))
}

const ON_ITS_CENTER: &str =
    "図形の真ん中が中心と重なるので、回さずには並べられません（T で回します）";

/// 片方の向きだけに並べるか。
fn is_single(step: Vec2) -> bool {
    is_zero_len(step.x) || is_zero_len(step.y)
}

/// 前の回の個数のうち、`step` の向きに使うもの。
fn remembered(step: Vec2, s: &ArraySettings) -> Option<Grid> {
    let (columns, rows) = if is_zero_len(step.y) {
        (s.columns, 1)
    } else if is_zero_len(step.x) {
        (1, s.rows)
    } else {
        (s.columns, s.rows)
    };
    let grid = Grid {
        step,
        columns,
        rows,
    };
    (grid.total() >= 2).then_some(grid)
}

impl ArrayTool {
    fn is_polar(&self, s: &ToolSettings) -> bool {
        self.polar.unwrap_or(s.array.polar)
    }

    fn turns(&self, s: &ToolSettings) -> bool {
        self.turns.unwrap_or(s.array.turns)
    }

    fn sweep_deg(&self, s: &ToolSettings) -> f64 {
        self.sweep_deg.unwrap_or(s.array.sweep_deg)
    }

    fn ring(&self, center: Point2, count: u32, ctx: &ToolCtx<'_>) -> Ring {
        Ring {
            center,
            count,
            sweep: self.sweep_deg(&ctx.settings).to_radians(),
            turns: self.turns(&ctx.settings),
            pivot: extent(ctx).map_or(center, |b| b.center()),
        }
    }

    /// `center` から見て、元の図形からカーソルまでの角度（反時計回り、0 以上 1 周未満）。
    fn angle_to(center: Point2, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<f64> {
        let to = (cursor - center).normalized()?.angle();
        let pivot = extent(ctx).and_then(|b| (b.center() - center).normalized());
        Some(wrap_2pi(to - pivot.map_or(0.0, Vec2::angle)))
    }

    /// カーソルの所に次の 1 個が来る個数の、円形の並び。
    fn ring_through(&self, center: Point2, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<Ring> {
        let ring = self.ring(center, 2, ctx);
        let angle = Self::angle_to(center, cursor, ctx)?;
        let whole = ring.sweep.abs();
        let count = if whole >= TAU {
            to_count(TAU / angle.min(TAU - angle))
        } else {
            let angle = if ring.sweep < 0.0 { TAU - angle } else { angle };
            to_count(whole / angle).saturating_add(1)
        };
        Some(Ring {
            count: count.max(2),
            ..ring
        })
    }

    /// いま決めたら置くもの。`typed` は打った数。
    fn plan(
        &self,
        typed: Option<f64>,
        cursor: Option<Point2>,
        ctx: &ToolCtx<'_>,
    ) -> Result<Option<Plan>, String> {
        let typed = typed.map(typed_count).transpose()?;
        let grid = match self.stage {
            Stage::Anchor | Stage::Spacing { .. } | Stage::Sweep { .. } => None,
            Stage::Columns { base, step } => match (typed, cursor) {
                (Some(n), _) if is_zero_len(step.x) => Some(Grid {
                    step,
                    columns: 1,
                    rows: n,
                }),
                (typed, cursor) => {
                    let rows = cursor.map_or((step.y, 1), |c| along(base.y, c.y, step.y));
                    let columns = match (typed, cursor) {
                        (Some(n), _) => Some((step.x, n)),
                        (None, cursor) => cursor.map(|c| along(base.x, c.x, step.x)),
                    };
                    columns.map(|(x, columns)| Grid {
                        step: Vec2::new(x, rows.0),
                        columns,
                        rows: rows.1,
                    })
                }
            },
            Stage::Rows {
                base,
                step,
                columns,
            } => {
                let rows = match typed {
                    Some(n) => Some((step.y, n)),
                    None => cursor.map(|c| along(base.y, c.y, step.y)),
                };
                rows.map(|(y, rows)| Grid {
                    step: Vec2::new(step.x, y),
                    columns,
                    rows,
                })
            }
            Stage::Around { center } => {
                let ring = match typed {
                    Some(count) => Some(self.ring(center, count, ctx)),
                    None => cursor.and_then(|c| self.ring_through(center, c, ctx)),
                };
                return Ok(ring.map(Plan::Ring));
            }
        };
        Ok(grid.map(Plan::Grid))
    }

    /// 並べて終わる。
    fn finish(&self, plan: &Plan, ctx: &ToolCtx<'_>) -> StepOutcome {
        let sources = ctx.selection.to_vec();
        if sources.is_empty() {
            return StepOutcome::Finish;
        }
        if let Some(why) = plan.refusal(ctx) {
            return StepOutcome::Reject(why);
        }
        let mut settings = ctx.settings;
        let kept = &mut settings.array;
        let note = match plan {
            Plan::Grid(grid) => {
                kept.polar = false;
                kept.spacing_x = grid.step.x;
                kept.spacing_y = grid.step.y;
                // 片方の向きだけに並べたときは、もう片方の数はそのまま。
                if !is_zero_len(grid.step.x) {
                    kept.columns = grid.columns;
                }
                if !is_zero_len(grid.step.y) {
                    kept.rows = grid.rows;
                }
                format!("{}に並べました", grid.label())
            }
            Plan::Ring(ring) => {
                kept.polar = true;
                kept.around = ring.count;
                kept.sweep_deg = self.sweep_deg(&ctx.settings);
                kept.turns = ring.turns;
                format!("{} 個を円形に並べました", ring.count)
            }
        };
        let places = plan.places().into_iter().map(|(place, _)| place).collect();
        let cmd = ArrayEntities::new("ARRAY", sources, places);
        StepOutcome::ApplyRememberAndFinish(Box::new(cmd), settings, note)
    }

    fn take_spacing(&mut self, base: Point2, step: Vec2) -> StepOutcome {
        if step.is_zero() {
            return StepOutcome::Reject(
                "基点と同じ点です。隣の 1 個の位置を指定してください".to_owned(),
            );
        }
        self.stage = Stage::Columns { base, step };
        StepOutcome::Continue
    }

    /// 個数の段階で、点か数を受け取る。
    fn take_count(
        &mut self,
        typed: Option<f64>,
        point: Option<Point2>,
        ctx: &ToolCtx<'_>,
    ) -> StepOutcome {
        if let (Stage::Columns { base, step }, Some(n)) = (self.stage, typed) {
            if !is_single(step) {
                return match typed_count(n) {
                    Ok(columns) => {
                        if let Some(why) = refusal(u64::from(columns), ctx) {
                            return StepOutcome::Reject(why);
                        }
                        // 端の列が置けないなら、行の数を聞く前に言う。
                        let end = Motion::shift(Vec2::new(step.x * f64::from(columns - 1), 0.0));
                        let last = transformed_selection(ctx, |g| end.apply(g));
                        if let Err(why) = check_range(&last, ctx.doc) {
                            return StepOutcome::Reject(why);
                        }
                        self.stage = Stage::Rows {
                            base,
                            step,
                            columns,
                        };
                        StepOutcome::Continue
                    }
                    Err(why) => StepOutcome::Reject(why),
                };
            }
        }
        match self.plan(typed, point, ctx) {
            Ok(Some(plan)) => self.finish(&plan, ctx),
            Ok(None) => StepOutcome::Reject("中心から離れた所を指定してください".to_owned()),
            Err(why) => StepOutcome::Reject(why),
        }
    }

    /// 点で指した、円形の全体の角度 [度]。中心と同じ点なら `None`。
    ///
    /// # Errors
    ///
    /// 元の図形と同じ向きのとき。画面で 1px も離れていなければ、同じ向きを指したとみなす。そのまま通すと、
    /// ごくわずかな角度か、1 周にわずかに足りない角度になり、複写が元に重なる。
    fn pointed_sweep(
        center: Point2,
        cursor: Point2,
        ctx: &ToolCtx<'_>,
    ) -> Option<Result<f64, String>> {
        let angle = Self::angle_to(center, cursor, ctx)?;
        let (off, ahead) = angle.sin_cos();
        let is_same = ahead > 0.0 && off.abs() * center.dist(cursor) <= ctx.px_len;
        if is_same || eq_angle(angle, 0.0) {
            return Some(Err(SAME_DIRECTION.to_owned()));
        }
        Some(Ok(angle.to_degrees()))
    }

    /// いま決めたらなる、円形の全体の角度 [度]。
    fn sweep_now(center: Point2, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<Result<f64, String>> {
        match ctx.typed {
            Some(deg) => Some(whole_angle(deg)),
            None => Self::pointed_sweep(center, cursor, ctx),
        }
    }

    fn take_sweep(&mut self, center: Point2, deg: Result<f64, String>) -> StepOutcome {
        match deg {
            Ok(deg) => {
                self.sweep_deg = Some(deg);
                self.stage = Stage::Around { center };
                StepOutcome::Continue
            }
            Err(why) => StepOutcome::Reject(why),
        }
    }

    /// 空の `Enter`。前の回の値があれば、それで進む。
    fn enter(&mut self, ctx: &ToolCtx<'_>) -> StepOutcome {
        let kept = ctx.settings.array;
        match self.stage {
            Stage::Anchor => StepOutcome::Finish,
            Stage::Spacing { base } => {
                let step = Vec2::new(kept.spacing_x, kept.spacing_y);
                if step.is_zero() {
                    return StepOutcome::Finish;
                }
                self.take_spacing(base, step)
            }
            Stage::Columns { step, .. } => match remembered(step, &kept) {
                Some(grid) => self.finish(&Plan::Grid(grid), ctx),
                None => StepOutcome::Finish,
            },
            Stage::Rows { step, columns, .. } => {
                let rows = kept.rows.max(1);
                let grid = Grid {
                    step,
                    columns,
                    rows,
                };
                self.finish(&Plan::Grid(grid), ctx)
            }
            Stage::Around { .. } if kept.around < 2 => StepOutcome::Finish,
            Stage::Around { center } => {
                self.finish(&Plan::Ring(self.ring(center, kept.around, ctx)), ctx)
            }
            Stage::Sweep { center } => self.take_sweep(center, Ok(self.sweep_deg(&ctx.settings))),
        }
    }

    fn option(&mut self, word: &str, ctx: &ToolCtx<'_>) -> StepOutcome {
        let is_polar = self.is_polar(&ctx.settings);
        match (word, self.stage) {
            ("P", Stage::Anchor) if !is_polar => self.polar = Some(true),
            ("R", Stage::Anchor) if is_polar => self.polar = Some(false),
            ("A", Stage::Around { center }) => self.stage = Stage::Sweep { center },
            ("T", Stage::Around { .. }) => self.turns = Some(!self.turns(&ctx.settings)),
            _ => return StepOutcome::Reject(format!("不明なオプションです: {word}")),
        }
        StepOutcome::Continue
    }
}

impl Tool for ArrayTool {
    fn name(&self) -> &'static str {
        "ARRAY"
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let kept = settings.array;
        match self.stage {
            Stage::Anchor if self.is_polar(settings) => {
                "並べる円の中心点を指定 [縦横(R)]:".to_owned()
            }
            Stage::Anchor => "基点を指定 [円形(P)]:".to_owned(),
            Stage::Spacing { .. } => {
                let (x, y) = (fmt_compact(kept.spacing_x), fmt_compact(kept.spacing_y));
                if Vec2::new(kept.spacing_x, kept.spacing_y).is_zero() {
                    "隣の 1 個の位置を指定:".to_owned()
                } else {
                    format!("隣の 1 個の位置を指定 <Enter で 間隔 {x},{y}>:")
                }
            }
            Stage::Columns { step, .. } => {
                let last = remembered(step, &kept).map(|grid| grid.label());
                match (is_single(step), last) {
                    (true, None) => "個数か、端の位置を指定:".to_owned(),
                    (true, Some(n)) => format!("個数か、端の位置を指定 <Enter で {n}>:"),
                    (false, None) => "列の数か、端の位置を指定:".to_owned(),
                    (false, Some(n)) => format!("列の数か、端の位置を指定 <Enter で {n}>:"),
                }
            }
            Stage::Rows { columns, .. } => {
                let rows = kept.rows.max(1);
                format!("行の数か、端の位置を指定（{columns} 列） <Enter で {rows} 行>:")
            }
            Stage::Around { .. } => {
                let a = fmt_short(self.sweep_deg(settings));
                let t = if self.turns(settings) {
                    "オン"
                } else {
                    "オフ"
                };
                if kept.around < 2 {
                    format!("個数か、次の 1 個の位置を指定 [全体の角度(A)={a}/図形も回す(T)={t}]:")
                } else {
                    let n = kept.around;
                    format!("個数か、次の 1 個の位置を指定 [全体の角度(A)={a}/図形も回す(T)={t}] <Enter で {n} 個>:")
                }
            }
            Stage::Sweep { .. } => {
                let a = fmt_short(self.sweep_deg(settings));
                format!("全体の角度か、最後の 1 個の位置を指定 <Enter で {a} のまま>:")
            }
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        match self.stage {
            Stage::Anchor => None,
            Stage::Spacing { base } | Stage::Columns { base, .. } | Stage::Rows { base, .. } => {
                Some(base)
            }
            Stage::Around { center } | Stage::Sweep { center } => Some(center),
        }
    }

    fn dimension_base(&self) -> Option<Point2> {
        match self.stage {
            Stage::Spacing { base } => Some(base),
            _ => None,
        }
    }

    /// 個数の段階のカーソルは、いちばん近い個数を決めるだけなので、水平・垂直に寄せない（寄せると、縦横に
    /// 並べられない）。
    fn tracking_base(&self) -> Option<Point2> {
        match self.stage {
            Stage::Spacing { base } => Some(base),
            Stage::Sweep { center } => Some(center),
            _ => None,
        }
    }

    fn click_confirms_typed(&self) -> bool {
        !matches!(self.stage, Stage::Anchor | Stage::Spacing { .. })
    }

    fn asks_option(&self) -> bool {
        matches!(self.stage, Stage::Sweep { .. })
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (input, self.stage) {
            (StepInput::SelectionReady, _) => StepOutcome::Continue,
            (StepInput::Enter, _) => self.enter(ctx),
            (StepInput::Word(w), _) => self.option(&w, ctx),
            (StepInput::Entity { .. }, _) => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            (StepInput::Number(_), Stage::Anchor | Stage::Spacing { .. }) => {
                StepOutcome::Reject("点を指定してください".to_owned())
            }
            (StepInput::Point(p), Stage::Anchor) => {
                self.stage = if self.is_polar(&ctx.settings) {
                    Stage::Around { center: p }
                } else {
                    Stage::Spacing { base: p }
                };
                StepOutcome::Continue
            }
            (StepInput::Point(p), Stage::Spacing { base }) => {
                self.take_spacing(base, spacing(base, p, ctx))
            }
            (StepInput::Point(p), Stage::Sweep { center }) => {
                match Self::pointed_sweep(center, p, ctx) {
                    Some(deg) => self.take_sweep(center, deg),
                    None => StepOutcome::Reject("中心と同じ点です".to_owned()),
                }
            }
            (StepInput::Number(deg), Stage::Sweep { center }) => {
                self.take_sweep(center, whole_angle(deg))
            }
            (StepInput::Point(p), _) => self.take_count(None, Some(p), ctx),
            (StepInput::Number(n), _) => self.take_count(Some(n), ctx.cursor, ctx),
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let plan = match self.stage {
            Stage::Spacing { base } => {
                let step = spacing(base, cursor, ctx);
                let many = |v: f64| if is_zero_len(v) { 1 } else { 2 };
                let (columns, rows) = (many(step.x), many(step.y));
                Some(Plan::Grid(Grid {
                    step,
                    columns,
                    rows,
                }))
            }
            Stage::Sweep { center } => {
                let deg = Self::sweep_now(center, cursor, ctx).and_then(Result::ok);
                deg.map(|d| {
                    let count = ctx.settings.array.around.max(2);
                    let ring = self.ring(center, count, ctx);
                    Plan::Ring(Ring {
                        sweep: d.to_radians(),
                        ..ring
                    })
                })
            }
            _ => self.plan(ctx.typed, Some(cursor), ctx).ok().flatten(),
        };
        let plan = plan.filter(|plan| plan.refusal(ctx).is_none());
        plan.map_or_else(Vec::new, |plan| ghosts(&plan.places(), ctx))
    }

    fn guides(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Line> {
        match self.stage {
            Stage::Around { center } | Stage::Sweep { center } => {
                let pivot = extent(ctx).map(|b| Line::new(center, b.center()));
                let mut lines: Vec<Line> = pivot.into_iter().collect();
                if ctx.typed.is_none() {
                    lines.push(Line::new(center, cursor));
                }
                lines
            }
            _ => Vec::new(),
        }
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        match self.stage {
            Stage::Anchor => None,
            Stage::Spacing { base } => {
                let step = spacing(base, cursor, ctx);
                let (x, y) = (fmt_compact(step.x), fmt_compact(step.y));
                Some(format!("間隔 {x}, {y}"))
            }
            Stage::Sweep { center } => Some(match Self::sweep_now(center, cursor, ctx)? {
                Ok(deg) => format!("全体の角度 {}°", fmt_compact(deg)),
                Err(why) => why,
            }),
            _ => {
                let plan = match self.plan(ctx.typed, Some(cursor), ctx) {
                    Ok(plan) => plan?,
                    Err(why) => return Some(why),
                };
                if plan.total() < 2 {
                    return Some(plan.label());
                }
                Some(plan.refusal(ctx).unwrap_or_else(|| plan.label()))
            }
        }
    }
}
