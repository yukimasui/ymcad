//! 見る範囲を変えるコマンド（ZOOM・PAN。Issue #119、ADR-0083）。
//!
//! 図面は変えない。どこを見せるかを [`ViewAction`] で返し、視点を動かすのは `app.rs`。

use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::{Aabb, Line, Point2};

use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::cmdline::calc::{self, Typed};
use crate::cmdline::coord;
use crate::input::ViewAction;
use crate::{selection, session};

/// 窓の長いほうの辺がこれより短いクリックは断る [px]。同じ所を 2 回押しただけで、何も見えない所まで
/// 寄ってしまわないように。打った座標なら、どんなに小さくてもよい。
const MIN_WINDOW_PX: f64 = 5.0;

/// ZOOM。始めたらすぐ窓を引ける。
#[derive(Debug, Default, Clone)]
pub struct ZoomTool {
    stage: ZoomStage,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum ZoomStage {
    /// 倍率か、窓の 1 点目。
    #[default]
    Start,
    /// 窓のもう一方の角。
    Corner(Point2),
    /// 何も選ばずに `O` と打った。寄る図形を指してもらう。
    Shape,
}

/// `ids` が収まる範囲へ寄る。
fn zoom_to(ids: &[cad_core::EntityId], ctx: &ToolCtx<'_>) -> StepOutcome {
    let bounds = session::bounds_of(ctx.doc, ids);
    if bounds.is_empty() {
        return StepOutcome::Reject(
            "作図線はどこまでも続くので、合わせられません。ほかの図形を選んでください".to_owned(),
        );
    }
    StepOutcome::View(ViewAction::ZoomTo(bounds))
}

/// 今の `factor` 倍にする。
fn zoom_by(factor: f64) -> StepOutcome {
    if factor.is_finite() && factor > 0.0 {
        StepOutcome::View(ViewAction::ZoomBy(factor))
    } else {
        StepOutcome::Reject("倍率は 0 より大きい数で指定してください".to_owned())
    }
}

impl ZoomTool {
    fn option(&mut self, word: &str, ctx: &ToolCtx<'_>) -> StepOutcome {
        match word {
            "A" | "ALL" => StepOutcome::View(ViewAction::ZoomAll),
            "E" | "EXTENTS" => StepOutcome::View(ViewAction::ZoomExtents),
            "P" | "PREVIOUS" => StepOutcome::View(ViewAction::Previous),
            "O" | "OBJECT" if ctx.selection.is_empty() => {
                self.stage = ZoomStage::Shape;
                StepOutcome::Continue
            }
            "O" | "OBJECT" => zoom_to(&ctx.selection.to_vec(), ctx),
            // もう窓の 1 点目を聞いている。打つ習慣のある人を断らない。
            "W" | "WINDOW" => StepOutcome::Continue,
            // `2X`・`.5X`・`4/2X`。
            _ => match word.strip_suffix('X').map(calc::read) {
                Some(Typed::Number(factor) | Typed::Calculated(factor)) => zoom_by(factor),
                Some(Typed::Unfinished(why) | Typed::Broken(why)) => StepOutcome::Reject(why),
                _ => StepOutcome::Reject(format!("不明なオプションです: {word}")),
            },
        }
    }
}

impl Tool for ZoomTool {
    fn name(&self) -> &'static str {
        "ZOOM"
    }

    fn prompt(&self) -> String {
        match self.stage {
            ZoomStage::Start => "倍率か、拡大する窓の 1 点目を指定 \
                 [全体(A)/範囲(E)/前の表示(P)/選んだ図形(O)]:"
                .to_owned(),
            ZoomStage::Corner(_) => "窓のもう一方の角を指定:".to_owned(),
            ZoomStage::Shape => "大きく見る図形をクリック:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.stage {
            ZoomStage::Corner(p) => Some(p),
            _ => None,
        }
    }

    /// 対角は、直交や極で水平・垂直にすると、窓にならない。
    fn tracking_base(&self) -> Option<Point2> {
        None
    }

    fn frames_view(&self) -> bool {
        true
    }

    fn click_confirms_typed(&self) -> bool {
        self.stage == ZoomStage::Start
    }

    /// `4/2X`。`X` まで式として読むと「使えない名前」になるので、`X` の前だけを計算する。
    fn reads_ratio(&self, typed: &str) -> bool {
        let typed = coord::normalize_ascii(typed);
        let times = typed.trim().strip_suffix(['X', 'x']);
        self.stage == ZoomStage::Start && times.is_some_and(|t| calc::read(t) != Typed::Other)
    }

    fn wants_entity(&self) -> bool {
        self.stage == ZoomStage::Shape
    }

    fn click_refusal(&self, p: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let ZoomStage::Corner(from) = self.stage else {
            return None;
        };
        (longer_side(from, p) < MIN_WINDOW_PX * ctx.px_len).then(|| {
            "窓が小さすぎます。見たい所を囲むように、もう一方の角を指してください".to_owned()
        })
    }

    fn box_width(&self, from: Point2, to: Point2, _ctx: &ToolCtx<'_>) -> Option<f64> {
        (self.stage == ZoomStage::Start).then(|| longer_side(from, to))
    }

