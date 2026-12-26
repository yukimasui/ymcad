//! 図形の上の 2 点の間を消す・1 点で 2 つに分ける（BREAK。Issue #129、ADR-0087）。

use std::cell::RefCell;
use std::rc::Rc;

use cad_core::command::ReplaceWithParts;
use cad_core::geom::tolerance::len_tolerance;
use cad_core::geom::trim::split::{
    break_along, break_between, can_break, goes_around, split_at, Broken,
};
use cad_core::geom::{Point2, Segment};
use cad_core::snap::SnapKind;
use cad_core::{Entity, EntityId, Geometry};

use super::edit::keeps_bindings;
use super::offset::reason;
use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx};
use crate::app::PICK_RADIUS_PX;
use crate::cmdline::dimension::DimKind;
use crate::properties::SHOWN_STEP;
use crate::selection::is_editable;

/// 切り始める所 → 切り終わる所。続けて何か所でもでき、`Enter` で終わる。
#[derive(Debug, Default, Clone)]
pub struct BreakTool {
    /// 1 点で分けるほうか。
    splits: bool,
    /// 1 点目。2 点目待ちなら `Some`。
    first: Option<First>,
}

#[derive(Debug, Clone, Copy)]
struct First {
    id: EntityId,
    at: Point2,
    /// 一回りしている図形か（反対側を消せる）。
    is_closed: bool,
    /// 円や閉じた図形で、長いほうを消すか。
    other_side: bool,
}

/// 指した図形を切る所を決める点。吸い付いていれば、その点。
///
/// 図形から外れていてもよい（隣の線の端点など）。切る所は、そこから図形へ下ろした足になる。ただし、その図形
/// 自身の円や円弧の中心からは、足が決まらない。指した所のままにする。
pub(super) fn point_on(geom: &Geometry, at: Point2, ctx: &ToolCtx<'_>) -> Point2 {
    let snapped = ctx.snapped.zip(ctx.cursor);
    let usable = snapped.filter(|(kind, p)| *kind != SnapKind::Center || !turns_around(geom, *p));
    usable.map_or(at, |(_, p)| p)
}

/// `center` を中心とする円か円弧が、`geom` にあるか。
fn turns_around(geom: &Geometry, center: Point2) -> bool {
    match geom {
        Geometry::Circle(c) => c.center.eq_tol(center),
        Geometry::Arc(a) => a.center.eq_tol(center),
        Geometry::Polyline(p) => p.segments().any(|s| match s {
            Segment::Arc(arc) => arc.center().eq_tol(center),
            Segment::Line(_) => false,
        }),
        _ => false,
    }
}

/// 切った後の形。切れなければ、その理由。
type Plan = Result<Rc<Broken>, String>;

/// 最後に求めた、切った後の形。
///
/// 消える部分・残る部分・距離・できない理由を、画面のあちこちが毎フレーム聞く。頂点の多い線では重いので、
/// 1 回で済ませる。
#[derive(Debug, Default)]
pub struct BreakCache {
    last: RefCell<Option<(PlanKey, Plan)>>,
    /// 計算した回数。
    #[cfg(test)]
    pub(crate) runs: std::cell::Cell<u32>,
}

/// 形を決めるもの。位置と長さは `to_bits` で比べる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlanKey {
    revision: u64,
    id: EntityId,
    other_side: bool,
    from: [u64; 2],
    to: [u64; 2],
    typed: Option<u64>,
}

impl BreakCache {
    /// 図面が入れ替わった。版番号は、別の図面と同じになりうる。
    pub fn clear(&self) {
        self.last.take();
    }

    fn get(&self, key: PlanKey, make: impl FnOnce() -> Result<Broken, String>) -> Plan {
        let mut last = self.last.borrow_mut();
        if let Some((_, made)) = last.as_ref().filter(|(k, _)| *k == key) {
            return made.clone();
        }
        #[cfg(test)]
        self.runs.set(self.runs.get() + 1);
        let made = make().map(Rc::new);
        *last = Some((key, made.clone()));
        made
    }
}

const NOT_ON_SHAPE: &str = "図形の上をクリックしてください";

const EXPRESSION_LOST: &str = "式で動く線だったので、切った後の線からは式が外れました";

