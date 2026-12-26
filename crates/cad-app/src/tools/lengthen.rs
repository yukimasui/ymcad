//! 線の端を動かして長さを変える（LENGTHEN。Issue #129、ADR-0087）。

use cad_core::command::{dimensions_after, ReplaceWithParts};
use cad_core::geom::trim::lengthen::{can_lengthen, length_of, lengthen, Lengthened, Reach};
use cad_core::geom::Point2;
use cad_core::{EntityId, Geometry};

use super::edit::keeps_bindings;
use super::offset::reason;
use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::dimension::DimKind;
use crate::properties::fmt_short;

/// ポリラインの、端の辺より手前の辺を指したとみなす距離 [px]。
const NEAR_PX: f64 = 10.0;

/// 動かす端の側 → 行き先。続けて何本でもでき、`Enter` で終わる。
#[derive(Debug, Default, Clone)]
pub struct LengthenTool {
    way: Way,
    /// カーソルで動かしている端。
    held: Option<(EntityId, Point2)>,
    /// 値の入力待ちか。
    asks: Option<Way>,
}

/// 長さの決め方。
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Way {
    /// カーソルで端を動かす。
    #[default]
    Cursor,
    /// 足す長さを決めておき、指した端に足していく。
    Add,
    /// 全体の長さを決めておき、指した線をそろえていく。
    Total,
}

/// 残した数字は、端を指した後の「足す長さ」として、知らないうちに使われてしまう。
const TYPED_TOO_EARLY: &str =
    "打った数字はまだ使いません。Backspace で消して、端の側をクリックするか、D か T で長さを決めてください";

const BOUND_END: &str = "この端は式で決まっているので、動かせません";

impl LengthenTool {
    /// `id` の `pick` に近い側の端を動かすと、どうなるか。
    ///
    /// クリックと、乗せたとき・動かしている間の見え方が、ここだけを通る。
    fn plan(
        id: EntityId,
        pick: Point2,
        reach: Reach,
        ctx: &ToolCtx<'_>,
    ) -> Result<Lengthened, String> {
        let entity = ctx.doc.entities().get(id).ok_or("図形が見つかりません")?;
        let made = lengthen(&entity.geom, pick, reach).map_err(|e| reason(&e))?;
        if !keeps_bindings(id, &entity.geom, &made.geom, ctx.editing, ctx.doc) {
            return Err(BOUND_END.to_owned());
        }
        Ok(made)
    }

    /// 動かしている端の行き先。`typed` は打った、足す長さ。
    fn plan_held(
        &self,
        to: Option<Point2>,
        typed: Option<f64>,
        ctx: &ToolCtx<'_>,
    ) -> Option<Result<Lengthened, String>> {
        let (id, pick) = self.held?;
        let near = NEAR_PX * ctx.px_len;
        let reach = match typed {
            Some(by) => Reach::By(by),
            None => Reach::To { point: to?, near },
        };
        Some(Self::plan(id, pick, reach, ctx))
    }

    /// 決めてある長さ。カーソルで動かすなら `None`。
    fn fixed(&self, settings: &ToolSettings) -> Option<Reach> {
        match self.way {
            Way::Cursor => None,
            Way::Add => Some(Reach::By(settings.lengthen_by)),
            Way::Total => Some(Reach::Total(settings.lengthen_total)),
        }
    }

    fn apply(
        id: EntityId,
        made: Result<Lengthened, String>,
        ctx: &ToolCtx<'_>,
    ) -> Result<StepOutcome, String> {
        let made = made?;
        let follows = keeps_vertices(id, &made.geom, ctx);
        let cmd = ReplaceWithParts::new("LENGTHEN", id, vec![made.geom]);
        let cmd = if follows {
            cmd.carrying_dimensions()
        } else {
            cmd
        };
        Ok(StepOutcome::ApplyAndContinue(Box::new(cmd)))
    }

    fn set_value(&mut self, way: Way, v: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        let mut settings = ctx.settings;
        match way {
            Way::Total if !v.is_finite() || v <= 0.0 => {
                return StepOutcome::Reject("0 より大きい値を指定してください".to_owned());
            }
            _ if !v.is_finite() || v == 0.0 => {
                return StepOutcome::Reject("0 でない値を指定してください".to_owned());
            }
            Way::Total => settings.lengthen_total = v,
            _ => settings.lengthen_by = v,
        }
        self.asks = None;
        self.way = way;
        StepOutcome::Setting(settings)
    }

    fn picked(
        &mut self,
        id: EntityId,
        at: Point2,
        ctx: &ToolCtx<'_>,
    ) -> Result<StepOutcome, String> {
        if ctx.typed.is_some() {
            return Err(TYPED_TOO_EARLY.to_owned());
        }
        if let Some(reach) = self.fixed(&ctx.settings) {
            return Self::apply(id, Self::plan(id, at, reach, ctx), ctx);
        }
        self.usable(id, ctx)?;
        self.held = Some((id, at));
        Ok(StepOutcome::Continue)
    }

    /// 長さを変えられる図形か。できなければ、その理由。
    fn usable(&self, id: EntityId, ctx: &ToolCtx<'_>) -> Result<(), String> {
        let entity = ctx.doc.entities().get(id).ok_or("図形が見つかりません")?;
        can_lengthen(&entity.geom).map_err(|e| reason(&e))
    }
}

/// 頂点の数が変わらないか。寸法は点の番号で付いてくるので、変わると別の点に付いてしまう。
fn keeps_vertices(id: EntityId, after: &Geometry, ctx: &ToolCtx<'_>) -> bool {
    let before = ctx.doc.entities().get(id).map(|e| &e.geom);
    match (before, after) {
        (Some(Geometry::Polyline(a)), Geometry::Polyline(b)) => {
            a.vertices.len() == b.vertices.len()
        }
        _ => true,
    }
}

