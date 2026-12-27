//! 選択とヒットテスト。

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use cad_core::component::{self, DefinitionTable, FrameLimit, ShownPart};
use cad_core::geom::{intersect, Aabb, Hatch, Line, Point2, Polyline};
use cad_core::{Dimension, Document, Entity, EntityId, Geometry, GroupId, Text};

/// 選択中のエンティティ。
///
/// `BTreeMap` なので走査順は `EntityId` 昇順（= 作成順）で決定的。
///
/// `clone` は中身を共有する（`Rc`）ので、1 万図形を選んでいても一瞬で済む。コマンドの途中の
/// 「1 手戻る」が 1 手ごとに写しを取るため（ADR-0052）。中身を変えるときだけ、共有していれば写す。
#[derive(Debug, Default, Clone)]
pub struct Selection {
    /// 値は、選んだ順（[`Self::in_order`]）。
    ids: Rc<BTreeMap<EntityId, u64>>,
    /// 中身が変わるたびに増える版番号（[`Self::revision`]）。
    revision: u64,
}

impl Selection {
    /// 空の選択。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 選択数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// 何も選択されていないか。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// 選択中の図形（値は、選んだ順）。`Selection` は別のスレッドに渡せないので、手分けして描くときに使う。
    #[must_use]
    pub fn ids(&self) -> &BTreeMap<EntityId, u64> {
        &self.ids
    }

    /// 含まれているか。
    #[must_use]
    pub fn contains(&self, id: EntityId) -> bool {
        self.ids.contains_key(&id)
    }

    /// 走査する。
    pub fn iter(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.ids.keys().copied()
    }

    /// `Vec` として取り出す。コマンドへ渡すときに使う。
    #[must_use]
    pub fn to_vec(&self) -> Vec<EntityId> {
        self.ids.keys().copied().collect()
    }

    /// 選んだ順。まとめて選んだものは `EntityId` 昇順。
    #[must_use]
    pub fn in_order(&self) -> Vec<EntityId> {
        let mut ids: Vec<(u64, EntityId)> = self.ids.iter().map(|(id, at)| (*at, *id)).collect();
        ids.sort_unstable();
        ids.into_iter().map(|(_, id)| id).collect()
    }

    /// 中身が実際に変わるたびに増える版番号。
    ///
    /// 選択から作る派生データ（プロパティパネルの要約など）が、数え直すかどうかを
    /// 1 万図形を走査せずに決めるためのキー。同じ図形をもう一度足す・無い図形を外す・
    /// 空の選択を解除する、のように中身が変わらない操作では増えない。
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 追加する。
    pub fn insert(&mut self, id: EntityId) {
        if !self.ids.contains_key(&id) {
            // 版番号は足すたびに増えるので、選んだ順になる。
            Rc::make_mut(&mut self.ids).insert(id, self.revision);
            self.revision += 1;
        }
    }

    /// まとめて追加する。順に [`Self::insert`] したのと同じで、何万個でも速い。
    pub fn extend(&mut self, ids: impl IntoIterator<Item = EntityId>) {
        let new = ids.into_iter().filter(|id| !self.ids.contains_key(id));
        let mut added: Vec<(EntityId, u64)> = new.zip(self.revision..).collect();
        let Some((_, last)) = added.last() else {
            return;
        };
        let revision = last + 1;
        // 同じ図形が 2 度あれば、先のほうを残す。
        added.sort_by_key(|(id, _)| *id);
        added.dedup_by_key(|(id, _)| *id);
        Rc::make_mut(&mut self.ids).append(&mut added.into_iter().collect());
        self.revision = revision;
    }

    /// 取り除く。
    pub fn remove(&mut self, id: EntityId) {
        if self.ids.contains_key(&id) {
            Rc::make_mut(&mut self.ids).remove(&id);
            self.revision += 1;
        }
    }

    /// すべて解除する。
    pub fn clear(&mut self) {
        if !self.ids.is_empty() {
            self.ids = Rc::default();
            self.revision += 1;
        }
    }

    /// 中身を `saved`（前に取った写し）へ戻す。
    ///
    /// 版番号は写しの値へ戻さず、中身が違うときだけ進める。戻すと、間に作った派生データの版番号と
    /// 重なり、古い結果を使い回してしまう。
    pub fn restore(&mut self, saved: &Self) {
        if self.ids != saved.ids {
            self.ids = Rc::clone(&saved.ids);
            self.revision += 1;
        }
    }

    /// 消えたエンティティを選択から外す。
    ///
    /// Undo / Redo で図面が変わった後に呼ぶ。世代が変わった ID もここで落ちる。
    pub fn retain_existing(&mut self, doc: &Document) {
        self.retain(|id| doc.entities().contains(id));
    }

    /// 編集できなくなったエンティティ（削除・ロック・非表示のレイヤ）を選択から外す。
    /// 選ぶときと同じ判定（`is_selectable`）を使う。
    ///
    /// パネルの操作など、実行中のコマンドの外で図面が変わった後に呼ぶ（ADR-0039）。
    pub fn retain_editable(&mut self, doc: &Document) {
        self.retain(|id| is_editable(doc, id));
    }

    /// 見えなくなったエンティティだけを選択から外す。ロックしたレイヤの図形も指せる間（`LAYISO`）に使う。
    pub fn retain_shown(&mut self, doc: &Document) {
        self.retain(|id| doc.entities().get(id).is_some_and(|e| is_shown(doc, e)));
    }

    /// 条件に合うものだけ残す。外れたものがあれば版番号を進める。
    fn retain(&mut self, mut keep: impl FnMut(EntityId) -> bool) {
        let dropped: Vec<EntityId> = self.iter().filter(|id| !keep(*id)).collect();
        if dropped.is_empty() {
            return;
        }
        let ids = Rc::make_mut(&mut self.ids);
        for id in dropped {
            ids.remove(&id);
        }
        self.revision += 1;
    }
}

