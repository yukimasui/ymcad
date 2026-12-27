//! 円弧（ARC）。

use cad_core::geom::construct::{arc_about, arc_of_bulge, bulge_of_angle, bulge_of_radius};
use cad_core::geom::tolerance::wrap_2pi;
use cad_core::geom::{Arc, ArcSegment, Circle, Line, Point2, Vec2};
use cad_core::snap::SnapBase;
use cad_core::Geometry;

use super::draw::{add_one_and_finish, is_size, COLLINEAR};
use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::cmdline::dimension::DimKind;
use crate::properties::{fmt_compact, fmt_fixed, fmt_limit, Limit};
use crate::selection;

/// 中心角に使えない値を打ったときの案内。
const BAD_ANGLE: &str = "中心角は 0 より大きく 360 より小さい値を指定してください";
/// 続ける相手が図面に無いときの案内。
const NOTHING_TO_CONTINUE: &str =
    "続ける線分・円弧・ポリラインがまだありません。円弧の始点を指定してください";
/// 打った半径の弧が、まっすぐな線になるときの案内。
const FLAT_RADIUS: &str = "半径が大きすぎて、まっすぐな線になります。小さい値を指定してください";
/// 打った中心角の弧が、線か、けた違いに大きな円になるときの案内。
const FLAT_ANGLE: &str = "この中心角では円弧になりません。0 と 360 から離れた値を指定してください";
/// 続ける円弧が作れないときの案内。
const STRAIGHT: &str = "まっすぐ先と真後ろへは、円弧をつなげません。横へずらしてください";

