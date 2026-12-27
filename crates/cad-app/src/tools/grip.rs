//! グリップ編集のツール（Issue #30 段階 1・2、ADR-0045）。
//!
//! 待機中に選択した図形のグリップをクリックすると `Session::start_grip` がこれを始める。
//! 同じ位置に重なったグリップ（選んだ図形どうしの共有点）はまとめて掴む（段階 2）。
//! 次のクリック（または座標・長さの打ち込み）で、掴んだ点をそこへ動かした形に置き換える
//! （1 回の `ReplaceGeometries`、Undo 1 回。全部か無しか）。形の計算は [`crate::grips`] の純粋関数。
//!
//! ほかのツールと同じ `Tool` なので、スナップ・直交・極トラッキング（`tracking_base`）・
//! 寸法入力と直接距離入力（`dimension_base`）・座標の打ち込みがそのまま効く。
//! 丸ごと選んだグループには一員ごとのグリップの代わりに 1 つだけ出て、全員を平行移動する
//! （ADR-0045 の決定 12）。
//! 名前で始めるコマンドではない（コマンド表に無く、空の Enter で再実行されない）。

use cad_core::command::{MoveEntities, ReplaceGeometries};
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::snap::{SnapBase, TangentBy};
use cad_core::{Document, EntityId, Geometry};

use super::dimension;
use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::cmdline::dimension::DimKind;
use crate::grips::{self, Grip, GripError, GripGroup, Handle};
use crate::properties::kind_of;
use crate::selection;

/// ツールの名前（Undo の履歴に積む名前）。コマンド表には無い。案内に出すときは `command_label::display_name` を通す。
pub const GRIP_COMMAND: &str = "GRIP";

/// 動かすと隣の円弧の形が変わる辺（長円の辺など）を掴んだときの断り。
pub const EDGE_BESIDE_AN_ARC: &str = "隣の円弧の形も変わります";

/// 掴んだ図形 1 つと、動かすグリップと、その図形の元の形。
#[derive(Debug, Clone)]
struct Target {
    id: EntityId,
    /// 動かすグリップ（[`GripGroup::parts`]）。ふつうは 1 つ。代表の図形なら先頭が代表。
    handles: Vec<Handle>,
    /// 掴んだときの形の写し。仮の形と確定する形はここから計算する。
    original: Geometry,
}

/// 掴んでいる間のツール。
///
/// 掴んだグリップは図形ごとの**列**で持つ（段階 2: 重なったグリップをまとめて動かす）。
/// 先頭が代表（クリックで拾われたグリップの図形）で、長さ・角度の基点と直交・極は代表の規則で決まる。
#[derive(Debug, Clone)]
pub struct GripTool {
    targets: Vec<Target>,
    /// 掴んだ点の元の位置（相対座標 `@` の基準）。
    from: Point2,
    /// 代表のグリップが決まった向きにしか動かないなら、その向き（[`grips::axis`]）。
    axis: Option<Vec2>,
    /// プロンプトに出す案内（[`GripGroup::prompt_label`]。「端点を動かす（2 個）」など）。
    label: String,
}

impl GripTool {
    /// `group` を掴む。図形が無い・そのグリップが無いものが 1 つでもあれば `None`。
    #[must_use]
    pub fn new(doc: &Document, group: &GripGroup) -> Option<Self> {
        let rep = group.representative();
        let mut targets = Vec::new();
        for (id, handles) in group.parts() {
            let original = doc.entities().get(id)?.geom.clone();
            // まとまりのグリップは、図形の点ではない。
            if group.whole_group().is_none() {
                for h in &handles {
                    grips::position(&original, *h)?;
                }
            }
            targets.push(Target {
                id,
                handles,
                original,
            });
        }
        let from = match group.whole_group() {
            Some(_) => rep.at,
            None => grips::position(&targets.first()?.original, rep.handle)?,
        };
        let axis = grips::axis(&targets.first()?.original, rep.handle);
        Some(Self {
            targets,
            from,
            axis,
            label: group.prompt_label(),
        })
    }

