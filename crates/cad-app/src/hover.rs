//! ホバーで強調する選択プレビュー（Issue #34 段階 1、ADR-0042）。
//!
//! カーソルを乗せた図形のうち、**クリックしたら拾われるもの**を強調する。
//! 何が拾われるかは `Session::click_target` が決め、クリック（`Session::handle_click`）も
//! 同じ関数と同じ [`PickIndex`] を通るので、強調とクリックの結果は構造上一致する。
//!
//! # 空間インデックス
//!
//! 索引は [`NearbyIndex`]（`Document::revision()` がキー）で、スナップ（`snap::SnapState`）と同じ 1 つを
//! 使う。10 万図形では作り直しに数十ミリ秒掛かるため（ADR-0089）。
//!
//! # 結果プレビュー（段階 2、ADR-0043）
//!
//! 図形を指す段階では、強調する図形をクリックしたら図面がどう変わるか（TRIM で消える部分、
//! EXTEND で伸びる部分）も求める（`Session::entity_preview`）。相手の一覧のキャッシュ
//! （[`Boundaries`]）もここに持つので、図面を入れ替えたとき（`Hover::sharing` で作り直す）に
//! 索引と一緒に捨てられる。
//!
//! # グリップ（Issue #30、ADR-0045）
//!
//! 待機中は、選択した図形のグリップが図形より先に拾われる（`ClickTarget::Grip`）。これも
//! `click_target` が決めるので、乗せて大きくなったグリップとクリックで掴まれるグリップは一致する。
//! 重なったグリップの束（段階 2）も同じ結果に入っているので、束も一致する。
//! グリップは選択から作るので、結果を使い回す鍵に**選択の版**も入れる（選び直したら、同じ位置でも
//! 計算し直す）。

use cad_core::component::FrameLimit;
use cad_core::geom::{Aabb, Point2};
use cad_core::{Document, Entity, EntityId};

use crate::grips::GripGroup;
use crate::nearby::NearbyIndex;
use crate::selection::{self, Picker};
use crate::session::{ClickTarget, PickStage, Session};
use crate::tools::entity_preview::Boundaries;
use crate::tools::EntityPreview;
use crate::trace::Trace;
use crate::unseen;

/// 空間インデックスで候補を絞って拾う。
///
/// 採点は [`selection::pick_among`] なので、全走査（[`selection::pick_at`]）と同じ結果になる。
#[derive(Debug, Default)]
pub struct PickIndex {
    nearby: NearbyIndex,
}

impl PickIndex {
    /// `pos` の周りで拾われうる候補。
    ///
    /// 拾い半径の 2 倍の正方形で引く。距離の計算の丸めで、境界ぎりぎりの図形を
    /// 落とさないための余裕（候補が少し増えるだけで、結果は `pick_among` が決める）。
    ///
    /// 一緒に、`doc` の枠にする境目も返す。
    fn candidates(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
    ) -> (FrameLimit, Vec<EntityId>) {
        let area = Aabb::new(pos, pos).expanded(tolerance * 2.0);
        let index = self.nearby.of(doc);
        (index.frame_limit().clone(), index.query(area))
    }

    /// 線分 `a`–`b` と交わりうる候補（なぞって指すとき）。
    pub fn along(&mut self, doc: &Document, a: Point2, b: Point2) -> Vec<EntityId> {
        self.nearby.of(doc).query(Aabb::new(a, b))
    }
}

impl Picker for PickIndex {
    fn pick_usable(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        let (limit, candidates) = self.candidates(doc, pos, tolerance);
        selection::pick_among(doc, &limit, candidates, pos, tolerance, usable)
    }

    fn pick_usable_locked(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        let (limit, candidates) = self.candidates(doc, pos, tolerance);
        selection::pick_locked_among(doc, &limit, candidates, pos, tolerance, usable)
    }
}

/// 前フレームの結果を使い回すための鍵。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    revision: u64,
    /// 位置と半径は `to_bits` で比べる（同じ値なら同じ結果、を厳密に）。
    x: u64,
    y: u64,
    tolerance: u64,
    stage: PickStage,
    /// 選択の版。グリップは選択から作るので、選び直したら計算し直す。
    selection: u64,
    /// グリップを掴める状態か（何も実行していない・選択数が上限以下）。
    grips: bool,
    /// Shift が押されているか（押している間はグリップを無視する）。
    shift: bool,
}

/// ホバーの強調の状態。
#[derive(Debug, Default)]
pub struct Hover {
    picker: PickIndex,
    /// 最後に計算した鍵と結果。
    last: Option<(Key, ClickTarget)>,
    /// このフレームで強調するか（カーソルがキャンバスの外・矩形選択中などは偽）。
    shown: bool,
    /// 結果プレビュー（TRIM / EXTEND）の相手の一覧のキャッシュ。
    boundaries: Boundaries,
    /// このフレームの結果プレビュー。
    preview: Option<EntityPreview>,
    /// 乗せている図形を、実行中のコマンドが受け付けない理由。
    refusal: Option<String>,
    /// クリックする前に知らせること。
    note: Option<String>,
    /// 最後に乗せた図形が枠だけの部品なら、その説明。図面の版と図形が鍵（中身の数を数えるので、使い回す）。
    framed: Option<(u64, EntityId, Option<String>)>,
    /// 計算し直した回数（使い回しのテスト用）。
    #[cfg(test)]
    computed: usize,
}

impl Hover {
    /// 空の状態。
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// 空の状態。索引は `nearby` を使う。
    #[must_use]
    pub fn sharing(nearby: NearbyIndex) -> Self {
        Self {
            picker: PickIndex { nearby },
            ..Self::default()
        }
    }