/// 図形が選ぶ・拾う対象になるか（表示中でロックされていないレイヤにある）。
///
/// コンポーネントのインスタンスは、中身が全部隠れているとき（[`component::is_hidden`]）も対象に
/// ならない。レイヤが非表示の図形と同じ扱い（ADR-0077）。
///
/// クリック（[`pick_among`]）・矩形選択（[`pick_in_rect`]）・グループの展開（[`expand_to_group`]）・
/// 全選択（[`selectable_ids`]）・選択の見直し（[`is_editable`]）が**すべてここを通る**。
/// 判定を 1 つにしておけば、「クリックで拾える図形」と「全選択で選ばれる図形」がずれない。
///
/// インプレース編集（ADR-0033）中かどうかは見ない。編集の外の図形は薄く表示されるが、
/// クリックで拾えるので、全選択にも入る（Issue #34 ユーザー判断 6、ADR-0044）。
fn is_selectable(doc: &Document, entity: &Entity) -> bool {
    let (defs, layers) = (doc.definitions(), doc.layers());
    layers.is_entity_editable(entity) && !component::is_hidden(entity, defs, layers)
}

/// `entity` の見えている図形（[`component::shown_parts`]）。拾う・選ぶ判定は、これだけを相手にする。
fn shown<'a>(
    doc: &Document,
    entity: &'a Entity,
    limit: &FrameLimit,
) -> impl Iterator<Item = ShownPart<'a>> {
    component::shown_parts(entity, doc.definitions(), doc.layers(), limit)
}

/// 図形が見えているか。ロックしているかは問わない。
fn is_shown(doc: &Document, entity: &Entity) -> bool {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let visible = layers.get(entity.layer).is_some_and(|l| l.visible);
    visible && !component::is_hidden(entity, defs, layers)
}

/// エンティティがあり、選べるか（表示中でロックされていない）。
#[must_use]
pub fn is_editable(doc: &Document, id: EntityId) -> bool {
    doc.entities()
        .get(id)
        .is_some_and(|e| is_selectable(doc, e))
}

/// 選べる図形すべて（`EntityId` 昇順）。全選択（`Session::select_all`）が使う。
///
/// 判定はクリック・矩形選択と同じ `is_selectable`。グループは展開しなくてよい
/// （全部を選ぶので、選べる一員はすべて入り、ロック・非表示の一員は入らない。Issue #51 案 A）。
pub fn selectable_ids(doc: &Document) -> impl Iterator<Item = EntityId> + '_ {
    doc.entities()
        .iter()
        .filter(|(_, e)| is_selectable(doc, e))
        .map(|(id, _)| id)
}

/// 窓選択の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    /// 左→右ドラッグ。矩形に **完全に含まれる** ものだけ選ぶ。
    Window,
    /// 右→左ドラッグ。矩形に **少しでも掛かる** ものを選ぶ。
    Crossing,
}

impl WindowMode {
    /// ドラッグの向きから決める。左から右なら窓選択。
    #[must_use]
    pub fn from_drag(from_x: f64, to_x: f64) -> Self {
        if to_x >= from_x {
            Self::Window
        } else {
            Self::Crossing
        }
    }
}

/// クリック位置にあるエンティティを 1 つ拾う（図面の全図形を走査する）。
///
/// `tolerance` はモデル空間での拾い半径（画面上で一定になるよう、
/// 呼び出し側が `Viewport::px_to_model_len` で換算して渡すこと）。
///
/// 採点は [`pick_among`] と同じ。アプリは空間インデックスで候補を絞る
/// `hover::PickIndex` を使い、こちらはテストで結果を突き合わせる基準に使う。
#[cfg(test)]
#[must_use]
pub fn pick_at(doc: &Document, pos: Point2, tolerance: f64) -> Option<EntityId> {
    let ids = doc.entities().ids();
    pick_among(doc, &doc.frame_limit(), ids, pos, tolerance, &|_| true)
}

/// 候補の列から、クリック位置で拾われるエンティティを 1 つ選ぶ。
///
/// - 非表示・ロックされたレイヤの要素、存在しない ID、`usable` でない図形は対象外
/// - 拾い半径 `tolerance` の内側で **最も近いもの**。インスタンスは、見えている中身までの距離
/// - **塗りは、ほかの図形が 1 つも拾えないときだけ**（ADR-0062）
/// - 距離が同じなら **`EntityId` の大きいもの**（後から作られた = 手前に描かれるもの）
///
/// 同じ距離の決め方を候補の並び順に頼らないので、空間インデックスが返す順序
/// （木の形で変わる）でも全走査でも同じ結果になる（ADR-0042）。候補に重複があってもよい。
///
/// `limit` は `doc` の [`Document::frame_limit`]。カーソルが動くたびに呼ぶので、控えたものを渡す。
#[must_use]
pub fn pick_among(
    doc: &Document,
    limit: &FrameLimit,
    candidates: impl IntoIterator<Item = EntityId>,
    pos: Point2,
    tolerance: f64,
    usable: &dyn Fn(&Entity) -> bool,
) -> Option<EntityId> {
    let accepts = |entity: &Entity| is_selectable(doc, entity) && usable(entity);
    nearest(doc, limit, candidates, pos, tolerance, &accepts)
}

/// [`pick_among`] の、ロックしたレイヤの図形だけを拾う版（LAYULK）。見えないものは拾わない。
#[must_use]
pub fn pick_locked_among(
    doc: &Document,
    limit: &FrameLimit,
    candidates: impl IntoIterator<Item = EntityId>,
    pos: Point2,
    tolerance: f64,
    usable: &dyn Fn(&Entity) -> bool,
) -> Option<EntityId> {
    let is_locked = |entity: &Entity| doc.layers().get(entity.layer).is_some_and(|l| l.locked);
    let accepts = |entity: &Entity| is_locked(entity) && is_shown(doc, entity) && usable(entity);
    nearest(doc, limit, candidates, pos, tolerance, &accepts)
}

