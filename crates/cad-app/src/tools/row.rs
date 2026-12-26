//! COPY の途中で、まっすぐ等間隔に並べる（`A`。Issue #129、ADR-0088）。
//!
//! 個数は、ARRAY と同じく**元の図形も入れて**数える。

use cad_core::command::Motion;
use cad_core::geom::{Point2, Vec2};

use super::array::{along, refusal, to_count, typed_count, TOO_FEW};
use super::{ToolCtx, ToolSettings};
use crate::properties::fmt_compact;

/// 並べ方と、決まった所まで。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Row {
    /// 指した位置を、次の 1 個ではなく最後の 1 個にして、間を等分するか。
    is_last: bool,
    /// 基点から、指した位置まで。
    to: Option<Vec2>,
}

/// 並べると決まったもの。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RowPlan {
    step: Vec2,
    /// 元も入れた個数。
    pub(super) count: u32,
}

impl RowPlan {
    pub(super) fn places(&self) -> Vec<Motion> {
        let place = |i: u32| Motion::shift(self.step * f64::from(i));
        (1..self.count).map(place).collect()
    }

    /// 並べられない理由。
    pub(super) fn refusal(&self, ctx: &ToolCtx<'_>) -> Option<String> {
        if self.count < 2 {
            return Some(TOO_FEW.to_owned());
        }
        refusal(u64::from(self.count), ctx)
    }

    /// カーソルのそばに出す個数と間隔。並べた後のプロンプトの「複写 n 個」は元を入れない数なので、
    /// 数え方も言う。
    fn label(&self) -> String {
        format!(
            "元も入れて {} 個（間隔 {}）",
            self.count,
            fmt_compact(self.step.len())
        )
    }
}

impl Row {
    pub(super) fn prompt_with(&self, settings: &ToolSettings) -> String {
        let n = settings.array.in_a_row;
        match (self.to, self.is_last, n) {
            (None, false, _) => "次の 1 個の位置を指定 [最後の位置で決める(F)=オフ]:".to_owned(),
            (None, true, _) => "最後の 1 個の位置を指定 [最後の位置で決める(F)=オン]:".to_owned(),
            (Some(_), false, 0) => {
                "個数か、端の位置を指定 [最後の位置で決める(F)=オフ]:".to_owned()
            }
            (Some(_), false, _) => {
                format!("個数か、端の位置を指定 [最後の位置で決める(F)=オフ] <Enter で元も入れて {n} 個>:")
            }
            (Some(_), true, 0) => {
                "個数か、次の 1 個の位置を指定 [最後の位置で決める(F)=オン]:".to_owned()
            }
            (Some(_), true, _) => format!(
                "個数か、次の 1 個の位置を指定 [最後の位置で決める(F)=オン] <Enter で元も入れて {n} 個>:"
            ),
        }
    }

    /// 位置が決まって、個数を待っているか。
    pub(super) fn is_counting(&self) -> bool {
        self.to.is_some()
    }

    pub(super) fn turn_over(&mut self) {
        self.is_last = !self.is_last;
    }

    /// 位置を決める。
    ///
    /// # Errors
    ///
    /// 基点と同じ点のとき。
    pub(super) fn place(&mut self, to: Vec2) -> Result<(), String> {
        if to.is_zero() {
            return Err("基点と同じ点です".to_owned());
        }
        self.to = Some(to);
        Ok(())
    }

    fn with_count(&self, count: u32) -> Option<RowPlan> {
        let to = self.to?;
        let gaps = if self.is_last { count.max(2) - 1 } else { 1 };
        let step = to / f64::from(gaps);
        Some(RowPlan { step, count })
    }

    /// 打った個数か、カーソルの所から決まる並び。位置がまだなら `None`。
    ///
    /// # Errors
    ///
    /// 打った数が個数にならないとき。
    pub(super) fn plan(
        &self,
        typed: Option<f64>,
        base: Point2,
        cursor: Option<Point2>,
    ) -> Result<Option<RowPlan>, String> {
        let Some(to) = self.to else {
            return Ok(None);
        };
        if let Some(n) = typed {
            return Ok(self.with_count(typed_count(n)?));
        }
        // 並びの線の上で、指した位置を 1 とした所。
        let Some(at) = cursor.map(|c| (c - base).dot(to) / to.len_sq()) else {
            return Ok(None);
        };
        if self.is_last {
            let gaps = to_count(1.0 / at.max(0.0)).max(1);
            return Ok(self.with_count(gaps.saturating_add(1)));
        }
        let (step, count) = along(0.0, at, 1.0);
        Ok(Some(RowPlan {
            step: to * step,
            count,
        }))
    }

    /// 前の回の個数での並び。まだ無ければ `None`。
    pub(super) fn again(&self, settings: &ToolSettings) -> Option<RowPlan> {
        let n = settings.array.in_a_row;
        self.with_count(n).filter(|_| n >= 2)
    }

    pub(super) fn readout(
        &self,
        base: Point2,
        cursor: Point2,
        ctx: &ToolCtx<'_>,
    ) -> Option<String> {
        match self.plan(ctx.typed, base, Some(cursor)) {
            Ok(None) => None,
            Err(why) => Some(why),
            Ok(Some(plan)) => Some(plan.refusal(ctx).unwrap_or_else(|| plan.label())),
        }
    }
}
