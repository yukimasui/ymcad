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
use super::{EntityPreview, LockedShapes, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::{fmt_compact, fmt_limit, Limit};

/// 半径に使えない値を打ったときの案内。
const BAD_RADIUS: &str = "半径は 0 より大きい値を指定してください";
/// 接する相手にできない図形を指したときの案内。
const NOT_ROUND_OR_STRAIGHT: &str =
    "接する相手にできるのは、線分・作図線・ポリラインの辺・円・円弧です";
/// 同じ相手をもう一度指したときの案内。
const SAME_CURVE: &str = "もう指した線（円）と重なっています。別の線か円をクリックしてください";
/// 3 点を通る円が無いときの案内。
const IN_A_ROW: &str =
    "3 点が一直線に並んでいるため、円を作れません。線から離れた点を指定してください";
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
        let ranges = tangent_radii(a, b);
        if ranges
            .iter()
            .any(|(least, most)| (*least..=*most).contains(&radius))
        {
            // 円はあるのに求められないのは、図形に比べて桁違いの値だけ。
            return "この半径では計算できません。図形に合った大きさの値を指定してください"
                .to_owned();
        }
        let ranges: Vec<String> = ranges.into_iter().map(told_range).collect();
        format!(
            "半径 {} では、両方に接する円がありません。{}にしてください",
            fmt_compact(radius),
            ranges.join("か、")
        )
    })
}

/// 使える半径の範囲を言う。端の値をそのまま打っても描ける。
fn told_range((least, most): (f64, f64)) -> String {
    let from = fmt_limit(least, Limit::Least);
    if !most.is_finite() {
        return format!("{from} 以上");
    }
    let to = fmt_limit(most, Limit::Most);
    let is_empty = matches!((from.parse::<f64>(), to.parse::<f64>()), (Ok(a), Ok(b)) if a > b);
    if is_empty {
        // 4 桁の間に収まる狭い範囲。
        format!("{least} 〜 {most}")
    } else {
        format!("{from} 〜 {to}")
    }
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

    fn length_from(&self, _to: Point2) -> Option<Point2> {
        match self.state {
            CircleState::Radius { center } | CircleState::Diameter { center } => Some(center),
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

    /// 接する相手は見るだけなので、ロックしてあっても指せる（下図に接する円を描ける）。
    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Also
    }

    /// 打った半径（直径）の円が見えているので、クリックはその円に決める。
    fn click_confirms_typed(&self) -> bool {
        matches!(
            self.state,
            CircleState::Radius { .. }
                | CircleState::Diameter { .. }
                | CircleState::TouchingRadius { .. }
        )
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
                    "TTR" | "T" | "TTT" => CircleState::Touching {
                        picked: Vec::new(),
                        by_radius: w != "TTT",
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
        // 打った値（使えない数なら何も出さない）か、カーソルまでの長さ。
        let around = |center: Point2, share: f64| {
            let size = ctx.typed.unwrap_or_else(|| center.dist(cursor));
            if ctx.typed.is_some() && !is_size(size) {
                return Vec::new();
            }
            circle(Circle::new(center, size * share))
        };
        match &self.state {
            CircleState::Radius { center } => around(*center, 1.0),
            CircleState::Diameter { center } => around(*center, 0.5),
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
            CircleState::TouchingRadius { .. } => {
                self.touching(cursor, ctx).map(circle).unwrap_or_default()
            }
            // 接する相手は、指したものごとに `entity_preview` で見せる。何も指していない所はクリックしても
            // 断るので、描けるように見せない。
            CircleState::Center | CircleState::TwoPointsFirst | CircleState::Touching { .. } => {
                Vec::new()
            }
        }
    }

    /// 指している所で決まる半径か直径。欄にもプロンプトにも出ない。接する円が無いときは理由。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let size = |center: Point2| fmt_compact(center.dist(cursor));
        match self.state {
            CircleState::Radius { center } if ctx.typed.is_none() => {
                Some(format!("半径 {}", size(center)))
            }
            CircleState::Diameter { center } if ctx.typed.is_none() => {
                Some(format!("直径 {}", size(center)))
            }
            CircleState::TouchingRadius { .. } => Some(match self.touching(cursor, ctx) {
                Ok(c) => format!("半径 {}", fmt_compact(c.radius)),
                Err(why) => why,
            }),
            _ => None,
        }
    }

    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let made = self.plan(Touch { id, at }, &ctx.tool)?;
        Ok(made.map(|c| EntityPreview {
            added: vec![Geometry::Circle(c)],
            ..EntityPreview::default()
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
            (Some(c), true, _) => {
                let note = format!(
                    "この 2 つに接する円の半径は {} に決まるので、そのまま描きました",
                    fmt_compact(c.radius)
                );
                match adding("CIRCLE", Geometry::Circle(c), ctx) {
                    Ok(cmd) => StepOutcome::ApplyAndTell(cmd, note),
                    Err(why) => StepOutcome::Reject(why),
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::Lcg;

    /// 断る知らせに出てくる「〜以上」「〜 〜 〜」の数。
    fn told(message: &str) -> Vec<f64> {
        let (_, advice) = message.split_once("がありません。").expect("範囲を言う");
        let words = advice.split(|c: char| !(c.is_ascii_digit() || c == '.'));
        words.filter_map(|w| w.parse().ok()).collect()
    }

    /// 断ったときに言う範囲の端は、そのまま打つと描ける。
    #[test]
    fn the_told_radii_really_work() {
        let mut rng = Lcg::new(1303);
        let mut count = 0;
        for round in 0..4000 {
            let mut point = || Point2::new(rng.next_f64(-50.0, 50.0), rng.next_f64(-50.0, 50.0));
            let (p, q, r) = (point(), point(), point());
            // 離れた円どうし・中に収まる円・線と円。
            let inner = Circle::new(p, rng.next_f64(0.01, 8.0));
            let other = match round % 3 {
                0 => Geometry::Circle(Circle::new(q, rng.next_f64(0.01, 8.0))),
                1 => {
                    let center = p.lerp(q, 0.05);
                    let slack = rng.next_f64(0.001, 9.0);
                    let radius = center.dist(p) + inner.radius + slack;
                    Geometry::Circle(Circle::new(center, radius))
                }
                _ => Geometry::Line(Line::new(q, r)),
            };
            let (Some(a), Some(b)) = (
                Contact::of(&Geometry::Circle(inner), p),
                Contact::of(&other, q),
            ) else {
                continue;
            };
            for bad in [0.0005, 200.0] {
                let Err(why) = of_radius(&a, &b, bad) else {
                    continue;
                };
                for radius in told(&why) {
                    count += 1;
                    let made = of_radius(&a, &b, radius);
                    assert!(made.is_ok(), "{round}: {why} → {radius} → {made:?}");
                }
            }
        }
        assert!(count > 4000, "{count}");
    }

    /// 4 桁では書けない狭い範囲は、丸めずに言う。
    #[test]
    fn a_narrow_range_is_told_without_rounding() {
        assert_eq!(told_range((1.234_51, 5.678_99)), "1.2346 〜 5.6789");
        assert_eq!(told_range((1.000_01, 1.000_02)), "1.00001 〜 1.00002");
        assert_eq!(told_range((20.0, f64::INFINITY)), "20 以上");
    }
}