impl BreakTool {
    fn geom<'a>(id: EntityId, ctx: &ToolCtx<'a>) -> Result<&'a Geometry, String> {
        let entity: Option<&Entity> = ctx.doc.entities().get(id);
        entity
            .map(|e| &e.geom)
            .ok_or_else(|| "図形が見つかりません".to_owned())
    }

    /// 打った座標 `at` が載っている図形。
    ///
    /// # Errors
    ///
    /// 載っている図形が無いか、いくつもあって決まらないとき。切れない図形だけなら、その理由。
    fn through(at: Point2, ctx: &ToolCtx<'_>) -> Result<EntityId, String> {
        let defs = ctx.doc.definitions();
        let reach = SHOWN_STEP + len_tolerance(at.x, at.y);
        let on_it = ctx
            .doc
            .entities()
            .iter()
            .filter(|(id, e)| is_editable(ctx.doc, *id) && e.geom.dist_to(defs, at) <= reach);
        let (mut found, mut why) = (None, None);
        for (id, entity) in on_it {
            match can_break(&entity.geom) {
                Ok(()) if found.is_some() => {
                    return Err(
                        "そこは線がいくつも通る所です。切る線をクリックしてください".to_owned()
                    )
                }
                Ok(()) => found = Some(id),
                Err(e) => why = Some(reason(&e)),
            }
        }
        found.ok_or_else(|| {
            why.unwrap_or_else(|| {
                "そこに図形がありません。図形の上をクリックするか、図形の上の座標を打ってください"
                    .to_owned()
            })
        })
    }

    /// `at` から切り始めるか、そこで分ける。
    fn start(&mut self, id: EntityId, at: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        let geom = match Self::geom(id, ctx) {
            Ok(geom) => geom,
            Err(why) => return StepOutcome::Reject(why),
        };
        if self.splits {
            return self.split(id, at, ctx);
        }
        if let Err(e) = can_break(geom) {
            return StepOutcome::Reject(reason(&e));
        }
        self.first = Some(First {
            id,
            at,
            is_closed: goes_around(geom),
            other_side: false,
        });
        StepOutcome::Continue
    }

    /// 1 点目から `to` まで（打った長さがあれば、`to` のほうへその長さだけ）消すと、どうなるか。
    fn plan(&self, to: Point2, typed: Option<f64>, ctx: &ToolCtx<'_>) -> Plan {
        let first = self.first.ok_or("1 点目がありません")?;
        let bits = |p: Point2| [p.x.to_bits(), p.y.to_bits()];
        let key = PlanKey {
            revision: ctx.doc.revision(),
            id: first.id,
            other_side: first.other_side,
            from: bits(first.at),
            to: bits(to),
            typed: typed.map(f64::to_bits),
        };
        ctx.breaks.get(key, || {
            let geom = Self::geom(first.id, ctx)?;
            let broken = match typed {
                Some(length) => break_along(geom, first.at, to, length, first.other_side),
                None => break_between(geom, first.at, to, first.other_side),
            };
            broken.map_err(|e| reason(&e))
        })
    }

    /// 図面へ渡して、次の 1 点目を待つ。
    fn apply(&mut self, id: EntityId, parts: Vec<Geometry>, ctx: &ToolCtx<'_>) -> StepOutcome {
        let before = match Self::geom(id, ctx) {
            Ok(geom) => geom,
            Err(why) => return StepOutcome::Reject(why),
        };
        self.first = None;
        let is_kept = |after| keeps_bindings(id, before, after, ctx.editing, ctx.doc);
        let keeps = parts.first().is_some_and(is_kept);
        let cmd = ReplaceWithParts::new("BREAK", id, parts);
        if keeps {
            return StepOutcome::ApplyAndContinue(Box::new(cmd));
        }
        // 元の ID を引き継ぐと、編集を終えたときに式の値が当てはまり、切った線が元へ戻る。
        StepOutcome::ApplyContinueAndWarn(Box::new(cmd.with_new_ids()), EXPRESSION_LOST.to_owned())
    }

    fn split(&mut self, id: EntityId, at: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        let parts = Self::geom(id, ctx).and_then(|g| split_at(g, at).map_err(|e| reason(&e)));
        match parts {
            Ok(parts) => self.apply(id, parts.to_vec(), ctx),
            Err(why) => StepOutcome::Reject(why),
        }
    }

    fn cut(&mut self, to: Point2, typed: Option<f64>, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.first, self.plan(to, typed, ctx)) {
            (Some(first), Ok(broken)) => self.apply(first.id, broken.kept.clone(), ctx),
            (_, Err(why)) => StepOutcome::Reject(why),
            (None, _) => StepOutcome::Continue,
        }
    }
}

