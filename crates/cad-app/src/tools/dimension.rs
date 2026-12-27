//! 寸法を付ける `DIM`（Issue #9、ADR-0069）。
//!
//! 図形をクリック → 位置をクリック、または 2 点 → 位置。どちらの入口かは、クリックした所で決まる
//! （端点などに吸い付いていれば点、図形の途中なら図形。[`Tool::takes_shape`]）。
//! 何を測るかと、カーソルの位置から形を決める計算は [`measure`] にある。

pub mod edit;
mod measure;
mod narrow;

use cad_core::command::{AddEntities, MacroCommand, ReplaceGeometries, SetDrawingSettings};
use cad_core::dimension::{DimShape, DimStyle, Dimension, TextPlace};
use cad_core::geom::{Line, Point2};
use cad_core::settings::DrawingSettings;
use cad_core::snap::SnapKind;
use cad_core::{CadError, Command, Entity, EntityId, Geometry};

use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::coord;
use crate::cmdline::dimension::{DimKind, NEEDS_CURSOR};
use crate::properties::fmt_short;
use measure::{distance_of, line_up, resized, target_of, Chain, Target, Turn};

pub use measure::{first_scale, FrameCache};

/// 近くの寸法線に吸い付く範囲 [px]。
const LINE_UP_PX: f64 = 8.0;
/// 選んだ線に近すぎて、置く所を指したとはみなさない範囲 [px]。
const MIN_REACH_PX: f64 = 5.0;

/// そろえた相手の端 `from` から、`dim` の近いほうの端までの補助線。
fn guide_from(from: Point2, dim: &Dimension) -> Line {
    let ends = dim.line_ends();
    let near = if ends[0].dist(from) <= ends[1].dist(from) {
        ends[0]
    } else {
        ends[1]
    };
    Line::new(from, near)
}

/// つまみで動かしている寸法 `dim`（寸法線は動かした先）を、付けるときと同じ決まりで近くの寸法線へそろえる。
///
/// 寸法線の新しい位置と、そろえた相手までの補助線。`held` は一緒に動かしている寸法。
pub(super) fn line_up_held(
    dim: &Dimension,
    held: &[EntityId],
    ctx: &ToolCtx<'_>,
) -> Option<(Point2, Option<Line>)> {
    let reach = LINE_UP_PX * ctx.px_len;
    let (to, from) = line_up(ctx.doc, held, &dim.shape, &dim.style, reach)?;
    let guide = from.map(|from| guide_from(from, &dim.with_line_at(to)));
    Some((to, guide))
}

const TOO_CLOSE: &str = "測る線に近すぎます。寸法線を置く側へカーソルを動かしてください";
const BAD_SCALE: &str = "尺度は 1:100 なら 100、2:1 なら 2:1 のように指定してください";

/// どの寸法を付けるか。`DIMRADIUS` などの、種類を決めて始めるコマンドで使う。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    /// 指したもので決まる（`DIM`）。
    #[default]
    Any,
    /// 水平・垂直の長さ。
    Straight,
    /// 2 点に平行な長さ。
    Aligned,
    Radius,
    Diameter,
    Angle,
}

/// いまの段階。
#[derive(Clone, Debug, PartialEq)]
enum Stage {
    /// 測る図形か、1 点目を待つ。`chain` があれば、続きの点も受け取る。
    Start { chain: Option<Chain> },
    /// 2 点目を待つ。
    Second { a: Point2 },
    /// 角度の 2 本目の線を待つ（`DIMANGULAR`）。
    SecondLine { first: Line },
    /// 寸法線の位置を待つ。
    Place { target: Target, turn: Option<Turn> },
    /// ひな形を待つ。終わったら `back` へ。
    Template { back: Box<Stage> },
    /// 尺度を待つ。
    Scale { back: Box<Stage> },
    /// 今ある寸法と文字も `scale` に合わせるかを待つ。
    Resize { scale: f64, back: Box<Stage> },
}

