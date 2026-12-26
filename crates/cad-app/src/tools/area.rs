//! 面積を測るコマンド（AREA。Issue #126 の段階 2）。
//!
//! 囲まれた所の中か、閉じた図形の線をクリックするたびに、面積と周の長さを答えて合計に足す。図面は変えない。

use std::rc::Rc;

use cad_core::geom::tolerance::{eq_len, is_zero_len};
use cad_core::geom::{Line, Point2, Polyline, RegionError};
use cad_core::{Document, Entity, EntityId, Geometry, LayerId};

use super::{LockedShapes, StepInput, StepOutcome, Tool, ToolCtx};
use crate::app::PICK_RADIUS_PX;
use crate::enclosed::{closed_ring, TintKind, Tinted};
use crate::properties::fmt_short;
use crate::render::Tint;

/// これ以上の面積には、㎡ に直した値を添える（図面の 1 は 1mm とみなす）。
const SHOW_SQUARE_METERS_FROM: f64 = 1_000_000.0;

const TOO_COMPLEX: &str = "形が複雑すぎて、面積を計算できません";
const ALREADY_ADDED: &str = "もう測った所です（引くなら S か Shift+クリック）";
const ALREADY_REMOVED: &str = "もう引いた所です";
const NOT_A_POINT: &str = "測る所の中をクリックしてください";

/// AREA。
#[derive(Debug, Default, Clone)]
pub struct AreaTool {
    /// 測った所。
    parts: Vec<Part>,
    /// 引くほうか（`S`）。
    is_removing: bool,
    /// 点を順に指して囲んでいる途中なら、その点（`P`）。
    corners: Option<Vec<Point2>>,
    /// 最後の手で答えたか。その後に `S` や `P` を打ったら偽。
    has_told: bool,
}

/// 測った所 1 つ。
#[derive(Debug, Clone)]
struct Part {
    tint: Rc<Tint>,
    /// 面積。いつも 0 以上。
    area: f64,
    is_removed: bool,
}

/// クリックで測ることになる所。
struct Target {
    /// 何を測るか。同じ部屋でも、囲まれた所（島は抜く）と外側の線の図形では面積が違う。
    what: &'static str,
    tint: Rc<Tint>,
}

impl AreaTool {
    /// 次に決まる所を引くか。まだ何も測っていなければ、引く相手が無い。
    ///
    /// 点を順に指している間の `Shift` は、直交の一時的な切り替えに使う。
    fn removes(&self, ctx: &ToolCtx<'_>) -> bool {
        let by_shift = ctx.shift && self.corners.is_none();
        !self.parts.is_empty() && (self.is_removing || by_shift)
    }

    /// 測った所と `area` の合計。
    fn total(&self, area: f64, is_removed: bool) -> f64 {
        let parts = self.parts.iter().map(|p| (p.area, p.is_removed));
        let (mut added, mut removed) = (0.0, 0.0);
        for (area, is_removed) in parts.chain([(area, is_removed)]) {
            *(if is_removed { &mut removed } else { &mut added }) += area;
        }
        // 同じ所を足して引いたときに、丸めの誤差を値として出さない。
        if eq_len(added, removed) {
            0.0
        } else {
            added - removed
        }
    }

    /// `target` の答え。2 つ目からは合計も。
    fn describe(&self, target: &Target, is_removed: bool) -> Option<String> {
        let area = target.tint.area()?;
        let sign = if is_removed { "引く " } else { "" };
        let mut text = format!(
            "{sign}{} 面積 {} 周の長さ {}",
            target.what,
            area_text(area),
            fmt_short(target.tint.perimeter())
        );
        if !self.parts.is_empty() {
            text += &format!(" 合計 {}", area_text(self.total(area, is_removed)));
        }
        Some(text)
    }

    /// `target` を測った所に加えて答える。
    fn measure(&mut self, target: Target, is_removed: bool) -> StepOutcome {
        let (Some(area), Some(answer)) = (target.tint.area(), self.describe(&target, is_removed))
        else {
            return StepOutcome::Reject(TOO_COMPLEX.to_owned());
        };
        // ダブルクリックや 2 回目のクリックで、同じ所を 2 度数えない。
        let same = self.parts.iter();
        let same = same.filter(|p| p.tint.loops() == target.tint.loops());
        let count = |removed| same.clone().filter(|p| p.is_removed == removed).count();
        match (is_removed, count(false).cmp(&count(true))) {
            (false, std::cmp::Ordering::Greater) => {
                return StepOutcome::Reject(ALREADY_ADDED.to_owned())
            }
            (true, std::cmp::Ordering::Less) => {
                return StepOutcome::Reject(ALREADY_REMOVED.to_owned())
            }
            _ => {}
        }
        self.parts.push(Part {
            tint: target.tint,
            area,
            is_removed,
        });
        self.has_told = true;
        StepOutcome::Answer(answer)
    }