    /// クリックで使う拾い手。ホバーと同じ索引を使う。
    pub fn picker(&mut self) -> &mut PickIndex {
        &mut self.picker
    }

    /// このフレームの強調を決める。
    ///
    /// `at` はクリックと同じカーソル位置（`CadApp::cursor_model`）。強調しない場面
    /// （キャンバスの外、矩形選択のドラッグ中）では `None` を渡す。点や値の入力待ちでは
    /// `click_target` が点を返すので、何も強調されない。
    ///
    /// `shift` はクリックと同じく、Shift が押されているか（押している間はグリップを拾わない）。
    ///
    /// 図面・位置・半径・段階・選択・Shift が前フレームと同じなら計算し直さない。
    pub fn update(
        &mut self,
        session: &Session,
        doc: &Document,
        at: Option<Point2>,
        tolerance: f64,
        shift: bool,
    ) {
        let Some(pos) = at else {
            self.shown = false;
            self.preview = None;
            self.refusal = None;
            self.note = None;
            return;
        };
        self.shown = true;
        let key = Key {
            revision: doc.revision(),
            x: pos.x.to_bits(),
            y: pos.y.to_bits(),
            tolerance: tolerance.to_bits(),
            stage: session.pick_stage(),
            selection: session.selection.revision(),
            grips: session.grips_enabled(doc),
            shift,
        };
        // 点か図形かは、吸い付いている点と実行中のツールの状態でも決まる。
        let is_fresh = self.last.as_ref().is_some_and(|(k, _)| *k == key);
        if !is_fresh || session.takes_shapes() {
            let target = session.click_target(pos, tolerance, shift, doc, &mut self.picker);
            self.last = Some((key, target));
            #[cfg(test)]
            {
                self.computed += 1;
            }
        }
        // 結果プレビューは毎回ツールに聞く。強調する図形が同じでも、実行中のツールが
        // 替わる（TRIM → EXTEND。`Shift` でも）と結果が変わるので、上の鍵では使い回せない。
        // 重いのは相手の一覧の複製で、そちらは `Boundaries` が版番号で使い回す。
        let shown = match &self.last {
            Some((_, target)) => session.entity_preview(target, doc, &mut self.boundaries),
            None => Ok(None),
        };
        (self.preview, self.refusal) = match shown {
            Ok(preview) => (preview, None),
            Err(why) => (None, Some(why)),
        };
        self.note = self
            .last
            .as_ref()
            .and_then(|(_, target)| session.entity_note(target, doc));
        if self.note.is_none() {
            self.note = self.about_frame(doc);
        }
    }

    /// 選ぶために乗せている図形が、枠だけの部品なら、その説明。
    fn about_frame(&mut self, doc: &Document) -> Option<String> {
        let (_, ClickTarget::Select(ids)) = self.last.as_ref()? else {
            return None;
        };
        // グループなら、代表の 1 つだけを見る。
        let id = *ids.first()?;
        let revision = doc.revision();
        let is_known = |(r, i, _): &(u64, EntityId, Option<String>)| (*r, *i) == (revision, id);
        if !self.framed.as_ref().is_some_and(is_known) {
            let index = self.picker.nearby.of(doc);
            let entity = doc.entities().get(id)?;
            let about = unseen::about_frame(doc, entity, index.frame_limit());
            self.framed = Some((revision, id, about));
        }
        self.framed.as_ref()?.2.clone()
    }

    /// なぞっている間の結果プレビューを決める。強調や理由は出さない（[`Self::update`] に `None` を渡した後に呼ぶ）。
    pub fn update_trace(
        &mut self,
        session: &Session,
        doc: &Document,
        trace: &mut Trace,
        shift: bool,
    ) {
        self.preview = trace.preview(session, doc, shift, &mut self.boundaries);
    }

    /// 乗せている図形をクリックする前に知らせること（一部の角だけが丸まる、など）。
    #[must_use]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// 乗せている図形を、実行中のコマンドが受け付けない理由。
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// クリックしたら図面がどう変わるか（TRIM で消える部分・EXTEND で伸びる部分・FILLET の弧）。
    ///
    /// 強調している図形（[`Self::highlighted`]）をクリックした結果か、いまなぞり終えた結果。計算できない
    /// （使えない図形・交点が無い等）・強調しない場面では `None`。
    #[must_use]
    pub fn entity_preview(&self) -> Option<&EntityPreview> {
        self.preview.as_ref()
    }

    /// 相手の一覧のキャッシュ（テスト用）。
    #[cfg(test)]
    pub(crate) fn boundaries(&self) -> &Boundaries {
        &self.boundaries
    }

    /// 乗せているグリップの束（クリックすると掴まれるもの。重なったグリップはまとめて）。
    /// 大きく描き、カーソル横に案内を出す。
    #[must_use]
    pub fn hovered_grip(&self) -> Option<&GripGroup> {
        match (&self.last, self.shown) {
            (Some((_, ClickTarget::Grip(g))), true) => Some(g),
            _ => None,
        }
    }

    /// クリックしたら指すことになる図形と、その位置。
    #[must_use]
    pub fn pointed(&self) -> Option<(EntityId, Point2)> {
        match (&self.last, self.shown) {
            (Some((_, ClickTarget::Entity { id, at })), true) => Some((*id, *at)),
            _ => None,
        }
    }

    /// 強調する図形。
    #[must_use]
    pub fn highlighted(&self) -> &[EntityId] {
        match (&self.last, self.shown) {
            (Some((_, target)), true) => target.highlighted(),
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests;