/// 寸法を付ける。`Enter` で終えるまで、何個でも続けて付ける。
#[derive(Clone, Debug)]
pub struct DimTool {
    kind: Kind,
    stage: Stage,
    /// 次のクリックを、図形の上でも点として使う（`P`）。
    points_only: bool,
    /// 続けて付ける寸法を、反対の端から測って段を重ねる（`B`）。
    stacks: bool,
    /// 次に置く寸法のひな形。1 つ置いたら忘れる。
    template: Option<String>,
}

impl Default for DimTool {
    fn default() -> Self {
        Self::of(Kind::Any)
    }
}

impl DimTool {
    fn of(kind: Kind) -> Self {
        Self {
            kind,
            stage: Stage::Start { chain: None },
            points_only: false,
            stacks: false,
            template: None,
        }
    }

    /// 水平・垂直の長さだけ（`DIMLINEAR`）。
    #[must_use]
    pub fn linear() -> Self {
        Self::of(Kind::Straight)
    }

    /// 平行な長さだけ（`DIMALIGNED`）。
    #[must_use]
    pub fn aligned() -> Self {
        Self::of(Kind::Aligned)
    }

    /// 半径だけ（`DIMRADIUS`）。
    #[must_use]
    pub fn radius() -> Self {
        Self::of(Kind::Radius)
    }

    /// 直径だけ（`DIMDIAMETER`）。
    #[must_use]
    pub fn diameter() -> Self {
        Self::of(Kind::Diameter)
    }

    /// 角度だけ（`DIMANGULAR`）。
    #[must_use]
    pub fn angular() -> Self {
        Self::of(Kind::Angle)
    }

    /// これから置く寸法の見た目。
    fn style(ctx: &ToolCtx<'_>) -> DimStyle {
        ctx.doc.settings().dim_style.unwrap_or(DimStyle {
            scale: first_scale(ctx.px_len),
            ..DimStyle::default()
        })
    }

    /// クリックした図形 `entity` で、次に進む段階。この段階で使わない図形なら `None`。
    fn after_shape(&self, entity: &Entity, at: Point2, ctx: &ToolCtx<'_>) -> Option<Stage> {
        let mut target = target_of(ctx, entity, at)?;
        let line = target.line();
        match (&self.stage, self.kind) {
            (Stage::Start { .. }, Kind::Angle) => line.map(|first| Stage::SecondLine { first }),
            (Stage::Start { .. }, kind) => {
                match (&mut target, kind) {
                    (Target::Round { is_diameter, .. }, Kind::Radius) => *is_diameter = false,
                    (Target::Round { is_diameter, .. }, Kind::Diameter) => *is_diameter = true,
                    (_, Kind::Any) | (Target::Span { .. }, Kind::Straight | Kind::Aligned) => {}
                    _ => return None,
                }
                Some(Stage::Place { target, turn: None })
            }
            (Stage::SecondLine { first }, _) => {
                let target = Target::between(*first, line?)?;
                matches!(target, Target::Corner { .. })
                    .then_some(Stage::Place { target, turn: None })
            }
            (Stage::Place { target, .. }, Kind::Any) => {
                let target = Target::between(target.line()?, line?)?;
                Some(Stage::Place { target, turn: None })
            }
            _ => None,
        }
    }

    /// 測る向き。種類を決めて始めたときは、それで決まる。
    fn turn(&self, target: &Target, turn: Option<Turn>, at: Point2) -> Option<Turn> {
        match (self.kind, target) {
            (Kind::Aligned, _) => Some(Turn::Aligned),
            (Kind::Straight, Target::Span { a, b, .. }) => {
                turn.or_else(|| Some(measure::straight_turn(*a, *b, at)))
            }
            _ => turn,
        }
    }