/// 増える・消える部分と、付いてくる寸法。
fn shown(id: EntityId, made: Lengthened, ctx: &ToolCtx<'_>) -> EntityPreview {
    let follows = ctx.settings.dimensions_follow && keeps_vertices(id, &made.geom, ctx);
    let followed = if follows {
        dimensions_after(ctx.doc, &[(id, made.geom)])
    } else {
        Vec::new()
    };
    let dims = followed
        .into_iter()
        .map(|d| Geometry::Dimension(Box::new(d)));
    EntityPreview {
        removed: made.removed.into_iter().collect(),
        added: made.added.into_iter().collect(),
        made: dims.collect(),
    }
}

impl Tool for LengthenTool {
    fn name(&self) -> &'static str {
        "LENGTHEN"
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let by = fmt_short(settings.lengthen_by);
        let total = fmt_short(settings.lengthen_total);
        match (self.asks, self.held, self.way) {
            (Some(Way::Total), ..) => {
                format!("全体の長さを指定 <Enter で {total} のまま>:")
            }
            (Some(_), ..) => {
                format!("足す長さを指定（負の値で縮める） <Enter で {by} のまま>:")
            }
            (None, Some(_), _) => "端の行き先の点か足す長さを指定（負の値で縮める）:".to_owned(),
            (None, None, Way::Cursor) => {
                "動かす端の側をクリック [足す長さ(D)/全体の長さ(T)] <Enter で終了>:".to_owned()
            }
            (None, None, Way::Add) => {
                format!("{by} 足す側をクリック [足す(D)/全体(T)/カーソル(C)] <Enter で終了>:")
            }
            (None, None, Way::Total) => {
                format!("全体を {total} にする側をクリック [足す(D)/全体(T)/カーソル(C)] <Enter で終了>:")
            }
        }
    }

    fn wants_entity(&self) -> bool {
        self.asks.is_none() && self.held.is_none()
    }

    fn takes_point(&self) -> bool {
        self.asks.is_none()
    }

    fn takes_distance(&self) -> bool {
        self.held.is_some()
    }

    fn dimension_kind(&self) -> DimKind {
        DimKind::Distance
    }

    fn click_confirms_typed(&self) -> bool {
        self.held.is_some() || self.asks.is_some()
    }

    fn distance_now(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<f64> {
        Some(self.plan_held(cursor, ctx.typed, ctx)?.ok()?.by)
    }

    /// 動かした後の全体の長さ。できないなら、その理由。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let made = self.plan_held(Some(cursor), ctx.typed, ctx)?;
        Some(match made {
            Ok(made) => format!("全体 {}", fmt_short(made.length)),
            Err(why) => why,
        })
    }

    /// 決めた長さを足すときは、クリックする前に、できあがる長さを出す。
    fn entity_note(&self, id: EntityId, at: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let now = length_of(&ctx.doc.entities().get(id)?.geom)?;
        let Some(reach) = self.fixed(&ctx.settings) else {
            return Some(format!("全体 {}", fmt_short(now)));
        };
        let made = Self::plan(id, at, reach, ctx).ok()?;
        Some(format!(
            "全体 {} → {}",
            fmt_short(now),
            fmt_short(made.length)
        ))
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.held.iter().map(|(id, _)| *id).collect()
    }

    fn asks_option(&self) -> bool {
        self.asks.is_some()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if let Some(way) = self.asks {
            return match input {
                StepInput::Number(v) => self.set_value(way, v, ctx),
                StepInput::Enter => {
                    self.asks = None;
                    self.way = way;
                    StepOutcome::Continue
                }
                _ => StepOutcome::Reject("数値を指定してください".to_owned()),
            };
        }
        if let Some((id, _)) = self.held {
            let made = match input {
                StepInput::Point(to) => self.plan_held(Some(to), None, ctx),
                StepInput::Number(by) => self.plan_held(None, Some(by), ctx),
                StepInput::Word(w) => {
                    return StepOutcome::Reject(format!("不明なオプションです: {w}"));
                }
                _ => None,
            };
            let made = made.unwrap_or_else(|| Err("行き先の点を指定してください".to_owned()));
            return match Self::apply(id, made, ctx) {
                Ok(applied) => {
                    self.held = None;
                    applied
                }
                Err(why) => StepOutcome::Reject(why),
            };
        }
        match input {
            StepInput::Entity { id, at } => {
                self.picked(id, at, ctx).unwrap_or_else(StepOutcome::Reject)
            }
            StepInput::Word(w) => match (w.as_str(), self.way) {
                ("D", _) => {
                    self.asks = Some(Way::Add);
                    StepOutcome::Continue
                }
                ("T", _) => {
                    self.asks = Some(Way::Total);
                    StepOutcome::Continue
                }
                ("C", Way::Add | Way::Total) => {
                    self.way = Way::Cursor;
                    StepOutcome::Continue
                }
                _ => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            },
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Point(_) | StepInput::Number(_) => {
                StepOutcome::Reject("図形の上をクリックしてください".to_owned())
            }
        }
    }

    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let ctx = &ctx.tool;
        if ctx.typed.is_some() {
            return Err(TYPED_TOO_EARLY.to_owned());
        }
        let Some(reach) = self.fixed(&ctx.settings) else {
            return self.usable(id, ctx).map(|()| None);
        };
        Ok(Some(shown(id, Self::plan(id, at, reach, ctx)?, ctx)))
    }

    fn outcome(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<EntityPreview> {
        let (id, _) = self.held?;
        let made = self.plan_held(cursor, ctx.typed, ctx)?.ok()?;
        Some(shown(id, made, ctx))
    }
}
