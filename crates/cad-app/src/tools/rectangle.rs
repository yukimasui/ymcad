//! 矩形（RECTANGLE）。

use cad_core::geom::construct::rectangle_on_edge;
use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::{Line, Point2, Polyline};
use cad_core::Geometry;

use super::draw::{add_one_and_finish, adding, within_range, TOO_LARGE};
use super::{StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::dimension::DimKind;
use crate::properties::fmt_short;

/// 辺の長さか高さが 0 の矩形になるときの案内。
const FLAT: &str = "面積が 0 の矩形です。縦にも横にも離れた点を指定してください";
const NO_HEIGHT: &str = "面積が 0 の矩形です。辺から離れた点を指定してください";

/// 矩形。対角 2 点で指定し、閉じたポリラインとして作る。`C` で中心から、`R` で傾けて描く。
/// `F` で角丸の半径を決める。
///
/// `F` は途中の段階でも受け付ける。前に決めた半径が大きすぎて断られたとき、
/// 1 つ目の点を指し直さずに変えられるように。
#[derive(Debug, Default, Clone)]
pub struct RectangleTool {
    way: Way,
    /// 1 つ目の点（角・中心・辺の始点）。
    first: Option<Point2>,
    /// 傾けて描くときの、辺の終点。
    second: Option<Point2>,
    /// 角丸の半径の入力待ちなら、`F` を打ったときの半径（空の `Enter` で使う値）。
    asking_radius: Option<f64>,
}

/// 何から決めるか。
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Way {
    /// 対角の 2 点。
    #[default]
    Corners,
    /// 中心と 1 つの角。
    Center,
    /// 1 つの辺と、向かいの辺までの高さ。
    Tilted,
}

/// 角丸の半径が大きすぎるときの案内。
fn too_round(radius: f64) -> String {
    // 黙って半径を縮めない。同じ半径でそろえるつもりの角が、1 つだけ違う大きさになる。
    format!(
        "角丸の半径 {} が大きすぎます。短い辺が {} 以上になる所を指定するか、\
         F で半径を変えてください",
        fmt_short(radius),
        fmt_short(2.0 * radius)
    )
}

/// 対角 2 点と角丸の半径から矩形を作る。作れないときは理由。
fn rectangle(a: Point2, b: Point2, radius: f64) -> Result<Polyline, String> {
    let short_side = (b.x - a.x).abs().min((b.y - a.y).abs());
    if is_zero_len(short_side) {
        return Err(FLAT.to_owned());
    }
    Polyline::rounded_rectangle(a, b, radius).ok_or_else(|| too_round(radius))
}

/// 辺 `a` → `b` と高さから矩形を作る。作れないときは理由。
fn tilted(a: Point2, b: Point2, height: f64, radius: f64) -> Result<Polyline, String> {
    if is_zero_len(height) {
        return Err(NO_HEIGHT.to_owned());
    }
    rectangle_on_edge(a, b, height, radius).ok_or_else(|| too_round(radius))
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
        match (self.way, self.first, self.second) {
            (Way::Corners, None, _) if sharp => {
                "矩形の 1 つ目の角を指定 [中心から(C)/傾ける(R)/角丸の半径(F)]:".to_owned()
            }
            (Way::Corners, None, _) => {
                format!("矩形の 1 つ目の角を指定 [中心から(C)/傾ける(R)/角丸の半径(F)={radius}]:")
            }
            (Way::Corners, ..) if sharp => "矩形のもう一方の角を指定 [角丸の半径(F)]:".to_owned(),
            (Way::Corners, ..) => format!("矩形のもう一方の角を指定 [角丸の半径(F)={radius}]:"),
            (Way::Center, None, _) if sharp => "矩形の中心点を指定 [角丸の半径(F)]:".to_owned(),
            (Way::Center, None, _) => format!("矩形の中心点を指定 [角丸の半径(F)={radius}]:"),
            (Way::Center, ..) if sharp => "矩形の 1 つの角を指定 [角丸の半径(F)]:".to_owned(),
            (Way::Center, ..) => format!("矩形の 1 つの角を指定 [角丸の半径(F)={radius}]:"),
            (Way::Tilted, None, _) if sharp => "矩形の辺の始点を指定 [角丸の半径(F)]:".to_owned(),
            (Way::Tilted, None, _) => format!("矩形の辺の始点を指定 [角丸の半径(F)={radius}]:"),
            (Way::Tilted, _, None) if sharp => "矩形の辺の終点を指定 [角丸の半径(F)]:".to_owned(),
            (Way::Tilted, _, None) => format!("矩形の辺の終点を指定 [角丸の半径(F)={radius}]:"),
            (Way::Tilted, ..) if sharp => {
                "矩形の向かいの辺の位置を指定 [角丸の半径(F)]:".to_owned()
            }
            (Way::Tilted, ..) => {
                format!("矩形の向かいの辺の位置を指定 [角丸の半径(F)={radius}]:")
            }
        }
    }

    fn last_point(&self) -> Option<Point2> {
        let last = self.second.or(self.first);
        last.filter(|_| self.asking_radius.is_none())
    }

    fn takes_point(&self) -> bool {
        self.asking_radius.is_none()
    }

    /// 2 つ目の点は、幅と高さ（傾けて描くときの辺は、長さと角度）で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.last_point().filter(|_| self.second.is_none())
    }

    fn dimension_kind(&self) -> DimKind {
        match self.way {
            Way::Corners => DimKind::WidthHeight,
            Way::Center => DimKind::CenteredWidthHeight,
            Way::Tilted if self.second.is_some() => DimKind::Rise,
            Way::Tilted => DimKind::LengthAngle,
        }
    }

    /// 傾けて描くときの高さ。どちら側へ伸ばすかは、カーソルで決まる。
    fn takes_distance(&self) -> bool {
        self.second.is_some() && self.asking_radius.is_none()
    }

    /// 打った高さの形が見えているので、クリックはその高さに決める。
    fn click_confirms_typed(&self) -> bool {
        self.takes_distance()
    }

    fn distance_now(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<f64> {
        self.height(ctx.typed, cursor).map(f64::abs)
    }

    /// 傾けて描くときの高さは、辺の線から測る。
    fn length_from(&self, to: Point2) -> Option<Point2> {
        let (a, b) = (self.first?, self.second.filter(|_| self.takes_distance())?);
        let edge = Line::new(a, b);
        Some(edge.point_at(edge.closest_param(to)))
    }

    /// 対角の点と向かいの辺は、向きではなく位置で決まる。直交にすると面積 0 の矩形になって
    /// 必ず断られるので、直交・極トラッキングから外す（ADR-0038）。傾ける辺には効く。
    fn tracking_base(&self) -> Option<Point2> {
        self.last_point()
            .filter(|_| self.way == Way::Tilted && self.second.is_none())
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
            StepInput::Point(p) => match (self.first, self.way, self.second) {
                (None, ..) => {
                    self.first = Some(p);
                    StepOutcome::Continue
                }
                (Some(a), Way::Tilted, None) => {
                    if a.eq_tol(p) {
                        return StepOutcome::Reject("同じ点が指定されました".to_owned());
                    }
                    self.second = Some(p);
                    StepOutcome::Continue
                }
                _ => self.finish(ctx.typed, Some(p), ctx),
            },
            StepInput::Number(v) if self.takes_distance() => {
                if !v.is_finite() || v <= 0.0 {
                    let why = "高さは 0 より大きい値を指定してください（側はカーソルで決まります）";
                    return StepOutcome::Reject(why.to_owned());
                }
                self.finish(Some(v), ctx.cursor, ctx)
            }
            StepInput::Word(w) if w == "F" => {
                self.asking_radius = Some(ctx.settings.rectangle_radius);
                StepOutcome::Continue
            }
            StepInput::Word(w) => {
                let at_start = self.way == Way::Corners && self.first.is_none();
                self.way = match w.as_str() {
                    "C" if at_start => Way::Center,
                    "R" if at_start => Way::Tilted,
                    _ => return StepOutcome::Reject(format!("不明なオプションです: {w}")),
                };
                StepOutcome::Continue
            }
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
        }
    }

    /// 角を丸めきれない大きさの間は、丸めない矩形を出す（縮めた角丸を見せて断ることはしない）。
    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(first) = self.last_point().and(self.first) else {
            return Vec::new();
        };
        if self.way == Way::Tilted && self.second.is_none() {
            return vec![Geometry::Line(Line::new(first, cursor))];
        }
        let radius = ctx.settings.rectangle_radius;
        let made = self.shape(ctx.typed, Some(cursor), radius);
        let made = made.or_else(|_| self.shape(ctx.typed, Some(cursor), 0.0));
        let flat = |_| match self.second {
            Some(second) => Geometry::Line(Line::new(first, second)),
            None => Geometry::Polyline(Polyline::rectangle(first, cursor)),
        };
        vec![made.map_or_else(flat, Geometry::Polyline)]
    }
}