    /// カーソルが `at` のときに置く寸法と、そろえた相手までの補助線。
    fn plan(
        &self,
        target: &Target,
        turn: Option<Turn>,
        at: Point2,
        typed: Option<f64>,
        ctx: &ToolCtx<'_>,
    ) -> Option<(Dimension, Option<Line>)> {
        let style = Self::style(ctx);
        let turn = self.turn(target, turn, at);
        let mut shape = target.shape(at, turn, typed, ctx.px_len)?;
        let mut guide = None;
        // 打った値と座標、吸い付いた点は、そのまま使う。
        let is_free = ctx.cursor.is_some_and(|c| c.eq_tol(at)) && ctx.snapped.is_none();
        if typed.is_none() && is_free {
            let reach = LINE_UP_PX * ctx.px_len;
            if let Some((to, from)) = line_up(ctx.doc, &[], &shape, &style, reach) {
                if let DimShape::Linear { line_at, .. } = &mut shape {
                    *line_at = to;
                }
                guide = from;
            }
        }
        let mut dim = self.dimension(shape, style);
        dim.text_at = target.text_at(at);
        let guide = guide.map(|from| guide_from(from, &dim));
        Some((dim, guide))
    }

    fn dimension(&self, shape: DimShape, style: DimStyle) -> Dimension {
        Dimension {
            text: self.template.clone(),
            ..Dimension::new(shape, style)
        }
    }

    /// 図面に入れて `next` へ進む。
    ///
    /// 図面にまだ尺度が無ければ、使った尺度もいっしょに決める（同じ 1 回の取り消し）。
    fn place(&mut self, dim: Dimension, next: Option<Chain>, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let Err(e) = dim.validate() {
            return StepOutcome::Reject(match e {
                CadError::DegenerateGeometry(why) => why.to_owned(),
                other => other.to_string(),
            });
        }
        let style = dim.style;
        let raised = narrow::raised(ctx.doc, &dim);
        let entity = Entity::new(Geometry::Dimension(Box::new(dim)), ctx.layer);
        let add = AddEntities::one(self.name(), entity);
        self.stage = Stage::Start { chain: next };
        self.points_only = false;
        self.template = None;
        let mut all: Vec<Box<dyn Command>> = Vec::new();
        if ctx.doc.settings().dim_style.is_none() {
            all.push(Box::new(self.settle(style)));
        }
        if !raised.is_empty() {
            all.push(Box::new(ReplaceGeometries::new(self.name(), raised)));
        }
        if all.is_empty() {
            return StepOutcome::ApplyAndContinue(Box::new(add));
        }
        all.push(Box::new(add));
        StepOutcome::ApplyAndContinue(Box::new(MacroCommand::new(self.name(), all)))
    }

    /// これから置く寸法の見た目を `style` にするコマンド。
    fn settle(&self, style: DimStyle) -> SetDrawingSettings {
        let settings = DrawingSettings {
            dim_style: Some(style),
        };
        SetDrawingSettings::new(self.name(), settings)
    }

    /// 文字の位置を、次のもの（線の上 → 線の間 → 線の間に水平）に変える。
    fn next_text_place(&self, ctx: &ToolCtx<'_>) -> StepOutcome {
        let style = Self::style(ctx);
        let text_place = match style.text_place {
            TextPlace::Above => TextPlace::Between,
            TextPlace::Between => TextPlace::Level,
            TextPlace::Level => TextPlace::Above,
        };
        let command = self.settle(DimStyle {
            text_place,
            ..style
        });
        let note = format!("寸法の文字の位置: {}（L で変更）", text_place.label());
        StepOutcome::ApplyContinueAndTell(Box::new(command), note)
    }

    /// 寸法線の位置を決めた。
    fn place_at(&mut self, at: Point2, typed: Option<f64>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let Stage::Place { target, turn } = self.stage.clone() else {
            return StepOutcome::Continue;
        };
        let Some((dim, _)) = self.plan(&target, turn, at, typed, ctx) else {
            return StepOutcome::Reject("寸法線の位置が決まりません".to_owned());
        };
        let next = match target {
            // 線の間の距離には、続きの点が無い。
            Target::Span { .. } => Chain::after(&dim.shape),
            _ => None,
        };
        self.place(dim, next, ctx)
    }

