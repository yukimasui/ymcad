//! 端のつながった線を 1 本にまとめる（JOIN。Issue #129、ADR-0087）。

use std::rc::Rc;

use cad_core::command::JoinEntities;
use cad_core::geom::join::{can_join, join, Allowance, Joined};
use cad_core::geom::{Gap, Point2};
use cad_core::{Entity, EntityId, Geometry};

use super::offset::reason;
use super::{EntityPreview, StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::fmt_short;

/// 線を選ぶ → 確定。ぴったりつながれば、そこで終わる。
///
/// 端が離れている所があれば、つないだ形とすき間を見せて、許すすき間を聞く。
#[derive(Debug, Default, Clone)]
pub struct JoinTool {
    /// 選び終えたら入る。中身は大きくなるので、1 手ごとの写しと分け合う。
    ready: Option<Rc<Ready>>,
}

/// 選んだ線と、つないだ形。
#[derive(Debug)]
struct Ready {
    /// 先に選んだ順。
    ids: Vec<EntityId>,
    /// つなげない図形の数と、その理由（はじめの 1 つ）。
    refused: Option<(usize, String)>,
    gap: Allowance,
    joined: Joined,
    /// 形を求めたときの図面。
    revision: u64,
}

const NOTHING_MEETS: &str = "つながる端がありません";

const FORKS_ONLY: &str = "端が 3 つ以上集まっているか重なっていて、つなぐ相手が決まりません";

/// 右クリックのメニューの項目（`context_menu.rs`）で閉じる。
const HOW_TO_CLOSE: &str = "閉じるなら、線を右クリック →「閉じる」";

const BOUND: &str = "式で動く線は、つなげません（つなぐと式が外れます）";

impl Ready {
    /// 選んだものを、つなぐ線とそうでないものに分けて求める。
    ///
    /// # Errors
    ///
    /// つなぐ線が 1 本も無ければ、その理由。
    fn new(ctx: &ToolCtx<'_>) -> Result<Self, String> {
        let mut ids = Vec::new();
        let mut refused = 0;
        let mut why = None;
        for id in ctx.selection.in_order() {
            let Some(entity) = ctx.doc.entities().get(id) else {
                continue;
            };
            let is_bound = ctx.editing.is_some_and(|s| s.is_bound(ctx.doc, id));
            let usable = if is_bound {
                Err(BOUND.to_owned())
            } else {
                can_join(&entity.geom).map_err(|e| reason(&e))
            };
            match usable {
                Ok(()) => ids.push(id),
                Err(e) => {
                    refused += 1;
                    why.get_or_insert(e);
                }
            }
        }
        match why {
            Some(why) if ids.is_empty() => Err(why),
            why => Ok(Self::at(
                ids,
                why.map(|why| (refused, why)),
                // 覚えた幅は、わずかに離れた所にだけ使う。別の図面で、離れた壁どうしを結ばない。
                Allowance::slight(ctx.settings.join_gap),
                ctx,
            )),
        }
    }

    fn at(
        ids: Vec<EntityId>,
        refused: Option<(usize, String)>,
        gap: Allowance,
        ctx: &ToolCtx<'_>,
    ) -> Self {
        let geoms: Vec<&Geometry> = ids
            .iter()
            .filter_map(|id| Some(&ctx.doc.entities().get(*id)?.geom))
            .collect();
        Self {
            joined: join(&geoms, gap),
            ids,
            refused,
            gap,
            revision: ctx.doc.revision(),
        }
    }

    /// 許すすき間を変えて求め直す。
    fn with_gap(&self, gap: Allowance, ctx: &ToolCtx<'_>) -> Self {
        Self::at(self.ids.clone(), self.refused.clone(), gap, ctx)
    }

    /// 聞くことが無いか。すき間を埋めも残しもせずにつながったか、線が 1 本しか無い。
    ///
    /// 何もつながらなかったときは、離れた端をつなぎたいのかもしれないので、許すすき間を聞く。
    fn is_settled(&self) -> bool {
        let is_plain = self.joined.apart.is_empty() && self.joined.bridged.is_empty();
        is_plain && (!self.joined.chains.is_empty() || self.ids.len() == 1)
    }

    /// つながる所が無かったことの案内。
    fn nothing(&self) -> &'static str {
        if self.joined.forks.is_empty() {
            NOTHING_MEETS
        } else {
            FORKS_ONLY
        }
    }

    /// 離れている所の案内。
    fn apart(&self) -> Option<String> {
        let widest = fmt_short(self.joined.widest()?.width());
        Some(match self.joined.apart.len() {
            1 => format!("端が離れています（すき間 {widest}）"),
            n => format!("{n} か所の端が離れています（いちばん広い所 {widest}）"),
        })
    }

    /// 埋めるすき間の案内。
    fn bridges(&self) -> Option<String> {
        let widths = self.joined.bridged.iter().map(Gap::width);
        let widest = fmt_short(widths.max_by(f64::total_cmp)?);
        Some(match self.joined.bridged.len() {
            1 => format!("1 か所のすき間（{widest}）を埋めます"),
            n => format!("{n} か所のすき間（いちばん広い所 {widest}）を埋めます"),
        })
    }

    /// 選んだ線がもう 1 本の開いた形で、相手がいないか。
    fn is_one_open_path(&self, ctx: &ToolCtx<'_>) -> bool {
        let geom = |id: &EntityId| Some(&ctx.doc.entities().get(*id)?.geom);
        matches!(&self.ids[..], [id] if geom(id).and_then(open_width).is_some())
    }

    /// つないで終わる。できなかったことがあれば、それも知らせる。`has_asked` … 許すすき間を聞いた後か。
    fn finish(&self, has_asked: bool, ctx: &ToolCtx<'_>) -> StepOutcome {
        let chains = &self.joined.chains;
        if chains.is_empty() {
            let nothing = self.nothing();
            return StepOutcome::Abort(if self.is_one_open_path(ctx) {
                format!("{nothing}。{HOW_TO_CLOSE}")
            } else {
                nothing.to_owned()
            });
        }
        let members: usize = chains.iter().map(|c| c.members.len()).sum();
        let closed = chains.iter().filter(|c| is_closed(&c.geom)).count();
        let made = chains.len();
        let mut note = if members == made {
            "閉じた形にしました".to_owned()
        } else {
            format!("{members} 本を {made} 本につなぎました")
        };
        match closed {
            0 => {}
            _ if members == made => {}
            n if n == made => note += "（閉じた形）",
            n => note += &format!("（うち {n} 本は閉じた形）"),
        }
        let left = self.joined.left.len();
        // もともと離れている端は、離れているとは言わずに終わる。つなぎたいのかもしれない。
        let may_reach = !has_asked && self.joined.forks.is_empty() && made - closed + left > 1;
        let mut next =
            may_reach.then_some("離れた端もつなぐなら、もう一度 J で許すすき間を打ちます");
        if let [only] = &chains[..] {
            if let Some(width) = open_width(&only.geom) {
                note += &format!("（開いた形。端の間 {}）", fmt_short(width));
                if left == 0 {
                    next = Some(HOW_TO_CLOSE);
                }
            }
        }

        let mut lacks = Vec::new();
        if let Some(apart) = self.apart() {
            lacks.push(apart);
        }
        let forks = self.joined.forks.len();
        if forks > 0 {
            lacks.push(format!(
                "端が 3 つ以上集まるか重なっている {forks} か所は、つなぐ相手が決まりません"
            ));
        }
        if left > 0 {
            lacks.push(format!("つながらない線が {left} 本残りました"));
        }
        if let Some((n, why)) = &self.refused {
            lacks.push(format!("{n} 個は使いません。{why}"));
        }
        if self.is_mixed(ctx) {
            lacks.push("レイヤか色が違うものは、先に選んだ線に合わせました".to_owned());
        }
        let command = Box::new(JoinEntities::new("JOIN", self.ids.clone(), self.gap));
        let is_plain = lacks.is_empty();
        lacks.extend(next.map(str::to_owned));
        lacks.insert(0, note);
        let told = lacks.join("。");
        if is_plain {
            StepOutcome::ApplyAndTell(command, told)
        } else {
            StepOutcome::ApplyAndWarn(command, told)
        }
    }

    /// 見た目の違う線を 1 本にまとめるか。
    fn is_mixed(&self, ctx: &ToolCtx<'_>) -> bool {
        let look = |i: &usize| -> Option<_> {
            let entity: &Entity = ctx.doc.entities().get(self.ids[*i])?;
            Some((entity.layer, entity.color))
        };
        let differs = |members: &[usize]| {
            let first = members.first().map(look);
            members.iter().any(|i| Some(look(i)) != first)
        };
        self.joined.chains.iter().any(|c| differs(&c.members))
    }
}