/// 円弧。3 点（始点・通過点・終点）が既定。`C` で中心から、`E` で両端から決める。
/// 始点の代わりに `Enter` で、直前に描いた線の終わりからなめらかに続ける。
#[derive(Debug, Default, Clone)]
pub struct ArcTool {
    state: ArcState,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum ArcState {
    /// 始点（またはオプション・`Enter`）待ち。
    #[default]
    Start,
    /// 3 点指定の通過点待ち。
    Through { start: Point2 },
    /// 3 点指定の終点待ち。
    Until { start: Point2, through: Point2 },
    /// 直前の線から続ける。`dir` の向きに出て、着く点を待っている。
    ///
    /// `other` … カーソルが図面の外にあるうちに始めた（ボタンを押した）ときの、円弧の反対の端。カーソルが
    /// そちらに近づいたら入れ替える（[`Tool::follow`]）。
    Continuing {
        start: Point2,
        dir: Vec2,
        other: Option<(Point2, Vec2)>,
    },
    /// 中心待ち。
    Center,
    /// 中心が決まり、始点待ち。
    FromCenter { center: Point2 },
    /// 中心と始点が決まり、終点か中心角待ち。
    Sweeping {
        center: Point2,
        start: Point2,
        clockwise: bool,
    },
    /// 両端の 1 点目待ち。
    FirstEnd,
    /// 両端の 2 点目待ち。
    SecondEnd { start: Point2 },
    /// 両端が決まり、ふくらみ待ち。打つ数値は `by_angle` なら中心角、でなければ半径。
    Bulging {
        start: Point2,
        end: Point2,
        by_angle: bool,
    },
}

/// `Enter` で続ける相手の終わりから、続ける段階。
///
/// いちばん後に描いた線分・円弧・開いたポリライン。円弧の図形は描いた向きを持たないので、`cursor` に近い
/// ほうの端にする（どちらから続くかは、クリックの前にラバーバンドで見える）。カーソルが図面の外なら
/// （リボンや画面下のボタンを押した）、描き終わった端にして、カーソルが来たら近いほうへ替える。
fn loose_end(ctx: &ToolCtx<'_>) -> Option<ArcState> {
    let from = |(start, dir)| ArcState::Continuing {
        start,
        dir,
        other: None,
    };
    let drawn_from = |id| ctx.drawn_from.iter().rfind(|(arc, _)| *arc == id);
    let of = |id, geom: &Geometry| match geom {
        Geometry::Line(l) => Some(from((l.b, l.dir()?))),
        Geometry::Polyline(p) if !p.closed => {
            Some(from((p.vertices.last()?.point, p.end_direction()?)))
        }
        Geometry::Arc(a) => {
            let leaving = |end: Point2, turn: f64| {
                let dir = (end - a.center).normalized()?.perp() * turn;
                Some((end, dir))
            };
            let first = leaving(a.start_point(), -1.0)?;
            let last = leaving(a.end_point(), 1.0)?;
            let is_first = match ctx.cursor {
                Some(c) => c.dist(first.0) < c.dist(last.0),
                None => drawn_from(id).is_some_and(|(_, from)| from.eq_tol(last.0)),
            };
            let ((start, dir), other) = if is_first {
                (first, last)
            } else {
                (last, first)
            };
            Some(ArcState::Continuing {
                start,
                dir,
                other: ctx.cursor.is_none().then_some(other),
            })
        }
        _ => None,
    };
    let ends = selection::selectable_ids(ctx.doc).filter_map(|id| {
        let geom = &ctx.doc.entities().get(id)?.geom;
        of(id, geom)
    });
    ends.last()
}

/// 半径か中心角とカーソルから、`start` と `end` を結ぶ円弧。
fn bulging(
    (start, end): (Point2, Point2),
    by_angle: bool,
    value: Option<f64>,
    cursor: Option<Point2>,
) -> Result<Arc, String> {
    let bulge = match (value, by_angle) {
        (Some(deg), true) => {
            let bulge = bulge_of_angle(start, end, deg.to_radians(), cursor);
            bulge.ok_or_else(|| BAD_ANGLE.to_owned())?
        }
        (Some(r), false) if !is_size(r) => {
            return Err("半径は 0 より大きい値を指定してください".to_owned())
        }
        (Some(r), false) => bulge_of_radius(start, end, r, cursor).ok_or_else(|| {
            format!(
                "半径 {} では両端に届きません。{} 以上にしてください",
                fmt_compact(r),
                fmt_limit(start.dist(end) / 2.0, Limit::Least)
            )
        })?,
        (None, _) => cursor
            .and_then(|c| ArcSegment::bulge_through(start, c, end))
            .ok_or_else(|| COLLINEAR.to_owned())?,
    };
    arc_of_bulge(start, end, bulge).ok_or_else(|| {
        match (value, by_angle) {
            (Some(_), true) => FLAT_ANGLE,
            (Some(_), false) => FLAT_RADIUS,
            (None, _) => COLLINEAR,
        }
        .to_owned()
    })
}

/// `center` のまわりを `start` から回る円弧。`degrees` が無ければ、`cursor` の向きまで。
fn sweeping(
    (center, start): (Point2, Point2),
    clockwise: bool,
    degrees: Option<f64>,
    cursor: Option<Point2>,
) -> Result<Arc, String> {
    let turn = if clockwise { -1.0 } else { 1.0 };
    let sweep = if let Some(degrees) = degrees {
        degrees.to_radians()
    } else {
        let to = cursor.and_then(|c| (c - center).normalized());
        let to = to.ok_or("終点が中心と重なっています。離れた点を指定してください")?;
        wrap_2pi((to.angle() - (start - center).angle()) * turn)
    };
    arc_about(center, start, sweep * turn).ok_or_else(|| {
        match degrees {
            Some(_) => "中心角は 0 以外で、360 より小さい値を指定してください",
            None => "始点と終点が同じ向きにあります。離れた点を指定してください",
        }
        .to_owned()
    })
}

impl Tool for ArcTool {
    fn name(&self) -> &'static str {
        "ARC"
    }

    fn prompt(&self) -> String {
        match self.state {
            ArcState::Start => {
                "円弧の始点を指定 [中心から(C)/両端から(E)] <Enter で直前の線から続ける>:"
            }
            ArcState::Through { .. } => "円弧の通過点を指定 [元に戻す(U)]:",
            ArcState::Until { .. } => "円弧の終点を指定 [元に戻す(U)]:",
            ArcState::Continuing { .. } => "続ける円弧の終点を指定:",
            ArcState::Center => "円弧の中心点を指定:",
            ArcState::FromCenter { .. } => "円弧の始点を指定:",
            ArcState::Sweeping { .. } => "円弧の中心角か、終点を指定 [逆回り(R)]:",
            ArcState::FirstEnd => "円弧の端の 1 点目を指定:",
            ArcState::SecondEnd { .. } => "円弧の端の 2 点目を指定:",
            ArcState::Bulging {
                by_angle: false, ..
            } => "円弧の半径か、通過点を指定 [中心角(A)]:",
            ArcState::Bulging { by_angle: true, .. } => "円弧の中心角か、通過点を指定 [半径(R)]:",
        }
        .to_owned()
    }

