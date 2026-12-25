//! 編集コマンドとビュー操作コマンド。

use cad_core::command::{
    CopyEntities, CornerEntities, CornerKind, CreateGroup, CutEdges, DeleteEntities,
    ExplodeEntities, ExtendEntities, MacroCommand, MirrorCopyEntities, MirrorEntities,
    MoveEntities, Picked, RotateCopyEntities, RotateEntities, ScaleCopyEntities, ScaleEntities,
    StretchEntities, TrimEntities, Ungroup,
};
use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::trim::{extend, trim};
use cad_core::geom::{Aabb, Line, Point2, Vec2};
use cad_core::{CadError, Command, Document, EntityId, Geometry};

use crate::cmdline::coord;
use crate::properties::fmt_short;

use super::offset::reason;
use super::{EntityPreview, PreviewCtx, StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::input::ViewAction;

/// 選択したオブジェクトを削除する。
#[derive(Debug, Default, Clone)]
pub struct EraseTool;

impl Tool for EraseTool {
    fn name(&self) -> &'static str {
        "ERASE"
    }

    fn prompt(&self) -> String {
        "オブジェクトを選択 (Enter で削除):".to_owned()
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                StepOutcome::Apply(Box::new(DeleteEntities::new("ERASE", targets)))
            }
            _ => StepOutcome::Reject("Enter で削除を実行してください".to_owned()),
        }
    }
}

/// 選択したオブジェクトを平行移動する。
#[derive(Debug, Default, Clone)]
pub struct MoveTool {
    base: Option<Point2>,
}

impl Tool for MoveTool {
    fn name(&self) -> &'static str {
        "MOVE"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else {
            "目的点を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                StepOutcome::Apply(Box::new(MoveEntities::new("MOVE", targets, p - base)))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        translated_selection(self.base, cursor, ctx)
    }
}

/// 選択したオブジェクトを複写する。目的点を指定するたびに複写し、続けて入力できる。
#[derive(Debug, Default, Clone)]
pub struct CopyTool {
    base: Option<Point2>,
    copies: usize,
}

impl Tool for CopyTool {
    fn name(&self) -> &'static str {
        "COPY"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else if self.copies == 0 {
            // まだ 1 つも置いていないので、`Enter` で終えると何もしないのと同じになる。
            "目的点を指定:".to_owned()
        } else {
            format!("目的点を指定 <Enter で終了> (複写 {} 個):", self.copies)
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let sources = ctx.selection.to_vec();
                if sources.is_empty() {
                    return StepOutcome::Finish;
                }
                self.copies += 1;
                // 基点は保持したまま、続けて複数回コピーできるようにする。
                StepOutcome::ApplyAndContinue(Box::new(CopyEntities::new(
                    "COPY",
                    sources,
                    p - base,
                )))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        translated_selection(self.base, cursor, ctx)
    }
}

/// 選択中の図形を `base` → `cursor` の分だけずらしたラバーバンドを返す。
fn translated_selection(base: Option<Point2>, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
    let Some(base) = base else {
        return Vec::new();
    };
    let delta = cursor - base;
    ctx.selection
        .iter()
        .filter_map(|id| ctx.doc.entities().get(id))
        .map(|e| e.geom.translated(delta))
        .collect()
}

/// 図形 `id` を伸ばすときの範囲。交差窓で選んだものは窓、個別に選んだものは空（丸ごと動く）。
fn regions_of<'a>(id: EntityId, ctx: &ToolCtx<'a>) -> &'a [Aabb] {
    if ctx.crossed.contains(id) {
        ctx.crossing_rects
    } else {
        &[]
    }
}

/// 選択中の図形を `delta` だけ伸ばした形。
fn stretched_selection<'a>(
    delta: Vec2,
    ctx: &'a ToolCtx<'_>,
) -> impl Iterator<Item = (&'a Geometry, Geometry)> {
    ctx.selection.iter().filter_map(move |id| {
        let geom = &ctx.doc.entities().get(id)?.geom;
        Some((geom, geom.stretched(regions_of(id, ctx), delta)))
    })
}

/// 囲んだ窓の中に、動かせる点が無いときの断り。
const NOTHING_TO_STRETCH: &str = "囲んだ窓の中に、伸ばす端（頂点）が入っていません。\
                                  伸ばしたい端を右から左へ囲み足して、もう一度 S を打ってください";