/// `accepts` な候補のうち、`pos` にいちばん近いもの。
fn nearest(
    doc: &Document,
    limit: &FrameLimit,
    candidates: impl IntoIterator<Item = EntityId>,
    pos: Point2,
    tolerance: f64,
    accepts: &dyn Fn(&Entity) -> bool,
) -> Option<EntityId> {
    let mut best: Option<(EntityId, (bool, f64))> = None;
    for id in candidates {
        let Some(entity) = doc.entities().get(id) else {
            continue;
        };
        if !accepts(entity) {
            continue;
        }
        // 塗りかどうかを先に比べる。塗りの中は距離が 0 なので、距離だけで比べると、
        // 塗りの上の線がどこを指しても選べない。
        let hits = shown(doc, entity, limit).filter_map(|part| {
            let d = part.geom.dist_to(doc.definitions(), pos);
            (d <= tolerance).then_some((matches!(*part.geom, Geometry::Hatch(_)), d))
        });
        let order = |a: &(bool, f64), b: &(bool, f64)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1));
        let Some(hit) = hits.min_by(order) else {
            continue;
        };
        let better =
            best.is_none_or(|(other, theirs)| order(&hit, &theirs).then(other.cmp(&id)).is_lt());
        if better {
            best = Some((id, hit));
        }
    }
    best.map(|(id, _)| id)
}

/// クリック位置で拾われる図形を 1 つ返すもの。
///
/// `Session::click_target` はこれを通して拾う。ホバーの強調とクリックで同じものを
/// 渡すので、強調された図形とクリックで拾われる図形が一致する（ADR-0042）。
pub trait Picker {
    /// `pos` で拾われる図形。採点は [`pick_among`] と同じでなければならない。
    fn pick(&mut self, doc: &Document, pos: Point2, tolerance: f64) -> Option<EntityId> {
        self.pick_usable(doc, pos, tolerance, &|_| true)
    }