impl Tool for BreakTool {
    fn name(&self) -> &'static str {
        "BREAK"
    }

    fn prompt(&self) -> String {
        match self.first {
            None if self.splits => {
                "2 つに分ける所をクリック [2 点の間を消す(S)] <Enter で終了>:".to_owned()
            }
            None => "切り始める所をクリック [1 点で分ける(S)] <Enter で終了>:".to_owned(),
            Some(first) if first.is_closed => {
                "切り終わる点か距離を指定 [反対側を消す(R)]:".to_owned()
            }
            Some(_) => "切り終わる点か距離を指定 [ここで分ける(S)]:".to_owned(),
        }
    }

    fn takes_shapes(&self, _typed: Option<f64>) -> bool {
        self.first.is_none()
    }

    /// 交点では、点だけだとどの線を切るのかが決まらない。
    fn needs_shape(&self) -> bool {
        self.first.is_none()
    }

    /// 切れない図形も受け取り、理由を言う。
    fn takes_shape(&self, _entity: &Entity, _at: Point2, _ctx: &ToolCtx<'_>) -> bool {
        true
    }

    fn prefers_shape(&self, _snapped: SnapKind) -> bool {
        true
    }

    /// 自分の中心に吸い付いた円は、指した所で切る。
    fn uses_snapped(&self, id: EntityId, ctx: &ToolCtx<'_>) -> bool {
        let is_center = ctx.snapped == Some(SnapKind::Center);
        let geom = Self::geom(id, ctx).ok().zip(ctx.cursor);
        !geom.is_some_and(|(geom, p)| is_center && turns_around(geom, p))
    }

    /// 光っている図形が無い所では始めない。グリッドに合わせた点がたまたま線に載っていても、見えていない。
    /// 吸い付いた点と、2 点の中点は、印が見えている。
    fn click_refusal(&self, _p: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let is_unseen = self.first.is_none() && ctx.snapped.is_none() && !ctx.is_midpoint;
        is_unseen.then(|| NOT_ON_SHAPE.to_owned())
    }

    fn takes_distance(&self) -> bool {
        self.first.is_some()
    }

    fn dimension_kind(&self) -> DimKind {
        DimKind::Distance
    }

    fn click_confirms_typed(&self) -> bool {
        self.first.is_some()
    }

    fn distance_now(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<f64> {
        Some(self.plan(cursor?, ctx.typed, ctx).ok()?.length)
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.first.iter().map(|f| f.id).collect()
    }

    /// 掴んだ線。2 点目は線から離れた所も指せるので、どの線を切るのかを見せておく。消える部分には敷かない。
    /// 赤い破線が埋もれる。
    fn held_parts(&self, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(first) = self.first else {
            return Vec::new();
        };
        let broken = ctx.cursor.map(|to| self.plan(to, ctx.typed, ctx));
        match broken {
            Some(Ok(broken)) => broken.kept.clone(),
            _ => Self::geom(first.id, ctx)
                .ok()
                .cloned()
                .into_iter()
                .collect(),
        }
    }

    /// いま決めても切れないなら、その理由。1 点目を指した直後の、まだ動いていない間は言わない。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let still = f64::from(PICK_RADIUS_PX) * ctx.px_len;
        if ctx.typed.is_none() && self.first?.at.dist(cursor) <= still {
            return None;
        }
        self.plan(cursor, ctx.typed, ctx).err()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let Some(first) = &mut self.first else {
            return match input {
                StepInput::Entity { id, at } => match Self::geom(id, ctx) {
                    Ok(geom) => self.start(id, point_on(geom, at, ctx), ctx),
                    Err(why) => StepOutcome::Reject(why),
                },
                StepInput::Point(at) => match Self::through(at, ctx) {
                    Ok(id) => self.start(id, at, ctx),
                    Err(why) => StepOutcome::Reject(why),
                },
                StepInput::Word(w) if w == "S" => {
                    self.splits = !self.splits;
                    StepOutcome::Continue
                }
                StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
                StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
                StepInput::Number(_) => StepOutcome::Reject(NOT_ON_SHAPE.to_owned()),
            };
        };
        match input {
            StepInput::Word(w) if w == "R" && first.is_closed => {
                first.other_side = !first.other_side;
                StepOutcome::Continue
            }
            StepInput::Word(w) if w == "S" && !first.is_closed => {
                let (id, at) = (first.id, first.at);
                self.split(id, at, ctx)
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Point(to) => self.cut(to, None, ctx),
            StepInput::Number(length) => {
                let toward = ctx.cursor.unwrap_or(first.at);
                self.cut(toward, Some(length), ctx)
            }
            _ => StepOutcome::Reject("切り終わる点を指定してください".to_owned()),
        }
    }

    /// 切れない図形なら、クリックする前に理由を出す。1 点で分けるほうでは、分かれた片方を色を変えて見せる。
    fn entity_preview(
        &self,
        id: EntityId,
        at: Point2,
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        let geom = Self::geom(id, &ctx.tool)?;
        can_break(geom).map_err(|e| reason(&e))?;
        if !self.splits {
            return Ok(None);
        }
        let [first, _] = split_at(geom, point_on(geom, at, &ctx.tool)).map_err(|e| reason(&e))?;
        Ok(Some(EntityPreview {
            made: vec![first],
            ..EntityPreview::default()
        }))
    }

    fn outcome(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Option<EntityPreview> {
        let broken = self.plan(cursor?, ctx.typed, ctx).ok()?;
        Some(EntityPreview {
            removed: vec![broken.removed.clone()],
            ..EntityPreview::default()
        })
    }
}