/// 選択のどの図形も、動く点を持たないか。
fn stretches_nothing(ctx: &ToolCtx<'_>) -> bool {
    // 動く点があるかだけを知りたいので、動かす量は 0 でなければ何でもよい。
    let mut stretched = stretched_selection(Vec2::new(1.0, 1.0), ctx);
    stretched.all(|(before, after)| *before == after)
}

/// 選択したオブジェクトのうち、交差範囲に入っている定義点だけを移動する。
///
/// AutoCAD の STRETCH。範囲の外にある点は動かないので、
/// 図形の形そのものが変わる（線分が伸びる、矩形が変形する）。
///
/// 範囲は「選択のときに使われた交差窓」。クリックや窓選択だけで選んだ場合は
/// 範囲が無いので、MOVE と同じく丸ごと移動になる。これは AutoCAD と同じ挙動。
///
/// 窓の中に動かせる点が 1 つも無ければ、基点を聞く前に断る（Issue #139）。2 点を指定させてから
/// 何も起きないと、故障に見える。
#[derive(Debug, Default, Clone)]
pub struct StretchTool {
    base: Option<Point2>,
}

impl Tool for StretchTool {
    fn name(&self) -> &'static str {
        "STRETCH"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            "基点を指定:".to_owned()
        } else {
            "目的点を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    /// 基点を指定した後の目的点は、基点からの長さ・角度で指定できる。
    fn dimension_base(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady if stretches_nothing(ctx) => {
                StepOutcome::Abort(NOTHING_TO_STRETCH.to_owned())
            }
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(base) = self.base else {
                    self.base = Some(p);
                    return StepOutcome::Continue;
                };
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                let (crossed, whole): (Vec<_>, Vec<_>) = targets
                    .into_iter()
                    .partition(|id| ctx.crossed.contains(*id));
                let stretch = |targets: Vec<EntityId>, rects: &[Aabb]| -> Box<dyn Command> {
                    let regions = rects.to_vec();
                    Box::new(StretchEntities::new("STRETCH", targets, regions, p - base))
                };
                StepOutcome::Apply(Box::new(MacroCommand::new(
                    "STRETCH",
                    vec![stretch(crossed, ctx.crossing_rects), stretch(whole, &[])],
                )))
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(base) = self.base else {
            return Vec::new();
        };
        let stretched = stretched_selection(cursor - base, ctx);
        stretched.map(|(_, after)| after).collect()
    }
}

// ---------------------------------------------------------------------------
// ROTATE / SCALE / MIRROR
// ---------------------------------------------------------------------------

/// 選択中の図形を変換したラバーバンドを返す。
///
/// `base` が未指定なら何も返さない（変換の基準が決まっていないため）。
fn transformed_selection(
    ctx: &ToolCtx<'_>,
    transform: impl Fn(&Geometry) -> Geometry,
) -> Vec<Geometry> {
    ctx.selection
        .iter()
        .filter_map(|id| ctx.doc.entities().get(id))
        .map(|e| transform(&e.geom))
        .collect()
}

/// 基点から見たカーソルの角度 [rad]。基点と重なっていれば `None`。
fn angle_from(base: Point2, cursor: Point2) -> Option<f64> {
    (cursor - base).normalized().map(|d| d.angle())
}

/// 選択したオブジェクトを基点まわりに回転する。
///
/// AutoCAD の ROTATE。角度は**度**で入力する（座標入力の `@100<45` と同じ約束）。
/// 点で指定した場合は「基点から見たその点の方向」が角度になる。
#[derive(Debug, Default, Clone)]
pub struct RotateTool {
    base: Option<Point2>,
    /// `C` が指定されたら元図形を残す。
    copy: bool,
}