    fn last_point(&self) -> Option<Point2> {
        match self.state {
            ArcState::Start | ArcState::Center | ArcState::FirstEnd => None,
            ArcState::Through { start }
            | ArcState::Continuing { start, .. }
            | ArcState::Sweeping { start, .. }
            | ArcState::SecondEnd { start } => Some(start),
            ArcState::Until { through, .. } => Some(through),
            ArcState::FromCenter { center } => Some(center),
            ArcState::Bulging { end, .. } => Some(end),
        }
    }

    fn drawn_from(&self) -> Option<Point2> {
        match self.state {
            ArcState::Until { start, .. }
            | ArcState::Continuing { start, .. }
            | ArcState::Sweeping { start, .. }
            | ArcState::Bulging { start, .. } => Some(start),
            _ => None,
        }
    }

    fn follow(&mut self, cursor: Point2) {
        if let ArcState::Continuing {
            start,
            dir,
            other: Some(other),
        } = &mut self.state
        {
            if cursor.dist(other.0) < cursor.dist(*start) {
                (*start, *dir, *other) = (other.0, other.1, (*start, *dir));
            }
        }
    }

    /// 中心のまわりを回るときと、ふくらみを決めるときは、指した点に向かう線を引いていない。
    fn snap_base(&self) -> Option<SnapBase> {
        match self.state {
            ArcState::Sweeping { .. } | ArcState::Bulging { .. } => None,
            _ => self.last_point().map(SnapBase::from),
        }
    }

    /// 中心からの始点（半径と向き）と、弦を引く段階は、長さと角度で指定できる。
    /// 3 点の円弧の通過点と終点は、どこから測るのかが紛らわしいので参加しない。
    fn dimension_base(&self) -> Option<Point2> {
        match self.state {
            ArcState::FromCenter { .. }
            | ArcState::Continuing { .. }
            | ArcState::SecondEnd { .. } => self.last_point(),
            _ => None,
        }
    }

    fn dimension_kind(&self) -> DimKind {
        match self.state {
            ArcState::Continuing { .. } | ArcState::SecondEnd { .. } => DimKind::ChordAngle,
            _ => DimKind::LengthAngle,
        }
    }

    /// 中心のまわりを回るときは中心から。ふくらみは向きではなく位置で決まるので、直交・極から外す
    /// （端から水平・垂直にすると、選べる形がほとんど無くなる）。
    fn tracking_base(&self) -> Option<Point2> {
        match self.state {
            ArcState::Sweeping { center, .. } => Some(center),
            ArcState::Bulging { .. } => None,
            _ => self.last_point(),
        }
    }

    /// 打った半径・中心角の円弧が見えているので、クリックはそれに決める。
    fn click_confirms_typed(&self) -> bool {
        matches!(
            self.state,
            ArcState::Sweeping { .. } | ArcState::Bulging { .. }
        )
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => self.place(p, ctx),
            StepInput::Word(w) => {
                let next = match (self.state, w.as_str()) {
                    (ArcState::Start, "C") => ArcState::Center,
                    (ArcState::Start, "E") => ArcState::FirstEnd,
                    (
                        ArcState::Sweeping {
                            center,
                            start,
                            clockwise,
                        },
                        "R",
                    ) => ArcState::Sweeping {
                        center,
                        start,
                        clockwise: !clockwise,
                    },
                    (ArcState::Bulging { start, end, .. }, "A" | "R") => ArcState::Bulging {
                        start,
                        end,
                        by_angle: w == "A",
                    },
                    _ => return StepOutcome::Reject(format!("不明なオプションです: {w}")),
                };
                self.state = next;
                StepOutcome::Continue
            }
            StepInput::Number(v) if self.click_confirms_typed() => {
                finish(self.shaped(Some(v), ctx.cursor), ctx)
            }
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            StepInput::Enter if self.state == ArcState::Start => match loose_end(ctx) {
                Some(state) => {
                    self.state = state;
                    StepOutcome::Continue
                }
                None => StepOutcome::Reject(NOTHING_TO_CONTINUE.to_owned()),
            },
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let line = |from| Geometry::Line(Line::new(from, cursor));
        let arc = self.shaped(ctx.typed, Some(cursor)).map(Geometry::Arc);
        match self.state {
            ArcState::Start | ArcState::Center | ArcState::FirstEnd => Vec::new(),
            // どの円の上の弧になるかを、始点を決める前に見せる。
            ArcState::FromCenter { center } => vec![
                line(center),
                Geometry::Circle(Circle::new(center, center.dist(cursor))),
            ],
            // 終点は、中心からカーソルへの線が円を横切る所。
            ArcState::Sweeping { center, .. } => {
                let mut shapes: Vec<_> = arc.into_iter().collect();
                if ctx.typed.is_none() {
                    shapes.push(line(center));
                }
                shapes
            }
            ArcState::Through { start } | ArcState::SecondEnd { start } => vec![line(start)],
            // 弧にならない所では、代わりに補助線を出す。
            ArcState::Until { through, .. } => vec![arc.unwrap_or_else(|_| line(through))],
            ArcState::Continuing { start, .. } => vec![arc.unwrap_or_else(|_| line(start))],
            ArcState::Bulging { start, end, .. } => match (arc, ctx.typed) {
                (Ok(arc), _) => vec![arc],
                (Err(_), None) => vec![Geometry::Line(Line::new(start, end))],
                (Err(_), Some(_)) => Vec::new(),
            },
        }
    }