    /// `pos` で拾われる、`usable` な図形。
    ///
    /// 壁の線のすぐ上に寸法補助線があるときのように、使えない図形が重なっていても、下のものを指せる。
    fn pick_usable(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId>;

    /// `pos` で拾われる、ロックしたレイヤの図形（[`pick_locked_among`]）。
    fn pick_locked(&mut self, doc: &Document, pos: Point2, tolerance: f64) -> Option<EntityId> {
        self.pick_usable_locked(doc, pos, tolerance, &|_| true)
    }

    /// `pos` で拾われる、ロックしたレイヤの、`usable` な図形。
    fn pick_usable_locked(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId>;
}

/// 図面の全図形を走査して拾う（[`pick_at`]）。テスト用。
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub struct ScanAll;

#[cfg(test)]
impl Picker for ScanAll {
    fn pick_usable(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        let ids = doc.entities().ids();
        pick_among(doc, &doc.frame_limit(), ids, pos, tolerance, usable)
    }

    fn pick_usable_locked(
        &mut self,
        doc: &Document,
        pos: Point2,
        tolerance: f64,
        usable: &dyn Fn(&Entity) -> bool,
    ) -> Option<EntityId> {
        let ids = doc.entities().ids();
        pick_locked_among(doc, &doc.frame_limit(), ids, pos, tolerance, usable)
    }
}

/// `id` と同じグループに属する要素のうち、**編集できるものだけ**を返す。
///
/// グループに属していなければ `id` 自身だけ。
///
/// AutoCAD の既定と同じく、**グループの一員を選ぶと全体が選ばれる**。ただし
/// ロック・非表示のレイヤにある一員は入らない（Issue #51、ADR-0022）。
/// 編集できるかは [`is_editable`] と同じ判定なので、クリック直後の選択と、
/// パネル操作・UNDO / REDO 後の [`Selection::retain_editable`] の結果が一致する。
/// 所属はエンティティ側が持っているので、走査して求める。
///
/// 前提: `id` は `pick_at` / `pick_in_rect` が返した、編集できる図形。
/// 編集できない `id` を渡すと、`id` 自身は結果に含まれない
/// （グループ所属なら他の編集できる一員だけ、所属なしなら空）。
#[must_use]
pub fn expand_to_group(doc: &Document, id: EntityId) -> Vec<EntityId> {
    let Some(group) = doc.entities().get(id).and_then(|e| e.group) else {
        return if is_editable(doc, id) {
            vec![id]
        } else {
            Vec::new()
        };
    };
    members_of(doc, &BTreeSet::from([group]))
}

/// `ids` それぞれを [`expand_to_group`] で広げて、並べたもの。同じグループは 1 度だけ入る。
///
/// 1 つずつ広げると、そのたびに図面を全部たどる。
#[must_use]
pub fn expand_all_to_groups(doc: &Document, ids: &[EntityId]) -> Vec<EntityId> {
    let group_of = |id: &EntityId| doc.entities().get(*id).and_then(|e| e.group);
    let mut members: BTreeMap<GroupId, Vec<EntityId>> = ids
        .iter()
        .filter_map(group_of)
        .map(|group| (group, Vec::new()))
        .collect();
    if !members.is_empty() {
        for (id, entity) in doc.entities().iter() {
            let group = entity.group.and_then(|group| members.get_mut(&group));
            if let Some(group) = group.filter(|_| is_selectable(doc, entity)) {
                group.push(id);
            }
        }
    }
    let mut all = Vec::with_capacity(ids.len());
    for id in ids {
        match group_of(id) {
            Some(group) => all.extend(members.remove(&group).into_iter().flatten()),
            None => all.extend(is_editable(doc, *id).then_some(*id)),
        }
    }
    all
}

/// `selection` に一員がいるグループ。
#[must_use]
pub fn groups_of(doc: &Document, selection: &Selection) -> BTreeSet<GroupId> {
    let entities = selection.iter().filter_map(|id| doc.entities().get(id));
    entities.filter_map(|e| e.group).collect()
}

/// `selection` に、選べる一員が全部入っているグループ。
#[must_use]
pub fn whole_groups_of(doc: &Document, selection: &Selection) -> BTreeSet<GroupId> {
    let mut groups = groups_of(doc, selection);
    if groups.is_empty() {
        return groups;
    }
    for (id, entity) in doc.entities().iter() {
        if let Some(group) = entity.group.filter(|g| groups.contains(g)) {
            if !selection.contains(id) && is_selectable(doc, entity) {
                groups.remove(&group);
            }
        }
    }
    groups
}

/// `selection` のグループのうち、ロックか非表示のレイヤにあって選べない一員の数を言う。消した・切り取った
/// 知らせに続ける（無ければ空）。グループごと消えたと思わせない。
#[must_use]
pub fn kept_note(doc: &Document, selection: &Selection) -> String {
    let groups = groups_of(doc, selection);
    if groups.is_empty() {
        return String::new();
    }
    let is_locked = |e: &Entity| doc.layers().get(e.layer).is_some_and(|l| l.locked);
    let entities = doc.entities().iter().map(|(_, e)| e);
    let members = entities.filter(|e| e.group.is_some_and(|g| groups.contains(&g)));
    let kept = members.filter(|e| !is_selectable(doc, e));
    let (locked, hidden): (Vec<_>, Vec<_>) = kept.partition(|e| is_locked(e));
    let whose = match (locked.is_empty(), hidden.is_empty()) {
        (true, true) => return String::new(),
        (false, true) => "ロックしたレイヤ",
        (true, false) => "隠れているレイヤ",
        (false, false) => "ロックしたレイヤ・隠れているレイヤ",
    };
    format!("。{whose}の {} 個は残しました", locked.len() + hidden.len())
}

/// `groups` の、選べる一員すべて（[`expand_to_group`] と同じ判定）。
#[must_use]
pub fn members_of(doc: &Document, groups: &BTreeSet<GroupId>) -> Vec<EntityId> {
    let members = doc.entities().iter().filter(|(_, e)| {
        let grouped = e.group.is_some_and(|g| groups.contains(&g));
        grouped && is_selectable(doc, e)
    });
    members.map(|(id, _)| id).collect()
}

/// 矩形に掛かるエンティティを集める。インスタンスは、見えている中身だけで決める。
#[must_use]
pub fn pick_in_rect(doc: &Document, rect: Aabb, mode: WindowMode) -> Vec<EntityId> {
    let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
    doc.entities()
        .iter()
        .filter(|(_, e)| is_selectable(doc, e))
        .filter(|(_, e)| match mode {
            WindowMode::Window => component::shown_bbox(e, defs, layers, &limit)
                .is_some_and(|b| rect.contains_aabb(&b)),
            WindowMode::Crossing => {
                shown(doc, e, &limit).any(|part| crosses_rect(&part.geom, rect, defs))
            }
        })
        .map(|(id, _)| id)
        .collect()
}

/// 図形が矩形に掛かるか（交差選択の判定）。
///
/// 境界ボックスの重なりだけで判定すると、円のように bbox に対して隙間の多い図形で
/// 「掛かっていないのに選ばれる」ことが起きる。そこで
///
/// 1. 図形全体が矩形に収まっていれば掛かっている
/// 2. そうでなければ矩形の 4 辺と実際に交点を持つか調べる
///
/// の 2 段で厳密に判定する。インスタンスは、中身へ展開してから渡すこと（[`shown`]）。
#[must_use]
fn crosses_rect(geom: &Geometry, rect: Aabb, defs: &DefinitionTable) -> bool {
    if rect.is_empty() {
        return false;
    }

    // 境界ボックスすら重ならないなら確実に掛かっていない（安価な足切り）。
    if !rect.intersects(&geom.bbox(defs)) {
        return false;
    }

    // 完全に内側なら掛かっている。
    if rect.contains_aabb(&geom.bbox(defs)) {
        return true;
    }

    match geom {
        Geometry::Text(t) => return touches_text(t, rect),
        Geometry::Dimension(d) => return touches_dimension(d, rect),
        Geometry::Hatch(h) => return touches_hatch(h, rect),
        _ => {}
    }
    rect_edges(rect)
        .iter()
        .any(|edge| !intersections(edge, geom).is_empty())
}

/// 矩形に、文字の枠の縁か字の線が入っているか。
///
/// 枠の中の余白だけを囲んだ矩形では選ばない。大きな文字の下にある図形を囲めるように。
fn touches_text(text: &Text, rect: Aabb) -> bool {
    let enters = |a, b| Line::new(a, b).clip_to(rect).is_some();
    let frame = text.frame();
    if (0..4).any(|i| enters(frame[i], frame[(i + 1) % 4])) {
        return true;
    }
    let mut touched = false;
    text.for_each_stroke(&mut Vec::new(), |points| {
        touched |= points.windows(2).any(|w| enters(w[0], w[1]));
    });
    touched
}

/// 矩形に、寸法の線・矢印・文字のどれかが入っているか。寸法線と図形の間の空いた所では選ばない。
fn touches_dimension(dim: &Dimension, rect: Aabb) -> bool {
    let parts = dim.parts();
    let enters = |a, b| Line::new(a, b).clip_to(rect).is_some();
    let touches_fill = |outline: &[Point2]| {
        (0..outline.len()).any(|i| enters(outline[i], outline[(i + 1) % outline.len()]))
    };
    parts.lines.iter().any(|l| enters(l.a, l.b))
        || parts.arcs.iter().any(|a| {
            rect.contains_aabb(&a.bbox())
                || rect_edges(rect)
                    .iter()
                    .any(|edge| !intersect::line_arc(edge, a).is_empty())
        })
        || parts.fills.iter().any(|f| {
            let coarse = 0.1 * dim.style.arrow_size * dim.style.scale;
            touches_fill(&f.outline(coarse))
        })
        || touches_text(&parts.text, rect)
}

/// 矩形に、塗った所が入っているか。穴の中だけを囲んだ矩形では選ばない。
fn touches_hatch(hatch: &Hatch, rect: Aabb) -> bool {
    let edges = rect_edges(rect);
    let crosses = |l: &Polyline| {
        l.points().any(|p| rect.contains(p))
            || edges
                .iter()
                .any(|edge| !intersect::line_polyline(edge, l).is_empty())
    };
    hatch.loops.iter().any(crosses) || hatch.is_inside(rect.min)
}

/// 矩形の 4 辺。
fn rect_edges(rect: Aabb) -> [Line; 4] {
    let (min, max) = (rect.min, rect.max);
    let bl = min;
    let br = Point2::new(max.x, min.y);
    let tr = max;
    let tl = Point2::new(min.x, max.y);
    [
        Line::new(bl, br),
        Line::new(br, tr),
        Line::new(tr, tl),
        Line::new(tl, bl),
    ]
}

/// 線分と図形の交点。
fn intersections(edge: &Line, geom: &Geometry) -> Vec<Point2> {
    match geom {
        Geometry::Line(l) => intersect::line_line(edge, l),
        Geometry::Circle(c) => intersect::line_circle(edge, c),
        Geometry::Arc(a) => intersect::line_arc(edge, a),
        Geometry::Xline(x) => intersect::xline_line(x, edge),
        Geometry::Polyline(p) => intersect::line_polyline(edge, p),
        Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) => {
            unreachable!("crosses_rect が、先に調べる")
        }
        Geometry::Instance(_) => unreachable!("pick_in_rect が、見えている中身へ展開してから渡す"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テスト用の空の定義テーブル。コンポーネントを含まない図形だけを調べるところで使う。
    fn defs() -> DefinitionTable {
        DefinitionTable::new()
    }
    use cad_core::command::AddEntities;
    use cad_core::geom::{Circle, HatchFill, PolyVertex};
    use cad_core::{Entity, LayerId};

    fn doc_with(geoms: Vec<Geometry>) -> Document {
        let mut d = Document::new();
        let entities = geoms
            .into_iter()
            .map(|g| Entity::new(g, LayerId::ZERO))
            .collect();
        d.apply(Box::new(AddEntities::many("TEST", entities)))
            .unwrap();
        d
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Aabb {
        Aabb::new(Point2::new(x0, y0), Point2::new(x1, y1))
    }

    /// まとめて足しても、1 つずつ足したのと、中身も選んだ順も同じになること。
    #[test]
    fn extending_is_the_same_as_inserting_one_by_one() {
        let line = Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0)));
        let doc = doc_with(vec![line; 40]);
        let all: Vec<EntityId> = doc.entities().ids().collect();
        let mut rng = crate::test_util::Lcg::new(3);
        let (mut bulk, mut single) = (Selection::new(), Selection::new());
        for round in 0..6 {
            let some: Vec<EntityId> = (0..20)
                .map(|_| all[usize::try_from(rng.below(40)).expect("40 未満")])
                .collect();
            let before = bulk.revision();
            let is_new = some.iter().any(|id| !bulk.contains(*id));
            bulk.extend(some.iter().copied());
            some.iter().for_each(|id| single.insert(*id));
            assert_eq!(bulk.to_vec(), single.to_vec(), "{round}");
            assert_eq!(bulk.in_order(), single.in_order(), "{round}");
            assert_eq!(bulk.revision() > before, is_new, "{round}");
        }
        let before = bulk.revision();
        bulk.extend(bulk.to_vec());
        assert_eq!(bulk.revision(), before, "増えなければ版も進まない");
    }

    /// まとめて広げても、1 つずつ広げて足していったのと同じ順になること。ロック中の一員は入らない。
    #[test]
    fn expanding_together_is_the_same_as_one_by_one() {
        use cad_core::command::{AddLayer, CreateGroup, SetLayerProperties};
        let mut doc = Document::new();
        let add_layer = AddLayer::new("L1", cad_core::layer::AciColor::WHITE);
        doc.apply(Box::new(add_layer)).unwrap();
        let locked = doc.layers().by_name("L1").unwrap();
        let entities = (0..35).map(|i| {
            let layer = if i % 5 == 0 { locked } else { LayerId::ZERO };
            Entity::new(line(0.0, 0.0, 1.0, 0.0), layer)
        });
        let entities = entities.collect();
        doc.apply(Box::new(AddEntities::many("TEST", entities)))
            .unwrap();
        let ids: Vec<EntityId> = doc.entities().ids().collect();
        for (start, name) in ["a", "b", "c"].into_iter().enumerate() {
            let members = ids.iter().copied().skip(start).step_by(4).collect();
            doc.apply(Box::new(CreateGroup::new("GROUP", name, members)))
                .unwrap();
        }
        let lock = SetLayerProperties::new(locked).locked(true);
        doc.apply(Box::new(lock)).unwrap();

        let mut rng = crate::test_util::Lcg::new(8);
        for _ in 0..20 {
            let hits = ids.iter().copied();
            let hits: Vec<EntityId> = hits.filter(|_| rng.below(6) == 0).collect();
            let (mut together, mut single) = (Selection::new(), Selection::new());
            together.extend(expand_all_to_groups(&doc, &hits));
            for id in hits {
                let whole = expand_to_group(&doc, id);
                whole.into_iter().for_each(|id| single.insert(id));
            }
            assert_eq!(together.in_order(), single.in_order());
        }
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
        Geometry::Line(Line::new(Point2::new(x0, y0), Point2::new(x1, y1)))
    }

    #[test]
    fn window_mode_follows_drag_direction() {
        assert_eq!(WindowMode::from_drag(0.0, 10.0), WindowMode::Window);
        assert_eq!(WindowMode::from_drag(10.0, 0.0), WindowMode::Crossing);
    }

    #[test]
    fn selection_basic_operations() {
        let d = doc_with(vec![line(0.0, 0.0, 1.0, 0.0)]);
        let id = d.entities().ids().next().unwrap();

        let mut s = Selection::new();
        assert!(s.is_empty());
        s.insert(id);
        assert!(s.contains(id) && s.len() == 1);
        s.remove(id);
        assert!(s.is_empty());
    }

    /// 版番号は中身が実際に変わったときだけ増える（プロパティパネルの要約キャッシュのキー）。
    #[test]
    fn revision_advances_only_when_the_contents_change() {
        let mut d = doc_with(vec![line(0.0, 0.0, 1.0, 0.0), line(0.0, 1.0, 1.0, 1.0)]);
        let ids: Vec<_> = d.entities().ids().collect();
        let mut s = Selection::new();
        let r0 = s.revision();

        s.clear();
        s.remove(ids[0]);
        s.retain_existing(&d);
        assert_eq!(s.revision(), r0, "空の選択への操作では増えない");

        s.insert(ids[0]);
        let r1 = s.revision();
        assert!(r1 > r0);
        s.insert(ids[0]);
        assert_eq!(s.revision(), r1, "同じ図形をもう一度足しても増えない");
        s.retain_existing(&d);
        s.retain_editable(&d);
        assert_eq!(s.revision(), r1, "何も外れなければ増えない");

        s.insert(ids[1]);
        let r2 = s.revision();
        assert!(r2 > r1);
        s.remove(ids[1]);
        let r3 = s.revision();
        assert!(r3 > r2);

        d.undo().unwrap(); // 追加を取り消す（2 本とも消える）
        s.retain_existing(&d);
        assert!(s.revision() > r3, "消えた図形が外れたら増える");
        let r4 = s.revision();
        s.insert(ids[0]);
        s.clear();
        assert!(s.revision() > r4 + 1, "解除でも増える");
    }

    /// 写しへ戻しても版番号は巻き戻さない（派生データが古い結果を使い回さない）。
    /// 写しは、取った後に元を変えても変わらない（中身を共有していても）。
    #[test]
    fn restore_brings_the_contents_back_and_advances_the_revision() {
        let d = doc_with(vec![line(0.0, 0.0, 1.0, 0.0), line(0.0, 1.0, 1.0, 1.0)]);
        let ids: Vec<_> = d.entities().ids().collect();
        let mut s = Selection::new();
        s.insert(ids[0]);
        let saved = s.clone();
        let taken = s.revision();
        s.restore(&saved);
        assert_eq!(s.revision(), taken, "同じ中身なら増えない");

        s.insert(ids[1]);
        s.remove(ids[0]);
        assert_eq!(saved.to_vec(), vec![ids[0]], "写しは変わらない");
        let changed = s.revision();
        s.restore(&saved);
        assert_eq!(s.to_vec(), vec![ids[0]]);
        assert!(s.revision() > changed, "戻したことも変更に数える");

        s.clear();
        assert_eq!(saved.len(), 1, "解除しても写しは変わらない");
    }

    /// Undo などで消えた要素が選択に残らないこと。
    #[test]
    fn retain_existing_drops_deleted_entities() {
        let mut d = doc_with(vec![line(0.0, 0.0, 1.0, 0.0)]);
        let id = d.entities().ids().next().unwrap();
        let mut s = Selection::new();
        s.insert(id);

        d.undo().unwrap(); // 追加を取り消す
        s.retain_existing(&d);
        assert!(s.is_empty(), "消えた要素は選択から外れること");
    }

    /// ロック・非表示のレイヤの要素は、選ぶときと同じく選択から外れる（ADR-0039）。
    #[test]
    fn retain_editable_drops_locked_and_hidden_entities() {
        use cad_core::command::SetLayerProperties;
        for lock in [true, false] {
            let mut d = doc_with(vec![line(0.0, 0.0, 1.0, 0.0)]);
            let id = d.entities().ids().next().unwrap();
            let mut s = Selection::new();
            s.insert(id);
            s.retain_editable(&d);
            assert_eq!(s.len(), 1, "編集できるうちは残る");

            let cmd = if lock {
                SetLayerProperties::new(LayerId::ZERO).locked(true)
            } else {
                SetLayerProperties::new(LayerId::ZERO).visible(false)
            };
            d.apply(Box::new(cmd)).unwrap();
            s.retain_editable(&d);
            assert!(s.is_empty(), "ロック {lock}: 外れる");
            assert!(!is_editable(&d, id));
        }
    }

    /// グループの一員のうち、ロック・非表示のレイヤにあるものは展開結果に入らない（Issue #51）。
    #[test]
    fn expand_to_group_skips_locked_and_hidden_members() {
        use cad_core::command::{AddLayer, CreateGroup, SetLayerProperties};
        use cad_core::layer::AciColor;
        for op in [None, Some(true), Some(false)] {
            let mut d = Document::new();
            d.apply(Box::new(AddLayer::new("L1", AciColor::WHITE)))
                .unwrap();
            let l1 = d.layers().by_name("L1").unwrap();
            let ents = vec![
                Entity::new(line(0.0, 0.0, 1.0, 0.0), LayerId::ZERO),
                Entity::new(line(0.0, 1.0, 1.0, 1.0), l1),
            ];
            d.apply(Box::new(AddEntities::many("TEST", ents))).unwrap();
            let ids: Vec<_> = d.entities().ids().collect();
            d.apply(Box::new(CreateGroup::new("GROUP", "g", ids.clone())))
                .unwrap();

            match op {
                None => {}
                Some(lock) => {
                    let cmd = if lock {
                        SetLayerProperties::new(l1).locked(true)
                    } else {
                        SetLayerProperties::new(l1).visible(false)
                    };
                    d.apply(Box::new(cmd)).unwrap();
                }
            }
            let got = expand_to_group(&d, ids[0]);
            if op.is_none() {
                assert_eq!(got.len(), 2, "両方編集できれば両方返る");
                assert!(got.contains(&ids[0]) && got.contains(&ids[1]));
            } else {
                assert_eq!(got, vec![ids[0]], "{op:?}: 編集できない一員は含まれない");
            }
            // retain_editable と同じ結果になる。
            let mut s = Selection::new();
            for id in &ids {
                s.insert(*id);
            }
            s.retain_editable(&d);
            let mut a = got.clone();
            a.sort();
            let mut b = s.to_vec();
            b.sort();
            assert_eq!(a, b, "{op:?}: 後から確かめ直した選択と一致する");
        }
    }

    #[test]
    fn pick_at_finds_entity_within_tolerance() {
        let d = doc_with(vec![line(0.0, 0.0, 10.0, 0.0)]);
        let id = d.entities().ids().next().unwrap();

        assert_eq!(pick_at(&d, Point2::new(5.0, 0.4), 0.5), Some(id));
        assert_eq!(pick_at(&d, Point2::new(5.0, 2.0), 0.5), None);
    }

    /// 重なっている場合は後から作られた（手前の）ものが選ばれること。
    #[test]
    fn pick_at_prefers_topmost_on_tie() {
        let d = doc_with(vec![line(0.0, 0.0, 10.0, 0.0), line(0.0, 0.0, 10.0, 0.0)]);
        let ids: Vec<_> = d.entities().ids().collect();
        assert_eq!(pick_at(&d, Point2::new(5.0, 0.0), 0.5), Some(ids[1]));
    }

    /// より近いものが優先されること。
    #[test]
    fn pick_at_prefers_nearest() {
        let d = doc_with(vec![line(0.0, 0.0, 10.0, 0.0), line(0.0, 1.0, 10.0, 1.0)]);
        let ids: Vec<_> = d.entities().ids().collect();
        assert_eq!(pick_at(&d, Point2::new(5.0, 0.1), 2.0), Some(ids[0]));
        assert_eq!(pick_at(&d, Point2::new(5.0, 0.9), 2.0), Some(ids[1]));
    }

    /// 窓選択は完全に内包されるものだけ、交差選択は掛かるものすべて。
    #[test]
    fn window_requires_containment_crossing_does_not() {
        let d = doc_with(vec![
            line(1.0, 1.0, 2.0, 2.0),     // 内側
            line(1.0, 1.0, 100.0, 1.0),   // またぐ
            line(50.0, 50.0, 60.0, 60.0), // 外側
        ]);
        let ids: Vec<_> = d.entities().ids().collect();
        let r = rect(0.0, 0.0, 10.0, 10.0);

        assert_eq!(pick_in_rect(&d, r, WindowMode::Window), vec![ids[0]]);
        assert_eq!(
            pick_in_rect(&d, r, WindowMode::Crossing),
            vec![ids[0], ids[1]]
        );
    }

    /// 円のように bbox に隙間がある図形で、bbox だけの判定では誤検出すること、
    /// そして実装がそれを避けていることを確認する。
    #[test]
    fn crossing_is_exact_for_circles() {
        let c = Geometry::Circle(Circle::new(Point2::ORIGIN, 10.0));
        // 円の左上の「角」にある小さな矩形。bbox とは重なるが円周とは交わらない。
        let corner = rect(-10.0, 9.5, -9.5, 10.0);
        assert!(
            c.bbox(&defs()).intersects(&corner),
            "前提: bbox は重なっている（この判定だけだと誤検出する）"
        );
        assert!(!crosses_rect(&c, corner, &defs()), "円周には掛かっていない");

        // 円周をまたぐ矩形は掛かっている。
        assert!(crosses_rect(&c, rect(9.0, -1.0, 11.0, 1.0), &defs()));
        // 円を完全に含む矩形も掛かっている。
        assert!(crosses_rect(&c, rect(-20.0, -20.0, 20.0, 20.0), &defs()));
    }

    #[test]
    fn crossing_handles_polyline() {
        let p = Geometry::Polyline(Polyline::rectangle(
            Point2::new(0.0, 0.0),
            Point2::new(10.0, 10.0),
        ));
        // 左辺だけをまたぐ矩形。
        assert!(crosses_rect(&p, rect(-1.0, 4.0, 1.0, 6.0), &defs()));
        // ポリラインの内側だけにある矩形は、辺に触れないので掛かっていない。
        assert!(!crosses_rect(&p, rect(4.0, 4.0, 6.0, 6.0), &defs()));
    }

    /// 円弧の区間は、弦ではなく弧の上で拾える。窓は弧まで入っているか、交差は弧に触れるかで決まる。
    #[test]
    fn picking_a_polyline_follows_its_arcs() {
        // (0, 0) → (10, 0) が下へふくらむ半円、そこから上へ直線。
        let p = Polyline::with_bulges(
            vec![
                PolyVertex::new(Point2::ORIGIN, 1.0),
                PolyVertex::new(Point2::new(10.0, 0.0), 0.0),
                PolyVertex::new(Point2::new(10.0, 8.0), 0.0),
            ],
            false,
        );
        let d = doc_with(vec![Geometry::Polyline(p)]);
        let id = d.entities().ids().next();
        assert_eq!(pick_at(&d, Point2::new(5.0, -5.1), 0.5), id, "弧の底");
        assert_eq!(pick_at(&d, Point2::new(1.0, -2.9), 0.5), id, "弧の途中");
        assert_eq!(pick_at(&d, Point2::new(5.0, 0.0), 0.5), None, "弦の上");

        let window = |r| pick_in_rect(&d, r, WindowMode::Window).len();
        let crossing = |r| pick_in_rect(&d, r, WindowMode::Crossing).len();
        // 頂点は全部入っているが、弧がはみ出す。
        assert_eq!(window(rect(-1.0, -4.0, 11.0, 9.0)), 0);
        assert_eq!(window(rect(-1.0, -5.5, 11.0, 9.0)), 1);
        // 弧だけに掛かる矩形と、弦（線は無い）だけに掛かる矩形。
        assert_eq!(crossing(rect(4.0, -6.0, 6.0, -4.0)), 1);
        assert_eq!(crossing(rect(4.0, -1.0, 6.0, 1.0)), 0);
    }

    /// 塗りは、中のどこを押しても選べる。塗りの上や縁の線は、塗りより遠くても、あとで塗っても先に選べる。
    #[test]
    fn a_fill_is_picked_only_where_nothing_else_is() {
        let ring = |a: f64, b: f64| Polyline::rectangle(Point2::new(a, a), Point2::new(b, b));
        let fill = Hatch::new(vec![ring(0.0, 20.0), ring(12.0, 18.0)], HatchFill::Solid);
        let fill = Geometry::Hatch(fill.expect("塗りになる"));
        let edge = Geometry::Polyline(ring(0.0, 20.0));
        let d = doc_with(vec![line(-5.0, 5.0, 25.0, 5.0), edge, fill]);
        let ids: Vec<_> = d.entities().ids().collect();
        let at = |x, y| pick_at(&d, Point2::new(x, y), 0.5);
        assert_eq!(at(5.0, 9.0), Some(ids[2]), "中");
        assert_eq!(at(5.0, 5.4), Some(ids[0]), "上の線の近く");
        assert_eq!(at(0.3, 9.0), Some(ids[1]), "縁の線の近く");
        assert_eq!(at(15.0, 15.0), None, "穴の中");
        assert_eq!(at(11.0, 15.0), Some(ids[2]), "穴の外");

        let only = |r, mode| pick_in_rect(&d, r, mode).contains(&ids[2]);
        let (window, crossing) = (WindowMode::Window, WindowMode::Crossing);
        assert!(only(rect(-1.0, -1.0, 21.0, 21.0), window));
        assert!(!only(rect(-1.0, -1.0, 19.0, 21.0), window));
        assert!(only(rect(7.0, 7.0, 8.0, 8.0), crossing), "塗った所の中だけ");
        assert!(only(rect(11.0, 13.0, 13.0, 14.0), crossing), "穴の縁");
        assert!(!only(rect(13.0, 13.0, 14.0, 14.0), crossing), "穴の中だけ");
        assert!(!only(rect(21.0, 21.0, 30.0, 30.0), crossing), "外");
    }

    /// 塗りと線の入った部品は、塗りの所では後ろに回り、線の所では線として選ばれる。
    #[test]
    fn a_fill_inside_a_component_gives_way_too() {
        use cad_core::command::{DefineComponent, InsertInstance};
        use cad_core::component::Placement;

        let ring = Polyline::rectangle(Point2::ORIGIN, Point2::new(20.0, 20.0));
        let fill = Hatch::new(vec![ring], HatchFill::Solid).expect("塗りになる");
        let contents = [Geometry::Hatch(fill), line(0.0, 10.0, 20.0, 10.0)];
        let mut d = doc_with(vec![line(0.0, 5.0, 20.0, 5.0)]);
        let contents = contents.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
        let define = DefineComponent::new("COMPONENT", "柱", Point2::ORIGIN, contents);
        d.apply(Box::new(define)).unwrap();
        let def = d.definitions().by_name("柱").unwrap();
        let place =
            InsertInstance::new("INSERT", def, Placement::at(Point2::ORIGIN), LayerId::ZERO);
        d.apply(Box::new(place)).unwrap();
        let ids: Vec<_> = d.entities().ids().collect();
        let at = |y| pick_at(&d, Point2::new(7.0, y), 1.0);
        assert_eq!(at(2.0), Some(ids[1]), "部品の塗り");
        assert_eq!(at(5.4), Some(ids[0]), "部品の塗りの上の線");
        assert_eq!(at(10.4), Some(ids[1]), "部品の線");
    }

    /// インスタンスは、見えている中身だけで選ばれる。隠したレイヤの中身の所では拾わず、窓と交差の
    /// 判定にも入れない。中身が全部隠れたら、どうやっても選べない。
    #[test]
    fn an_instance_is_picked_by_its_shown_contents() {
        use cad_core::command::{AddLayer, DefineComponent, InsertInstance, SetLayerProperties};
        use cad_core::component::Placement;
        use cad_core::layer::AciColor;

        let mut d = Document::new();
        for name in ["壁", "寸法"] {
            d.apply(Box::new(AddLayer::new(name, AciColor::WHITE)))
                .unwrap();
        }
        let layer = |name| d.layers().by_name(name).unwrap();
        let (walls, notes) = (layer("壁"), layer("寸法"));
        // 高さ 0 に「壁」の線、高さ 10 に「寸法」の線。
        let contents = vec![
            Entity::new(line(0.0, 0.0, 10.0, 0.0), walls),
            Entity::new(line(0.0, 10.0, 10.0, 10.0), notes),
        ];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        d.apply(Box::new(define)).unwrap();
        let def = d.definitions().by_name("部品").unwrap();
        let at = Placement::at(Point2::ORIGIN);
        d.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            at,
            LayerId::ZERO,
        )))
        .unwrap();
        let id = d.entities().ids().next().unwrap();

        // 「壁」の線の上、「寸法」の線の上、「壁」の線だけを囲む窓、「寸法」の線だけに掛かる交差、
        // 「寸法」の線だけがすっぽり入る交差、全選択。
        let picked = |d: &Document| {
            let at = |y| pick_at(d, Point2::new(5.0, y), 1.0) == Some(id);
            let by = |r, mode| pick_in_rect(d, r, mode) == [id];
            [
                at(0.0),
                at(10.0),
                by(rect(-1.0, -1.0, 11.0, 1.0), WindowMode::Window),
                by(rect(4.0, 9.0, 6.0, 11.0), WindowMode::Crossing),
                by(rect(-1.0, 9.0, 11.0, 11.0), WindowMode::Crossing),
                selectable_ids(d).eq([id]),
            ]
        };
        let show = |d: &mut Document, layer, on| {
            let props = SetLayerProperties::new(layer).visible(on);
            d.apply(Box::new(props)).unwrap();
        };
        assert_eq!(picked(&d), [true, true, false, true, true, true]);
        show(&mut d, notes, false);
        assert_eq!(picked(&d), [true, false, true, false, false, true]);
        show(&mut d, walls, false);
        assert_eq!(picked(&d), [false; 6], "中身が全部隠れている");
        assert!(!is_editable(&d, id));
        show(&mut d, notes, true);
        assert_eq!(picked(&d), [false, true, false, true, true, true]);
    }

    #[test]
    fn empty_rect_selects_nothing() {
        let d = doc_with(vec![line(0.0, 0.0, 1.0, 1.0)]);
        assert!(pick_in_rect(&d, Aabb::EMPTY, WindowMode::Crossing).is_empty());
        assert!(pick_in_rect(&d, Aabb::EMPTY, WindowMode::Window).is_empty());
    }

    /// ロックされたレイヤの要素は選択できないこと。
    #[test]
    fn locked_layer_entities_are_not_selectable() {
        use cad_core::command::{Command, EditCtx};
        use cad_core::error::Result;

        /// テスト用にレイヤをロックするコマンド。
        #[derive(Debug)]
        struct LockLayer(LayerId);
        impl Command for LockLayer {
            fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
                ctx.layer_mut(self.0)?.locked = true;
                Ok(())
            }
            fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
                ctx.layer_mut(self.0)?.locked = false;
                Ok(())
            }
            fn name(&self) -> &'static str {
                "LOCK"
            }
        }

        let mut d = doc_with(vec![line(0.0, 0.0, 10.0, 0.0)]);
        d.apply(Box::new(LockLayer(LayerId::ZERO))).unwrap();

        assert_eq!(pick_at(&d, Point2::new(5.0, 0.0), 1.0), None);
        assert!(pick_in_rect(&d, rect(-1.0, -1.0, 11.0, 1.0), WindowMode::Crossing).is_empty());
    }
}
