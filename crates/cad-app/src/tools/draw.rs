//! 作図コマンド。
//!
//! いずれも確定するまで [`Document`](cad_core::Document) を変更しない。
//! 確定前の図形は [`Tool::preview`] が返すラバーバンドとして描くだけ。

use cad_core::command::AddEntities;
use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::{
    Arc, ArcSegment, Circle, Line, Point2, PolyVertex, Polyline, Segment, Vec2, Xline,
};
use cad_core::snap::{SnapBase, TangentBy};
use cad_core::{Command, Entity, Geometry};

use super::{StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::dimension::DimKind;
use crate::properties::fmt_short;

/// 3 点を通る円弧が無いときの案内（ARC と POLYLINE）。
const COLLINEAR: &str = "3 点が同一直線上にあるため円弧を作れません";

/// 図形 1 つを現在レイヤへ追加するコマンドを組み立てる。
fn adding(name: &'static str, geom: Geometry, ctx: &ToolCtx<'_>) -> Box<dyn Command> {
    Box::new(AddEntities::one(name, Entity::new(geom, ctx.layer)))
}

/// 図形 1 つを追加して、入力を続ける。
fn add_one(name: &'static str, geom: Geometry, ctx: &ToolCtx<'_>) -> StepOutcome {
    StepOutcome::ApplyAndContinue(adding(name, geom, ctx))
}

/// 図形 1 つを追加してコマンドを終える。
fn add_one_and_finish(name: &'static str, geom: Geometry, ctx: &ToolCtx<'_>) -> StepOutcome {
    StepOutcome::Apply(adding(name, geom, ctx))
}

// ---------------------------------------------------------------------------
// LINE
// ---------------------------------------------------------------------------

/// 連続線分。`Enter` で終了、`C` で始点へ閉じる。
///
/// プロンプトの `元に戻す(U)` は `Session` が扱う（どのツールにも同じに効く「1 手戻る」。ADR-0052）。
/// 点が 1 つ以上あれば必ず戻る手があるので、プロンプトは点の有無だけを見て出す。
/// 点を続けて打つ POLYLINE・ARC も同じ。
#[derive(Debug, Default, Clone)]
pub struct LineTool {
    /// 最初の点（`C` で閉じる先）。
    first: Option<Point2>,
    /// 直前の点（次の線分の始点）。
    last: Option<Point2>,
    /// 引いた線分の本数。閉じられるかの判断に使う。
    segments: usize,
}

impl Tool for LineTool {
    fn name(&self) -> &'static str {
        "LINE"
    }

    fn prompt(&self) -> String {
        if self.last.is_none() {
            "線分の始点を指定:".to_owned()
        } else if self.segments >= 2 {
            "線分の次の点を指定 [閉じる(C)/元に戻す(U)] <Enter で終了>:".to_owned()
        } else {
            "線分の次の点を指定 [元に戻す(U)] <Enter で終了>:".to_owned()
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.last
    }

    /// 2 点目以降は、直前の点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.last
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => {
                let Some(from) = self.last else {
                    self.first = Some(p);
                    self.last = Some(p);
                    return StepOutcome::Continue;
                };
                let line = Line::new(from, p);
                if line.is_degenerate() {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                }
                self.last = Some(p);
                self.segments += 1;
                add_one("LINE", Geometry::Line(line), ctx)
            }
            StepInput::Word(w) if w == "C" => self.close(ctx),
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => {
                StepOutcome::Reject("座標を指定してください (例: 100,50 / @100<45)".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        self.last
            .map(|from| vec![Geometry::Line(Line::new(from, cursor))])
            .unwrap_or_default()
    }
}

impl LineTool {
    fn close(&mut self, ctx: &ToolCtx<'_>) -> StepOutcome {
        // 2 本以上引いていないと「閉じる」意味がない。
        let (Some(first), Some(last)) = (self.first, self.last) else {
            return StepOutcome::Reject("まだ線分がありません".to_owned());
        };
        if self.segments < 2 {
            return StepOutcome::Reject("閉じるには線分が 2 本以上必要です".to_owned());
        }
        let line = Line::new(last, first);
        if line.is_degenerate() {
            return StepOutcome::Finish;
        }
        add_one_and_finish("LINE", Geometry::Line(line), ctx)
    }
}

// ---------------------------------------------------------------------------
// CIRCLE
// ---------------------------------------------------------------------------

/// 円。中心 + 半径が既定。`D` で直径指定、`2P` で 2 点指定。
#[derive(Debug, Default, Clone)]
pub struct CircleTool {
    state: CircleState,
}

#[derive(Debug, Default, Clone, PartialEq)]
enum CircleState {
    /// 中心（または `2P`）待ち。
    #[default]
    Center,
    /// 半径待ち。
    Radius { center: Point2 },
    /// 直径待ち。
    Diameter { center: Point2 },
    /// 2 点指定の 1 点目待ち。
    TwoPointsFirst,
    /// 2 点指定の 2 点目待ち。
    TwoPointsSecond { first: Point2 },
}

impl Tool for CircleTool {
    fn name(&self) -> &'static str {
        "CIRCLE"
    }

    fn prompt(&self) -> String {
        match self.state {
            CircleState::Center => "円の中心点を指定 [2点(2P)]:".to_owned(),
            CircleState::Radius { .. } => "円の半径を指定 [直径(D)]:".to_owned(),
            CircleState::Diameter { .. } => "円の直径を指定:".to_owned(),
            CircleState::TwoPointsFirst => "円の直径の 1 点目を指定:".to_owned(),
            CircleState::TwoPointsSecond { .. } => "円の直径の 2 点目を指定:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.state {
            CircleState::Radius { center } | CircleState::Diameter { center } => Some(center),
            CircleState::TwoPointsSecond { first } => Some(first),
            _ => None,
        }
    }

    /// 直径の段階では、円は指した点ではなく真ん中を通る。指した所で相手に触れないので、接点を出さない。
    fn snap_base(&self) -> Option<SnapBase> {
        let is_diameter = matches!(self.state, CircleState::Diameter { .. });
        self.last_point().map(|point| SnapBase {
            point,
            tangent: (!is_diameter).then_some(TangentBy::Circle),
        })
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (&self.state, input) {
            (CircleState::Center, StepInput::Point(p)) => {
                self.state = CircleState::Radius { center: p };
                StepOutcome::Continue
            }
            (CircleState::Center, StepInput::Word(w)) if w == "2P" => {
                self.state = CircleState::TwoPointsFirst;
                StepOutcome::Continue
            }

            (CircleState::Radius { center }, StepInput::Word(w)) if w == "D" => {
                self.state = CircleState::Diameter { center: *center };
                StepOutcome::Continue
            }
            (CircleState::Radius { .. }, StepInput::Number(r)) if !is_size(r) => {
                StepOutcome::Reject("半径は 0 より大きい値を指定してください".to_owned())
            }
            (CircleState::Radius { center }, StepInput::Number(r)) => Self::finish(*center, r, ctx),
            (CircleState::Radius { center }, StepInput::Point(p)) => {
                Self::finish(*center, center.dist(p), ctx)
            }

            (CircleState::Diameter { .. }, StepInput::Number(d)) if !is_size(d) => {
                StepOutcome::Reject("直径は 0 より大きい値を指定してください".to_owned())
            }
            (CircleState::Diameter { center }, StepInput::Number(d)) => {
                Self::finish(*center, d / 2.0, ctx)
            }
            (CircleState::Diameter { center }, StepInput::Point(p)) => {
                Self::finish(*center, center.dist(p) / 2.0, ctx)
            }

            (CircleState::TwoPointsFirst, StepInput::Point(p)) => {
                self.state = CircleState::TwoPointsSecond { first: p };
                StepOutcome::Continue
            }
            (CircleState::TwoPointsSecond { first }, StepInput::Point(p)) => {
                let center = first.lerp(p, 0.5);
                Self::finish(center, first.dist(p) / 2.0, ctx)
            }

            (_, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (_, StepInput::Word(w)) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            (_, StepInput::Number(_)) => StepOutcome::Reject("点を指定してください".to_owned()),
            (_, StepInput::Entity { .. }) => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        match self.state {
            CircleState::Radius { center } => {
                vec![Geometry::Circle(Circle::new(center, center.dist(cursor)))]
            }
            CircleState::Diameter { center } => vec![Geometry::Circle(Circle::new(
                center,
                center.dist(cursor) / 2.0,
            ))],
            CircleState::TwoPointsSecond { first } => {
                let center = first.lerp(cursor, 0.5);
                vec![Geometry::Circle(Circle::new(
                    center,
                    first.dist(cursor) / 2.0,
                ))]
            }
            _ => Vec::new(),
        }
    }
}

/// 円の半径・直径に使える値か。負の半径でも円の構造体は作れてしまい、画面では形が崩れる。
fn is_size(value: f64) -> bool {
    value.is_finite() && value > 0.0 && !is_zero_len(value)
}

impl CircleTool {
    fn finish(center: Point2, radius: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        let circle = Circle::new(center, radius);
        if circle.is_degenerate() {
            return StepOutcome::Reject("半径が 0 です".to_owned());
        }
        add_one_and_finish("CIRCLE", Geometry::Circle(circle), ctx)
    }
}

// ---------------------------------------------------------------------------
// ARC
// ---------------------------------------------------------------------------

/// 円弧。3 点（始点・通過点・終点）で指定する。
#[derive(Debug, Default, Clone)]
pub struct ArcTool {
    points: Vec<Point2>,
}

impl Tool for ArcTool {
    fn name(&self) -> &'static str {
        "ARC"
    }

    fn prompt(&self) -> String {
        match self.points.len() {
            0 => "円弧の始点を指定:".to_owned(),
            1 => "円弧の通過点を指定 [元に戻す(U)]:".to_owned(),
            _ => "円弧の終点を指定 [元に戻す(U)]:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.points.last().copied()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => {
                self.points.push(p);
                if self.points.len() < 3 {
                    return StepOutcome::Continue;
                }
                let (a, b, c) = (self.points[0], self.points[1], self.points[2]);
                match Arc::from_3_points(a, b, c) {
                    Some(arc) => add_one_and_finish("ARC", Geometry::Arc(arc), ctx),
                    None => {
                        // 3 点目をやり直させる。
                        self.points.pop();
                        StepOutcome::Reject(COLLINEAR.to_owned())
                    }
                }
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
        }
    }

    fn preview(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        match self.points.len() {
            1 => vec![Geometry::Line(Line::new(self.points[0], cursor))],
            2 => Arc::from_3_points(self.points[0], self.points[1], cursor)
                .map(|a| vec![Geometry::Arc(a)])
                // 同一直線上のときは弧にならないので、代わりに補助線を出す。
                .unwrap_or_else(|| vec![Geometry::Line(Line::new(self.points[1], cursor))]),
            _ => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// RECTANGLE
// ---------------------------------------------------------------------------

/// 矩形。対角 2 点で指定し、閉じたポリラインとして作る。`F` で角丸の半径を決める。
///
/// `F` は 2 つ目の角を待つ間も受け付ける。前に決めた半径が大きすぎて断られたとき、
/// 1 つ目の角を指し直さずに変えられるように。
#[derive(Debug, Default, Clone)]
pub struct RectangleTool {
    first: Option<Point2>,
    /// 角丸の半径の入力待ちなら、`F` を打ったときの半径（空の `Enter` で使う値）。
    asking_radius: Option<f64>,
}

/// 対角 2 点と角丸の半径から矩形を作る。作れないときは理由。
fn rectangle(a: Point2, b: Point2, radius: f64) -> Result<Polyline, String> {
    let short_side = (b.x - a.x).abs().min((b.y - a.y).abs());
    if is_zero_len(short_side) {
        return Err("面積が 0 の矩形です".to_owned());
    }
    // 黙って半径を縮めない。同じ半径でそろえるつもりの角が、1 つだけ違う大きさになる。
    Polyline::rounded_rectangle(a, b, radius).ok_or_else(|| {
        format!(
            "角丸の半径 {} が大きすぎます。短い辺が {} 以上になる角を指定するか、\
             F で半径を変えてください",
            fmt_short(radius),
            fmt_short(2.0 * radius)
        )
    })
}

impl Tool for RectangleTool {
    fn name(&self) -> &'static str {
        "RECTANGLE"
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    /// 決めてある半径は、始めたときから出す。次の起動まで残るので、忘れていると、2 つ目の角へ
    /// 動かしたラバーバンドで初めて気づくことになる。
    fn prompt_with(&self, settings: &ToolSettings) -> String {
        if let Some(now) = self.asking_radius.map(fmt_short) {
            return format!("角丸の半径を指定 (0 で角丸なし) <Enter で {now} のまま>:");
        }
        let sharp = is_zero_len(settings.rectangle_radius);
        let radius = fmt_short(settings.rectangle_radius);
        match (self.first.is_none(), sharp) {
            (true, true) => "矩形の 1 つ目の角を指定 [角丸の半径(F)]:".to_owned(),
            (true, false) => format!("矩形の 1 つ目の角を指定 [角丸の半径(F)={radius}]:"),
            (false, true) => "矩形のもう一方の角を指定 [角丸の半径(F)]:".to_owned(),
            (false, false) => format!("矩形のもう一方の角を指定 [角丸の半径(F)={radius}]:"),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.first.filter(|_| self.asking_radius.is_none())
    }

    fn takes_point(&self) -> bool {
        self.asking_radius.is_none()
    }

    /// 対角の点は向きではなく位置で決まる。直交にすると面積 0 の矩形になって
    /// 必ず断られるので、直交・極トラッキングから外す（ADR-0038）。
    fn tracking_base(&self) -> Option<Point2> {
        None
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let Some(now) = self.asking_radius {
            let radius = match input {
                StepInput::Number(v) => v,
                StepInput::Enter => now,
                _ => return StepOutcome::Reject("数値を指定してください".to_owned()),
            };
            if !radius.is_finite() || radius < 0.0 {
                return StepOutcome::Reject("0 以上の値を指定してください".to_owned());
            }
            self.asking_radius = None;
            return StepOutcome::Setting(ToolSettings {
                rectangle_radius: radius,
                ..ctx.settings
            });
        }
        match input {
            StepInput::Point(p) => {
                let Some(a) = self.first else {
                    self.first = Some(p);
                    return StepOutcome::Continue;
                };
                let radius = ctx.settings.rectangle_radius;
                let geom = match rectangle(a, p, radius) {
                    Ok(poly) => Geometry::Polyline(poly),
                    Err(why) => return StepOutcome::Reject(why),
                };
                if is_zero_len(radius) {
                    return add_one_and_finish(self.name(), geom, ctx);
                }
                // 前に決めた半径が残っていることに、描いた後でも気づけるように言う。プロンプトの
                // 値は見落としやすく、小さな角丸は画面でも分かりにくい（Issue #140）。
                StepOutcome::ApplyAndTell(
                    adding(self.name(), geom, ctx),
                    format!(
                        "角丸の半径 {} で描きました（RECTANGLE の F で変更、0 で角丸なし）",
                        fmt_short(radius)
                    ),
                )
            }
            StepInput::Word(w) if w == "F" => {
                self.asking_radius = Some(ctx.settings.rectangle_radius);
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
        }
    }

    /// 角を丸めきれない大きさの間は、丸めない矩形を出す（縮めた角丸を見せて断ることはしない）。
    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        self.last_point()
            .map(|a| {
                rectangle(a, cursor, ctx.settings.rectangle_radius)
                    .unwrap_or_else(|_| Polyline::rectangle(a, cursor))
            })
            .map(Geometry::Polyline)
            .into_iter()
            .collect()
    }
}

// ---------------------------------------------------------------------------
// POLYLINE
// ---------------------------------------------------------------------------

/// POLYLINE が次に引く区間と、そのために待っている点。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum NextSegment {
    /// 線分の終点。
    #[default]
    Line,
    /// 直前の区間の終わりの向きに、なめらかにつながる円弧の終点。
    Tangent,
    /// 3 点を通る円弧の、途中の点。
    Through,
    /// 3 点を通る円弧の、終点。
    Until {
        /// 途中の点。
        through: Point2,
    },
}

/// 連結ポリライン。`Enter` で確定、`C` で閉じる。`A` / `L` で次の区間を円弧・線分に切り替える。
///
/// LINE と違い、確定するまで 1 本も図面に入らない（全体で 1 要素になるため）。途中の `Esc` では、
/// 引いた区間までを確定する（[`Tool::keep_on_cancel`]）。
///
/// 円弧は直前の区間になめらかにつなぐ。最初の区間には「直前の向き」が無いので、
/// 途中の点を聞いて 3 点で決める（`S` でいつでもこの引き方にできる）。
#[derive(Debug, Default, Clone)]
pub struct PolylineTool {
    /// 置いた頂点。最後の頂点のふくらみは、次の点が決まるまで 0。
    vertices: Vec<PolyVertex>,
    next: NextSegment,
}

impl Tool for PolylineTool {
    fn name(&self) -> &'static str {
        "POLYLINE"
    }

    fn prompt(&self) -> String {
        let can_close = self.closed().is_ok();
        match self.next {
            _ if self.vertices.is_empty() => "ポリラインの始点を指定:",
            NextSegment::Line if can_close => {
                "次の点を指定 [円弧(A)/閉じる(C)/元に戻す(U)] <Enter で終了>:"
            }
            NextSegment::Line => "次の点を指定 [円弧(A)/元に戻す(U)] <Enter で終了>:",
            NextSegment::Tangent if can_close => {
                "円弧の終点を指定 [線分(L)/途中の点(S)/閉じる(C)/元に戻す(U)] <Enter で終了>:"
            }
            NextSegment::Tangent => {
                "円弧の終点を指定 [線分(L)/途中の点(S)/元に戻す(U)] <Enter で終了>:"
            }
            NextSegment::Through => "円弧の途中の点を指定 [線分(L)/元に戻す(U)] <Enter で終了>:",
            NextSegment::Until { .. } if can_close => {
                "円弧の終点を指定 [線分(L)/閉じる(C)/元に戻す(U)] <Enter で終了>:"
            }
            NextSegment::Until { .. } => "円弧の終点を指定 [線分(L)/元に戻す(U)] <Enter で終了>:",
        }
        .to_owned()
    }

    fn last_point(&self) -> Option<Point2> {
        match self.next {
            NextSegment::Until { through } => Some(through),
            _ => self.last_vertex(),
        }
    }

    /// 2 点目以降は、直前の頂点からの長さ・角度で指定できる（円弧なら、終点までの弦の長さ）。
    /// 3 点の円弧の途中の点と終点は、どこから測るのかが紛らわしいので参加しない（ARC と同じ）。
    fn dimension_base(&self) -> Option<Point2> {
        match self.next {
            NextSegment::Line | NextSegment::Tangent => self.last_vertex(),
            NextSegment::Through | NextSegment::Until { .. } => None,
        }
    }

    fn dimension_kind(&self) -> DimKind {
        match self.next {
            NextSegment::Tangent => DimKind::ChordAngle,
            _ => DimKind::LengthAngle,
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => match self.place(p) {
                Ok(()) => StepOutcome::Continue,
                Err(why) => StepOutcome::Reject(why.to_owned()),
            },
            StepInput::Word(w) if w == "C" => match self.closed() {
                Ok(poly) => add_one_and_finish("POLYLINE", Geometry::Polyline(poly), ctx),
                Err(why) => StepOutcome::Reject(why.to_owned()),
            },
            StepInput::Word(w) => match self.switch(&w) {
                Ok(next) => {
                    self.next = next;
                    StepOutcome::Continue
                }
                Err(why) => StepOutcome::Reject(why),
            },
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => match self.so_far() {
                Some(poly) => add_one_and_finish("POLYLINE", Geometry::Polyline(poly), ctx),
                None => StepOutcome::Finish,
            },
        }
    }

    /// `Enter` で終えたときと同じ形を残す。全部消えると、引き直すしかない（LINE は 1 本ずつ残る）。
    fn keep_on_cancel(&self, ctx: &ToolCtx<'_>) -> Option<(Box<dyn Command>, String)> {
        let poly = self.so_far()?;
        let note = format!(
            "ここまでの {} 区間を残しました（Ctrl+Z で消せます）",
            poly.segment_count()
        );
        Some((adding("POLYLINE", Geometry::Polyline(poly), ctx), note))
    }

    fn preview(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let mut vertices = self.vertices.clone();
        let Some(last) = vertices.last_mut() else {
            return Vec::new();
        };
        // 円弧にならない位置では、代わりに直線の補助線を出す（ARC と同じ）。
        last.bulge = self.bulge_to(cursor).unwrap_or(0.0);
        vertices.push(PolyVertex::from(cursor));
        vec![Geometry::Polyline(Polyline::with_bulges(vertices, false))]
    }
}

impl PolylineTool {
    /// 円弧の両端・途中の点が重なっているときの案内。
    const SAME_POINT: &'static str = "同じ点には円弧を引けません。離れた点を指定してください";
    /// なめらかにつながる円弧が無いときの案内。
    const STRAIGHT_BACK: &'static str =
        "真後ろへは円弧をつなげません。別の点か、S か L で引いてください";
    /// 面を囲めないときの案内。
    const TOO_FEW: &'static str = "閉じるには頂点が 3 つ以上必要です（円弧があれば 2 つ）";

    /// ここまでに引いた、開いた形。まだ 1 区間も引いていなければ `None`。
    fn so_far(&self) -> Option<Polyline> {
        let poly = Polyline::with_bulges(self.vertices.clone(), false);
        (!poly.is_degenerate()).then_some(poly)
    }

    fn last_vertex(&self) -> Option<Point2> {
        self.vertices.last().map(|v| v.point)
    }

    /// 直前の区間の終わりの向き。
    fn direction(&self) -> Option<Vec2> {
        Polyline::with_bulges(self.vertices.clone(), false).end_direction()
    }

    /// 円弧を引くときに、最初に待つ点。
    fn arc(&self) -> NextSegment {
        if self.direction().is_some() {
            NextSegment::Tangent
        } else {
            NextSegment::Through
        }
    }

    /// 引き方を切り替えるオプション。使えないときは理由。
    fn switch(&self, word: &str) -> Result<NextSegment, String> {
        let is_arc = self.next != NextSegment::Line;
        let why = match word {
            "A" | "L" | "S" if self.vertices.is_empty() => "先に始点を指定してください",
            "A" if !is_arc => return Ok(self.arc()),
            "L" if is_arc => return Ok(NextSegment::Line),
            "S" if self.next == NextSegment::Tangent => return Ok(NextSegment::Through),
            "A" => "もう円弧を引いています（線分に戻すには L）",
            "L" => "もう線分を引いています（円弧にするには A）",
            "S" if is_arc => "もう途中の点を通る円弧を引いています",
            "S" => "先に A で円弧にしてください",
            _ => return Err(format!("不明なオプションです: {word}")),
        };
        Err(why.to_owned())
    }

    /// 直前の頂点から `to` までの区間のふくらみ。引けないときは理由。
    fn bulge_to(&self, to: Point2) -> Result<f64, &'static str> {
        let Some(from) = self.last_vertex() else {
            return Ok(0.0);
        };
        if matches!(self.next, NextSegment::Line | NextSegment::Through) {
            return Ok(0.0);
        }
        if from.eq_tol(to) {
            return Err(Self::SAME_POINT);
        }
        let bulge = match self.next {
            NextSegment::Until { through } => {
                ArcSegment::bulge_through(from, through, to).ok_or(COLLINEAR)?
            }
            _ => self
                .direction()
                .and_then(|d| ArcSegment::bulge_tangent(from, d, to))
                .ok_or(Self::STRAIGHT_BACK)?,
        };
        // 直線とみなすほど平らなら 0 にそろえる。丸めで残った値を持たせると、まっすぐな線が
        // 「円弧のあるポリライン」として保存される。
        Ok(match Segment::new(from, to, bulge) {
            Segment::Arc(_) => bulge,
            Segment::Line(_) => 0.0,
        })
    }

    /// 指定された点を、待っている点として受け取る。使えないときは理由。
    fn place(&mut self, p: Point2) -> Result<(), &'static str> {
        if self.next == NextSegment::Through {
            if self.last_vertex().is_some_and(|last| last.eq_tol(p)) {
                return Err(Self::SAME_POINT);
            }
            self.next = NextSegment::Until { through: p };
            return Ok(());
        }
        let bulge = self.bulge_to(p)?;
        if let Some(last) = self.vertices.last_mut() {
            last.bulge = bulge;
        }
        self.vertices.push(PolyVertex::from(p));
        if self.next != NextSegment::Line {
            self.next = NextSegment::Tangent;
        }
        Ok(())
    }

    /// いまの引き方のまま、始点へ閉じた形（`C`）。閉じられないときは理由。
    fn closed(&self) -> Result<Polyline, &'static str> {
        let mut vertices = self.vertices.clone();
        let Some(first) = vertices.first().map(|v| v.point) else {
            return Err(Self::TOO_FEW);
        };
        let at_start = |v: &PolyVertex| v.point.eq_tol(first);
        match self.next {
            _ if vertices.len() < 2 => {}
            NextSegment::Through => return Err("先に円弧の途中の点を指定してください"),
            NextSegment::Line | NextSegment::Tangent if vertices.last().is_some_and(at_start) => {
                // もう始点に戻っている。重なった頂点を除けば、最後に引いた区間が閉じる区間になる
                // （残すと、長さ 0 の区間で閉じることになる）。
                while vertices.len() > 1 && vertices.last().is_some_and(at_start) {
                    vertices.pop();
                }
            }
            _ => {
                let bulge = self.bulge_to(first)?;
                if let Some(last) = vertices.last_mut() {
                    last.bulge = bulge;
                }
            }
        }
        let poly = Polyline::with_bulges(vertices, true);
        if poly.can_close() {
            Ok(poly)
        } else {
            Err(Self::TOO_FEW)
        }
    }
}

// ---------------------------------------------------------------------------
// XLINE（作図線）
// ---------------------------------------------------------------------------

/// 無限に伸びる作図線。AutoCAD の XLINE。
///
/// 既定は 2 点指定。オプションで水平・垂直・角度・オフセットを選べる。
///
/// 作図線は図面範囲（ZOOM EXTENTS）に影響しない。AutoCAD と同じ扱い。
#[derive(Debug, Default, Clone)]
pub struct XlineTool {
    state: XlineState,
}

#[derive(Debug, Default, Clone, PartialEq)]
enum XlineState {
    /// 通過点（またはオプション）待ち。
    #[default]
    Root,
    /// 2 点指定の 2 点目待ち。
    ThroughSecond { first: Point2 },
    /// 水平線の通過点待ち。
    Horizontal,
    /// 垂直線の通過点待ち。
    Vertical,
    /// 角度の入力待ち。
    AngleValue,
    /// 角度が決まり、通過点待ち。
    AnglePoint { angle: f64 },
    /// オフセット距離の入力待ち。
    OffsetDistance,
    /// オフセット元の図形（線分）を指す点の待ち。
    OffsetBase { distance: f64 },
    /// オフセットの向きを示す点の待ち。
    OffsetSide { distance: f64, source: Line },
}

impl Tool for XlineTool {
    fn name(&self) -> &'static str {
        "XLINE"
    }

    fn prompt(&self) -> String {
        match self.state {
            XlineState::Root => "点を指定 [水平(H)/垂直(V)/角度(A)/オフセット(O)]:".to_owned(),
            XlineState::ThroughSecond { .. } => "通過点を指定:".to_owned(),
            XlineState::Horizontal => "水平な作図線の通過点を指定:".to_owned(),
            XlineState::Vertical => "垂直な作図線の通過点を指定:".to_owned(),
            XlineState::AngleValue => "作図線の角度を指定:".to_owned(),
            XlineState::AnglePoint { .. } => "作図線の通過点を指定:".to_owned(),
            XlineState::OffsetDistance => "オフセット距離を指定:".to_owned(),
            XlineState::OffsetBase { .. } => "オフセット元の線分上の点を指定:".to_owned(),
            XlineState::OffsetSide { .. } => "オフセットする側を指定:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.state {
            XlineState::ThroughSecond { first } => Some(first),
            _ => None,
        }
    }

    fn takes_point(&self) -> bool {
        !matches!(
            self.state,
            XlineState::AngleValue | XlineState::OffsetDistance
        )
    }

    /// オフセット元の線分を選ぶ段階だけ、クリックを図形の指定として受け取る。
    fn wants_entity(&self) -> bool {
        matches!(self.state, XlineState::OffsetBase { .. })
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (&self.state, input) {
            // ---- オプション ----
            (XlineState::Root, StepInput::Word(w)) => match w.as_str() {
                "H" => {
                    self.state = XlineState::Horizontal;
                    StepOutcome::Continue
                }
                "V" => {
                    self.state = XlineState::Vertical;
                    StepOutcome::Continue
                }
                "A" => {
                    self.state = XlineState::AngleValue;
                    StepOutcome::Continue
                }
                "O" => {
                    self.state = XlineState::OffsetDistance;
                    StepOutcome::Continue
                }
                other => StepOutcome::Reject(format!("不明なオプションです: {other}")),
            },

            // ---- 2 点指定 ----
            (XlineState::Root, StepInput::Point(p)) => {
                self.state = XlineState::ThroughSecond { first: p };
                StepOutcome::Continue
            }
            (XlineState::ThroughSecond { first }, StepInput::Point(p)) => {
                match Xline::through(*first, p) {
                    Some(x) => add_one_and_finish("XLINE", Geometry::Xline(x), ctx),
                    None => StepOutcome::Reject("同じ点が指定されました".to_owned()),
                }
            }

            // ---- 水平 / 垂直 ----
            (XlineState::Horizontal, StepInput::Point(p)) => {
                add_one_and_finish("XLINE", Geometry::Xline(Xline::horizontal(p)), ctx)
            }
            (XlineState::Vertical, StepInput::Point(p)) => {
                add_one_and_finish("XLINE", Geometry::Xline(Xline::vertical(p)), ctx)
            }

            // ---- 角度 ----
            // 角度は度で入力する（座標入力の @100<45 と同じ約束）。
            (XlineState::AngleValue, StepInput::Number(deg)) => {
                self.state = XlineState::AnglePoint {
                    angle: deg.to_radians(),
                };
                StepOutcome::Continue
            }
            (XlineState::AnglePoint { angle }, StepInput::Point(p)) => {
                add_one_and_finish("XLINE", Geometry::Xline(Xline::at_angle(p, *angle)), ctx)
            }

            // ---- オフセット ----
            (XlineState::OffsetDistance, StepInput::Number(d)) => {
                if !d.is_finite() || d <= 0.0 {
                    return StepOutcome::Reject(
                        "オフセット距離は 0 より大きい値を指定してください".to_owned(),
                    );
                }
                self.state = XlineState::OffsetBase { distance: d };
                StepOutcome::Continue
            }
            (XlineState::OffsetBase { distance }, StepInput::Entity { id, .. }) => {
                match ctx.doc.entities().get(id).map(|e| &e.geom) {
                    Some(Geometry::Line(source)) => {
                        self.state = XlineState::OffsetSide {
                            distance: *distance,
                            source: *source,
                        };
                        StepOutcome::Continue
                    }
                    // 線分以外（円・円弧・作図線）は等距離線を一意に決められない。
                    _ => StepOutcome::Reject("線分をクリックしてください".to_owned()),
                }
            }
            // 拾い半径の内側に何も無かったクリック。
            (XlineState::OffsetBase { .. }, StepInput::Point(_)) => {
                StepOutcome::Reject("線分の上をクリックしてください".to_owned())
            }
            (XlineState::OffsetSide { distance, source }, StepInput::Point(p)) => {
                match offset_xline(source, *distance, p) {
                    Some(x) => add_one_and_finish("XLINE", Geometry::Xline(x), ctx),
                    None => StepOutcome::Reject("オフセットできませんでした".to_owned()),
                }
            }

            (_, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (_, StepInput::Word(w)) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            // 数値を待っている状態（角度・オフセット距離）で点が来た場合。
            (_, StepInput::Point(_)) => StepOutcome::Reject("数値を指定してください".to_owned()),
            (_, StepInput::Number(_)) => StepOutcome::Reject("点を指定してください".to_owned()),
            (_, StepInput::Entity { .. }) => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let xline = match &self.state {
            XlineState::Root => return Vec::new(),
            XlineState::ThroughSecond { first } => Xline::through(*first, cursor),
            XlineState::Horizontal => Some(Xline::horizontal(cursor)),
            XlineState::Vertical => Some(Xline::vertical(cursor)),
            XlineState::AngleValue | XlineState::OffsetDistance | XlineState::OffsetBase { .. } => {
                None
            }
            XlineState::AnglePoint { angle } => Some(Xline::at_angle(cursor, *angle)),
            XlineState::OffsetSide { distance, source } => offset_xline(source, *distance, cursor),
        };
        let _ = ctx;
        xline.map(|x| vec![Geometry::Xline(x)]).unwrap_or_default()
    }
}

/// 線分を `distance` だけ `side` の側へずらした作図線。
fn offset_xline(source: &Line, distance: f64, side: Point2) -> Option<Xline> {
    let dir = source.dir()?;
    let normal = dir.perp();
    // side がどちら側にあるかで法線の向きを決める。
    let sign = if (side - source.a).dot(normal) < 0.0 {
        -1.0
    } else {
        1.0
    };
    let origin = source.a + normal * (distance * sign);
    Xline::new(origin, Vec2::new(dir.x, dir.y))
}
