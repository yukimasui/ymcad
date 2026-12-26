//! 円（CIRCLE）。

use cad_core::geom::construct::{
    circle_through, tangent_of_fixed_radius, tangent_of_radius, tangent_radii, tangent_through,
    tangent_to_three, Contact,
};
use cad_core::geom::corner::picked_part;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::snap::{SnapBase, TangentBy};
use cad_core::{EntityId, Geometry};

use super::draw::{add_one_and_finish, adding, is_size};
use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::fmt_short;

/// 半径に使えない値を打ったときの案内。
const BAD_RADIUS: &str = "半径は 0 より大きい値を指定してください";
/// 接する相手にできない図形を指したときの案内。
const NOT_ROUND_OR_STRAIGHT: &str =
    "接する相手にできるのは、線分・作図線・ポリラインの辺・円・円弧です";
/// 同じ相手をもう一度指したときの案内。
const SAME_CURVE: &str = "もう指した線（円）と重なっています。別の線か円をクリックしてください";
/// 3 点を通る円が無いときの案内。
const IN_A_ROW: &str = "3 点が一直線に並んでいるため、円を作れません";
/// 3 つに接する円が無いときの案内。
const NONE_FOR_THREE: &str =
    "3 つすべてに接する円がありません。平行でない線か、別の円をクリックしてください";

/// 円。中心 + 半径が既定。`D` で直径、`2P`・`3P` で通る点、`TTR`・`TTT` で接する相手から決める。
#[derive(Debug, Default, Clone)]
pub struct CircleTool {
    state: CircleState,
}

/// 接する相手として指した図形と、指した所。
///
/// 線の位置は覚えず、使うたびに図面から読む（途中でパネルから変えられても、古い位置で描かない）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Touch {
    id: EntityId,
    at: Point2,
}

#[derive(Debug, Default, Clone, PartialEq)]
enum CircleState {
    /// 中心（またはオプション）待ち。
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
    /// 3 点指定の、1〜3 点目待ち。
    ThreePoints { points: Vec<Point2> },
    /// 接する相手を指すのを待っている。`by_radius` なら 2 つと半径、でなければ 3 つ。
    Touching { picked: Vec<Touch>, by_radius: bool },
    /// 2 つの相手が決まり、半径待ち。
    TouchingRadius { first: Touch, second: Touch },
}

impl Touch {
    /// 接する相手としての線か円。
    fn contact(self, ctx: &ToolCtx<'_>) -> Result<Contact, String> {
        let entity = ctx.doc.entities().get(self.id);
        entity
            .and_then(|e| Contact::of(&e.geom, self.at))
            .ok_or_else(|| NOT_ROUND_OR_STRAIGHT.to_owned())
    }
}

/// 半径 `radius` で 2 つに接する円。無ければ、何を変えればよいか。
fn of_radius(a: &Contact, b: &Contact, radius: f64) -> Result<Circle, String> {
    if !is_size(radius) {
        return Err(BAD_RADIUS.to_owned());
    }
    tangent_of_radius(a, b, radius).ok_or_else(|| {
        let ranges = tangent_radii(a, b).into_iter().map(|(least, most)| {
            if most.is_finite() {
                format!("{} 〜 {}", fmt_short(least), fmt_short(most))
            } else {
                format!("{} 以上", fmt_short(least))
            }
        });
        let ranges = ranges.collect::<Vec<_>>().join("か、");
        format!(
            "半径 {} では、両方に接する円がありません。{ranges}にしてください",
            fmt_short(radius)
        )
    })
}

/// 2 つに接し、`through` を通る円。
fn through_point(a: &Contact, b: &Contact, through: Point2) -> Result<Circle, String> {
    tangent_through(a, b, through).ok_or_else(|| {
        "ここを通って両方に接する円がありません。別の所をクリックするか、半径を打ってください"
            .to_owned()
    })
}

