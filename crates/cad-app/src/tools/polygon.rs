//! 正多角形（POLYGON）。1 本の閉じたポリラインとして作る。

use cad_core::geom::construct::{
    polygon_circumscribed, polygon_inscribed, polygon_on_edge, upright_arm, POLYGON_SIDES,
};
use cad_core::geom::{Point2, Polyline};
use cad_core::snap::SnapBase;
use cad_core::Geometry;

use super::draw::{add_one_and_finish, is_size, within_range, TOO_LARGE};
use super::{StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::properties::fmt_compact;

const BAD_RADIUS: &str = "半径は 0 より大きい値を指定してください";
const RADIUS_TOO_LARGE: &str = "半径が大きすぎます。小さい値を指定してください";
const SAME_POINT: &str = "同じ点が指定されました";

/// 正多角形。辺の数 → 中心 → 半径。`E` で 1 つの辺から描く。
///
/// 辺の数を変えないなら、いきなり中心を指せる（マウスだけで描けるように）。
#[derive(Debug, Default, Clone)]
pub struct PolygonTool {
    state: PolygonState,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum PolygonState {
    /// 辺の数か、中心待ち。
    #[default]
    Sides,
    /// 辺の数が決まり、中心待ち。
    Center,
    /// 半径待ち。
    Radius { center: Point2 },
    /// 辺の始点待ち。
    EdgeStart,
    /// 辺の終点待ち。
    EdgeEnd { start: Point2 },
}

/// 打った辺の数。3〜1024 の整数でなければ `None`。
fn sides_from(value: f64) -> Option<u32> {
    // 整数を f64 にするほうは誤差が無いので、比べて探す（逆は切り捨てになる）。
    POLYGON_SIDES.into_iter().find(|n| f64::from(*n) == value)
}

impl Tool for PolygonTool {
    fn name(&self) -> &'static str {
        "POLYGON"
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    /// 前に使った辺の数と、内接・外接のどちらかを、使う段階で見せる。
    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let sides = settings.polygon_sides;
        match (self.state, settings.polygon_circumscribed) {
            (PolygonState::Sides, _) => {
                format!("辺の数か、多角形の中心点を指定 [辺から(E)] <Enter で {sides} 角形のまま>:")
            }
            (PolygonState::Center, _) => {
                format!("辺の数か、{sides} 角形の中心点を指定 [辺から(E)]:")
            }
            (PolygonState::Radius { .. }, false) => {
                format!("半径か、{sides} 角形の角の位置を指定 [円の外側に(C)]:")
            }
            (PolygonState::Radius { .. }, true) => {
                format!("半径か、{sides} 角形の辺の真ん中の位置を指定 [円の内側に(I)]:")
            }
            (PolygonState::EdgeStart, _) => format!("{sides} 角形の辺の始点を指定:"),
            (PolygonState::EdgeEnd { .. }, _) => format!("{sides} 角形の辺の終点を指定:"),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.state {
            PolygonState::Radius { center } => Some(center),
            PolygonState::EdgeEnd { start } => Some(start),
            _ => None,
        }
    }

    /// 角や辺が指した点を通るだけで、相手に触れるとは限らない。接点を出さない。
    fn snap_base(&self) -> Option<SnapBase> {
        self.last_point().map(|point| SnapBase {
            point,
            tangent: None,
        })
    }

    /// 辺は、長さと角度で指定できる。中心からの数値は半径。
    fn dimension_base(&self) -> Option<Point2> {
        match self.state {
            PolygonState::EdgeEnd { start } => Some(start),
            _ => None,
        }
    }

    /// 打った半径の形が見えているので、クリックはそれに決める。辺の数を打ったときも、クリックで
    /// 中心まで決めると、打った数が次の半径の欄に残る。
    fn click_confirms_typed(&self) -> bool {
        matches!(
            self.state,
            PolygonState::Sides | PolygonState::Center | PolygonState::Radius { .. }
        )
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let is_choosing = matches!(self.state, PolygonState::Sides | PolygonState::Center);
        match (self.state, input) {
            // 中心を聞いている間も、数を打ち直せば辺の数を変える（ほかの意味が無い）。
            (PolygonState::Sides | PolygonState::Center, StepInput::Number(value)) => {
                match sides_from(value) {
                    Some(polygon_sides) => {
                        self.state = PolygonState::Center;
                        StepOutcome::Setting(ToolSettings {
                            polygon_sides,
                            ..ctx.settings
                        })
                    }
                    None => StepOutcome::Reject(format!(
                        "辺の数は {} 〜 {} の整数で指定してください",
                        POLYGON_SIDES.start(),
                        POLYGON_SIDES.end()
                    )),
                }
            }
            (PolygonState::Sides, StepInput::Enter) => {
                self.state = PolygonState::Center;
                StepOutcome::Continue
            }
            (_, StepInput::Word(w)) if is_choosing && w == "E" => {
                self.state = PolygonState::EdgeStart;
                StepOutcome::Continue
            }
            (PolygonState::Sides | PolygonState::Center, StepInput::Point(p)) => {
                self.state = PolygonState::Radius { center: p };
                StepOutcome::Continue
            }
            (PolygonState::Radius { .. }, StepInput::Word(w)) if w == "I" || w == "C" => {
                StepOutcome::Setting(ToolSettings {
                    polygon_circumscribed: w == "C",
                    ..ctx.settings
                })
            }
            (PolygonState::EdgeStart, StepInput::Point(p)) => {
                self.state = PolygonState::EdgeEnd { start: p };
                StepOutcome::Continue
            }
            (PolygonState::Radius { .. }, StepInput::Number(r)) => {
                self.finish(Some(r), Point2::ORIGIN, ctx)
            }
            (PolygonState::Radius { .. } | PolygonState::EdgeEnd { .. }, StepInput::Point(p)) => {
                self.finish(None, p, ctx)
            }
            (_, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (_, StepInput::Word(w)) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            (_, StepInput::Number(_)) => StepOutcome::Reject("点を指定してください".to_owned()),
            (_, StepInput::Entity { .. }) => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let made = self.shape(ctx.typed, cursor, &ctx.settings);
        made.map(|poly| vec![Geometry::Polyline(poly)])
            .unwrap_or_default()
    }

    /// 半径は、欄にもプロンプトにも出ない。打った半径で形ができないときは理由。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let PolygonState::Radius { center } = self.state else {
            return None;
        };
        if ctx.typed.is_some() {
            if let Err(why) = self.shape(ctx.typed, cursor, &ctx.settings) {
                return Some(why);
            }
        }
        let radius = ctx.typed.unwrap_or_else(|| center.dist(cursor));
        Some(format!("半径 {}", fmt_compact(radius)))
    }
}

impl PolygonTool {
    /// 打った半径 `typed` か、無ければ `to` で決まる形。作れないときは理由。
    ///
    /// 半径だけを打ったときは、下の辺を水平にする。向きも決めたいときは、点を指すか `@10<30` と打つ。
    fn shape(
        &self,
        typed: Option<f64>,
        to: Point2,
        settings: &ToolSettings,
    ) -> Result<Polyline, String> {
        let (sides, outside) = (settings.polygon_sides, settings.polygon_circumscribed);
        let (made, too_large) = match self.state {
            PolygonState::Radius { center } => {
                let to = match typed {
                    Some(radius) if !is_size(radius) => return Err(BAD_RADIUS.to_owned()),
                    Some(radius) => center + upright_arm(radius, sides, outside),
                    None => to,
                };
                if center.eq_tol(to) {
                    return Err(SAME_POINT.to_owned());
                }
                let made = if outside {
                    polygon_circumscribed(center, to, sides)
                } else {
                    polygon_inscribed(center, to, sides)
                };
                (made, RADIUS_TOO_LARGE)
            }
            PolygonState::EdgeEnd { start } if !start.eq_tol(to) => {
                (polygon_on_edge(start, to, sides), TOO_LARGE)
            }
            _ => return Err(SAME_POINT.to_owned()),
        };
        // 外側に接する形の角や、長い辺の向かいは、指した点よりずっと遠くにできる。
        within_range(made, too_large)
    }

    fn finish(&self, typed: Option<f64>, to: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        match self.shape(typed, to, &ctx.settings) {
            Ok(made) => add_one_and_finish(self.name(), Geometry::Polyline(made), ctx),
            Err(why) => StepOutcome::Reject(why),
        }
    }
}