impl Tool for RotateTool {
    fn name(&self) -> &'static str {
        "ROTATE"
    }

    fn prompt(&self) -> String {
        match (self.base, self.copy) {
            (None, _) => "基点を指定:".to_owned(),
            (Some(_), false) => "回転角度を指定 [コピー(C)]:".to_owned(),
            (Some(_), true) => "回転角度を指定 <コピー>:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,

            // 基点の指定。
            StepInput::Point(p) if self.base.is_none() => {
                self.base = Some(p);
                StepOutcome::Continue
            }
            // 角度を点で示した場合。
            StepInput::Point(p) => {
                let base = self.base.expect("直前の腕で None は除外済み");
                match angle_from(base, p) {
                    Some(angle) => self.commit(base, angle, ctx),
                    None => StepOutcome::Reject("基点と同じ点です".to_owned()),
                }
            }
            // 角度を数値（度）で入力した場合。
            StepInput::Number(deg) => match self.base {
                Some(base) => self.commit(base, deg.to_radians(), ctx),
                None => StepOutcome::Reject("先に基点を指定してください".to_owned()),
            },

            StepInput::Word(w) if w == "C" => {
                if self.base.is_none() {
                    return StepOutcome::Reject("先に基点を指定してください".to_owned());
                }
                self.copy = true;
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(base) = self.base else {
            return Vec::new();
        };
        let Some(angle) = angle_from(base, cursor) else {
            return Vec::new();
        };
        transformed_selection(ctx, |g| g.rotated(base, angle))
    }
}

impl RotateTool {
    fn commit(&self, base: Point2, angle: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if self.copy {
            StepOutcome::Apply(Box::new(RotateCopyEntities::new(
                "ROTATE", targets, base, angle,
            )))
        } else {
            StepOutcome::Apply(Box::new(RotateEntities::new(
                "ROTATE", targets, base, angle,
            )))
        }
    }
}

/// 選択したオブジェクトを基点を中心に拡大縮小する。
///
/// AutoCAD の SCALE。倍率は数値で入力する。
/// 点で指定した場合は「基点からの距離」が倍率になる。
#[derive(Debug, Default, Clone)]
pub struct ScaleTool {
    base: Option<Point2>,
    /// `C` が指定されたら元図形を残す。
    copy: bool,
}

impl Tool for ScaleTool {
    fn name(&self) -> &'static str {
        "SCALE"
    }

    fn prompt(&self) -> String {
        match (self.base, self.copy) {
            (None, _) => "基点を指定:".to_owned(),
            (Some(_), false) => "尺度を指定 [コピー(C)]:".to_owned(),
            (Some(_), true) => "尺度を指定 <コピー>:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn last_point(&self) -> Option<Point2> {
        self.base
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,

            StepInput::Point(p) if self.base.is_none() => {
                self.base = Some(p);
                StepOutcome::Continue
            }
            // 基点からの距離を倍率とみなす。
            StepInput::Point(p) => {
                let base = self.base.expect("直前の腕で None は除外済み");
                self.commit(base, base.dist(p), ctx)
            }
            StepInput::Number(factor) => match self.base {
                Some(base) => self.commit(base, factor, ctx),
                None => StepOutcome::Reject("先に基点を指定してください".to_owned()),
            },

            StepInput::Word(w) if w == "C" => {
                if self.base.is_none() {
                    return StepOutcome::Reject("先に基点を指定してください".to_owned());
                }
                self.copy = true;
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(base) = self.base else {
            return Vec::new();
        };
        let factor = base.dist(cursor);
        if !Self::is_valid_factor(factor) {
            return Vec::new();
        }
        transformed_selection(ctx, |g| g.scaled(base, factor))
    }
}

impl ScaleTool {
    /// 使える倍率か。
    ///
    /// 0 は図形が点に潰れ、負値は鏡像になってしまう。どちらも SCALE の意図ではないので拒否する
    /// （鏡像が欲しいなら MIRROR を使う）。
    fn is_valid_factor(factor: f64) -> bool {
        factor.is_finite() && !is_zero_len(factor) && factor > 0.0
    }

    fn commit(&self, base: Point2, factor: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !Self::is_valid_factor(factor) {
            return StepOutcome::Reject(
                "尺度は 0 より大きい値を指定してください（反転は MIRROR を使います）".to_owned(),
            );
        }
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if self.copy {
            StepOutcome::Apply(Box::new(ScaleCopyEntities::new(
                "SCALE", targets, base, factor,
            )))
        } else {
            StepOutcome::Apply(Box::new(ScaleEntities::new("SCALE", targets, base, factor)))
        }
    }
}

/// 選択したオブジェクトを鏡像反転する。
///
/// AutoCAD の MIRROR。鏡像軸を 2 点で指定し、最後に元図形を消すか聞く（既定は残す）。
#[derive(Debug, Default, Clone)]
pub struct MirrorTool {
    first: Option<Point2>,
    /// 軸が確定した状態。元を消すかの返事待ち。
    axis: Option<Line>,
}

impl Tool for MirrorTool {
    fn name(&self) -> &'static str {
        "MIRROR"
    }

    fn prompt(&self) -> String {
        if self.axis.is_some() {
            "元のオブジェクトを消去しますか? [はい(Y)/いいえ(N)] <N>:".to_owned()
        } else if self.first.is_none() {
            "対称軸の 1 点目を指定:".to_owned()
        } else {
            "対称軸の 2 点目を指定:".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn takes_point(&self) -> bool {
        self.axis.is_none()
    }

    fn last_point(&self) -> Option<Point2> {
        self.first
    }

    /// 軸が決まった後は Y / N の返事を待つだけで点を指さないので、直交・極トラッキングを
    /// 外す（補助線が出ると点を指せと言われているように見える。ADR-0038）。
    fn tracking_base(&self) -> Option<Point2> {
        if self.axis.is_some() {
            None
        } else {
            self.first
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        // 軸が決まった後は Y / N の返事だけを受ける。
        if let Some(axis) = self.axis {
            return match input {
                // 既定は「残す」。AutoCAD と同じ。
                StepInput::Enter => self.commit(axis, false, ctx),
                StepInput::Word(w) if w == "N" || w == "NO" => self.commit(axis, false, ctx),
                StepInput::Word(w) if w == "Y" || w == "YES" => self.commit(axis, true, ctx),
                _ => StepOutcome::Reject("はい(Y) または いいえ(N) を指定してください".to_owned()),
            };
        }

        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(p) => {
                let Some(first) = self.first else {
                    self.first = Some(p);
                    return StepOutcome::Continue;
                };
                let axis = Line::new(first, p);
                if axis.is_degenerate() {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                }
                self.axis = Some(axis);
                StepOutcome::Continue
            }
            StepInput::Enter => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            StepInput::Number(_) => StepOutcome::Reject("点を指定してください".to_owned()),
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }

    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        // 軸が決まる前は、1 点目とカーソルを結ぶ仮の軸で鏡像を見せる。
        let axis = match (self.axis, self.first) {
            (Some(axis), _) => axis,
            (None, Some(first)) => Line::new(first, cursor),
            (None, None) => return Vec::new(),
        };
        if axis.is_degenerate() {
            return Vec::new();
        }
        transformed_selection(ctx, |g| g.mirrored_readable(&axis))
    }
}

impl MirrorTool {
    fn commit(&self, axis: Line, erase_source: bool, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if erase_source {
            StepOutcome::Apply(Box::new(MirrorEntities::new("MIRROR", targets, axis)))
        } else {
            StepOutcome::Apply(Box::new(MirrorCopyEntities::new("MIRROR", targets, axis)))
        }
    }
}

/// ビューのズーム。
///
/// Phase 2 では `Z` → `E` の 2 段キー入力を暫定の状態機械で扱っていたが、
/// コマンドラインができたのでこちらへ統合した。
#[derive(Debug, Default, Clone)]
pub struct ZoomTool;

impl Tool for ZoomTool {
    fn name(&self) -> &'static str {
        "ZOOM"
    }

    fn prompt(&self) -> String {
        "ZOOM オプションを指定 [全体(A)/範囲(E)]:".to_owned()
    }

    fn takes_point(&self) -> bool {
        false
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Word(w) => match w.as_str() {
                "A" | "ALL" => StepOutcome::View(ViewAction::ZoomAll),
                "E" | "EXTENTS" => StepOutcome::View(ViewAction::ZoomExtents),
                other => StepOutcome::Reject(format!("不明なオプションです: {other}")),
            },
            StepInput::Enter => StepOutcome::Finish,
            _ => StepOutcome::Reject("A（全体）または E（範囲）を指定してください".to_owned()),
        }
    }
}

// ---------------------------------------------------------------------------
// GROUP / UNGROUP / EXPLODE
// ---------------------------------------------------------------------------

/// 選択した要素を 1 つのグループにまとめる。
///
/// AutoCAD の GROUP。名前を省略すると連番の既定名が付く。
/// グループの一員をクリックすると全体が選択されるようになる。
#[derive(Debug, Default, Clone)]
pub struct GroupTool {
    /// 選択が終わり、名前の入力待ちか。
    naming: bool,
}

impl Tool for GroupTool {
    fn name(&self) -> &'static str {
        "GROUP"
    }

    fn prompt(&self) -> String {
        if self.naming {
            "グループ名を入力 <Enter で既定名>:".to_owned()
        } else {
            "オブジェクトを選択 (Enter で確定):".to_owned()
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    /// 名前は打ったまま受ける（長音を `-` に直さない。大文字にもしない）。
    fn wants_raw_text(&self) -> bool {
        self.naming
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => {
                self.naming = true;
                StepOutcome::Continue
            }
            // 既定名で作る。
            StepInput::Enter => self.commit(ctx.doc.groups().next_default_name(), ctx),
            // 打った文字列をそのまま名前にする。生の文字列で届くので、座標は断る。
            StepInput::Word(w) => match coord::parse(&w) {
                Some(_) => StepOutcome::Reject(super::component::coordinate_is_not_a_name(&w)),
                None => self.commit(w.trim().to_owned(), ctx),
            },
            StepInput::Number(_) | StepInput::Point(_) => {
                StepOutcome::Reject("グループ名を入力してください".to_owned())
            }
            StepInput::Entity { .. } => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
        }
    }
}

/// 数値を定義名の形にする。整数なら小数点を付けない。
///
/// 定義名の照合で、`1.50` と打って `1.5` を引くのに使う。
pub(super) fn format_number_name(n: f64) -> String {
    if n.fract() == 0.0 && n.is_finite() {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

impl GroupTool {
    fn commit(&self, group_name: String, ctx: &ToolCtx<'_>) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if ctx.doc.groups().by_name(&group_name).is_some() {
            return StepOutcome::Reject(format!("同じ名前のグループがあります: {group_name}"));
        }
        StepOutcome::Apply(Box::new(CreateGroup::new("GROUP", group_name, targets)))
    }
}

/// グループを解除する。
///
/// AutoCAD の UNGROUP。選択した要素が属するグループを解除する。
/// 要素そのものは残る。
#[derive(Debug, Default, Clone)]
pub struct UngroupTool;

impl Tool for UngroupTool {
    fn name(&self) -> &'static str {
        "UNGROUP"
    }

    fn prompt(&self) -> String {
        "解除するグループの要素を選択 (Enter で確定):".to_owned()
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                // 選択されている要素が属するグループを集める。
                let mut groups: Vec<_> = ctx
                    .selection
                    .iter()
                    .filter_map(|id| ctx.doc.entities().get(id))
                    .filter_map(|e| e.group)
                    .collect();
                groups.sort_unstable();
                groups.dedup();

                match groups.len() {
                    0 => StepOutcome::Reject("選択した要素はグループに属していません".to_owned()),
                    // 複数のグループにまたがる場合は、まとめて解除する。
                    _ => StepOutcome::Apply(Box::new(Ungroup::many("UNGROUP", groups))),
                }
            }
            _ => StepOutcome::Reject("Enter で解除を実行してください".to_owned()),
        }
    }
}