    /// 点を順に指している途中の 1 手。
    fn corner_step(&mut self, input: StepInput) -> StepOutcome {
        let Some(corners) = &mut self.corners else {
            return StepOutcome::Continue;
        };
        match input {
            StepInput::Point(p) => {
                if corners.last().is_some_and(|last| is_zero_len(last.dist(p))) {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                }
                corners.push(p);
                StepOutcome::Continue
            }
            StepInput::Enter if corners.is_empty() => StepOutcome::Finish,
            StepInput::Enter => {
                let Some(target) = polygon(corners.clone()) else {
                    let why = "囲む点を 3 つ以上、一直線にならないように指してください";
                    return StepOutcome::Reject(why.to_owned());
                };
                let outcome = self.measure(target, self.is_removing);
                if matches!(outcome, StepOutcome::Answer(_)) {
                    self.corners = None;
                }
                outcome
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            _ => StepOutcome::Reject("囲む点を指定してください".to_owned()),
        }
    }

    /// カーソルの所をクリックしたら測ることになる所。
    fn target_under(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<Target> {
        if let Some(corners) = &self.corners {
            return polygon(corners.iter().copied().chain([cursor]).collect());
        }
        if let Some((id, _)) = ctx.pointed {
            return figure(id, ctx);
        }
        if let Some(tint) = ctx.enclosed.under_cursor() {
            return Some(Target {
                what: "囲まれた所",
                tint,
            });
        }
        let is_open = ctx.enclosed.is_open();
        is_open.then(|| hatch_around(cursor, ctx)).flatten()
    }
}

/// 面積の表示。大きければ ㎡ も。
fn area_text(area: f64) -> String {
    let text = fmt_short(area);
    if area.abs() < SHOW_SQUARE_METERS_FROM {
        return text;
    }
    format!("{text}（{:.2} ㎡）", area / SHOW_SQUARE_METERS_FROM)
}

/// 測れない理由と、次にすること。
fn refusal(why: &RegionError) -> String {
    match why {
        RegionError::Open { gap: Some(gap) } => format!("{why}（幅 {}）", fmt_short(gap.width())),
        RegionError::Open { gap: None } => format!("{why}（P で、点を順に指して測れます）"),
        _ => why.to_string(),
    }
}

/// 点を順に結んだ所。面積が無ければ `None`。
fn polygon(corners: Vec<Point2>) -> Option<Target> {
    let shape = Polyline::new(corners, true);
    if !shape.can_close() || eq_len(shape.area().abs() / shape.length(), 0.0) {
        return None;
    }
    Some(Target {
        what: "点で囲んだ所",
        tint: Rc::new(Tint::new(vec![shape])),
    })
}

/// 閉じた図形の、線の内がわ。
fn figure(id: EntityId, ctx: &ToolCtx<'_>) -> Option<Target> {
    let entity = ctx.doc.entities().get(id)?;
    let (what, loops) = match &entity.geom {
        Geometry::Hatch(h) => ("塗り", h.loops.clone()),
        geom => ("閉じた図形", vec![closed_ring(geom)?]),
    };
    let tint = ctx.enclosed.tint_of(id, ctx.doc, loops);
    Some(Target { what, tint })
}

/// 線で囲まれていない所にある塗り。重なっていれば、いちばん上に見えているもの。
fn hatch_around(at: Point2, ctx: &ToolCtx<'_>) -> Option<Target> {
    let is_around = |(id, entity): (EntityId, &Entity)| {
        let Geometry::Hatch(h) = &entity.geom else {
            return None;
        };
        (is_visible(ctx.doc, entity.layer) && h.is_inside(at)).then_some(id)
    };
    let found = ctx.doc.entities().iter().filter_map(is_around).last()?;
    figure(found, ctx)
}

fn is_visible(doc: &Document, layer: LayerId) -> bool {
    doc.layers().get(layer).is_some_and(|l| l.visible)
}

impl Tool for AreaTool {
    fn name(&self) -> &'static str {
        "AREA"
    }

    fn prompt(&self) -> String {
        let text = match &self.corners {
            Some(corners) if corners.is_empty() => "囲む 1 点目を指定:",
            Some(corners) if corners.len() < 3 => "囲む次の点を指定 [元に戻す(U)]:",
            Some(_) => "囲む次の点を指定 [元に戻す(U)] <Enter で測る>:",
            None if self.parts.is_empty() => "測る所の中をクリック [点で囲む(P)]:",
            None if self.is_removing => {
                "引く所の中をクリック [足す(A)/点で囲む(P)/元に戻す(U)] <Enter で終了>:"
            }
            None => "足す所の中をクリック [引く(S)/点で囲む(P)/元に戻す(U)] <Enter で終了>:",
        };
        text.to_owned()
    }

    fn pointer_hints(&self, _shift: bool) -> &'static [(&'static str, &'static str)] {
        if self.parts.is_empty() || self.is_removing {
            &[]
        } else {
            &[("Shift+クリック", "引く")]
        }
    }