    /// 1 点目か、続きの点。
    fn first_point(&mut self, p: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        let style = Self::style(ctx);
        let next = match &self.stage {
            Stage::Start { chain: Some(chain) } => chain.next(p, self.stacks, &style),
            _ => None,
        };
        if let Some((shape, next)) = next {
            return self.place(self.dimension(shape, style), Some(next), ctx);
        }
        // もう寸法のある範囲の中の点なら、そこから測り直す（全体の寸法など）。
        self.stage = Stage::Second { a: p };
        self.points_only = false;
        StepOutcome::Continue
    }

    fn second_point(&mut self, a: Point2, b: Point2) -> StepOutcome {
        if a.eq_tol(b) {
            return StepOutcome::Reject("同じ点が指定されました".to_owned());
        }
        let target = Target::Span {
            a,
            b,
            on_line: false,
        };
        self.stage = Stage::Place { target, turn: None };
        self.points_only = false;
        StepOutcome::Continue
    }

    /// オプション。
    fn option(&mut self, word: &str) -> StepOutcome {
        let wants_turn = |t| match word {
            "H" => Some(Turn::Horizontal),
            "V" => Some(Turn::Vertical),
            "A" => Some(Turn::Aligned),
            _ => t,
        };
        let has_turns = self.kind != Kind::Aligned;
        let (kind, mixes) = (self.kind, self.mixes_shapes());
        match (&mut self.stage, word) {
            (stage, "T") => {
                let back = Box::new(stage.clone());
                *stage = Stage::Template { back };
            }
            (stage, "S") => {
                let back = Box::new(stage.clone());
                *stage = Stage::Scale { back };
            }
            (Stage::Start { chain: Some(_) }, "B") => self.stacks = !self.stacks,
            (Stage::Start { .. } | Stage::Second { .. }, "P") if mixes => {
                self.points_only = !self.points_only;
            }
            (
                Stage::Place {
                    target: Target::Span { .. },
                    turn,
                },
                "H" | "V" | "A",
            ) if has_turns && !(word == "A" && kind == Kind::Straight) => {
                let wanted = wants_turn(None);
                // もう一度押すと、カーソルで決まるように戻る。
                *turn = if *turn == wanted { None } else { wanted };
            }
            (
                Stage::Place {
                    target: Target::Round { is_diameter, .. },
                    ..
                },
                "R" | "D",
            ) if kind == Kind::Any => *is_diameter = word == "D",
            _ => return StepOutcome::Reject(format!("不明なオプションです: {word}")),
        }
        StepOutcome::Continue
    }

    /// 点と図形のどちらも受け取る種類か。
    fn mixes_shapes(&self) -> bool {
        matches!(self.kind, Kind::Any | Kind::Straight | Kind::Aligned)
    }

    /// 段階を `back` に戻す。
    fn return_to(&mut self, back: &Stage) -> StepOutcome {
        self.stage = back.clone();
        StepOutcome::Continue
    }

    /// 尺度を決めた。大きさの違う寸法や文字が図面にあれば、合わせるかを聞く。
    fn set_scale(&mut self, scale: f64, back: &Stage, ctx: &ToolCtx<'_>) -> StepOutcome {
        let style = DimStyle {
            scale,
            ..Self::style(ctx)
        };
        if !scale.is_finite() || style.validate().is_err() {
            return StepOutcome::Reject(BAD_SCALE.to_owned());
        }
        if !resized(ctx, scale_of(ctx), scale).is_empty() {
            self.stage = Stage::Resize {
                scale,
                back: Box::new(back.clone()),
            };
            return StepOutcome::Continue;
        }
        self.stage = back.clone();
        StepOutcome::ApplyAndContinue(Box::new(self.settle(style)))
    }

    /// 尺度を決め、`all` なら今ある寸法と文字も合わせる。1 回の取り消しで両方戻る。
    fn resize(&mut self, scale: f64, back: &Stage, all: bool, ctx: &ToolCtx<'_>) -> StepOutcome {
        let style = DimStyle {
            scale,
            ..Self::style(ctx)
        };
        let mut commands: Vec<Box<dyn Command>> = vec![Box::new(self.settle(style))];
        if all {
            let shapes = resized(ctx, scale_of(ctx), scale);
            commands.push(Box::new(ReplaceGeometries::new(self.name(), shapes)));
        }
        self.stage = back.clone();
        StepOutcome::ApplyAndContinue(Box::new(MacroCommand::new(self.name(), commands)))
    }