impl RectangleTool {
    /// 傾けて描くときの高さ。辺を進む左側が正。
    fn height(&self, typed: Option<f64>, at: Option<Point2>) -> Option<f64> {
        let (a, b) = (self.first?, self.second?);
        let across = (b - a).normalized()?;
        let side = at.map(|at| across.cross(at - a));
        match typed {
            // カーソルが無ければ、進む左側。
            Some(height) => Some(height.copysign(side.unwrap_or(1.0))),
            None => side,
        }
    }

    /// `to`（か、打った高さ `typed`）で決まる矩形。作れないときは理由。
    fn shape(
        &self,
        typed: Option<f64>,
        to: Option<Point2>,
        radius: f64,
    ) -> Result<Polyline, String> {
        let missing = || "点を指定してください".to_owned();
        let first = self.first.ok_or_else(missing)?;
        if let Some(second) = self.second {
            let height = self.height(typed, to).ok_or_else(missing)?;
            return within_range(tilted(first, second, height, radius)?, TOO_LARGE);
        }
        let to = to.ok_or_else(missing)?;
        let made = match self.way {
            Way::Center => rectangle(first + (first - to), to, radius),
            _ => rectangle(first, to, radius),
        };
        within_range(made?, TOO_LARGE)
    }

    fn finish(&self, typed: Option<f64>, to: Option<Point2>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let radius = ctx.settings.rectangle_radius;
        let geom = match self.shape(typed, to, radius) {
            Ok(poly) => Geometry::Polyline(poly),
            Err(why) => return StepOutcome::Reject(why),
        };
        if is_zero_len(radius) {
            return add_one_and_finish(self.name(), geom, ctx);
        }
        // 前に決めた半径が残っていることに、描いた後でも気づけるように言う。プロンプトの
        // 値は見落としやすく、小さな角丸は画面でも分かりにくい（Issue #140）。
        let note = format!(
            "角丸の半径 {} で描きました（RECTANGLE の F で変更、0 で角丸なし）",
            fmt_short(radius)
        );
        match adding(self.name(), geom, ctx) {
            Ok(cmd) => StepOutcome::ApplyAndTell(cmd, note),
            Err(why) => StepOutcome::Reject(why),
        }
    }
}
