//! 面積を測るコマンド（AREA。Issue #126 の段階 2）。
//!
//! 囲まれた所の中か、閉じた図形の線をクリックするたびに、面積と周の長さを答えて合計に足す。図面は変えない。

use std::rc::Rc;

use cad_core::geom::tolerance::{eq_len, is_zero_len, len_tolerance};
use cad_core::geom::{fill, Line, Point2, Polyline, RegionError};
use cad_core::{Document, Entity, EntityId, Geometry, LayerId};

use super::{LockedShapes, StepInput, StepOutcome, Tool, ToolCtx};
use crate::app::PICK_RADIUS_PX;
use crate::enclosed::{self, closed_ring, near_miss_text, NotFound, TintKind, Tinted};
use crate::properties::fmt_short;
use crate::render::Tint;

/// これ以上の面積には、㎡ に直した値を添える（図面の 1 は 1mm とみなす）。
pub const SHOW_SQUARE_METERS_FROM: f64 = 1_000_000.0;

const TOO_COMPLEX: &str = "形が細かすぎて、面積を計算できません";
const ALREADY_ADDED: &str = "もう測った所です（引くなら S か Shift+クリック）";
const ALREADY_REMOVED: &str = "もう引いた所です";
const LEFT_OUT: &str = "ここは始めから抜いてあります";
const PARTLY_ADDED: &str = "足していない所も入っています（足した所を 1 つずつ引いてください）";
/// 合計に添える。前に測った所の知らせは履歴の上へ流れていくので、合計だけを見ても気づけるように。
const HAS_NEAR_MISS: &str = "（線の端が離れた所を含む）";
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
    target: Target,
    /// 面積。いつも 0 以上。
    area: f64,
    is_removed: bool,
}

/// クリックで測ることになる所。
#[derive(Debug, Clone)]
struct Target {
    /// 何を測るか。同じ部屋でも、囲まれた所（島は抜く）と外側の線の図形では面積が違う。
    what: &'static str,
    place: Place,
    tint: Rc<Tint>,
}

/// 測る所の決め方。同じ所をもう測ったかを見分けるのに使う。
#[derive(Debug, Clone, Copy)]
enum Place {
    /// この点を囲む所。
    Around(Point2),
    /// 図形か、点で囲んだ所。
    Shape,
}

impl Target {
    /// `at` を囲む所。
    fn around(at: Point2, tint: Rc<Tint>) -> Self {
        Self {
            what: "囲まれた所",
            place: Place::Around(at),
            tint,
        }
    }

    /// `other` と同じ所か。
    ///
    /// 囲まれた所の輪は、探し始めた点によって、始まる頂点や島の順が変わる。並びでは比べない。
    fn is_same(&self, other: &Target) -> bool {
        match (self.place, other.place) {
            (Place::Around(at), Place::Around(_)) => fill::is_inside(other.tint.loops(), at),
            _ => covers_same(&self.tint, &other.tint),
        }
    }

    /// 囲まれた所の島のうち、`other` が入っているもの。始めから面積に入っていない。
    fn hole_around(&self, other: &Target) -> Option<&Polyline> {
        let Place::Around(_) = self.place else {
            return None;
        };
        // 囲まれた所の輪は、外側の輪、島の順に並ぶ。
        let mut holes = self.tint.loops().iter().skip(1);
        holes.find(|hole| other.is_within(std::slice::from_ref(hole)))
    }

    /// 測った面積に、`other` の分が入っているか。
    fn includes(&self, other: &Target) -> bool {
        self.hole_around(other).is_none() && other.is_within(self.tint.loops())
    }

    /// 輪で囲んだ所の中に、すっぽり入っているか。輪に触れているのはよい。
    fn is_within(&self, loops: &[Polyline]) -> bool {
        if let Place::Around(at) = self.place {
            return fill::is_inside(loops, at);
        }
        // 頂点だけでは、円の 2 点のように、はみ出しを見落とす。
        let sides = self.tint.loops().iter().flat_map(Polyline::segments);
        let mut points = sides.flat_map(|s| [s.start(), s.midpoint()]);
        points.all(|p| is_on(loops, p) || fill::is_inside(loops, p))
    }
}

/// `p` が、どれかの輪の線の上にあるか。
fn is_on(loops: &[Polyline], p: Point2) -> bool {
    let near = len_tolerance(p.x, p.y);
    loops.iter().any(|l| l.dist_to(p) <= near)
}