    /// 掴んだときに添える断り。
    #[must_use]
    pub fn caution(&self) -> Option<&'static str> {
        let bends = |t: &Target| {
            let mut handles = t.handles.iter();
            handles.any(|h| grips::bends_a_neighbor(&t.original, *h))
        };
        self.targets.iter().any(bends).then_some(EDGE_BESIDE_AN_ARC)
    }

    /// 掴んでいるグリップ（描画で「ホット」にする）。
    #[must_use]
    pub fn grips(&self) -> Vec<Grip> {
        self.targets
            .iter()
            .flat_map(|t| {
                t.handles.iter().map(|h| Grip {
                    id: t.id,
                    handle: *h,
                    at: self.from,
                })
            })
            .collect()
    }

    /// 代表のグリップの役目。
    fn handle(&self) -> Handle {
        self.first().handles[0]
    }

    /// まとまりのグリップを掴んでいるか。
    fn moves_group(&self) -> bool {
        matches!(self.handle(), Handle::Group(_))
    }

    /// 代表の図形。長さ・角度の基点を決める。
    fn first(&self) -> &Target {
        &self.targets[0]
    }

    /// `to` で離したら変わる図形と、その形。成り立たない位置では空。
    pub fn reshaped(&self, to: Point2) -> Vec<(EntityId, Geometry)> {
        self.moved(to).unwrap_or_default()
    }

    /// 寸法線を上げ下げしていて、近くの寸法線へそろうなら、その位置と補助線（付けるときと同じ決まり）。
    ///
    /// 打った値と座標、吸い付いた点は、そのまま使う。
    fn lined_up(&self, to: Point2, ctx: &ToolCtx<'_>) -> Option<(Point2, Option<Line>)> {
        let is_free = ctx.cursor.is_some_and(|c| c.eq_tol(to)) && ctx.snapped.is_none();
        let mut handles = self.targets.iter().flat_map(|t| &t.handles);
        if !is_free || !handles.all(|h| matches!(h, Handle::DimensionLine(_))) {
            return None;
        }
        let Geometry::Dimension(dim) = &self.first().original else {
            return None;
        };
        dimension::line_up_held(&dim.with_line_at(to), &self.held_entities(), ctx)
    }

    /// クリックで入る位置。
    fn settled(&self, to: Point2, ctx: &ToolCtx<'_>) -> Point2 {
        self.lined_up(to, ctx).map_or(to, |(to, _)| to)
    }

    /// `to` へ動かした形の列。どれか 1 つでも成り立たなければ、どの図形のどの理由かを書いた
    /// 文言で `Err`（全部か無しか）。
    fn moved(&self, to: Point2) -> Result<Vec<(EntityId, Geometry)>, String> {
        if self.moves_group() {
            // 元の位置なら動かさない（ほかのグリップの恒等性と同じ）。
            let by = if to.eq_tol(self.from) {
                Vec2::ZERO
            } else {
                to - self.from
            };
            let shift = |t: &Target| Ok((t.id, grips::shift(&t.original, by)?));
            let moved: Result<_, GripError> = self.targets.iter().map(shift).collect();
            return moved.map_err(|e| e.message());
        }
        let parts: Vec<(&Geometry, &[Handle])> = self
            .targets
            .iter()
            .map(|t| (&t.original, t.handles.as_slice()))
            .collect();
        match grips::apply_group(&parts, to) {
            Ok(moved) => Ok(self.targets.iter().map(|t| t.id).zip(moved).collect()),
            Err(e) if self.targets.len() == 1 => Err(e.error.message()),
            Err(e) => {
                let t = &self.targets[e.index];
                Err(format!(
                    "まとめて動かす {} 個のうち{}が動かせません: {}",
                    self.targets.len(),
                    kind_of(&t.original).label(),
                    e.error.message()
                ))
            }
        }
    }

    /// 掴んだ図形が、掴んだときのまま（形が同じで、編集できる）か。
    ///
    /// 確定の前に確かめる（Issue #30 段階 1 のレビュー N1）。関係の無い変更（別のレイヤの色など）
    /// では中断しない。レイヤのロック・非表示・削除は `Session::revalidate` が `held_entities` で
    /// その場で中断するが、念のためここでも見る。
    fn unchanged(&self, doc: &Document) -> bool {
        self.targets.iter().all(|t| {
            selection::is_editable(doc, t.id)
                && doc
                    .entities()
                    .get(t.id)
                    .is_some_and(|e| e.geom == t.original)
        })
    }
}