/// 開いたポリラインの、端と端の間。ほかの図形は `None`。
fn open_width(geom: &Geometry) -> Option<f64> {
    match geom {
        Geometry::Polyline(p) if !p.closed => {
            let (first, last) = (p.vertices.first()?, p.vertices.last()?);
            Some(first.point.dist(last.point))
        }
        _ => None,
    }
}

fn is_closed(geom: &Geometry) -> bool {
    match geom {
        Geometry::Circle(_) => true,
        Geometry::Polyline(p) => p.closed,
        _ => false,
    }
}

impl JoinTool {
    fn set_gap(&mut self, gap: Allowance, ctx: &ToolCtx<'_>) -> StepOutcome {
        let Some(ready) = &self.ready else {
            return StepOutcome::Continue;
        };
        self.ready = Some(Rc::new(ready.with_gap(gap, ctx)));
        let mut settings = ctx.settings;
        settings.join_gap = gap.width();
        StepOutcome::Setting(settings)
    }
}

impl Tool for JoinTool {
    fn name(&self) -> &'static str {
        "JOIN"
    }

    fn prompt(&self) -> String {
        let Some(ready) = &self.ready else {
            return "つなぐ線を選択 (Enter で確定):".to_owned();
        };
        let enter = if ready.joined.chains.is_empty() {
            "終了"
        } else {
            "つなぐ"
        };
        let gap = ready.gap.width();
        match ready.joined.widest() {
            // いまの幅まで書くと、カーソル横の 1 行に収まらない。
            Some(widest) => {
                let n = ready.joined.apart.len();
                let widest = fmt_short(widest.width());
                format!("許すすき間を指定 [離れた {n} か所もつなぐ(F)={widest}] <Enter で{enter}>:")
            }
            None if gap > 0.0 => {
                let gap = fmt_short(gap);
                format!("許すすき間を指定（いま {gap}） <Enter で{enter}>:")
            }
            None => format!("許すすき間を指定 <Enter で{enter}>:"),
        }
    }

    fn selection_prompt(&self) -> Option<String> {
        Some(Self::default().prompt())
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn takes_point(&self) -> bool {
        false
    }

    /// 許すすき間を打ってクリックしたら、その幅の形を見せる。
    fn click_confirms_typed(&self) -> bool {
        self.ready.is_some()
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.ready.as_ref().map_or_else(Vec::new, |r| r.ids.clone())
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let Some(ready) = &self.ready else {
            // 選択待ちが終わって届くのは、選び終えた知らせだけ。
            let ready = match Ready::new(ctx) {
                Ok(ready) => ready,
                Err(why) => return StepOutcome::Abort(why),
            };
            if ready.is_settled() {
                return ready.finish(false, ctx);
            }
            let nothing = || {
                let is_empty = ready.joined.chains.is_empty();
                is_empty.then(|| {
                    format!(
                        "{}。離れた端は、許すすき間を打てばつなぎます",
                        ready.nothing()
                    )
                })
            };
            let told: Vec<String> = ready.bridges().into_iter().chain(ready.apart()).collect();
            let note = if told.is_empty() {
                nothing()
            } else {
                Some(told.join("。"))
            };
            self.ready = Some(Rc::new(ready));
            return note.map_or(StepOutcome::Continue, StepOutcome::ContinueAndTell);
        };
        match input {
            StepInput::Number(gap) if !gap.is_finite() || gap < 0.0 => {
                StepOutcome::Reject("0 以上の値を指定してください".to_owned())
            }
            StepInput::Number(gap) => self.set_gap(Allowance::any(gap), ctx),
            StepInput::Word(word) => match (word.as_str(), ready.joined.widest()) {
                ("F", Some(widest)) => {
                    let gap = ready.gap.and_slight(widest.width());
                    self.set_gap(gap, ctx)
                }
                _ => StepOutcome::Reject(format!("不明なオプションです: {word}")),
            },
            StepInput::Enter if ready.joined.chains.is_empty() => StepOutcome::Finish,
            StepInput::Enter if ready.revision != ctx.doc.revision() => {
                ready.with_gap(ready.gap, ctx).finish(true, ctx)
            }
            StepInput::Enter => ready.finish(true, ctx),
            _ => StepOutcome::Reject("許すすき間を打つか、Enter でつないでください".to_owned()),
        }
    }

    fn outcome(&self, _cursor: Option<Point2>, _ctx: &ToolCtx<'_>) -> Option<EntityPreview> {
        let chains = &self.ready.as_ref()?.joined.chains;
        Some(EntityPreview {
            made: chains.iter().map(|c| c.geom.clone()).collect(),
            ..EntityPreview::default()
        })
    }

    fn gaps(&self) -> &[Gap] {
        self.ready.as_ref().map_or(&[], |r| &r.joined.apart)
    }

    fn bridged_gaps(&self) -> &[Gap] {
        self.ready.as_ref().map_or(&[], |r| &r.joined.bridged)
    }
}