/// 同じ形か。頂点の並びと、途中に余分な頂点があるかは問わない。
fn covers_same(a: &Tint, b: &Tint) -> bool {
    let (Some(area), Some(other)) = (a.area(), b.area()) else {
        return false;
    };
    let runs_on = |a: &Tint, b: &Tint| {
        let mut points = a.loops().iter().flat_map(Polyline::points);
        points.all(|p| is_on(b.loops(), p))
    };
    (area - other).abs() <= area_slack(a) && runs_on(a, b) && runs_on(b, a)
}

/// 同じ面積とみなすずれ。線の位置がずれてよい分だけ、面積もずれてよい。原点から遠いほど大きい。
fn area_slack(tint: &Tint) -> f64 {
    let points = tint.loops().iter().flat_map(Polyline::points);
    let near = points.map(|p| len_tolerance(p.x, p.y)).fold(0.0, f64::max);
    near * tint.perimeter()
}

impl AreaTool {
    /// 次に決まる所を引くか。まだ何も測っていなければ、引く相手が無い。
    ///
    /// 点を順に指している間の `Shift` は、直交の一時的な切り替えに使う。
    fn removes(&self, ctx: &ToolCtx<'_>) -> bool {
        let by_shift = ctx.shift && self.corners.is_none();
        !self.parts.is_empty() && (self.is_removing || by_shift)
    }

    /// 測った所の合計。`next` … これから測る所の面積と、引くか。
    fn total(&self, next: Option<(f64, bool)>) -> f64 {
        let parts = self.parts.iter().map(|p| (p.area, p.is_removed));
        let (mut added, mut removed) = (0.0, 0.0);
        for (area, is_removed) in parts.chain(next) {
            *(if is_removed { &mut removed } else { &mut added }) += area;
        }
        // 同じ所を足して引いたときに、丸めの誤差を値として出さない。
        if eq_len(added, removed) {
            0.0
        } else {
            added - removed
        }
    }

    /// 合計の文。`next` … これから測る所の面積と、引くか。
    fn total_text(&self, next: Option<(f64, bool)>) -> String {
        let doubtful = if self.counts_near_miss() {
            HAS_NEAR_MISS
        } else {
            ""
        };
        format!("合計 {}{doubtful}", area_text(self.total(next)))
    }

    /// 合計に、中の線の端が離れた所が入っているか。足してから引いた所は、入っていない。
    fn counts_near_miss(&self) -> bool {
        let is_doubtful = |part: &&Part| !part.target.tint.near_misses().is_empty();
        self.parts.iter().filter(is_doubtful).any(|part| {
            let same = self.parts.iter().filter(|p| part.target.is_same(&p.target));
            let (removed, added): (Vec<_>, Vec<_>) = same.partition(|p| p.is_removed);
            added.len() != removed.len()
        })
    }

    /// `target` と同じ所を、最後に引いたか。まだ測っていなければ `None`。
    fn last_removed(&self, target: &Target) -> Option<bool> {
        let mut parts = self.parts.iter().rev();
        let last = parts.find(|part| target.is_same(&part.target))?;
        Some(last.is_removed)
    }