impl Tool for GripTool {
    fn name(&self) -> &'static str {
        GRIP_COMMAND
    }

    fn prompt(&self) -> String {
        format!(
            "** {} ** 点を指定 (空の Enter・Esc で取り消し):",
            self.label
        )
    }

    /// 相対座標 `@dx,dy` は掴んだ点の元の位置から。
    fn last_point(&self) -> Option<Point2> {
        Some(self.from)
    }

    /// 円の四分点なら、動かすのは半径。中心から円を広げているものとして、垂線・接点を決める。
    fn snap_base(&self) -> Option<SnapBase> {
        if !matches!(self.handle(), Handle::CircleQuadrant(_)) {
            return self.last_point().map(SnapBase::from);
        }
        self.dimension_base().map(|center| SnapBase {
            point: center,
            tangent: Some(TangentBy::Circle),
        })
    }

    /// 長さ・角度は代表の形の基準から（ユーザー判断 1。線分の端点なら反対側の端点）。
    fn dimension_base(&self) -> Option<Point2> {
        if self.moves_group() {
            return Some(self.from);
        }
        let t = self.first();
        grips::dimension_base(&t.original, self.handle())
    }

    /// 代表が円の四分点なら「半径」、角を丸めた形の辺なら「距離」の 1 欄（角度に意味が無い）。
    fn dimension_kind(&self) -> DimKind {
        if matches!(self.handle(), Handle::CircleQuadrant(_)) {
            DimKind::Radius
        } else if self.axis.is_some() {
            DimKind::Distance
        } else {
            DimKind::LengthAngle
        }
    }

    fn moves_along(&self) -> Option<Vec2> {
        self.axis
    }

    /// 直交・極も寸法入力と同じ基点から。代表が円の四分点（半径）か、動く向きの決まった辺なら外す。
    fn tracking_base(&self) -> Option<Point2> {
        if grips::tracks(self.handle()) && self.axis.is_none() {
            self.dimension_base()
        } else {
            None
        }
    }

    fn length_from(&self, _to: Point2) -> Option<Point2> {
        let is_radius = matches!(self.handle(), Handle::CircleQuadrant(_));
        self.dimension_base().filter(|_| is_radius)
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.targets.iter().map(|t| t.id).collect()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let StepInput::Point(to) = input else {
            // 空の Enter・`U`・コマンド名は `Session` が先に扱う。
            return StepOutcome::Reject("点を指定するか Esc で取り消してください".to_owned());
        };
        if !self.unchanged(ctx.doc) {
            return StepOutcome::Abort(
                "掴んだ後に図形が変わったため確定できません。グリップを取り消しました".to_owned(),
            );
        }
        let moved = match self.moved(self.settled(to, ctx)) {
            Ok(m) => m,
            Err(why) => return StepOutcome::Reject(why),
        };
        let changed: Vec<(EntityId, Geometry)> = moved
            .into_iter()
            .zip(&self.targets)
            .filter(|((_, g), t)| *g != t.original)
            .map(|(m, _)| m)
            .collect();
        if changed.is_empty() {
            // 元の位置でのクリック。履歴を増やさずに終える（ADR-0040 の補足）。
            return StepOutcome::Finish;
        }
        if self.moves_group() {
            // `MOVE` と同じコマンドで動かす（結果をそろえる）。
            let ids = self.held_entities();
            let by = to - self.from;
            return StepOutcome::Apply(Box::new(MoveEntities::new(GRIP_COMMAND, ids, by)));
        }
        StepOutcome::Apply(Box::new(ReplaceGeometries::new(GRIP_COMMAND, changed)))
    }

    /// 仮の形が出せない位置では、その理由。クリックして断られる前に分かる。
    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        // まとまりはどこへでも動く。何万個もあるので、毎フレームもう一度は計算しない。
        if self.moves_group() {
            return None;
        }
        self.moved(self.settled(cursor, ctx)).err()
    }

    /// 琥珀色の仮の形。成り立たない位置では何も出さず、理由を出す（[`Tool::readout`]）。
    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        self.moved(self.settled(cursor, ctx))
            .map(|m| m.into_iter().map(|(_, g)| g).collect())
            .unwrap_or_default()
    }

    fn guides(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Line> {
        let guide = self.lined_up(cursor, ctx).and_then(|(_, guide)| guide);
        guide.into_iter().collect()
    }

    fn grip(&self) -> Option<&GripTool> {
        Some(self)
    }
}