/// 選択した要素を分解する。
///
/// AutoCAD の EXPLODE。ポリラインを線分と円弧にする。
#[derive(Debug, Default, Clone)]
pub struct ExplodeTool;

impl Tool for ExplodeTool {
    fn name(&self) -> &'static str {
        "EXPLODE"
    }

    fn prompt(&self) -> String {
        "分解するオブジェクトを選択 (Enter で確定):".to_owned()
    }

    fn note_for_groups(&self) -> Option<&'static str> {
        Some("グループはまとまったままです。まとまりを解くには UNGROUP")
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady | StepInput::Enter => {
                let targets = ctx.selection.to_vec();
                if targets.is_empty() {
                    return StepOutcome::Finish;
                }
                StepOutcome::Apply(Box::new(ExplodeEntities::new("EXPLODE", targets)))
            }
            _ => StepOutcome::Reject("Enter で分解を実行してください".to_owned()),
        }
    }
}

// ---------------------------------------------------------------------------
// TRIM / EXTEND / FILLET / CHAMFER
// ---------------------------------------------------------------------------

/// 切り取る（TRIM）・伸ばす（EXTEND）。
///
/// **切る相手は選ばない。** 見えている図形ぜんぶを相手にして、いきなり「切る部分をクリック」で始める
/// （近年の AutoCAD のクイックモード相当）。続けて何本でも切れる。`Enter` か `Esc` で終わる。
///
/// `Shift` を押している間は、もう片方になる。切りすぎた線を伸ばして直すのに、コマンドを替えなくてよい。
#[derive(Debug, Clone)]
pub struct CutTool {
    /// 伸ばすコマンドとして始めたか。
    is_extend: bool,
    /// `Shift` で入れ替わっているか。
    swapped: bool,
}