impl Tool for CircleTool {
    fn name(&self) -> &'static str {
        "CIRCLE"
    }

    fn prompt(&self) -> String {
        match &self.state {
            CircleState::Center => {
                "円の中心点を指定 [2点(2P)/3点(3P)/接点2つと半径(TTR)/接点3つ(TTT)]:"
            }
            CircleState::Radius { .. } => "円の半径を指定 [直径(D)]:",
            CircleState::Diameter { .. } => "円の直径を指定:",
            CircleState::TwoPointsFirst => "円の直径の 1 点目を指定:",
            CircleState::TwoPointsSecond { .. } => "円の直径の 2 点目を指定:",
            CircleState::ThreePoints { points } => match points.len() {
                0 => "円が通る 1 点目を指定:",
                1 => "円が通る 2 点目を指定:",
                _ => "円が通る 3 点目を指定:",
            },
            CircleState::Touching { picked, .. } => match picked.len() {
                0 => "円が接する 1 つ目の線か円をクリック:",
                1 => "円が接する 2 つ目の線か円をクリック:",
                _ => "円が接する 3 つ目の線か円をクリック:",
            },
            CircleState::TouchingRadius { .. } => "円の半径か、円が通る点を指定:",
        }
        .to_owned()
    }

    fn last_point(&self) -> Option<Point2> {
        match &self.state {
            CircleState::Radius { center } | CircleState::Diameter { center } => Some(*center),
            CircleState::TwoPointsSecond { first } => Some(*first),
            CircleState::ThreePoints { points } => points.last().copied(),
            _ => None,
        }
    }

    /// 直径の段階では、円は指した点ではなく真ん中を通る。3 点を通る円は、指した点を通っても触れるとは
    /// 限らない。指した所で相手に触れないので、接点を出さない。
    fn snap_base(&self) -> Option<SnapBase> {
        let touches = !matches!(
            self.state,
            CircleState::Diameter { .. } | CircleState::ThreePoints { .. }
        );
        self.last_point().map(|point| SnapBase {
            point,
            tangent: touches.then_some(TangentBy::Circle),
        })
    }

    fn wants_entity(&self) -> bool {
        matches!(self.state, CircleState::Touching { .. })
    }

    fn takes_point(&self) -> bool {
        !self.wants_entity()
    }

    /// 打った半径の円が見えているので、クリックはその円に決める。
    fn click_confirms_typed(&self) -> bool {
        matches!(self.state, CircleState::TouchingRadius { .. })
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.touches().iter().map(|t| t.id).collect()
    }

    fn held_parts(&self, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let part = |t: &Touch| picked_part(&ctx.doc.entities().get(t.id)?.geom, t.at);
        self.touches().iter().filter_map(part).collect()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (&mut self.state, input) {
            (CircleState::Center, StepInput::Point(p)) => {
                self.state = CircleState::Radius { center: p };
                StepOutcome::Continue
            }
            (CircleState::Center, StepInput::Word(w)) => {
                self.state = match w.as_str() {
                    "2P" => CircleState::TwoPointsFirst,
                    "3P" => CircleState::ThreePoints { points: Vec::new() },
                    "TTR" | "TTT" => CircleState::Touching {
                        picked: Vec::new(),
                        by_radius: w == "TTR",
                    },
                    _ => return StepOutcome::Reject(format!("不明なオプションです: {w}")),
                };
                StepOutcome::Continue
            }

            (CircleState::Radius { center }, StepInput::Word(w)) if w == "D" => {
                self.state = CircleState::Diameter { center: *center };
                StepOutcome::Continue
            }
            (CircleState::Radius { .. }, StepInput::Number(r)) if !is_size(r) => {
                StepOutcome::Reject(BAD_RADIUS.to_owned())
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

            (CircleState::ThreePoints { points }, StepInput::Point(p)) => match points[..] {
                [a, b] => match circle_through(a, b, p) {
                    Some(c) => Self::finish(c.center, c.radius, ctx),
                    None => StepOutcome::Reject(IN_A_ROW.to_owned()),
                },
                // ここで断らないと、3 点目をどこに置いても円ができない。
                [a] if a.eq_tol(p) => StepOutcome::Reject("同じ点が指定されました".to_owned()),
                _ => {
                    points.push(p);
                    StepOutcome::Continue
                }
            },

            (CircleState::Touching { .. }, StepInput::Entity { id, at }) => {
                self.touch(Touch { id, at }, ctx)
            }
            (CircleState::Touching { .. }, StepInput::Point(_)) => {
                StepOutcome::Reject("線か円の上をクリックしてください".to_owned())
            }
            (CircleState::Touching { .. }, StepInput::Number(_)) => {
                StepOutcome::Reject("線か円をクリックしてください".to_owned())
            }
            (CircleState::TouchingRadius { first, second }, StepInput::Number(r)) => {
                let made = Self::between(*first, *second, ctx, |a, b| of_radius(a, b, r));
                Self::finish_with(made, ctx)
            }
            (CircleState::TouchingRadius { first, second }, StepInput::Point(p)) => {
                let made = Self::between(*first, *second, ctx, |a, b| through_point(a, b, p));
                Self::finish_with(made, ctx)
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
        let circle = |c: Circle| vec![Geometry::Circle(c)];
        match &self.state {
            CircleState::Radius { center } => circle(Circle::new(*center, center.dist(cursor))),
            CircleState::Diameter { center } => {
                circle(Circle::new(*center, center.dist(cursor) / 2.0))
            }
            CircleState::TwoPointsSecond { first } => circle(Circle::new(
                first.lerp(cursor, 0.5),
                first.dist(cursor) / 2.0,
            )),
            CircleState::ThreePoints { points } => match points[..] {
                [] => Vec::new(),
                [.., last] => {
                    let through = |a: &[Point2]| circle_through(*a.first()?, last, cursor);
                    // 円にならない間は、代わりに補助線を出す（ARC と同じ）。
                    through(&points[..points.len() - 1])
                        .map_or_else(|| vec![Geometry::Line(Line::new(last, cursor))], circle)
                }
            },
            // 3 つ目を指す前から、2 つに接してカーソルを通る円を見せる。
            CircleState::Touching { picked, .. } => match picked[..] {
                [first, second] if ctx.pointed.is_none() => {
                    let made =
                        Self::between(first, second, ctx, |a, b| through_point(a, b, cursor));
                    made.map(circle).unwrap_or_default()
                }
                _ => Vec::new(),
            },
            CircleState::TouchingRadius { .. } => {
                self.touching(cursor, ctx).map(circle).unwrap_or_default()
            }
            CircleState::Center | CircleState::TwoPointsFirst => Vec::new(),
        }
    }

    /// 接する円の、カーソルで決まる半径。円が無いときは理由。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        matches!(self.state, CircleState::TouchingRadius { .. }).then(|| {
            match self.touching(cursor, ctx) {
                Ok(c) => format!("半径 {}", fmt_short(c.radius)),
                Err(why) => why,
            }
        })
    }

    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let made = self.plan(Touch { id, at }, &ctx.tool)?;
        Ok(made.map(|c| EntityPreview {
            removed: Vec::new(),
            added: vec![Geometry::Circle(c)],
        }))
    }
}

