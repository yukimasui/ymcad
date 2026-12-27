//! 測るコマンド（DIST・ID。Issue #126 の段階 1）。
//!
//! 図面は変えない。答えは、動かしている間はカーソルのそばに、点を指したら履歴に出す。

use cad_core::geom::tolerance::{eq_len, is_zero_len};
use cad_core::geom::{Line, Point2};

use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::cmdline::dimension;
use crate::properties::fmt_short;

/// DIST。2 点の間を測る。続けて指すと、折れ線の合計も出る。
///
/// 長さは聞かれる値ではなく答えなので、寸法入力には参加しない（`Tool::dimension_base`）。欄を出すと、
/// カーソルのそばに同じ長さと角度が 2 つ並ぶ。直交・極・垂線は、直前の点から LINE と同じに効く。
#[derive(Debug, Default, Clone)]
pub struct DistTool {
    /// 指した点。
    points: Vec<Point2>,
}

impl DistTool {
    /// 直前の点から `to` までの値。区間が 2 つ以上になるなら、合計も。同じ点なら `None`。
    fn describe(&self, to: Point2) -> Option<String> {
        let from = *self.points.last()?;
        let live = dimension::live(from, to);
        // 遠い座標ほど、計算の丸めのずれは大きい。差の大きさではなく、座標どうしを比べる。
        let gap = |a: f64, b: f64| if eq_len(a, b) { 0.0 } else { (b - a).abs() };
        let (wide, high) = (gap(from.x, to.x), gap(from.y, to.y));
        if is_zero_len(wide.max(high)) {
            return None;
        }
        let angle = live.angle_deg?;
        let mut text = format!(
            "長さ {} 横 {} 縦 {} 角度 {}",
            fmt_short(live.length),
            fmt_short(wide),
            fmt_short(high),
            dimension::format_angle(angle)
        );
        if self.points.len() > 1 {
            let before: f64 = self.points.windows(2).map(|w| w[0].dist(w[1])).sum();
            text += &format!(" 合計 {}", fmt_short(before + live.length));
        }
        Some(text)
    }
}

/// 座標の値の表示。計算の丸めの分だけ 0 からずれた値は、0 と書く。
fn value_text(v: f64) -> String {
    fmt_short(if is_zero_len(v) { 0.0 } else { v })
}

impl Tool for DistTool {
    fn name(&self) -> &'static str {
        "DIST"
    }

    fn prompt(&self) -> String {
        if self.points.is_empty() {
            "測る 1 点目を指定:".to_owned()
        } else {
            "測る次の点を指定 [元に戻す(U)] <Enter で終了>:".to_owned()
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.points.last().copied()
    }

    fn has_answered(&self) -> bool {
        self.points.len() > 1
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => {
                let answer = self.describe(p);
                if answer.is_none() && !self.points.is_empty() {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                }
                self.points.push(p);
                answer.map_or(StepOutcome::Continue, StepOutcome::Answer)
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Number(_) | StepInput::Entity { .. } => {
                StepOutcome::Reject("測る点を指定してください".to_owned())
            }
        }
    }

    /// 測っている線。点線で見せる。実線にすると、これから描く線に見える。
    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let ends = self.points.iter().skip(1).copied().chain([cursor]);
        self.points
            .iter()
            .zip(ends)
            .map(|(&from, to)| Line::new(from, to))
            .collect()
    }

    fn readout(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        self.describe(cursor)
    }
}

/// ID。指した点の座標を出して終わる。
#[derive(Debug, Default, Clone)]
pub struct IdTool;

/// 座標。入力欄へそのまま写せる形にする。
fn position_text(p: Point2) -> String {
    format!("座標 {}", position(p))
}

/// 入力欄へそのまま写せる座標。
pub fn position(p: Point2) -> String {
    format!("{},{}", value_text(p.x), value_text(p.y))
}

impl Tool for IdTool {
    fn name(&self) -> &'static str {
        "ID"
    }

    fn prompt(&self) -> String {
        "座標を調べる点を指定:".to_owned()
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => StepOutcome::AnswerAndFinish(position_text(p)),
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) | StepInput::Entity { .. } => {
                StepOutcome::Reject("座標を調べる点を指定してください".to_owned())
            }
        }
    }

    fn readout(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        Some(position_text(cursor))
    }
}