    fn last_point(&self) -> Option<Point2> {
        self.corners.as_ref()?.last().copied()
    }

    fn has_answered(&self) -> bool {
        self.has_told
    }

    fn aims_at_region(&self) -> bool {
        self.corners.is_none()
    }

    fn takes_shapes(&self, _typed: Option<f64>) -> bool {
        self.corners.is_none()
    }

    /// 測るだけなので、ロックしてあっても指せる。
    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Also
    }

    /// 塗りは、縁を指したときだけ。中では、ほかの所と同じに、線で囲まれた所を測る。
    fn takes_shape(&self, entity: &Entity, at: Point2, ctx: &ToolCtx<'_>) -> bool {
        match &entity.geom {
            Geometry::Hatch(h) => h.dist_to_edge(at) <= f64::from(PICK_RADIUS_PX) * ctx.px_len,
            geom => closed_ring(geom).is_some(),
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        if self.corners.is_some() {
            return self.corner_step(input);
        }
        let is_removed = self.removes(ctx);
        match input {
            StepInput::Point(at) => match ctx.enclosed.find(at, ctx.doc) {
                Ok(tint) => {
                    let what = "囲まれた所";
                    self.measure(Target { what, tint }, is_removed)
                }
                Err(why) => match hatch_around(at, ctx) {
                    Some(target) => {
                        ctx.enclosed.forget_gap();
                        self.measure(target, is_removed)
                    }
                    None => StepOutcome::Reject(refusal(&why)),
                },
            },
            StepInput::Entity { id, .. } => match figure(id, ctx) {
                Some(target) => {
                    ctx.enclosed.forget_gap();
                    self.measure(target, is_removed)
                }
                None => StepOutcome::Reject(NOT_A_POINT.to_owned()),
            },
            StepInput::Word(w) => match w.as_str() {
                "P" => {
                    self.corners = Some(Vec::new());
                    self.has_told = false;
                    StepOutcome::Continue
                }
                "S" | "A" if self.parts.is_empty() => {
                    StepOutcome::Reject("先に、足す所を測ってください".to_owned())
                }
                "S" | "A" => {
                    self.is_removing = w == "S";
                    self.has_told = false;
                    StepOutcome::Continue
                }
                _ => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            },
            StepInput::Enter if !self.has_told && !self.parts.is_empty() => {
                StepOutcome::Done("測り終えました".to_owned())
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Number(_) => StepOutcome::Reject(NOT_A_POINT.to_owned()),
        }
    }

    /// 測った所は、終わるまで塗っておく。引くことになる所は、足す所と違う色にする。
    fn tints(&self, cursor: Option<Point2>, ctx: &ToolCtx<'_>) -> Vec<Tinted> {
        let done = self.parts.iter().map(|part| Tinted {
            tint: Rc::clone(&part.tint),
            kind: if part.is_removed {
                TintKind::Removed
            } else {
                TintKind::Added
            },
        });
        let target = cursor.and_then(|c| self.target_under(c, ctx));
        let target = target.map(|t| Tinted {
            tint: t.tint,
            kind: if self.removes(ctx) {
                TintKind::Removed
            } else {
                TintKind::Pointed
            },
        });
        done.chain(target).collect()
    }

    /// 点を順に結んだ線。
    fn guides(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        let Some(corners) = self.corners.as_ref().filter(|c| !c.is_empty()) else {
            return Vec::new();
        };
        let ends = corners.iter().skip(1).copied();
        let ends = ends.chain([cursor, corners[0]]);
        let starts = corners.iter().copied().chain([cursor]);
        starts.zip(ends).map(|(a, b)| Line::new(a, b)).collect()
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        let target = self.target_under(cursor, ctx)?;
        self.describe(&target, self.removes(ctx))
    }
}