impl CutTool {
    /// TRIM。
    #[must_use]
    pub fn trim() -> Self {
        Self {
            is_extend: false,
            swapped: false,
        }
    }

    /// EXTEND。
    #[must_use]
    pub fn extend() -> Self {
        Self {
            is_extend: true,
            swapped: false,
        }
    }

    /// いま、伸ばすほうか。
    fn extends(&self) -> bool {
        self.is_extend != self.swapped
    }

    fn command(&self, picked: Vec<Picked>, ctx: &ToolCtx<'_>) -> Box<dyn Command> {
        if self.extends() {
            return Box::new(ExtendEntities::new("EXTEND", picked));
        }
        let renewed = outgrown(&picked, ctx);
        Box::new(TrimEntities::new("TRIM", picked).with_new_ids(renewed))
    }

    /// 指した所で図面がどう変わるか。実行と同じ関数・同じ相手で求める。1 つも変わらなければ、はじめの理由。
    fn effect(
        &self,
        picked: &[Picked],
        ctx: &mut PreviewCtx<'_>,
    ) -> Result<EntityPreview, CadError> {
        let doc = ctx.tool.doc;
        let edges = ctx.edges();
        let mut preview = EntityPreview::default();
        let mut refused = None;
        for (id, at) in picked {
            let entity = doc.entities().get(*id).ok_or(CadError::EntityNotFound)?;
            let result = if self.extends() {
                extend(&entity.geom, edges.except(*id), at).map(|r| preview.added.extend(r.added))
            } else {
                trim(&entity.geom, edges.except(*id), at).map(|r| preview.removed.extend(r.removed))
            };
            if let Err(e) = result {
                refused.get_or_insert(e);
            }
        }
        match refused {
            Some(e) if preview == EntityPreview::default() => Err(e),
            _ => Ok(preview),
        }
    }
}