    /// 見本を出す段階（ひな形と尺度を聞いている間は、聞く前の段階）。
    fn shown_stage(&self) -> &Stage {
        match &self.stage {
            Stage::Template { back } | Stage::Scale { back } | Stage::Resize { back, .. } => back,
            stage => stage,
        }
    }

    /// カーソルが `cursor` のときに見せる寸法と、補助線。
    fn sample(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<(Dimension, Option<Line>)> {
        // 図形に乗せている。クリックしたら進む段階の見本を出す。
        let pointed = ctx.pointed.and_then(|(id, at)| {
            let entity = ctx.doc.entities().get(id)?;
            Some((self.after_shape(entity, at, ctx)?, at))
        });
        if let Some((Stage::Place { target, turn }, at)) = pointed {
            let at = target.sample_at(at, &Self::style(ctx));
            return self.plan(&target, turn, at, None, ctx);
        }
        match self.shown_stage() {
            Stage::Start { chain: Some(chain) } => {
                let style = Self::style(ctx);
                let (shape, _) = chain.next(cursor, self.stacks, &style)?;
                Some((self.dimension(shape, style), None))
            }
            Stage::Second { a } => {
                let target = Target::Span {
                    a: *a,
                    b: cursor,
                    on_line: false,
                };
                let at = Target::Span {
                    a: *a,
                    b: cursor,
                    on_line: true,
                }
                .sample_at(*a, &Self::style(ctx));
                self.plan(&target, Some(Turn::Aligned), at, None, ctx)
            }
            Stage::Place { target, turn } => self.plan(target, *turn, cursor, self.typed(ctx), ctx),
            _ => None,
        }
    }

    /// 打ちかけの、測る線からの離れ。
    fn typed(&self, ctx: &ToolCtx<'_>) -> Option<f64> {
        ctx.typed.filter(|d| self.takes_distance() && *d > 0.0)
    }
}

/// いま決まっている尺度。
fn scale_of(ctx: &ToolCtx<'_>) -> Option<f64> {
    ctx.doc.settings().dim_style.map(|s| s.scale)
}

/// `1:100` のような書き方の尺度。1 より大きく描く図では `2:1`。
#[must_use]
pub fn scale_text(scale: f64) -> String {
    if scale >= 1.0 {
        format!("1:{}", fmt_short(scale))
    } else {
        format!("{}:1", fmt_short(1.0 / scale))
    }
}

/// 打った尺度（`1:50`・`2:1`）。数だけの `100` は、数値として届く。
fn parse_scale(word: &str) -> Option<f64> {
    let (paper, drawing) = word.split_once([':', '/'])?;
    let read = |s: &str| s.trim().parse::<f64>().ok().filter(|v| *v > 0.0);
    Some(read(drawing)? / read(paper)?)
}

/// 打ちにくい記号の書き方（AutoCAD と同じ `%%C` など）を直す。
fn read_template(typed: &str) -> Option<String> {
    let mut out = typed.trim().to_owned();
    for (code, symbol) in [("%%c", "φ"), ("%%d", "°"), ("%%p", "±")] {
        out = out
            .replace(code, symbol)
            .replace(&code.to_uppercase(), symbol);
    }
    // 全角で打った `＜＞` も、測った値にする。
    let out = out.replace("＜＞", "<>");
    (!out.is_empty() && out != "<>").then_some(out)
}

impl Tool for DimTool {
    fn name(&self) -> &'static str {
        match self.kind {
            Kind::Any => "DIM",
            Kind::Straight => "DIMLINEAR",
            Kind::Aligned => "DIMALIGNED",
            Kind::Radius => "DIMRADIUS",
            Kind::Diameter => "DIMDIAMETER",
            Kind::Angle => "DIMANGULAR",
        }
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let l = settings.dim_text_place.label();
        let on = |on: bool| if on { "オン" } else { "オフ" };
        let (p, b) = (on(self.points_only), on(self.stacks));
        match &self.stage {
            Stage::Start { chain: None } => match self.kind {
                Kind::Radius => {
                    format!("半径を付ける円か円弧をクリック [文字(T)/尺度(S)/文字の位置(L)={l}] <Enter で終了>:")
                }
                Kind::Diameter => {
                    format!("直径を付ける円か円弧をクリック [文字(T)/尺度(S)/文字の位置(L)={l}] <Enter で終了>:")
                }
                Kind::Angle => {
                    format!("角度の 1 本目の線をクリック [文字(T)/尺度(S)/文字の位置(L)={l}] <Enter で終了>:")
                }
                _ => format!(
                    "測る図形か 1 点目を指定 [点だけ(P)={p}/文字(T)/尺度(S)/文字の位置(L)={l}] <Enter で終了>:"
                ),
            },
            Stage::Start { chain: Some(_) } => {
                format!(
                    "続く点か図形を指定 [段を重ねる(B)={b}/点だけ(P)={p}/文字の位置(L)={l}] <Enter で最初へ>:"
                )
            }
            Stage::Second { .. } => {
                format!("寸法の 2 点目を指定 [文字(T)/尺度(S)/文字の位置(L)={l}]:")
            }
            Stage::SecondLine { .. } => {
                format!("角度の 2 本目の線をクリック [文字(T)/尺度(S)/文字の位置(L)={l}]:")
            }
            Stage::Place { target, turn } => {
                let way = match turn {
                    None => "向きは自動",
                    Some(Turn::Horizontal) => "水平に固定",
                    Some(Turn::Vertical) => "垂直に固定",
                    Some(Turn::Aligned) => "平行に固定",
                };
                match (target, self.kind) {
                    (Target::Span { on_line: true, .. }, Kind::Any) => {
                        format!(
                            "別の線か位置を指定（{way}） [水平(H)/垂直(V)/平行(A)/文字(T)/尺度(S)/文字の位置(L)={l}]:"
                        )
                    }
                    (Target::Span { .. }, Kind::Any) => {
                        format!(
                            "寸法線の位置を指定（{way}） [水平(H)/垂直(V)/平行(A)/文字(T)/尺度(S)/文字の位置(L)={l}]:"
                        )
                    }
                    (Target::Span { .. }, Kind::Straight) => {
                        format!(
                            "寸法線の位置を指定（{way}） [水平(H)/垂直(V)/文字(T)/尺度(S)/文字の位置(L)={l}]:"
                        )
                    }
                    (Target::Round { .. }, Kind::Any) => {
                        format!("寸法の文字を置く点を指定 [半径(R)/直径(D)/文字(T)/尺度(S)/文字の位置(L)={l}]:")
                    }
                    (Target::Round { .. }, _) => {
                        format!("寸法の文字を置く点を指定 [文字(T)/尺度(S)/文字の位置(L)={l}]:")
                    }
                    _ => {
                        format!("寸法線の位置を指定 [文字(T)/尺度(S)/文字の位置(L)={l}]:")
                    }
                }
            }
            Stage::Template { .. } => {
                "寸法の文字を入力（<> が測った値。例 4-<>、<>H7）<Enter で測った値だけ>:".to_owned()
            }
            Stage::Scale { .. } => {
                "寸法の尺度を指定 (1:100 なら 100) <Enter で変えない>:".to_owned()
            }
            Stage::Resize { scale, .. } => {
                let scale = scale_text(*scale);
                format!(
                    "今ある寸法と文字も {scale} の大きさに合わせますか? [はい(Y)/いいえ(N)] <Y>:"
                )
            }
        }
    }