impl CircleTool {
    fn finish(center: Point2, radius: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        let circle = Circle::new(center, radius);
        if circle.is_degenerate() {
            return StepOutcome::Reject("半径が 0 です".to_owned());
        }
        add_one_and_finish("CIRCLE", Geometry::Circle(circle), ctx)
    }

    fn finish_with(made: Result<Circle, String>, ctx: &ToolCtx<'_>) -> StepOutcome {
        match made {
            Ok(c) => Self::finish(c.center, c.radius, ctx),
            Err(why) => StepOutcome::Reject(why),
        }
    }

    /// 接する相手として、もう指したもの。
    fn touches(&self) -> Vec<Touch> {
        match &self.state {
            CircleState::Touching { picked, .. } => picked.clone(),
            CircleState::TouchingRadius { first, second } => vec![*first, *second],
            _ => Vec::new(),
        }
    }

    /// 2 つの相手から `make` で作った円。
    fn between(
        first: Touch,
        second: Touch,
        ctx: &ToolCtx<'_>,
        make: impl FnOnce(&Contact, &Contact) -> Result<Circle, String>,
    ) -> Result<Circle, String> {
        make(&first.contact(ctx)?, &second.contact(ctx)?)
    }

    /// 半径を聞いている間の円。打ちかけの半径があればそれで、無ければカーソルを通るもの。
    fn touching(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Result<Circle, String> {
        let CircleState::TouchingRadius { first, second } = self.state else {
            return Err(String::new());
        };
        Self::between(first, second, ctx, |a, b| match ctx.typed {
            Some(radius) => of_radius(a, b, radius),
            None => through_point(a, b, cursor),
        })
    }

    /// `next` を指したらできる円。まだ決まらなければ `None`、指せなければ理由。
    fn plan(&self, next: Touch, ctx: &ToolCtx<'_>) -> Result<Option<Circle>, String> {
        let CircleState::Touching { picked, by_radius } = &self.state else {
            return Ok(None);
        };
        let new = next.contact(ctx)?;
        let picked = picked.iter().map(|t| t.contact(ctx));
        let picked = picked.collect::<Result<Vec<_>, _>>()?;
        if picked.iter().any(|c| c.is_on_same_curve(&new)) {
            return Err(SAME_CURVE.to_owned());
        }
        match &picked[..] {
            // 平行な 2 本の間のように、半径を選べない組み合わせ。聞いても、答えは 1 つしかない。
            [first] if *by_radius => Ok(tangent_of_fixed_radius(first, &new)),
            [first, second] => match tangent_to_three(first, second, &new) {
                Some(c) => Ok(Some(c)),
                None => Err(NONE_FOR_THREE.to_owned()),
            },
            _ => Ok(None),
        }
    }

    fn touch(&mut self, next: Touch, ctx: &ToolCtx<'_>) -> StepOutcome {
        let made = match self.plan(next, ctx) {
            Ok(made) => made,
            Err(why) => return StepOutcome::Reject(why),
        };
        let CircleState::Touching { picked, by_radius } = &mut self.state else {
            return StepOutcome::Continue;
        };
        match (made, *by_radius, &picked[..]) {
            (Some(c), true, _) => StepOutcome::ApplyAndTell(
                adding("CIRCLE", Geometry::Circle(c), ctx),
                format!(
                    "この 2 つに接する円の半径は {} に決まるので、そのまま描きました",
                    fmt_short(c.radius)
                ),
            ),
            (Some(c), false, _) => Self::finish(c.center, c.radius, ctx),
            (None, true, [first]) => {
                self.state = CircleState::TouchingRadius {
                    first: *first,
                    second: next,
                };
                StepOutcome::Continue
            }
            (None, ..) => {
                picked.push(next);
                StepOutcome::Continue
            }
        }
    }
}
