//! 図形を、相手の位置・向き・大きさに合わせる（ALIGN。Issue #129、ADR-0088）。

use cad_core::command::{AlignEntities, Motion};
use cad_core::geom::tolerance::{eq_angle, eq_len, wrap_signed};
use cad_core::geom::{Line, Point2};
use cad_core::Geometry;

use super::edit::{is_valid_factor, transformed_selection};
use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::fmt_compact;

/// 元の点と先の点。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pair {
    from: Point2,
    to: Point2,
}

/// 「元の点 → 先の点」1 組で動かし、2 組で向きも合わせる。
#[derive(Debug, Default, Clone)]
pub struct AlignTool {
    stage: Stage,
    /// 大きさも合わせるか。
    sizes: bool,
}

#[derive(Debug, Default, Clone, Copy)]
enum Stage {
    /// 1 組目の元の点を待っている。
    #[default]
    From,
    To {
        from: Point2,
    },
    /// 2 組目の元の点を待っている。
    SecondFrom {
        first: Pair,
    },
    SecondTo {
        first: Pair,
        from: Point2,
    },
}

const SAME_POINT: &str = "1 点目と同じ点です。向きを決めるので、離れた点を指定してください";

fn shift(pair: Pair) -> Motion {
    Motion {
        from: pair.from,
        to: pair.to,
        angle: 0.0,
        factor: 1.0,
    }
}

impl AlignTool {
    /// 2 組の点から決まる動かし方。先の点が重なっていて決まらなければ `None`。
    ///
    /// 向きや大きさがもう合っていれば、そこは変えない。計算の誤差を座標に入れず、寸法も付いてくる。
    fn motion(&self, first: Pair, from: Point2, to: Point2) -> Option<Motion> {
        let (before, after) = (from - first.from, to - first.to);
        let turn = wrap_signed(after.normalized()?.angle() - before.normalized()?.angle());
        let factor = after.len() / before.len();
        Some(Motion {
            angle: if eq_angle(turn, 0.0) { 0.0 } else { turn },
            factor: if self.sizes && !eq_len(factor, 1.0) {
                factor
            } else {
                1.0
            },
            ..shift(first)
        })
    }

    fn finish(motion: Motion, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if motion.is_shift() && motion.from.eq_tol(motion.to) {
            return StepOutcome::Done("もう合っているので、動かしていません".to_owned());
        }
        if !is_valid_factor(motion.factor) {
            return StepOutcome::Reject("大きさを合わせると、小さくなりすぎます".to_owned());
        }
        StepOutcome::Apply(Box::new(AlignEntities::new("ALIGN", targets, motion)))
    }

    /// カーソルが `cursor` のときの動かし方。
    fn motion_now(&self, cursor: Point2) -> Option<Motion> {
        match self.stage {
            Stage::From => None,
            Stage::To { from } => Some(shift(Pair { from, to: cursor })),
            Stage::SecondFrom { first } => Some(shift(first)),
            Stage::SecondTo { first, from } => self.motion(first, from, cursor),
        }
    }
}

impl Tool for AlignTool {
    fn name(&self) -> &'static str {
        "ALIGN"
    }

    fn prompt(&self) -> String {
        match (self.stage, self.sizes) {
            (Stage::From, _) => "合わせる元の 1 点目を指定:".to_owned(),
            (Stage::To { .. }, _) => "1 点目を重ねる先の点を指定:".to_owned(),
            (Stage::SecondFrom { .. }, _) => {
                "合わせる元の 2 点目を指定 <Enter で移動だけ>:".to_owned()
            }
            (Stage::SecondTo { .. }, false) => {
                "2 点目を向ける先の点を指定 [大きさも合わせる(S)=オフ]:".to_owned()
            }
            (Stage::SecondTo { .. }, true) => {
                "2 点目を重ねる先の点を指定 [大きさも合わせる(S)=オン]:".to_owned()
            }
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        match self.stage {
            Stage::From => None,
            Stage::To { from } => Some(from),
            Stage::SecondFrom { first } => Some(first.from),
            Stage::SecondTo { first, .. } => Some(first.to),
        }
    }

    fn dimension_base(&self) -> Option<Point2> {
        match self.stage {
            Stage::To { from } => Some(from),
            _ => None,
        }
    }

    /// 元の 2 点目は図形の上の点なので、1 点目からの向きに寄せない。
    fn tracking_base(&self) -> Option<Point2> {
        match self.stage {
            Stage::SecondFrom { .. } => None,
            _ => self.last_point(),
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let p = match (input, self.stage) {
            (StepInput::Point(p), _) => p,
            (StepInput::SelectionReady, _) => return StepOutcome::Continue,
            (StepInput::Enter, Stage::SecondFrom { first }) => {
                return Self::finish(shift(first), ctx);
            }
            (StepInput::Enter, _) => return StepOutcome::Finish,
            (StepInput::Word(w), Stage::SecondTo { .. }) if w == "S" => {
                self.sizes = !self.sizes;
                return StepOutcome::Continue;
            }
            (StepInput::Word(w), _) => {
                return StepOutcome::Reject(format!("不明なオプションです: {w}"));
            }
            (StepInput::Number(_) | StepInput::Entity { .. }, _) => {
                return StepOutcome::Reject("点を指定してください".to_owned());
            }
        };
        self.stage = match self.stage {
            Stage::From => Stage::To { from: p },
            Stage::To { from } => Stage::SecondFrom {
                first: Pair { from, to: p },
            },
            Stage::SecondFrom { first } if first.from.eq_tol(p) => {
                return StepOutcome::Reject(SAME_POINT.to_owned());
            }
            Stage::SecondFrom { first } => Stage::SecondTo { first, from: p },
            Stage::SecondTo { first, from } => {
                return match self.motion(first, from, p) {
                    Some(motion) => Self::finish(motion, ctx),
                    None => StepOutcome::Reject(SAME_POINT.to_owned()),
                };
            }
        };
        StepOutcome::Continue
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let motion = self.motion_now(cursor);
        let motion = motion.filter(|m| is_valid_factor(m.factor));
        motion.map_or_else(Vec::new, |m| transformed_selection(ctx, |g| m.apply(g)))
    }

    /// 決まった組と、いま決めている組を結ぶ線。
    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let line = |pair: Pair| Line::new(pair.from, pair.to);
        match self.stage {
            Stage::From => Vec::new(),
            Stage::To { from } => vec![Line::new(from, cursor)],
            Stage::SecondFrom { first } => vec![line(first)],
            Stage::SecondTo { first, from } => vec![line(first), Line::new(from, cursor)],
        }
    }

    fn readout(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        let Stage::SecondTo { first, from } = self.stage else {
            return None;
        };
        let motion = self.motion(first, from, cursor)?;
        let angle = format!("回転角 {}°", fmt_compact(motion.angle.to_degrees()));
        Some(if self.sizes {
            format!("{angle}・尺度 {}", fmt_compact(motion.factor))
        } else {
            angle
        })
    }
}