/// コンポーネントの中身のうち、切ると、式の指す所が変わる図形。
///
/// 元の ID を引き継ぐと、編集を終えたときに式の値が当てはまり、切った線が元へ戻る。
fn outgrown(picked: &[Picked], ctx: &ToolCtx<'_>) -> Vec<EntityId> {
    let Some(editing) = ctx.editing else {
        return Vec::new();
    };
    let edges = CutEdges::of(ctx.doc);
    let is_outgrown = |(id, at): &&Picked| {
        let bindings = editing.bindings(ctx.doc, *id);
        let Some(entity) = ctx.doc.entities().get(*id).filter(|_| !bindings.is_empty()) else {
            return false;
        };
        let cut = trim(&entity.geom, edges.except(*id), at);
        let Ok([first, ..]) = cut.as_ref().map(|r| &r.kept[..]) else {
            return false;
        };
        let holds = |b: &&cad_core::component::Binding| b.slot.is_untouched(&entity.geom, first);
        !bindings.iter().all(holds)
    };
    picked
        .iter()
        .filter(is_outgrown)
        .map(|(id, _)| *id)
        .collect()
}

impl Tool for CutTool {
    fn name(&self) -> &'static str {
        if self.is_extend {
            "EXTEND"
        } else {
            "TRIM"
        }
    }

    fn prompt(&self) -> String {
        if self.extends() {
            "伸ばす側の端をクリック <Enter で終了>:".to_owned()
        } else {
            "切り取る部分をクリック <Enter で終了>:".to_owned()
        }
    }

    fn wants_entity(&self) -> bool {
        true
    }

    fn wants_trace(&self) -> bool {
        true
    }

    fn trace(&mut self, picked: Vec<Picked>, ctx: &ToolCtx<'_>) -> StepOutcome {
        if picked.is_empty() {
            return StepOutcome::Reject(
                "なぞった線が、切る・伸ばす図形を横切っていません".to_owned(),
            );
        }
        StepOutcome::ApplyAndContinue(self.command(picked, ctx))
    }

    fn set_shift(&mut self, shift: bool) {
        self.swapped = shift;
    }

    fn pointer_hints(&self) -> &'static [(&'static str, &'static str)] {
        match (self.extends(), self.swapped) {
            (false, false) => &[("ドラッグ", "なぞって切る"), ("Shift", "伸ばす")],
            (true, false) => &[("ドラッグ", "なぞって伸ばす"), ("Shift", "切り取る")],
            (false, true) => &[("ドラッグ", "なぞって切る"), ("Shift を離す", "伸ばす")],
            (true, true) => &[("ドラッグ", "なぞって伸ばす"), ("Shift を離す", "切り取る")],
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Entity { id, at } => {
                StepOutcome::ApplyAndContinue(self.command(vec![(id, vec![at])], ctx))
            }
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            // 図形を拾えなかったクリック。外したことを伝えて続行する。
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
    ) -> Option<EntityPreview> {
        self.trace_preview(&[(id, vec![at])], ctx)
    }

    fn trace_preview(&self, picked: &[Picked], ctx: &mut PreviewCtx<'_>) -> Option<EntityPreview> {
        self.effect(picked, ctx).ok()
    }

    /// 何も起きない図形に乗せたら、クリックした後に出るのと同じ理由を出す（Issue #69）。
    fn entity_refusal(&self, id: EntityId, at: Point2, ctx: &mut PreviewCtx<'_>) -> Option<String> {
        let refused = self.effect(&[(id, vec![at])], ctx).err()?;
        Some(reason(&refused))
    }
}