    /// 決まりかけの半径と中心角。円弧が無いときは理由。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        if !self.click_confirms_typed() {
            return None;
        }
        Some(match self.shaped(ctx.typed, Some(cursor)) {
            Ok(arc) => format!(
                "半径 {} 中心角 {}°",
                fmt_compact(arc.radius),
                fmt_fixed(arc.sweep().to_degrees(), 2)
            ),
            Err(why) => why,
        })
    }
}

/// できた円弧を図面に足して終える。できなければ断る。
fn finish(made: Result<Arc, String>, ctx: &ToolCtx<'_>) -> StepOutcome {
    match made {
        Ok(arc) => add_one_and_finish("ARC", Geometry::Arc(arc), ctx),
        Err(why) => StepOutcome::Reject(why),
    }
}

impl ArcTool {
    /// 打った値 `value` か、無ければ `to` までの円弧。まだ形の決まらない段階なら断る理由が返る。
    fn shaped(&self, value: Option<f64>, to: Option<Point2>) -> Result<Arc, String> {
        let made = match (self.state, to) {
            (ArcState::Until { start, through }, Some(to)) => {
                Arc::from_3_points(start, through, to).ok_or(COLLINEAR)
            }
            (ArcState::Continuing { start, dir, .. }, Some(to)) => {
                ArcSegment::bulge_tangent(start, dir, to)
                    .and_then(|bulge| arc_of_bulge(start, to, bulge))
                    .ok_or(STRAIGHT)
            }
            (
                ArcState::Sweeping {
                    center,
                    start,
                    clockwise,
                },
                to,
            ) => return sweeping((center, start), clockwise, value, to),
            (
                ArcState::Bulging {
                    start,
                    end,
                    by_angle,
                },
                to,
            ) => return bulging((start, end), by_angle, value, to),
            _ => Err("点を指定してください"),
        };
        made.map_err(str::to_owned)
    }

    /// 指された点を、待っている点として受け取る。
    fn place(&mut self, p: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        self.state = match self.state {
            ArcState::Start => ArcState::Through { start: p },
            ArcState::Through { start } => ArcState::Until { start, through: p },
            ArcState::Center => ArcState::FromCenter { center: p },
            // ここで断らないと、次にどこを指しても円弧ができない。
            ArcState::FromCenter { center: last } | ArcState::SecondEnd { start: last }
                if last.eq_tol(p) =>
            {
                return StepOutcome::Reject("同じ点が指定されました".to_owned())
            }
            ArcState::FromCenter { center } => ArcState::Sweeping {
                center,
                start: p,
                clockwise: false,
            },
            ArcState::FirstEnd => ArcState::SecondEnd { start: p },
            ArcState::SecondEnd { start } => ArcState::Bulging {
                start,
                end: p,
                by_angle: false,
            },
            ArcState::Until { .. }
            | ArcState::Continuing { .. }
            | ArcState::Sweeping { .. }
            | ArcState::Bulging { .. } => return finish(self.shaped(None, Some(p)), ctx),
        };
        StepOutcome::Continue
    }
}