    /// `target` を足せない（引けない）理由。同じ所を続けて 2 度は足さない（引かない）。足した所を引くのと、
    /// 引いた所を足し直すのはよい。
    fn refusal(&self, target: &Target, is_removed: bool) -> Option<&'static str> {
        match (self.last_removed(target), is_removed) {
            (Some(true), true) => Some(ALREADY_REMOVED),
            (Some(false), false) => Some(ALREADY_ADDED),
            (None, true) => self.left_out(target),
            _ => None,
        }
    }

    /// `target` が測った所の島の中にあり、全部か一部が合計に入っていないので引けない、という理由。
    ///
    /// `target` の広さの分だけ中の部屋を足してあるか、島も入る測り方（輪郭の図形）をした所があれば、引ける。
    /// 一部しか足していないのに引くと、足していない分まで減る。
    fn left_out(&self, target: &Target) -> Option<&'static str> {
        let added = || self.parts.iter().filter(|p| !p.is_removed);
        let is_left_out = added().any(|p| p.target.hole_around(target).is_some());
        if !is_left_out {
            return None;
        }
        let kept = added().filter(|p| self.last_removed(&p.target) == Some(false));
        let (mut inside, mut slack) = (0.0, area_slack(&target.tint));
        for part in kept {
            if part.target.includes(target) {
                return None;
            }
            if part.target.is_within(target.tint.loops()) {
                inside += part.area;
                slack += area_slack(&part.target.tint);
            }
        }
        // 面積の無い所は、測る前に断ってある。
        if inside + slack >= target.tint.area()? {
            None
        } else if inside > 0.0 {
            Some(PARTLY_ADDED)
        } else {
            Some(LEFT_OUT)
        }
    }

    /// `target` の答え。2 つ目からは、`gap` で区切って合計も。
    fn describe(&self, target: &Target, is_removed: bool, gap: &str) -> Option<String> {
        let area = target.tint.area()?;
        let sign = if is_removed { "引く " } else { "" };
        let mut text = format!(
            "{sign}{} 面積 {} 周の長さ {}",
            target.what,
            area_text(area),
            fmt_short(target.tint.perimeter())
        );
        if !self.parts.is_empty() {
            text += gap;
            text += &self.total_text(Some((area, is_removed)));
        }
        if let Some(caution) = near_miss_text(target.tint.near_misses()) {
            text += gap;
            text += &caution;
        }
        Some(text)
    }

    /// `target` を測った所に加えて答える。
    fn measure(&mut self, target: Target, is_removed: bool) -> StepOutcome {
        let answer = self.describe(&target, is_removed, " ");
        let (Some(area), Some(answer)) = (target.tint.area(), answer) else {
            return StepOutcome::Reject(TOO_COMPLEX.to_owned());
        };
        if let Some(why) = self.refusal(&target, is_removed) {
            return StepOutcome::Reject(why.to_owned());
        }
        self.parts.push(Part {
            target,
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
            return Some(Target::around(cursor, tint));
        }
        let is_open = ctx.enclosed.is_open();
        is_open.then(|| hatch_around(cursor, ctx)).flatten()
    }
}

/// 面積の表示。大きければ ㎡ も添え、桁を数えやすいように小数は省く。
pub fn area_text(area: f64) -> String {
    if area.abs() < SHOW_SQUARE_METERS_FROM {
        return fmt_short(area);
    }
    format!("{area:.0}（{:.2} ㎡）", area / SHOW_SQUARE_METERS_FROM)
}

/// 測れない理由と、次にすること。
fn why_open(why: &NotFound) -> String {
    let text = enclosed::refusal(why);
    match why {
        NotFound::TooManyLines => format!(
            "{text}。LAYISO などで要らないレイヤを隠して減らすか、閉じた図形なら線の上を、ほかは P で点を順に指してください"
        ),
        NotFound::Region(RegionError::Open { gap: None }) => {
            format!("{text}（P で、点を順に指して測れます）")
        }
        _ => text,
    }
}

/// 点を順に結んだ所。面積が無ければ `None`。
fn polygon(corners: Vec<Point2>) -> Option<Target> {
    let shape = Polyline::new(corners, true);
    let area = fill::area(std::slice::from_ref(&shape));
    if !shape.can_close() || area.is_some_and(|a| eq_len(a / shape.length(), 0.0)) {
        return None;
    }
    Some(Target {
        what: "点で囲んだ所",
        place: Place::Shape,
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
    let place = Place::Shape;
    Some(Target { what, place, tint })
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

    fn region_asked(&self) -> Option<&'static str> {
        let name = match (self.parts.is_empty(), self.is_removing) {
            (true, _) => "測る所",
            (false, true) => "引く所",
            (false, false) => "足す所",
        };
        self.corners.is_none().then_some(name)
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
                Ok(tint) => self.measure(Target::around(at, tint), is_removed),
                Err(why) => match hatch_around(at, ctx) {
                    Some(target) => {
                        ctx.enclosed.forget_gap();
                        self.measure(target, is_removed)
                    }
                    None => StepOutcome::Reject(why_open(&why)),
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
            tint: Rc::clone(&part.target.tint),
            kind: if part.is_removed {
                TintKind::Removed
            } else {
                TintKind::Added
            },
        });
        let is_removed = self.removes(ctx);
        let target = cursor.and_then(|c| self.target_under(c, ctx));
        // クリックしても足されない（引かれない）所は塗らない。
        let target = target.filter(|t| self.refusal(t, is_removed).is_none());
        let target = target.map(|t| Tinted {
            tint: t.tint,
            kind: if is_removed {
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
        let is_removed = self.removes(ctx);
        let Some(why) = self.refusal(&target, is_removed) else {
            return self.describe(&target, is_removed, "\n");
        };
        let total = self.total_text(None);
        Some(if [LEFT_OUT, PARTLY_ADDED].contains(&why) {
            format!("{why}\n{total}")
        } else {
            total
        })
    }
}