/// 角丸めと面取りで、線分以外を指したときの断り。
const LINES_ONLY: &str =
    "線分だけに使えます。矩形やポリラインは、先に EXPLODE で線分に分けてください";

/// 図面の `id` が線分か。
fn is_line(doc: &Document, id: EntityId) -> bool {
    let geom = doc.entities().get(id).map(|e| &e.geom);
    matches!(geom, Some(Geometry::Line(_)))
}

/// 角丸めと面取りの共通のツール。
///
/// どちらも「値を決める → 2 本の線分をクリック」という同じ流れなので 1 つにまとめる。
/// 値は AutoCAD と同じくコマンド間で記憶される。
#[derive(Debug, Clone)]
pub struct CornerTool {
    /// 角丸めか面取りか。
    fillet: bool,
    /// 1 本目のクリック。2 本目待ちなら `Some`。
    first: Option<(cad_core::EntityId, Point2)>,
    /// 値の入力待ちか（`R` / `D` オプション）。
    editing: Option<CornerSetting>,
}

/// 値の入力待ちの内訳。
#[derive(Debug, Clone, Copy, PartialEq)]
enum CornerSetting {
    Radius,
    Distance1,
    Distance2 { d1: f64 },
}

impl CornerTool {
    /// 角丸め用。
    #[must_use]
    pub fn fillet() -> Self {
        Self {
            fillet: true,
            first: None,
            editing: None,
        }
    }

    /// 面取り用。
    #[must_use]
    pub fn chamfer() -> Self {
        Self {
            fillet: false,
            first: None,
            editing: None,
        }
    }

    fn kind(&self, s: &ToolSettings) -> CornerKind {
        if self.fillet {
            CornerKind::Fillet {
                radius: s.fillet_radius,
            }
        } else {
            CornerKind::Chamfer {
                d1: s.chamfer_d1,
                d2: s.chamfer_d2,
            }
        }
    }
}

