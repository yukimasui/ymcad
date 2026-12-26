//! ROTATE の角度と SCALE の倍率を、「今の向き・長さ」と「新しい向き・長さ」から決める（`R`。Issue #129、
//! ADR-0088）。

use cad_core::geom::{Line, Point2};

use super::StepInput;

/// 何を比べるか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Measure {
    /// 向き。値はラジアン、打つ数は度。
    Angle,
    /// 長さ。
    Length,
}

/// 今の向き・長さと比べて決める途中。
#[derive(Debug, Clone, Copy)]
pub(super) struct Reference {
    measure: Measure,
    /// 元の図形を残すか（`C`）。プロンプトに出す。
    copies: bool,
    stage: Stage,
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// 今の値か、測る 1 点目を待っている。
    Now,
    /// 測る 2 点目を待っている。
    To { from: Point2 },
    /// 新しい値を待っている。
    New { now: f64 },
}

/// 1 手の結果。
#[derive(Debug)]
pub(super) enum Referred {
    /// まだ決まらない。
    Asking,
    /// 決まった。角度なら回す角度 [rad]、長さなら倍率。
    Done(f64),
    /// 受け取れない。
    Refused(String),
    /// 空の `Enter`。
    Finish,
}

impl Reference {
    pub(super) fn new(measure: Measure, copies: bool) -> Self {
        Self {
            measure,
            copies,
            stage: Stage::Now,
        }
    }

    /// 途中で、元の図形を残すと決めた。
    pub(super) fn keep_original(&mut self) {
        self.copies = true;
    }

    pub(super) fn prompt(&self) -> String {
        let (ask, copying) = match (self.stage, self.measure) {
            (Stage::Now, Measure::Angle) => (
                "今の角度か、今の向きの 1 点目を指定 [コピー(C)]:",
                "今の角度か、今の向きの 1 点目を指定 <コピー>:",
            ),
            (Stage::Now, Measure::Length) => (
                "今の長さか、長さを測る 1 点目を指定 [コピー(C)]:",
                "今の長さか、長さを測る 1 点目を指定 <コピー>:",
            ),
            (Stage::To { .. }, Measure::Angle) => (
                "今の向きの 2 点目を指定 [コピー(C)]:",
                "今の向きの 2 点目を指定 <コピー>:",
            ),
            (Stage::To { .. }, Measure::Length) => (
                "長さを測る 2 点目を指定 [コピー(C)]:",
                "長さを測る 2 点目を指定 <コピー>:",
            ),
            (Stage::New { .. }, Measure::Angle) => (
                "新しい角度か、基点から見て向ける先の点を指定（水平・垂直は Shift か F8） [コピー(C)]:",
                "新しい角度か、基点から見て向ける先の点を指定（水平・垂直は Shift か F8） <コピー>:",
            ),
            (Stage::New { .. }, Measure::Length) => (
                "新しい長さか、基点からその長さの点を指定 [コピー(C)]:",
                "新しい長さか、基点からその長さの点を指定 <コピー>:",
            ),
        };
        if self.copies { copying } else { ask }.to_owned()
    }

    /// 相対座標と直交・極の基準になる点。
    pub(super) fn last_point(&self, base: Point2) -> Point2 {
        match self.stage {
            Stage::To { from } => from,
            Stage::Now | Stage::New { .. } => base,
        }
    }

    /// 1 点目は図形の上の点なので、基点からの向きに寄せない。
    pub(super) fn tracks(&self) -> bool {
        !matches!(self.stage, Stage::Now)
    }

    /// 数を打てる段階か。
    pub(super) fn takes_number(&self) -> bool {
        !matches!(self.stage, Stage::To { .. })
    }

    /// 測っている 2 点の線。
    pub(super) fn guide(&self, cursor: Point2) -> Option<Line> {
        match self.stage {
            Stage::To { from } => Some(Line::new(from, cursor)),
            _ => None,
        }
    }

    /// `from` から `to` を測った値。重なっていれば `None`。
    fn measure(&self, from: Point2, to: Point2) -> Option<f64> {
        let v = to - from;
        let direction = v.normalized()?;
        Some(match self.measure {
            Measure::Angle => direction.angle(),
            Measure::Length => v.len(),
        })
    }

    /// 打った数の値。使えなければ `None`。
    fn typed(&self, n: f64) -> Option<f64> {
        match self.measure {
            Measure::Angle => n.is_finite().then(|| n.to_radians()),
            Measure::Length => (n.is_finite() && n > 0.0).then_some(n),
        }
    }

    /// 新しい値を決める段階で、いま決めたら掛かる値。
    pub(super) fn result(&self, typed: Option<f64>, base: Point2, cursor: Point2) -> Option<f64> {
        let Stage::New { now } = self.stage else {
            return None;
        };
        let new = match typed {
            Some(n) => self.typed(n)?,
            None => self.measure(base, cursor)?,
        };
        Some(match self.measure {
            Measure::Angle => new - now,
            Measure::Length => new / now,
        })
    }

    pub(super) fn step(&mut self, input: &StepInput, base: Point2) -> Referred {
        let value = match (input, self.stage) {
            (StepInput::Point(p), Stage::Now) => {
                self.stage = Stage::To { from: *p };
                return Referred::Asking;
            }
            (StepInput::Point(p), Stage::To { from }) => self.measure(from, *p),
            (StepInput::Point(p), Stage::New { .. }) => self.measure(base, *p),
            (StepInput::Number(n), Stage::Now | Stage::New { .. }) => match self.typed(*n) {
                Some(value) => Some(value),
                None => {
                    return Referred::Refused("長さは 0 より大きい値を指定してください".to_owned());
                }
            },
            (StepInput::Word(w), _) => {
                return Referred::Refused(format!("不明なオプションです: {w}"));
            }
            (StepInput::Enter, _) => return Referred::Finish,
            _ => return Referred::Refused("点を指定してください".to_owned()),
        };
        let Some(value) = value else {
            return Referred::Refused("同じ点です。離れた点を指定してください".to_owned());
        };
        match (self.stage, self.measure) {
            (Stage::New { now }, Measure::Angle) => Referred::Done(value - now),
            (Stage::New { now }, Measure::Length) => Referred::Done(value / now),
            _ => {
                self.stage = Stage::New { now: value };
                Referred::Asking
            }
        }
    }
}
