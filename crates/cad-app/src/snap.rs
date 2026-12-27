//! オブジェクトスナップの UI 側。ヒステリシスと空間インデックスの管理。
//!
//! 検出そのものは [`cad_core::snap`] にある。ここが持つのは
//! 「一度吸い付いたら簡単には離さない」という **操作感を決める部分**。
//!
//! # ヒステリシスがなぜ必要か
//!
//! 単一の半径で「近ければ吸着」とすると、カーソルが境界上にあるとき
//! 吸着と解除が毎フレーム入れ替わり、マーカーが激しくちらつく。
//! さらに、狙った点に吸い付いた後に少し手が動いただけで外れるため、
//! 「掴んだ感じ」がまったくしない。
//!
//! そこで取得と解放で別の半径を使う。
//!
//! - 未吸着のとき: カーソルから [`ACQUIRE_RADIUS_PX`] 以内に候補があれば吸着する
//! - 吸着中のとき: **吸着点から** [`RELEASE_RADIUS_PX`] を超えて離れるまで保持する。ただし、別の点が
//!   吸着点よりはっきり近くなったら（[`SWITCH_GAP_RATIO`]）、離すのを待たずに乗り換える
//!
//! 乗り換えに差を求めるのは、2 つの点の真ん中で手ぶれのたびに行ったり来たりしないようにするため
//! （ADR-0055）。新しい点のほぼ真上を指していれば、小さい差で乗り換える（[`POINTED_GAP_RATIO`]）。
//!
//! 最近点だけは掴まない。線の上のどこにでもあるので、カーソルについて線の上を滑る。
//!
//! 種類を 1 つに絞っている間（[`SnapOnce::Only`]）は、そばに点が無くても、カーソルが載っている図形の点に
//! 吸い付く。大きな円の縁を指して中心を取るため。
//!
//! 判定の基準がカーソルではなく **吸着点** である点が肝。カーソル基準だと、
//! 吸着した瞬間に基準が動いてしまい履歴が効かない。

use std::rc::Rc;

use cad_core::geom::Point2;
use cad_core::snap::{
    detect, detect_best, detect_on_shapes, SnapBase, SnapCandidate, SnapKind, SnapModes, SnapQuery,
    SpatialIndex,
};
use cad_core::Document;

use crate::nearby::NearbyIndex;

/// 未吸着から吸着へ移る半径 [px]。
const ACQUIRE_RADIUS_PX: f32 = 10.0;
/// 吸着を解除する半径 [px]。取得半径より必ず大きくする。
pub const RELEASE_RADIUS_PX: f32 = 16.0;
/// 掴んでいる点から別の点へ乗り換えるのに要る、カーソルからの距離の差。取得半径に対する割合で、
/// 画面では 4px。
const SWITCH_GAP_RATIO: f64 = 0.4;
/// 別の点をほぼ真上から指しているときの、乗り換えの決まり。その点までの距離がこれ以内で、差もこれより
/// 大きければ乗り換える。取得半径に対する割合で、画面では 2px。
///
/// [`SWITCH_GAP_RATIO`] だけだと、4px より近くに並ぶ点へは、真上を指しても移れない。真上なら差が小さくても
/// よいのは、狙いがはっきりしているから。差を 0 にはしない。2 つの点の両方に近い所で、手ぶれのたびに
/// 入れ替わる。
const POINTED_GAP_RATIO: f64 = 0.2;

/// 次の 1 点だけの、スナップの絞り込み。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapOnce {
    /// この種類だけに吸い付く。
    Only(SnapKind),
    /// 吸い付かない。
    Off,
}

impl SnapOnce {
    fn modes(self) -> SnapModes {
        match self {
            Self::Only(kind) => SnapModes::only(kind),
            Self::Off => SnapModes::none(),
        }
    }

    /// 図形を指せば、その図形の点に届くか。最近点は、いつもカーソルのそばにある。
    fn reaches_over_shapes(self) -> bool {
        matches!(self, Self::Only(kind) if kind != SnapKind::Nearest)
    }
}

/// 画面に出す、OSNAP の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapStatus {
    /// 吸い付く。
    On,
    /// 全体を切っている（`F3`）。
    Off,
    /// 全体は入っているが、種類が全部オフなので吸い付かない。
    NoKinds,
}

/// スナップの状態。
///
/// 空間インデックスは **`Document` の中ではなくここ（派生キャッシュ）** に持ち、
/// `Document::revision()` をキーに再構築する。こうすることで
///
/// - すべてのコマンドがインデックスの更新を意識しなくてよい
/// - Undo / Redo でも revision が進むので、巻き戻しで自動的に無効化される
#[derive(Debug)]
pub struct SnapState {
    enabled: bool,
    modes: SnapModes,
    nearby: NearbyIndex,
    index: Rc<SpatialIndex>,
    /// `index` を作ったときの図面の版番号。まだ無ければ `None`。
    index_revision: Option<u64>,
    /// 現在吸着している候補。
    held: Option<SnapCandidate>,
    /// 直前の [`Self::update`] の基準点。変わったら、掴んでいる垂線・接点は当てにならない。
    from: Option<SnapBase>,
}