impl Tool for CornerTool {
    fn name(&self) -> &'static str {
        if self.fillet {
            "FILLET"
        } else {
            "CHAMFER"
        }
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    /// 使われる値は、始めたときから 2 本目を指すまで出す（RECTANGLE の角丸と同じ）。次の起動まで
    /// 残るので、忘れていると、丸めた後の形で初めて気づくことになる。
    ///
    /// どちらも 0 より大きい値しか受け付けないので、0 のときの書き方は要らない。
    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let radius = fmt_short(settings.fillet_radius);
        let d1 = fmt_short(settings.chamfer_d1);
        let d2 = fmt_short(settings.chamfer_d2);
        // 1 本目の値を聞かれて空の Enter を打つと、2 本目も聞かずに両方そのままにする。
        let both = if d1 == d2 { d1 } else { format!("{d1}, {d2}") };
        match (self.editing, self.fillet, self.first.is_none()) {
            (Some(CornerSetting::Radius), ..) => {
                format!("半径を指定 <Enter で {radius} のまま>:")
            }
            (Some(CornerSetting::Distance1), ..) => {
                format!("1 本目の距離を指定 <Enter で {both} のまま>:")
            }
            (Some(CornerSetting::Distance2 { .. }), ..) => {
                format!("2 本目の距離を指定 <Enter で {d2} のまま>:")
            }
            (None, true, true) => format!("1 本目の線分をクリック [半径(R)={radius}]:"),
            (None, true, false) => format!("2 本目の線分をクリック [半径(R)={radius}]:"),
            (None, false, true) => format!("1 本目の線分をクリック [距離(D)={both}]:"),
            (None, false, false) => format!("2 本目の線分をクリック [距離(D)={both}]:"),
        }
    }

    fn wants_entity(&self) -> bool {
        // 値の入力待ちのあいだは図形を拾わない。
        self.editing.is_none()
    }

    /// 線分を指すか、値を打つかのどちらか。
    fn takes_point(&self) -> bool {
        false
    }

    /// 1 本目に拾った線分（ADR-0039）。
    fn held_entities(&self) -> Vec<cad_core::EntityId> {
        self.first.map(|(id, _)| id).into_iter().collect()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        // ---- 値の入力待ち ----
        if let Some(pending) = self.editing {
            let StepInput::Number(v) = input else {
                return match input {
                    StepInput::Enter => {
                        self.editing = None;
                        StepOutcome::Continue
                    }
                    _ => StepOutcome::Reject("数値を指定してください".to_owned()),
                };
            };
            if !v.is_finite() || v <= 0.0 {
                return StepOutcome::Reject("0 より大きい値を指定してください".to_owned());
            }
            let mut s = ctx.settings;
            match pending {
                CornerSetting::Radius => {
                    s.fillet_radius = v;
                    self.editing = None;
                }
                CornerSetting::Distance1 => {
                    s.chamfer_d1 = v;
                    self.editing = Some(CornerSetting::Distance2 { d1: v });
                }
                CornerSetting::Distance2 { d1 } => {
                    s.chamfer_d1 = d1;
                    s.chamfer_d2 = v;
                    self.editing = None;
                }
            }
            return StepOutcome::Setting(s);
        }

        match input {
            StepInput::Word(w) if self.fillet && w == "R" => {
                self.editing = Some(CornerSetting::Radius);
                StepOutcome::Continue
            }
            StepInput::Word(w) if !self.fillet && w == "D" => {
                self.editing = Some(CornerSetting::Distance1);
                StepOutcome::Continue
            }
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),

            StepInput::Entity { id, at } => {
                // 指したその場で断る。1 本目に受け付けると、矩形の隣の辺を指しても（同じ図形なので）
                // 「別の線分を」としか出ず、矩形には使えないことが分からない。
                if !is_line(ctx.doc, id) {
                    return StepOutcome::Reject(LINES_ONLY.to_owned());
                }
                let Some((first_id, pick1)) = self.first else {
                    self.first = Some((id, at));
                    return StepOutcome::Continue;
                };
                if first_id == id {
                    return StepOutcome::Reject("別の線分をクリックしてください".to_owned());
                }
                let cmd = CornerEntities::new(
                    self.name(),
                    first_id,
                    id,
                    pick1,
                    at,
                    self.kind(&ctx.settings),
                );
                self.first = None;
                StepOutcome::ApplyAndContinue(Box::new(cmd))
            }

            StepInput::Point(_) => StepOutcome::Reject("線分の上をクリックしてください".to_owned()),
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            StepInput::Number(_) => StepOutcome::Reject(
                "先に R（半径）または D（距離）で値を指定してください".to_owned(),
            ),
        }
    }
}