    fn option_hints(&self) -> &'static [(&'static str, &'static str)] {
        // 続けて並べる間のプロンプトは、これを足すと 1280 幅で 1 行に収まらない。
        match self.stage {
            Stage::Start { chain: Some(_) } => &[("T", "文字"), ("S", "尺度")],
            _ => &[],
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.stage {
            Stage::Second { a } => Some(a),
            _ => None,
        }
    }

    fn takes_point(&self) -> bool {
        !self.asks_option()
    }

    fn asks_option(&self) -> bool {
        matches!(
            self.stage,
            Stage::Template { .. } | Stage::Scale { .. } | Stage::Resize { .. }
        )
    }

    /// 種類を決めて始めたときは、図形だけを指す。
    fn wants_entity(&self) -> bool {
        match self.stage {
            Stage::Start { .. } => !self.mixes_shapes(),
            Stage::SecondLine { .. } => true,
            _ => false,
        }
    }

    /// 測れない図形に乗せたら、クリックした後に出るのと同じ理由を出す。測れるなら、見本は寸法のほうで出る。
    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let ctx = &ctx.tool;
        match ctx.doc.entities().get(id) {
            Some(entity) if self.after_shape(entity, at, ctx).is_none() => {
                Err(self.wanted().to_owned())
            }
            _ => Ok(None),
        }
    }

    fn takes_shapes(&self, typed: Option<f64>) -> bool {
        match &self.stage {
            Stage::Start { .. } => !self.points_only && self.mixes_shapes(),
            Stage::Place { target, .. } => {
                self.kind == Kind::Any && typed.is_none() && target.line().is_some()
            }
            _ => false,
        }
    }

    fn takes_shape(&self, entity: &Entity, at: Point2, ctx: &ToolCtx<'_>) -> bool {
        self.after_shape(entity, at, ctx).is_some()
    }

    /// 端点などに吸い付いていれば点。中点は、線の真ん中をクリックしただけのことが多いので図形。四半円点は、
    /// 1 つ目では図形（円の右端や上端をクリックするのがふつうで、直径を付けたい）、続きの点では点。
    fn prefers_shape(&self, snapped: SnapKind) -> bool {
        match snapped {
            SnapKind::Midpoint | SnapKind::Nearest => true,
            SnapKind::Quadrant => matches!(self.stage, Stage::Start { chain: None }),
            _ => false,
        }
    }

    fn wants_raw_text(&self) -> bool {
        matches!(self.stage, Stage::Template { .. })
    }

    /// 測った値の印を消さずに前後へ足せるよう、はじめから入れておく。
    fn first_text(&self) -> Option<String> {
        let text = || self.template.clone().unwrap_or_else(|| "<>".to_owned());
        self.wants_raw_text().then(text)
    }

    fn reads_ratio(&self, typed: &str) -> bool {
        matches!(self.stage, Stage::Scale { .. })
            && parse_scale(&coord::normalize_ascii(typed)).is_some()
    }

    fn takes_distance(&self) -> bool {
        matches!(
            self.stage,
            Stage::Place {
                target: Target::Span { .. } | Target::Corner { .. },
                ..
            }
        )
    }

    fn dimension_kind(&self) -> DimKind {
        match self.stage {
            Stage::Place {
                target: Target::Corner { .. },
                ..
            } => DimKind::Radius,
            _ => DimKind::Distance,
        }
    }

    fn distance_now(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<f64> {
        let Stage::Place { target, turn } = &self.stage else {
            return None;
        };
        let (dim, _) = self.plan(target, *turn, cursor?, self.typed(ctx), ctx)?;
        distance_of(&dim.shape)
    }

    fn takes_side(&self, _settings: &super::ToolSettings, typed: Option<f64>) -> bool {
        typed.is_some() && self.takes_distance()
    }

    fn click_confirms_typed(&self) -> bool {
        self.takes_distance()
    }

    fn click_refusal(&self, p: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let near = MIN_REACH_PX * ctx.px_len;
        // 図形を選ぶクリックがダブルクリックになると、2 回目がここへ来る。
        let is_close = match &self.stage {
            Stage::Place { target, .. } => match target {
                Target::Span { on_line: true, .. } => target.line()?.dist_to(p) < near,
                Target::Corner { second, .. } => second.dist_to(p) < near,
                _ => false,
            },
            _ => false,
        };
        is_close.then(|| TOO_CLOSE.to_owned())
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        use StepInput::{Enter, Entity, Number, Point, SelectionReady, Word};
        match (self.stage.clone(), input) {
            (Stage::Template { back }, Word(text)) => {
                self.template = read_template(&text);
                self.return_to(&back)
            }
            (Stage::Template { back }, Enter) => {
                self.template = None;
                self.return_to(&back)
            }
            (Stage::Scale { back }, Enter) => self.return_to(&back),
            (Stage::Scale { back }, Number(n)) => self.set_scale(n, &back, ctx),
            (Stage::Scale { back }, Word(w)) => match parse_scale(&coord::normalize_ascii(&w)) {
                Some(scale) => self.set_scale(scale, &back, ctx),
                None => StepOutcome::Reject(BAD_SCALE.to_owned()),
            },
            (Stage::Resize { scale, back }, Enter) => self.resize(scale, &back, true, ctx),
            (Stage::Resize { scale, back }, Word(w)) if matches!(w.as_str(), "Y" | "N") => {
                self.resize(scale, &back, w == "Y", ctx)
            }
            (Stage::Template { .. } | Stage::Scale { .. } | Stage::Resize { .. }, _) => {
                StepOutcome::Reject("先に、聞かれている値を入力してください".to_owned())
            }

            (_, Word(w)) if w == "L" => self.next_text_place(ctx),
            (_, Word(w)) => self.option(&w),
            (Stage::Start { chain: Some(_) }, Enter) => {
                self.stage = Stage::Start { chain: None };
                self.points_only = false;
                StepOutcome::Continue
            }
            (_, Enter | SelectionReady) => StepOutcome::Finish,

            (_, Entity { id, at }) => {
                let entity = ctx.doc.entities().get(id);
                match entity.and_then(|e| self.after_shape(e, at, ctx)) {
                    Some(next) => {
                        self.stage = next;
                        StepOutcome::Continue
                    }
                    None => StepOutcome::Reject(self.wanted().to_owned()),
                }
            }
            (Stage::Start { .. }, Point(_)) if !self.mixes_shapes() => {
                StepOutcome::Reject(self.wanted().to_owned())
            }
            (Stage::SecondLine { .. }, Point(_)) => StepOutcome::Reject(self.wanted().to_owned()),
            (Stage::Start { .. }, Point(p)) => self.first_point(p, ctx),
            (Stage::Second { a }, Point(p)) => self.second_point(a, p),
            (Stage::Place { .. }, Point(p)) => self.place_at(p, None, ctx),
            (Stage::Place { .. }, Number(d)) if self.takes_distance() => {
                if !d.is_finite() || d <= 0.0 {
                    return StepOutcome::Reject(
                        "離れは 0 より大きい値を指定してください".to_owned(),
                    );
                }
                match ctx.cursor {
                    Some(at) => self.place_at(at, Some(d), ctx),
                    None => StepOutcome::Reject(format!(
                        "{NEEDS_CURSOR}に置いて、寸法線を置く側を決めてください"
                    )),
                }
            }
            (_, Number(_)) => {
                StepOutcome::Reject("図形か点をクリックしてください（座標は 100,50）".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let sample = self.sample(cursor, ctx).map(|(dim, _)| dim);
        let sample = sample.filter(|dim| dim.validate().is_ok());
        sample
            .map(|dim| Geometry::Dimension(Box::new(dim)))
            .into_iter()
            .collect()
    }

    fn guides(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Line> {
        let guide = self.sample(cursor, ctx).and_then(|(_, guide)| guide);
        guide.into_iter().collect()
    }
}

impl DimTool {
    /// 指してほしいもの。
    fn wanted(&self) -> &'static str {
        match (self.kind, &self.stage) {
            (Kind::Radius | Kind::Diameter, _) => "円か円弧をクリックしてください",
            (Kind::Angle, Stage::SecondLine { .. }) => {
                "平行でない、もう 1 本の線をクリックしてください"
            }
            (Kind::Angle, _) => "線をクリックしてください",
            _ => "寸法を付けられる図形か、点をクリックしてください",
        }
    }
}