impl Default for SnapState {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapState {
    /// 既定では、最近点のほかの全種類が有効（[`SnapModes::default`]）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            enabled: true,
            modes: SnapModes::default(),
            nearby: NearbyIndex::default(),
            index: Rc::default(),
            index_revision: None,
            held: None,
            from: None,
        }
    }

    /// OSNAP が有効か。
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// ON/OFF を決める（起動時に前の状態へ戻す）。
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.held = None;
    }

    /// `F3` による ON/OFF 切り替え。切り替えたら吸着状態は捨てる。
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        self.held = None;
    }

    /// 有効なスナップ種別。
    #[must_use]
    pub fn modes(&self) -> SnapModes {
        self.modes
    }

    /// いま実際に効いている状態。
    #[must_use]
    pub fn status(&self) -> SnapStatus {
        match (self.enabled, self.modes == SnapModes::none()) {
            (false, _) => SnapStatus::Off,
            (true, true) => SnapStatus::NoKinds,
            (true, false) => SnapStatus::On,
        }
    }

    /// 有効なスナップ種別を決める。
    pub fn set_modes(&mut self, modes: SnapModes) {
        if self.modes != modes {
            self.modes = modes;
            self.held = None;
        }
    }

    /// 現在吸着している候補。
    #[must_use]
    pub fn held(&self) -> Option<SnapCandidate> {
        self.held
    }

    /// 吸着を捨てる（コマンドの確定時など）。
    pub fn release(&mut self) {
        self.held = None;
    }

    /// 図面が丸ごと入れ替わった（NEW / OPEN）。索引と掴んでいた点を捨てる。
    ///
    /// 版番号は同じ図面の中でしか比べられない。入れ替えた図面の版番号が前の図面と
    /// 偶然一致すると、[`Self::refresh_index`] が前の図面の索引を使い回してしまう（Issue #65）。
    /// ON/OFF とスナップ種別の設定は利用者の設定なので残す。
    pub fn document_replaced(&mut self) {
        let Self {
            enabled: _,
            modes: _,
            nearby,
            index,
            index_revision,
            held,
            from,
        } = self;
        nearby.clear();
        *index = Rc::default();
        *index_revision = None;
        *held = None;
        *from = None;
    }

    /// 使っている索引。`hover` と共有する。
    #[must_use]
    pub fn nearby(&self) -> &NearbyIndex {
        &self.nearby
    }

    /// インデックスを必要なら作り直す。
    fn refresh_index(&mut self, doc: &Document) {
        if self.index_revision == Some(doc.revision()) {
            return;
        }
        // 作っている間、前の索引を持ち続けない。
        self.index = Rc::default();
        self.index = self.nearby.of(doc);
        self.index_revision = Some(doc.revision());
        // 図面が変わったら、掴んでいた点はもう当てにならない。
        self.held = None;
    }

    /// カーソル位置に対するスナップ結果を更新して返す。
    ///
    /// - `cursor` … カーソルのモデル座標
    /// - `acquire_radius` / `release_radius` … モデル空間での半径
    ///   （`Viewport::px_to_model_len` で換算して渡すこと）
    /// - `from` … 垂線・接点スナップの基準点（直前に確定した点）
    /// - `once` … 次の 1 点だけの絞り込み。ON/OFF と種別の設定より優先する
    pub fn update(
        &mut self,
        doc: &Document,
        cursor: Point2,
        acquire_radius: f64,
        release_radius: f64,
        from: Option<SnapBase>,
        once: Option<SnapOnce>,
    ) -> Option<SnapCandidate> {
        let modes = match once {
            Some(once) => once.modes(),
            None if self.enabled => self.modes,
            None => SnapModes::none(),
        };
        if modes == SnapModes::none() {
            self.held = None;
            return None;
        }

        self.refresh_index(doc);

        let query = SnapQuery {
            cursor,
            radius: acquire_radius,
            modes,
            from,
        };
        // 絞り込みが変わって吸い付かない種類になったものと、直前の点が変わって場所が変わる種類は離す。
        let moved = std::mem::replace(&mut self.from, from) != from;
        let before = self
            .held
            .filter(|held| modes.is_enabled(held.kind) && !(moved && held.kind.needs_base()));

        self.held = self.point_nearby(doc, &query, release_radius, before);
        if self.held.is_none() && once.is_some_and(SnapOnce::reaches_over_shapes) {
            self.held = self.point_of_pointed_shape(doc, &query, release_radius, before);
        }
        self.held
    }

    /// カーソルのそばの点。`before` は、直前に吸い付いていた点。
    fn point_nearby(
        &self,
        doc: &Document,
        q: &SnapQuery,
        release_radius: f64,
        before: Option<SnapCandidate>,
    ) -> Option<SnapCandidate> {
        // 取得は狭い半径で行う。
        let acquire = || detect_best(doc, &self.index, q);

        // 最近点は線の上のどこにでもあるので、掴み続けずに毎回選び直す（線に沿って滑る）。線から
        // 離れるときだけ、解放半径まで同じ図形に留める。
        if let Some(nearest) = before.filter(|held| held.kind == SnapKind::Nearest) {
            let wide = SnapQuery {
                radius: release_radius,
                modes: SnapModes::only(SnapKind::Nearest),
                ..*q
            };
            return acquire().or_else(|| {
                let mut found = detect(doc, &self.index, &wide).into_iter();
                found.find(|c| c.entity == nearest.entity)
            });
        }

        // 吸着中なら、まず「まだ保持できるか」を吸着点からの距離で判定する。
        let Some(held) = before.filter(|held| held.point.dist(q.cursor) <= release_radius) else {
            return acquire();
        };
        // 掴んでいる点より、`by`（取得半径に対する割合）だけカーソルに近い距離。
        let distance = held.point.dist(q.cursor);
        let closer = |by: f64| distance - q.radius * by;
        if closer(POINTED_GAP_RATIO) <= 0.0 {
            return Some(held);
        }
        let takes_over = |c: &SnapCandidate| {
            // 差がちょうど 2px では移らない。[`detect`] が「ほぼ同じ距離」とみなす幅と同じなので、種類の
            // 優先順位で選んだばかりの点から、カーソルを動かさなくても移ってしまう。
            let is_pointed = c.distance <= q.radius * POINTED_GAP_RATIO
                && c.distance < closer(POINTED_GAP_RATIO);
            is_pointed || c.distance <= closer(SWITCH_GAP_RATIO)
        };
        // 乗り換える先は、図形だけで決まる点。
        let points = SnapQuery {
            modes: q.modes.enabled().filter(|kind| kind.is_point()).collect(),
            ..*q
        };
        // いちばん良いものが届かなくても、ほぼ同じ距離で優先順位の低い点が届くことがある。
        let mut found = detect(doc, &self.index, &points).into_iter();
        found.find(takes_over).or(Some(held))
    }

    /// 種類を 1 つに絞っているとき、カーソルが載っている図形の、その種類の点（どんなに遠くても）。
    ///
    /// 2 つの点から同じくらいの所（線の真ん中で端点を選ぶときなど）と、図形から離れる所で行ったり来たり
    /// しないように、[`Self::point_nearby`] と同じ差と半径で `before` を保つ。
    fn point_of_pointed_shape(
        &self,
        doc: &Document,
        q: &SnapQuery,
        release_radius: f64,
        before: Option<SnapCandidate>,
    ) -> Option<SnapCandidate> {
        let is_same = |c: &SnapCandidate| before.is_some_and(|held| held.point == c.point);
        let found = detect_on_shapes(doc, &self.index, q);
        let Some(best) = found.first() else {
            before?;
            let wide = SnapQuery {
                radius: release_radius,
                ..*q
            };
            let mut found = detect_on_shapes(doc, &self.index, &wide).into_iter();
            return found.find(is_same);
        };
        let limit = best.distance + q.radius * SWITCH_GAP_RATIO;
        let same = found.iter().copied().find(is_same);
        same.filter(|c| c.distance < limit).or(Some(*best))
    }

    /// 画面上の px 半径をモデル空間へ換算して [`Self::update`] を呼ぶ。
    pub fn update_px(
        &mut self,
        doc: &Document,
        cursor: Point2,
        vp: &crate::viewport::Viewport,
        from: Option<SnapBase>,
        once: Option<SnapOnce>,
    ) -> Option<SnapCandidate> {
        let acquire = vp.px_to_model_len(ACQUIRE_RADIUS_PX);
        let release = vp.px_to_model_len(RELEASE_RADIUS_PX);
        self.update(doc, cursor, acquire, release, from, once)
    }

    /// カーソルが図形の線に載っているか。絞った種類の点へ届くときの「指している」と同じ範囲で見る。
    pub fn points_at_shape(
        &mut self,
        doc: &Document,
        cursor: Point2,
        vp: &crate::viewport::Viewport,
    ) -> bool {
        self.refresh_index(doc);
        let query = SnapQuery {
            cursor,
            radius: vp.px_to_model_len(ACQUIRE_RADIUS_PX),
            modes: SnapModes::only(SnapKind::Nearest),
            from: None,
        };
        detect_best(doc, &self.index, &query).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::AddEntities;
    use cad_core::geom::Line;
    use cad_core::{Entity, Geometry, LayerId};

    fn doc_with_line() -> Document {
        let mut d = Document::new();
        d.apply(Box::new(AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(100.0, 0.0))),
                LayerId::ZERO,
            ),
        )))
        .unwrap();
        d
    }

    /// 取得半径は解放半径より小さいこと。逆だとヒステリシスにならない。
    #[test]
    fn acquire_radius_is_smaller_than_release() {
        const { assert!(ACQUIRE_RADIUS_PX < RELEASE_RADIUS_PX) };
    }

    #[test]
    fn disabled_snap_returns_nothing() {
        let doc = doc_with_line();
        let mut s = SnapState::new();
        s.toggle();
        assert!(!s.is_enabled());
        assert!(s
            .update(&doc, Point2::new(0.5, 0.5), 5.0, 8.0, None, None)
            .is_none());
    }

    #[test]
    fn f3_toggles_back_and_forth() {
        let mut s = SnapState::new();
        assert!(s.is_enabled());
        s.toggle();
        assert!(!s.is_enabled());
        s.toggle();
        assert!(s.is_enabled());
    }

    /// 端点の近くで端点に吸着すること。
    #[test]
    fn acquires_endpoint_near_cursor() {
        let doc = doc_with_line();
        let mut s = SnapState::new();
        let got = s
            .update(&doc, Point2::new(1.0, 1.0), 5.0, 8.0, None, None)
            .expect("端点に吸着するはず");
        assert_eq!(got.kind, SnapKind::Endpoint);
        assert!(got.point.eq_tol(Point2::ORIGIN));
    }

    /// **ヒステリシスの本体。** 取得半径の外へ出ても、解放半径の内側なら保持し続けること。
    #[test]
    fn holds_snap_between_acquire_and_release_radius() {
        let doc = doc_with_line();
        let mut s = SnapState::new();

        // 取得半径 5、解放半径 8 で原点の端点を掴む。
        let held = s
            .update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None)
            .unwrap();
        assert!(held.point.eq_tol(Point2::ORIGIN));

        // 取得半径より外だが解放半径の内側 → 保持し続ける。
        let still = s
            .update(&doc, Point2::new(7.0, 0.0), 5.0, 8.0, None, None)
            .expect("解放半径の内側なので保持されるはず");
        assert!(
            still.point.eq_tol(Point2::ORIGIN),
            "同じ点を掴んだままのはず"
        );
    }

    /// 解放半径を超えたら離すこと。
    #[test]
    fn releases_beyond_release_radius() {
        let doc = doc_with_line();
        let mut s = SnapState::new();
        s.update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None)
            .unwrap();

        // 解放半径の外。線上なので「最近点」には吸くが、端点ではなくなる。
        let got = s.update(&doc, Point2::new(50.0, 0.0), 5.0, 8.0, None, None);
        if let Some(c) = got {
            assert!(
                !c.point.eq_tol(Point2::ORIGIN),
                "遠く離れたら端点は離すはず"
            );
        }
    }

    /// 図面が変わったら掴んでいた点を捨て、インデックスを作り直すこと。
    #[test]
    fn document_change_invalidates_held_snap() {
        let mut doc = doc_with_line();
        let mut s = SnapState::new();
        s.update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None)
            .unwrap();
        assert!(s.held().is_some());

        doc.undo().unwrap(); // 線を消す
        let got = s.update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None);
        assert!(got.is_none(), "図形が消えたら吸着も消えるはず");
    }

    /// インデックスは版番号が変わらない限り作り直さないこと。
    #[test]
    fn index_is_reused_while_revision_is_unchanged() {
        let doc = doc_with_line();
        let mut s = SnapState::new();
        s.update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None);
        assert_eq!(s.index_revision, Some(doc.revision()));

        s.update(&doc, Point2::new(2.0, 0.0), 5.0, 8.0, None, None);
        assert_eq!(s.nearby.built(), 1, "版が同じなら再構築しない");
    }

    /// 図面の入れ替えで索引を捨てること。版番号が同じでも新しい図面の点を引く（Issue #65）。
    #[test]
    fn document_replaced_drops_the_index_even_if_the_revision_matches() {
        let old = doc_with_line();
        let mut new = Document::new();
        new.apply(Box::new(AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::new(0.0, 50.0), Point2::new(100.0, 50.0))),
                LayerId::ZERO,
            ),
        )))
        .unwrap();
        assert_eq!(old.revision(), new.revision(), "前提: 版番号が同じ");

        let mut s = SnapState::new();
        s.update(&old, Point2::new(1.0, 0.0), 5.0, 8.0, None, None)
            .unwrap();
        s.document_replaced();

        assert!(s.held().is_none(), "掴んでいた点は捨てる");
        assert!(s.is_enabled(), "ON/OFF は利用者の設定なので残す");
        let got = s
            .update(&new, Point2::new(1.0, 50.0), 5.0, 8.0, None, None)
            .expect("新しい図面の端点に吸い付く");
        assert!(got.point.eq_tol(Point2::new(0.0, 50.0)), "{got:?}");
    }

    #[test]
    fn release_clears_held() {
        let doc = doc_with_line();
        let mut s = SnapState::new();
        s.update(&doc, Point2::new(1.0, 0.0), 5.0, 8.0, None, None);
        assert!(s.held().is_some());
        s.release();
        assert!(s.held().is_none());
    }

    /// 絞り込みは、全体の OFF と種別の設定より優先し、外せば元に戻る。
    #[test]
    fn the_one_time_filter_overrides_the_settings() {
        let doc = doc_with_line();
        let near_end = Point2::new(1.0, 0.0);
        let kinds = |s: &mut SnapState, once| {
            let got = s.update(&doc, near_end, 5.0, 8.0, None, once);
            got.map(|c| c.kind)
        };
        let nearest = Some(SnapOnce::Only(SnapKind::Nearest));
        let mut s = SnapState::new();
        assert_eq!(kinds(&mut s, None), Some(SnapKind::Endpoint));
        // 掴んでいた端点は、絞り込んだらすぐ離す。
        assert_eq!(kinds(&mut s, nearest), Some(SnapKind::Nearest));
        assert_eq!(kinds(&mut s, Some(SnapOnce::Off)), None);
        assert_eq!(kinds(&mut s, None), Some(SnapKind::Endpoint));
        s.toggle();
        assert_eq!(kinds(&mut s, None), None);
        assert_eq!(kinds(&mut s, nearest), Some(SnapKind::Nearest));
        assert_eq!(kinds(&mut s, None), None);
    }

    // ---- 点から点への乗り換え（ADR-0055）。カーソルを少しずつ動かして確かめる --------

    /// 1 画面 px がモデルの `scale` にあたる表示で、`doc` の上を `path`（px）の順に動かす。
    /// それぞれの所で吸い付いている点（px）と種類を返す。
    fn walk(
        s: &mut SnapState,
        doc: &Document,
        scale: f64,
        path: impl IntoIterator<Item = (f64, f64)>,
    ) -> Vec<Option<(f64, f64, SnapKind)>> {
        let step = |(x, y): (f64, f64)| {
            let cursor = Point2::new(x * scale, y * scale);
            let got = s.update(doc, cursor, 10.0 * scale, 16.0 * scale, None, None)?;
            // 倍率の掛け算で出る端数は落とす。
            let px = |v: f64| (v / scale * 1.0e3).round() / 1.0e3;
            Some((px(got.point.x), px(got.point.y), got.kind))
        };
        path.into_iter().map(step).collect()
    }

    /// 端点どうしが `gap` px 離れて並ぶ、短い縦線の列。x = 0, gap, 2*gap, …
    fn comb(gap: f64, count: u32, scale: f64) -> Document {
        let lines = (0..count).map(|i| {
            let x = f64::from(i) * gap * scale;
            let line = Line::new(Point2::new(x, 0.0), Point2::new(x, 500.0 * scale));
            Entity::new(Geometry::Line(line), LayerId::ZERO)
        });
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many("TEST", lines.collect())))
            .unwrap();
        doc
    }

    /// 変わったところだけにする。
    fn changes<T: PartialEq + Copy>(walked: &[T]) -> Vec<T> {
        let mut out = walked.to_vec();
        out.dedup();
        out
    }

    /// 混んだ所を通り過ぎると、隣の点へ 1 つずつ順に移る。離すまで前の点に残ることも、行ったり
    /// 来たりすることも無い。拡大しても、引いて見ても同じ。
    #[test]
    fn walking_through_crowded_points_visits_each_one_once() {
        for scale in [0.01, 1.0, 1.0e4] {
            let doc = comb(12.0, 6, scale);
            let path = (0..=600).map(|i| (f64::from(i) * 0.1, 0.0));
            let seen = walk(&mut SnapState::new(), &doc, scale, path);
            let ends: Vec<_> = changes(&seen)
                .into_iter()
                .map(|got| got.map(|(x, _, kind)| (x, kind)))
                .collect();
            let want: Vec<_> = (0..6)
                .map(|i| Some((f64::from(i) * 12.0, SnapKind::Endpoint)))
                .collect();
            assert_eq!(ends, want, "縮尺 {scale}");
        }
    }

    /// 移るのは、隣の点のほうが 4px 近くなった所。12px 離れた点なら 8px 進んだ所。
    #[test]
    fn the_snap_moves_on_when_the_next_point_is_four_pixels_closer() {
        let doc = comb(12.0, 2, 1.0);
        let mut s = SnapState::new();
        let x_at = |s: &mut SnapState, x| walk(s, &doc, 1.0, [(x, 0.0)])[0].unwrap().0;
        for (x, held) in [(0.0, 0.0), (6.0, 0.0), (7.9, 0.0), (8.1, 12.0)] {
            assert_eq!(x_at(&mut s, x), held, "行き {x}");
        }
        for (x, held) in [(6.0, 12.0), (4.1, 12.0), (3.9, 0.0)] {
            assert_eq!(x_at(&mut s, x), held, "帰り {x}");
        }
    }

    /// 点が 4px より近くに並んでいても、真上を指せばどれにも移れる（縮尺によらない）。
    #[test]
    fn points_closer_than_four_pixels_can_each_be_reached() {
        for scale in [0.01, 1.0, 1.0e4] {
            for gap in [2.5, 3.0, 3.9] {
                let doc = comb(gap, 5, scale);
                let there = (0..5).map(|i| (f64::from(i) * gap, 0.0));
                let path: Vec<_> = there.clone().chain(there.rev()).collect();
                let seen = walk(&mut SnapState::new(), &doc, scale, path.iter().copied());
                for ((x, _), got) in path.iter().zip(seen) {
                    let (got, ..) = got.expect("点の真上");
                    assert!(
                        (got - x).abs() < 0.01,
                        "間隔 {gap}・縮尺 {scale}: {x} で {got}"
                    );
                }
            }
        }
    }

    /// 混んだ所で手が震えても（幅 2px 足らず）、行ったり来たりしない。どこで震えても、移るのは 1 度まで。
    #[test]
    fn a_shaky_hand_never_goes_back_and_forth_between_crowded_points() {
        for gap in [1.0, 2.0, 2.5, 3.0, 3.9, 4.0, 4.1, 5.0, 6.0] {
            let doc = comb(gap, 2, 1.0);
            for from in [0.0, gap] {
                for middle in 0..=80 {
                    let middle = gap * (f64::from(middle) / 40.0 - 0.5);
                    let shake = [-0.99, 0.3, 0.99, -0.4];
                    let shaking = shake.iter().cycle().take(40).map(|by| (middle + by, 0.0));
                    let path = std::iter::once((from, 0.0)).chain(shaking);
                    let moves = changes(&walk(&mut SnapState::new(), &doc, 1.0, path)).len() - 1;
                    assert!(moves <= 1, "間隔 {gap}・{from} から {middle}: {moves} 回");
                }
            }
        }
    }

    /// ほぼ同じ距離なので優先順位で選んだ点から、カーソルを動かさないうちに移らない。
    #[test]
    fn a_point_chosen_by_priority_stays_while_the_cursor_rests() {
        // 線の端 (0,0) と、別の 2 本の交点 (3,0)。
        let doc = doc_of([
            line((0.0, 0.0), (0.0, 400.0)),
            line((3.0, -300.0), (3.0, 300.0)),
            line((-300.0, -300.0), (306.0, 300.0)),
        ]);
        for x in (0..=60).map(|i| f64::from(i) * 0.05) {
            let mut s = SnapState::new();
            let still = walk(&mut s, &doc, 1.0, std::iter::repeat_n((x, 0.0), 5));
            assert_eq!(changes(&still).len(), 1, "x = {x}: {still:?}");
        }
    }

    /// 2 つの点の真ん中で手が震えても、最初に掴んだほうのまま。
    #[test]
    fn a_shaky_hand_between_two_points_keeps_the_first() {
        let doc = comb(12.0, 2, 1.0);
        for from in [0.0, 12.0] {
            let shaking = (0..100).map(|i| (6.0 + f64::from(i % 4) - 1.5, f64::from(i % 3)));
            let path = std::iter::once((from, 0.0)).chain(shaking);
            let seen = walk(&mut SnapState::new(), &doc, 1.0, path);
            assert_eq!(changes(&seen), [Some((from, 0.0, SnapKind::Endpoint))]);
        }
        // 何も掴まずに、ちょうど真ん中へ来たとき。どちらかに決まり、そのまま変わらない。
        let mut s = SnapState::new();
        let still = walk(&mut s, &doc, 1.0, std::iter::repeat_n((6.0, 0.0), 20));
        assert_eq!(changes(&still).len(), 1);
    }

    /// 端点と中点・中心が混んでいても、狙った点へ寄せれば必ずそれに吸い付く（Issue #117 の報告）。
    #[test]
    fn every_kind_of_point_can_be_reached_in_a_crowd() {
        // 20px の線。端点・中点が 10px おきに並ぶ。
        let mut doc = Document::new();
        let line = Line::new(Point2::ORIGIN, Point2::new(20.0, 0.0));
        let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("LINE", line))).unwrap();
        let path = (-200..=400).map(|i| (f64::from(i) * 0.1, 1.0));
        let seen = walk(&mut SnapState::new(), &doc, 1.0, path);
        assert_eq!(
            changes(&seen),
            [
                None,
                Some((0.0, 0.0, SnapKind::Endpoint)),
                Some((10.0, 0.0, SnapKind::Midpoint)),
                Some((20.0, 0.0, SnapKind::Endpoint)),
                None,
            ]
        );
    }

    /// 最近点を掴んでいる間に点が取得半径へ入ったら、差が無くてもすぐ移る。
    #[test]
    fn a_point_takes_over_from_the_nearest_point_at_once() {
        let mut doc = Document::new();
        let line = Line::new(Point2::ORIGIN, Point2::new(200.0, 0.0));
        let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("LINE", line))).unwrap();
        let mut s = SnapState::new();
        s.set_modes(SnapModes::all());
        let seen = walk(&mut s, &doc, 1.0, [(14.0, 0.0), (10.5, 0.0), (9.5, 0.0)]);
        assert_eq!(
            seen,
            [
                Some((14.0, 0.0, SnapKind::Nearest)),
                Some((10.5, 0.0, SnapKind::Nearest)),
                Some((0.0, 0.0, SnapKind::Endpoint)),
            ]
        );
    }

    fn doc_of(shapes: impl IntoIterator<Item = Geometry>) -> Document {
        let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
            .unwrap();
        doc
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> Geometry {
        Geometry::Line(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1)))
    }

    /// 線の上の点を求めるときに出る端数を落とす。
    fn rounded(p: Point2) -> Point2 {
        let round = |v: f64| (v * 1.0e6).round() / 1.0e6;
        Point2::new(round(p.x), round(p.y))
    }

    /// 最近点は、カーソルについて線の上を滑る。線から離れるときは解放半径まで留まり、境目の手ぶれで
    /// ついたり消えたりしない。
    #[test]
    fn the_nearest_point_slides_along_the_line() {
        let doc = doc_of([line((-500.0, 0.0), (500.0, 0.0))]);
        let nearest = Some(SnapOnce::Only(SnapKind::Nearest));
        let mut s = SnapState::new();
        let mut at = |x: f64, y: f64| {
            let got = s.update(&doc, Point2::new(x, y), 10.0, 16.0, None, nearest);
            got.map(|c| rounded(c.point))
        };
        assert_eq!(at(100.0, 12.0), None, "まだ取得半径の外");
        for step in 0..100 {
            let x = 100.0 + f64::from(step) * 0.5;
            assert_eq!(at(x, f64::from(step % 9)), Some(Point2::new(x, 0.0)));
        }
        for y in [9.0, 11.0, 9.5, 10.5, 15.0] {
            assert_eq!(
                at(200.0, y),
                Some(Point2::new(200.0, 0.0)),
                "離れる途中 {y}"
            );
        }
        assert_eq!(at(200.0, 17.0), None);
        assert_eq!(at(200.0, 11.0), None, "離した後は、取得半径まで戻る");
    }

    /// 最近点から、垂線の足へもすぐ移る。
    #[test]
    fn a_perpendicular_foot_takes_over_from_the_nearest_point() {
        let doc = doc_of([line((-500.0, 0.0), (500.0, 0.0))]);
        let mut s = SnapState::new();
        s.set_modes(SnapModes::all());
        let from = Some(Point2::new(100.0, 80.0).into());
        let mut kind_at = |x| {
            let got = s.update(&doc, Point2::new(x, 1.0), 10.0, 16.0, from, None);
            got.unwrap().kind
        };
        assert_eq!(kind_at(120.0), SnapKind::Nearest);
        assert_eq!(kind_at(109.0), SnapKind::Perpendicular);
    }

    /// 直前の点が変わったら、前の点から下ろした垂線の足を離す。
    #[test]
    fn a_perpendicular_foot_is_dropped_when_its_base_moves() {
        let doc = doc_of([line((-500.0, 0.0), (500.0, 0.0))]);
        let mut s = SnapState::new();
        let mut foot = |base_x| {
            let from = Some(Point2::new(base_x, 80.0).into());
            s.update(&doc, Point2::new(100.0, 1.0), 10.0, 16.0, from, None)
                .map(|c| rounded(c.point).x)
        };
        assert_eq!(foot(103.0), Some(103.0));
        assert_eq!(foot(98.0), Some(98.0));
        assert_eq!(foot(300.0), None);
    }

    /// 種類を絞っている間は、図形を指せばその点に届く。そばに点があれば、そちらが先。
    /// 絞っていないときは届かない。
    #[test]
    fn a_filtered_kind_reaches_over_the_pointed_shape() {
        use cad_core::geom::Circle;

        let circle = |x, y, r| Geometry::Circle(Circle::new(Point2::new(x, y), r));
        // 大きな円の縁 (300,0) のそばに、小さな円の中心がある。
        let doc = doc_of([circle(0.0, 0.0, 300.0), circle(308.0, 0.0, 30.0)]);
        let center = Some(SnapOnce::Only(SnapKind::Center));
        let at = |once, x, y| {
            let got = SnapState::new().update(&doc, Point2::new(x, y), 10.0, 16.0, None, once);
            got.map(|c| c.point)
        };
        assert_eq!(at(center, 0.0, 295.0), Some(Point2::ORIGIN));
        assert_eq!(at(None, 210.0, 210.0), None, "絞っていない");
        assert_eq!(at(center, 301.0, 0.0), Some(Point2::new(308.0, 0.0)));
        assert_eq!(at(center, 100.0, 100.0), None, "何も指していない");
    }

    /// 遠い点に届いている間も、真ん中と図形の境目で行ったり来たりしない。
    #[test]
    fn a_far_point_is_held_against_a_shaky_hand() {
        let doc = doc_of([line((0.0, 0.0), (1000.0, 0.0))]);
        let end = Some(SnapOnce::Only(SnapKind::Endpoint));
        let mut s = SnapState::new();
        let mut at = |x, y| {
            let got = s.update(&doc, Point2::new(x, y), 10.0, 16.0, None, end);
            got.map(|c| c.point.x)
        };
        assert_eq!(at(490.0, 0.0), Some(0.0));
        for i in 0..20 {
            let shake = f64::from(i % 3) - 1.0;
            assert_eq!(at(500.0 + shake, 10.0 + shake), Some(0.0), "手ぶれ {i}");
        }
        assert_eq!(at(510.0, 0.0), Some(1000.0), "はっきり近い側へ");
        assert_eq!(at(510.0, 15.0), Some(1000.0));
        assert_eq!(at(510.0, 17.0), None, "図形から離れた");
        assert_eq!(at(510.0, 12.0), None);
    }

    /// いちばん良い候補が「4px 以上近い」に届かなくても、届く点があればそちらへ乗り換える。
    #[test]
    fn a_lower_ranked_point_that_is_clearly_closer_takes_over() {
        // 掴む端点 (0,0) からカーソルまで 11。交点 (17,0) は 6、端点 (18.5,0) は 7.5 で、差が 2 割
        // 以内なので端点が先に並ぶが、4px 以上近いのは交点だけ。
        let doc = doc_of([
            line((0.0, 0.0), (0.0, -300.0)),
            line((18.5, 0.0), (-600.0, 0.0)),
            line((17.0, -300.0), (17.0, 400.0)),
        ]);
        let seen = walk(&mut SnapState::new(), &doc, 1.0, [(0.0, 0.0), (11.0, 0.0)]);
        assert_eq!(seen[0], Some((0.0, 0.0, SnapKind::Endpoint)));
        assert_eq!(seen[1], Some((17.0, 0.0, SnapKind::Intersection)));
    }

    /// 1 万図形で、カーソルを少しずつ動かしたときの 1 回あたりの時間。
    fn walk_time(radius: f64, iterations: u32, once: Option<SnapOnce>) -> std::time::Duration {
        use crate::test_util::{average_time, Lcg};
        use cad_core::geom::{Arc, Circle, Polyline};

        let mut rng = Lcg::new(2024);
        let shapes = (0..10_000_u32).map(|i| {
            let at = Point2::new(rng.next_f64(-1e5, 1e5), rng.next_f64(-1e5, 1e5));
            let to = Point2::new(at.x + 10.0, at.y + 10.0);
            let geom = match i % 4 {
                0 => Geometry::Line(Line::new(at, to)),
                1 => Geometry::Circle(Circle::new(at, 5.0)),
                2 => Geometry::Arc(Arc::new(at, 5.0, 0.0, 3.0)),
                _ => Geometry::Polyline(Polyline::rectangle(at, to)),
            };
            Entity::new(geom, LayerId::ZERO)
        });
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many("TEST", shapes.collect())))
            .unwrap();
        let mut s = SnapState::new();
        // 索引を作る時間は測らない。
        s.update(&doc, Point2::ORIGIN, radius, radius * 1.6, None, None);
        let mut x = 0.0;
        average_time(iterations, || {
            x += radius * 0.1;
            let from = Some(Point2::new(x - 20.0 * radius, 0.0).into());
            s.update(&doc, Point2::new(x, x), radius, radius * 1.6, from, once);
        })
    }

    /// 1 万図形で、カーソルを動かすたびの検出が 1 フレームに収まる。点から点へ乗り換えるため、
    /// 掴んでいる間も調べている。
    ///
    /// 最後は、図面全体が拾い半径に入るほど引いた所。交点の組を総当たりすると、デバッグビルドで
    /// 1 回に 10 秒かかる。
    #[test]
    fn walking_over_ten_thousand_shapes_stays_fast() {
        use std::time::Duration;

        let frame = Duration::from_millis(16);
        let crossing = Some(SnapOnce::Only(SnapKind::Intersection));
        for (radius, iterations, once, limit) in [
            (50.0, 20_000, None, frame),
            (1.0e4, 100, None, frame),
            (1.0e5, 10, None, Duration::from_millis(500)),
            // 指した図形の交点は、広い範囲で探す。
            (50.0, 20_000, crossing, frame),
            (1.0e5, 10, crossing, Duration::from_millis(500)),
        ] {
            let took = walk_time(radius, iterations, once);
            println!("取得半径 {radius}・{once:?}: 1 回 {took:?}");
            assert!(took < limit, "取得半径 {radius}・{once:?}: 1 回 {took:?}");
        }
    }
}