    fn start_box(&mut self, from: Point2) {
        self.stage = ZoomStage::Corner(from);
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.stage, input) {
            (_, StepInput::Enter) => StepOutcome::Finish,
            (ZoomStage::Start, StepInput::Point(p)) => {
                self.stage = ZoomStage::Corner(p);
                StepOutcome::Continue
            }
            (ZoomStage::Start, StepInput::Number(n)) => zoom_by(n),
            (ZoomStage::Start, StepInput::Word(w)) => self.option(&w, ctx),
            (ZoomStage::Corner(from), StepInput::Point(p)) => {
                if is_zero_len(longer_side(from, p)) {
                    return StepOutcome::Reject("1 点目と違う点を指定してください".to_owned());
                }
                StepOutcome::View(ViewAction::ZoomWindow(Aabb::from_points([from, p])))
            }
            (ZoomStage::Corner(_), _) => {
                StepOutcome::Reject("窓のもう一方の角を指定してください".to_owned())
            }
            (ZoomStage::Shape, StepInput::Entity { id, .. }) => {
                zoom_to(&selection::expand_to_group(ctx.doc, id), ctx)
            }
            _ => StepOutcome::Reject("大きく見る図形をクリックしてください".to_owned()),
        }
    }

    /// 点線で見せる。実線にすると、これから描く矩形に見える。
    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let ZoomStage::Corner(from) = self.stage else {
            return Vec::new();
        };
        frame(from, cursor)
    }
}

/// `a` と `b` を対角とする枠の 4 辺。
fn frame(a: Point2, b: Point2) -> Vec<Line> {
    let corners = [a, Point2::new(b.x, a.y), b, Point2::new(a.x, b.y)];
    (0..4)
        .map(|i| Line::new(corners[i], corners[(i + 1) % 4]))
        .collect()
}

/// `a` と `b` を対角とする枠の、長いほうの辺。
fn longer_side(a: Point2, b: Point2) -> f64 {
    (a.x - b.x).abs().max((a.y - b.y).abs())
}

/// 印刷する範囲を、図面の上で囲む（印刷の窓の「窓で選ぶ」）。名前を打って始めるコマンドではない。
#[derive(Debug, Default, Clone)]
pub struct PrintAreaTool {
    from: Option<Point2>,
}

impl Tool for PrintAreaTool {
    fn name(&self) -> &'static str {
        "PRINT"
    }

    fn prompt(&self) -> String {
        match self.from {
            None => "紙に出す範囲の 1 つ目の角を指定:".to_owned(),
            Some(_) => "もう一方の角を指定:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.from
    }

    /// 対角は、直交や極で水平・垂直にすると、窓にならない。
    fn tracking_base(&self) -> Option<Point2> {
        None
    }

    fn click_refusal(&self, p: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let from = self.from?;
        (longer_side(from, p) < MIN_WINDOW_PX * ctx.px_len).then(|| {
            "範囲が小さすぎます。印刷する所を囲むように、もう一方の角を指してください".to_owned()
        })
    }

    fn box_width(&self, from: Point2, to: Point2, _ctx: &ToolCtx<'_>) -> Option<f64> {
        self.from.is_none().then(|| longer_side(from, to))
    }

    fn start_box(&mut self, from: Point2) {
        self.from = Some(from);
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.from, input) {
            (_, StepInput::Enter) => StepOutcome::Finish,
            (None, StepInput::Point(p)) => {
                self.from = Some(p);
                StepOutcome::Continue
            }
            (Some(from), StepInput::Point(p)) => {
                if is_zero_len(longer_side(from, p)) {
                    return StepOutcome::Reject("1 点目と違う点を指定してください".to_owned());
                }
                StepOutcome::View(ViewAction::PrintArea(Aabb::from_points([from, p])))
            }
            _ => StepOutcome::Reject("点を指定してください".to_owned()),
        }
    }

    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        self.from.map_or_else(Vec::new, |from| frame(from, cursor))
    }
}

/// PAN。つかむ点と、そこを持っていく先の 2 点で動かす。
///
/// 中ボタンのドラッグと同じことを、中ボタンの無いマウスやトラックパッドでもできるようにする。
#[derive(Debug, Default, Clone)]
pub struct PanTool {
    from: Option<Point2>,
}

impl Tool for PanTool {
    fn name(&self) -> &'static str {
        "PAN"
    }

    fn prompt(&self) -> String {
        match self.from {
            None => "表示をつかむ点を指定:".to_owned(),
            Some(_) => "動かす先の点を指定:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.from
    }

    /// つかんだ点から先は、どの向きへも動かせる。直交や極を入れたままでも、指した所へ来る。
    fn tracking_base(&self) -> Option<Point2> {
        None
    }

    fn frames_view(&self) -> bool {
        true
    }

    fn box_width(&self, from: Point2, to: Point2, _ctx: &ToolCtx<'_>) -> Option<f64> {
        self.from.is_none().then(|| longer_side(from, to))
    }

    fn start_box(&mut self, from: Point2) {
        self.from = Some(from);
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.from, input) {
            (_, StepInput::Enter) => StepOutcome::Finish,
            (None, StepInput::Point(p)) => {
                self.from = Some(p);
                StepOutcome::Continue
            }
            (Some(from), StepInput::Point(p)) => StepOutcome::View(ViewAction::PanBy(p - from)),
            _ => StepOutcome::Reject("点を指定してください".to_owned()),
        }
    }

    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        self.from
            .map(|from| Line::new(from, cursor))
            .into_iter()
            .collect()
    }
}
