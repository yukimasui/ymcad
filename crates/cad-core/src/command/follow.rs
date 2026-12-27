//! 図形を動かしたとき、その図形を測っている寸法も一緒に動かす。
//!
//! 寸法と図形の結び付きは持たない（保存形式を増やさず、よそから来た寸法でも効くように）。測る点が
//! **動く前の図形の点とぴったり重なっていた**ら、その図形を測っているとみなす（ADR-0069）。

mod entrance;
mod joint;
#[cfg(test)]
mod joint_tests;
#[cfg(test)]
mod parts_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub use entrance::{Returned, Since};

use entrance::Entrance;
use joint::{Corner, Joint, Spots};

use super::{Command, EditCtx};
use crate::component::{
    referenced_definitions, resolve_within, DefinitionId, DefinitionTable, FrameLimit,
};
use crate::dimension::{DimShape, Dimension};
use crate::document::Document;
use crate::entity::{EntityId, EntityStore, Geometry};
use crate::error::Result;
use crate::geom::tolerance::{eq_angle, eq_len, len_tolerance};
use crate::geom::{Line, Point2, Segment, Vec2};
use crate::layer::LayerTable;

/// 中のコマンドで形が変わる図形（[`Command::reshapes`]）を測っている寸法を、同じ 1 操作で動かす。
///
/// 中のコマンドの対象に入っている寸法は、そちらが動かすので触らない。ロックしたレイヤの寸法も動かさない。
#[derive(Debug)]
pub struct FollowDimensions {
    inner: Box<dyn Command>,
    /// 動かした寸法の、動かす前の形。
    originals: Vec<(EntityId, Geometry)>,
    left: Arc<AtomicUsize>,
}

impl FollowDimensions {
    /// `inner` に、寸法が付いてくる動きを足す。
    #[must_use]
    pub fn new(inner: Box<dyn Command>) -> Self {
        Self {
            inner,
            originals: Vec::new(),
            left: Arc::default(),
        }
    }

    /// 行き先が決まらず動かせなかった寸法の数が、実行した後に入る所。
    #[must_use]
    pub fn left(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.left)
    }

    /// 付いていった寸法を図面に入れ、付いていけなかった数を足す。
    fn put(&mut self, ctx: &mut EditCtx<'_>, (moved, left): (Vec<(EntityId, Dimension)>, usize)) {
        self.left.fetch_add(left, Ordering::Relaxed);
        for (id, new) in moved {
            if let Ok(entity) = ctx.entity_mut(id) {
                let new = Geometry::Dimension(Box::new(new));
                let old = std::mem::replace(&mut entity.geom, new);
                self.originals.push((id, old));
            }
        }
    }
}

impl Command for FollowDimensions {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.originals.clear();
        self.left.store(0, Ordering::Relaxed);
        let tables = (ctx.entities(), ctx.definitions());
        let reshaped = Reshaped::by(self.inner.as_ref(), tables.0, tables.1);
        let before = Following::before(reshaped, tables, ctx.layers());
        let entrance = Entrance::new(self.inner.as_ref(), tables, ctx.layers());
        self.inner.execute(ctx)?;
        if let Some(before) = before {
            let compared: BTreeMap<EntityId, Geometry> =
                self.inner.compared().into_iter().collect();
            let now = |id| ctx.entities().get(id).map(|e| &e.geom);
            let get = |id| compared.get(&id).or_else(|| now(id));
            let after = before.after((ctx.entities(), ctx.definitions()), &get);
            self.put(ctx, after);
        }
        if let Some((entrance, returned)) = entrance.zip(self.inner.returns()) {
            let tables = (ctx.entities(), ctx.definitions());
            let after = entrance.after(returned.since, tables, ctx.layers());
            self.put(ctx, after);
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        for (id, geom) in self.originals.drain(..).rev() {
            ctx.entity_mut(id)?.geom = geom;
        }
        self.inner.undo(ctx)
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn reshapes(&self) -> Vec<EntityId> {
        self.inner.reshapes()
    }

    fn compared(&self) -> Vec<(EntityId, Geometry)> {
        self.inner.compared()
    }

    fn turns(&self) -> Vec<EntityId> {
        self.inner.turns()
    }

    fn redefines(&self) -> Vec<Redefined> {
        self.inner.redefines()
    }

    fn returns(&self) -> Option<Returned<'_>> {
        self.inner.returns()
    }
}

/// 中身や既定の値を変える定義（[`Command::redefines`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redefined {
    /// 変える定義。
    pub definition: DefinitionId,
    /// 中身の図形の並びが変わらないか。変わるなら、どの点がどこへ動いたかは追えない。
    pub keeps_parts: bool,
}

/// コマンドがその場で形を変える図形。
#[derive(Debug, Default)]
struct Reshaped {
    targets: BTreeSet<EntityId>,
    /// `targets` のうち、中身の並びが変わる配置。
    rebuilt: BTreeSet<EntityId>,
}

impl Reshaped {
    fn by(cmd: &dyn Command, entities: &EntityStore, defs: &DefinitionTable) -> Self {
        let mut reshaped = Self {
            targets: cmd.reshapes().into_iter().collect(),
            rebuilt: BTreeSet::new(),
        };
        for change in cmd.redefines() {
            let users = users_of(change.definition, defs);
            let placed = entities.iter().filter(
                |(_, e)| matches!(&e.geom, Geometry::Instance(i) if users.contains(&i.definition)),
            );
            for (id, _) in placed {
                reshaped.targets.insert(id);
                if !change.keeps_parts {
                    reshaped.rebuilt.insert(id);
                }
            }
        }
        reshaped
    }
}

/// `changed` と、それを（入れ子の奥でも）中に置いている定義。
fn users_of(changed: DefinitionId, defs: &DefinitionTable) -> BTreeSet<DefinitionId> {
    let mut users = BTreeSet::from([changed]);
    loop {
        let uses = |def| {
            referenced_definitions(def)
                .iter()
                .any(|d| users.contains(d))
        };
        let more = defs
            .iter()
            .filter(|(id, def)| !users.contains(id) && uses(def));
        let more: Vec<DefinitionId> = more.map(|(id, _)| id).collect();
        if more.is_empty() {
            return users;
        }
        users.extend(more);
    }
}

/// 図面の表。
type Tables<'a> = (&'a EntityStore, &'a DefinitionTable);

/// 配置の中身を求めるのに要るもの。
///
/// `limit` は、変える前と後で同じものを使う。変えたせいで枠になる（枠でなくなる）部品があっても、枠と中身を
/// 取り違えて、寸法を動かさない。
#[derive(Clone, Copy)]
struct Parts<'a> {
    defs: &'a DefinitionTable,
    limit: &'a FrameLimit,
}

impl<'a> Parts<'a> {
    fn new(defs: &'a DefinitionTable, limit: &'a FrameLimit) -> Self {
        Self { defs, limit }
    }
}

fn limit_of((entities, defs): Tables<'_>, layers: &LayerTable) -> FrameLimit {
    FrameLimit::of(entities.iter().map(|(_, e)| e), defs, layers)
}

/// 図形を変える前の控え。
struct Following {
    reshaped: Reshaped,
    dims: Vec<(EntityId, Dimension)>,
    joints: Vec<Joint<EntityId>>,
    /// 角ごとの 2 本の辺。
    lines: Vec<[Option<Line>; 2]>,
    /// 形の変わる図形と、角を通してつながっている辺。
    targets: BTreeSet<EntityId>,
    marks: Vec<Marks>,
    limit: FrameLimit,
}

impl Following {
    /// 付いてくるかもしれない寸法が無ければ `None`。
    fn before(reshaped: Reshaped, tables: Tables<'_>, layers: &LayerTable) -> Option<Self> {
        if reshaped.targets.is_empty() {
            return None;
        }
        let dims = other_dimensions(tables.0, layers, &reshaped.targets);
        if dims.is_empty() {
            return None;
        }
        let joints = Joint::measured(tables.0, &dims);
        let targets = joint::with_lines(&reshaped.targets, &joints);
        let get = |id| tables.0.get(id).map(|e| &e.geom);
        let limit = limit_of(tables, layers);
        let parts = Parts::new(tables.1, &limit);
        Some(Self {
            lines: joints.iter().map(|j| j.lines(&get)).collect(),
            marks: marks_near(&dims, &targets, &get, parts),
            limit,
            reshaped,
            dims,
            joints,
            targets,
        })
    }

    /// 付いていった寸法と、行き先が決まらない寸法の数。`get` は、変えた後の形。
    fn after<'a>(
        self,
        tables: Tables<'_>,
        get: &impl Fn(EntityId) -> Option<&'a Geometry>,
    ) -> (Vec<(EntityId, Dimension)>, usize) {
        let tables = (tables.0, Parts::new(tables.1, &self.limit));
        // 控えなかった図形（[`marks_near`]）は、変えた後の形も見ない。
        let now = |(id, old): (&EntityId, &Marks)| {
            if old.points.is_empty() {
                return Marks::default();
            }
            marks_of(*id, get, tables.1)
        };
        let after: Vec<Marks> = self.targets.iter().zip(&self.marks).map(now).collect();
        let rebuilt = &self.reshaped.rebuilt;
        let pairs = self.targets.iter().zip(self.marks.iter().zip(&after));
        let mut changes: Vec<Change> = pairs
            .map(|(id, (old, new))| Change::between(old, new, !rebuilt.contains(id)))
            .collect();
        let joints = self.joints.iter().zip(self.lines);
        let corners = joints.map(|(joint, old)| (joint, joint.after(get, old)));
        joint::add_all(corners, &mut changes, &self.targets);
        let (moves, plans) = plans(self.dims, &self.joints, &changes, &self.targets, tables);
        let (mut followed, mut left) = (Vec::new(), 0);
        for plan in plans {
            // 測る点が 1 つに重なるなど、寸法にならない動きには付いていかない。
            match plan.followed(&moves) {
                Follow::Stays => {}
                Follow::Goes(new) if new == plan.dim => {}
                Follow::Goes(new) if new.validate().is_ok() => followed.push((plan.id, new)),
                Follow::Goes(_) | Follow::Lost => left += 1,
            }
        }
        (followed, left)
    }
}

fn marks_of<'a>(
    id: EntityId,
    get: &impl Fn(EntityId) -> Option<&'a Geometry>,
    defs: Parts<'_>,
) -> Marks {
    get(id).map_or_else(Marks::default, |g| Marks::of(g, defs))
}

/// `ids` の図形の、測れる点と円。どの寸法も測っていない配置は、空にする。
///
/// 中身の多い部品を何十個も動かすときに、全部の中身を持つと、動かす前と後の 2 組でメモリが何 GB にもなる。
fn marks_near<'a>(
    dims: &[(EntityId, Dimension)],
    ids: &BTreeSet<EntityId>,
    get: &impl Fn(EntityId) -> Option<&'a Geometry>,
    defs: Parts<'_>,
) -> Vec<Marks> {
    let measured = dims.iter().flat_map(|(_, d)| d.shape.measured_points());
    let mut measured: Vec<Point2> = measured.collect();
    measured.sort_by(|a, b| a.x.total_cmp(&b.x));
    let is_measured = |p: Point2| near(&measured, p, |q| *q).iter().any(|q| q.eq_tol(p));
    let of = |id: &EntityId| {
        let marks = marks_of(*id, get, defs);
        let is_part = matches!(get(*id), Some(Geometry::Instance(_)));
        if is_part && !marks.still_points().any(is_measured) {
            return Marks::default();
        }
        marks
    };
    ids.iter().map(of).collect()
}

fn plans(
    dims: Vec<(EntityId, Dimension)>,
    joints: &[Joint<EntityId>],
    changes: &[Change],
    targets: &BTreeSet<EntityId>,
    tables: (&EntityStore, Parts<'_>),
) -> (Moves, Vec<Plan>) {
    let moves = Moves::new(changes);
    let dims = dims.into_iter();
    let mut plans: Vec<Plan> = dims
        .filter_map(|(id, dim)| Plan::new(id, dim, &moves))
        .collect();
    mark_kept(&mut plans, tables, targets, (changes, joints));
    (moves, plans)
}

/// 図形を `changed` の形にしたら、付いてくる寸法がどうなるか。図面は変えない。
#[must_use]
pub fn dimensions_after(doc: &Document, changed: &[(EntityId, Geometry)]) -> Vec<Dimension> {
    let changed: BTreeMap<EntityId, &Geometry> = changed.iter().map(|(id, g)| (*id, g)).collect();
    let reshaped = Reshaped {
        targets: changed.keys().copied().collect(),
        rebuilt: BTreeSet::new(),
    };
    let tables = (doc.entities(), doc.definitions());
    let Some(before) = Following::before(reshaped, tables, doc.layers()) else {
        return Vec::new();
    };
    let get = |id| {
        let now = || doc.entities().get(id).map(|e| &e.geom);
        changed.get(&id).copied().or_else(now)
    };
    let (followed, _) = before.after(tables, &get);
    followed.into_iter().map(|(_, d)| d).collect()
}

/// `cmd` がその場で形を変える図形。定義の変更で形が変わる配置も、寸法を合わせるために図面へ戻す配置も入る。
#[must_use]
pub fn reshaped_by(doc: &Document, cmd: &dyn Command) -> Vec<EntityId> {
    let reshaped = Reshaped::by(cmd, doc.entities(), doc.definitions());
    let returned = cmd.returns().map(|r| r.id);
    reshaped.targets.into_iter().chain(returned).collect()
}

/// `targets` に入っていない、動かしてよい寸法。
fn other_dimensions(
    entities: &EntityStore,
    layers: &LayerTable,
    targets: &BTreeSet<EntityId>,
) -> Vec<(EntityId, Dimension)> {
    let is_locked = |layer| layers.get(layer).is_some_and(|l| l.locked);
    entities
        .iter()
        .filter(|(id, entity)| !targets.contains(id) && !is_locked(entity.layer))
        .filter_map(|(id, entity)| match &entity.geom {
            Geometry::Dimension(d) => Some((id, (**d).clone())),
            _ => None,
        })
        .collect()
}

/// 図形の点と円。動く前と後で同じ番号のものを比べられるよう、形が変わっても並びと数は変わらない。
#[derive(Debug, Default)]
struct Marks {
    /// 端点・中心・四半円点と、それが図形の点か（弧の上に無い四半円点は、図形の点ではない）。
    points: Vec<(Point2, bool)>,
    /// 円（円弧も）の中心と半径。
    circles: Vec<Option<(Point2, f64)>>,
    /// ポリラインの区間ごとの、両隣の辺が作る角。
    corners: Vec<Option<Corner>>,
    /// 配置の中身。ばらばらの線でできた角を探すのに使う。
    parts: Vec<Geometry>,
    /// 中身が多すぎて、代わりに枠を見ている配置か（ADR-0093）。
    is_frame: bool,
}

impl Marks {
    fn of(geom: &Geometry, defs: Parts<'_>) -> Self {
        let mut marks = Self::default();
        marks.add(geom, defs);
        marks
    }

    fn add(&mut self, geom: &Geometry, defs: Parts<'_>) {
        match geom {
            Geometry::Line(l) => self.points.extend([(l.a, true), (l.b, true)]),
            Geometry::Circle(c) => self.add_circle(c.center, c.radius, |_| true),
            Geometry::Arc(a) => {
                self.points
                    .extend([(a.start_point(), true), (a.end_point(), true)]);
                self.add_circle(a.center, a.radius, |p| {
                    a.contains_angle((p - a.center).angle())
                });
            }
            Geometry::Polyline(p) => {
                self.points
                    .extend(p.vertices.iter().map(|v| (v.point, true)));
                self.corners.extend(joint::corners(p));
                for segment in p.segments() {
                    match segment {
                        Segment::Arc(a) => self.add_circle(a.center(), a.radius(), |p| {
                            a.point_at(a.closest_param(p).clamp(0.0, 1.0)).eq_tol(p)
                        }),
                        // 曲がった区間が直線になっても、番号がずれないように場所を取っておく。
                        Segment::Line(l) => {
                            self.points.extend([(l.a, false); 5]);
                            self.circles.push(None);
                        }
                    }
                }
            }
            Geometry::Instance(i) => {
                let (parts, is_frame) = resolve_within(i, defs.defs, defs.limit);
                self.is_frame = is_frame;
                self.add_parts(i.placement.origin, parts, defs);
            }
            Geometry::Xline(_)
            | Geometry::Text(_)
            | Geometry::Dimension(_)
            | Geometry::Hatch(_) => {}
        }
    }

    /// `origin` に置いた配置の、置いた先の座標にした中身。
    fn add_parts(&mut self, origin: Point2, parts: Vec<Geometry>, defs: Parts<'_>) {
        self.points.push((origin, true));
        for part in &parts {
            self.add(part, defs);
        }
        self.parts = parts;
    }

    /// 測れる点。元の角も入る。
    fn still_points(&self) -> impl Iterator<Item = Point2> + '_ {
        let points = self.points.iter().filter(|p| p.1).map(|p| p.0);
        let corners = self.corners.iter().flatten();
        let corners = corners.filter(|c| c.is_cut).map(|c| c.at);
        let joints = Joint::among(self.parts.iter().enumerate());
        points
            .chain(corners)
            .chain(joints.into_iter().map(|j| j.at))
    }

    fn add_circle(&mut self, center: Point2, radius: f64, is_on: impl Fn(Point2) -> bool) {
        self.circles.push(Some((center, radius)));
        self.points.push((center, true));
        let axes = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
        self.points.extend(axes.map(|(x, y)| {
            let p = center + Vec2::new(x, y) * radius;
            (p, is_on(p))
        }));
    }
}

/// 図形 1 つの、測れる点と円の、変える前と後。無くなったものは `None`。
#[derive(Debug, Default)]
struct Change {
    points: Vec<(Point2, Option<Point2>)>,
    circles: Vec<Circles>,
    /// 図形が丸ごと平行移動したなら、その動き。
    whole: Option<Vec2>,
}

type Circles = ((Point2, f64), Option<(Point2, f64)>);

impl Change {
    /// `keeps_parts` は、点の並びが前と同じか。違えば、同じ場所に残っている点だけを、動かなかったとみなす。
    ///
    /// 片方だけが枠なら、どの点がどこへ行ったかは分からない。何も変わらなかったことにして、寸法を動かさない。
    fn between(old: &Marks, new: &Marks, keeps_parts: bool) -> Self {
        let sizes = |m: &Marks| (m.points.len(), m.circles.len(), m.parts.len());
        let mut change = Self::default();
        if old.is_frame != new.is_frame {
            return change;
        }
        if keeps_parts && sizes(old) == sizes(new) {
            let points = || old.points.iter().zip(&new.points);
            let shift = points().next().map_or(Vec2::ZERO, |(o, n)| n.0 - o.0);
            let is_whole = points().all(|(o, n)| (o.0 + shift).eq_tol(n.0));
            change.whole = is_whole.then_some(shift);
            for (old, new) in points().filter(|(o, _)| o.1) {
                change.add(old.0, Some(new.0));
            }
            for (old, new) in old.circles.iter().zip(&new.circles) {
                if let Some(old) = old {
                    change.add_circle(*old, *new);
                }
            }
            for (old, new) in old.corners.iter().zip(&new.corners) {
                if let Some(old) = old.filter(|c| c.is_cut) {
                    change.add(old.at, old.now(new.as_ref()));
                }
            }
            for joint in Joint::among(old.parts.iter().enumerate()) {
                let lines = joint.lines(&|i| old.parts.get(i));
                change.add(joint.at, joint.now(&|i| new.parts.get(i), lines));
            }
        } else {
            // 1 点ずつ全部と比べると、中身が 10 万個の部品で何十秒もかかる。
            let on_shapes = new.points.iter().filter(|(_, is_on)| *is_on);
            let points = Spots::new(on_shapes.map(|(p, _)| *p).collect(), |p| *p);
            let has = |p: Point2| points.near(p).any(|q| q.eq_tol(p));
            for p in old.still_points() {
                change.points.push((p, has(p).then_some(p)));
            }
            let circles = new.circles.iter().flatten().copied().collect();
            let circles = Spots::new(circles, |(center, _)| *center);
            for circle in old.circles.iter().flatten() {
                let is_same = |(c, r): &(Point2, f64)| c.eq_tol(circle.0) && eq_len(*r, circle.1);
                let is_kept = circles.near(circle.0).any(is_same);
                change.circles.push((*circle, is_kept.then_some(*circle)));
            }
        }
        change
    }

    /// 図形が `by` だけ丸ごと動いたときの変わり方。
    fn shifted(old: &Marks, by: Vec2) -> Self {
        let circles = old.circles.iter().flatten();
        Self {
            points: old.still_points().map(|p| (p, Some(p + by))).collect(),
            circles: circles
                .map(|(p, r)| ((*p, *r), Some((*p + by, *r))))
                .collect(),
            whole: Some(by),
        }
    }

    /// 点の行き先を足す。計算の誤差だけの動きは、動いていないとみなす。
    ///
    /// 斜めに回して置いた配置は、置き直すだけで誤差ぶんずれる。数えると、寸法が、動いていない線に付いていく。
    fn add(&mut self, old: Point2, new: Option<Point2>) {
        let new = new.map(|p| if p.eq_tol(old) { old } else { p });
        self.points.push((old, new));
    }

    /// 円の行き先を足す。計算の誤差の扱いは [`Self::add`] と同じ。
    fn add_circle(&mut self, old: (Point2, f64), new: Option<(Point2, f64)>) {
        let same = |c: Point2, r: f64| c.eq_tol(old.0) && eq_len(r, old.1);
        let new = new.map(|(c, r)| if same(c, r) { old } else { (c, r) });
        self.circles.push((old, new));
    }
}

/// 図形の点と円が、どこからどこへ動いたか。
#[derive(Debug, Default)]
struct Moves {
    /// 動いた点。動く前の x、y の順。
    points: Vec<Moved>,
    /// `points` を、動く前の場所ごとにまとめたもの。同じ順。
    places: Vec<Place>,
    /// 形の変わった図形の、動かなかった点。x の順。
    held: Vec<Moved>,
    /// 無くなった点。x の順。
    gone: Vec<Point2>,
    circles: Vec<Circles>,
    /// 図形ごとの、点の動く前と後。
    shapes: Vec<Vec<[Point2; 2]>>,
}

/// 動いた点 1 つ。
#[derive(Clone, Copy, Debug)]
struct Moved {
    from: Point2,
    by: Vec2,
    /// 図形が丸ごと平行移動したか。
    is_whole: bool,
    /// [`Moves::shapes`] の番号。
    shape: usize,
    /// 図形の並びと、図形の中の点の並びを通した番号。同じ場所に重なっていれば、小さいほうに付いていく。頂点は、
    /// 計算で求めた四半円点より先になる。
    order: usize,
}

/// 同じ場所から動いた点。1 点に何千本も集まる図面で、寸法ごとに全部を見直さないように持つ。
#[derive(Clone, Copy, Debug)]
struct Place {
    first: Moved,
    /// 端だけ動いた図形の、最初のもの。
    first_partial: Option<Moved>,
    /// 全部が `first` と同じだけ動いたか。
    is_together: bool,
}

impl Place {
    fn new(moved: &[Moved]) -> Option<Self> {
        let first = *moved.first()?;
        Some(Self {
            first,
            first_partial: moved.iter().find(|m| !m.is_whole).copied(),
            is_together: moved.iter().all(|m| m.by.eq_tol(first.by)),
        })
    }
}

impl Moves {
    fn new(changes: &[Change]) -> Self {
        let mut moves = Self::default();
        let mut order = 0;
        for (shape, change) in changes.iter().enumerate() {
            let is_changed = change.points.iter().any(|(o, n)| *n != Some(*o));
            let mut both = Vec::with_capacity(change.points.len());
            for (from, to) in &change.points {
                let Some(to) = to else {
                    moves.gone.push(*from);
                    continue;
                };
                both.push([*from, *to]);
                let by = *to - *from;
                let moved = Moved {
                    from: *from,
                    by,
                    is_whole: change.whole.is_some_and(|w| (*from + w).eq_tol(*to)),
                    shape,
                    order,
                };
                order += 1;
                if from != to {
                    moves.points.push(moved);
                } else if is_changed {
                    moves.held.push(moved);
                }
            }
            moves.shapes.push(both);
            moves.circles.extend(&change.circles);
        }
        let by_place = |a: &Moved, b: &Moved| {
            let (a, b) = (a.from, b.from);
            a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
        };
        moves.points.sort_by(by_place);
        moves.held.sort_by(by_place);
        let places = moves.points.chunk_by(|a, b| by_place(a, b).is_eq());
        moves.places = places.filter_map(Place::new).collect();
        moves.gone.sort_by(|a, b| a.x.total_cmp(&b.x));
        moves
    }

    fn is_gone(&self, p: Point2) -> bool {
        near(&self.gone, p, |q| *q).iter().any(|q| q.eq_tol(p))
    }

    /// `p` に重なっていた図形の点の動き。場所ごとにまとめてある。
    fn at(&self, p: Point2) -> impl Iterator<Item = &Place> {
        let here = near(&self.places, p, |m| m.first.from).iter();
        here.filter(move |m| m.first.from.eq_tol(p))
    }

    /// `p` に点を持つ、形の変わった図形の番号。動いた点が先、動かなかった点が後。
    fn shapes_at(&self, p: Point2) -> impl Iterator<Item = (usize, bool)> + '_ {
        let of = move |points, is_held| {
            let here = near(points, p, |m: &Moved| m.from).iter();
            let here = here.filter(move |m| m.from.eq_tol(p));
            here.map(move |m| (m.shape, is_held))
        };
        of(&self.points, false).chain(of(&self.held, true))
    }

    /// 角の 1 辺（頂点 `vertex` と、線の上の点 `on`）を持つ図形が動いていれば、動いた後のその線の上の 2 点。
    /// 後ろの点が `on` の行き先。
    ///
    /// 頂点を持たない図形（角の手前で切れた線）は、`on` を持つ動かなかった図形が無いときだけ、その辺とみなす。
    ///
    /// `on` が動かず、頂点の側の端だけが動いた線も、その辺とみなす（向きが変わったときだけ）。
    fn side(&self, vertex: Point2, on: &Measured) -> Option<[Point2; 2]> {
        let (is_shared, on) = (on.is_shared, on.at);
        let dir = (on - vertex).normalized()?;
        let is_off = |p: Point2| !eq_len(dir.cross(p - on), 0.0);
        let of = |points: &[[Point2; 2]], p: Point2| {
            let found = points.iter().find(|[old, _]| old.eq_tol(p));
            found.map(|[_, new]| *new)
        };
        // 頂点には何千本も集まりうるので、`on` の側から探す。頂点の動いた図形を先にする。
        let with_vertex = self.shapes_at(on).filter_map(|(shape, _)| {
            let points = &self.shapes[shape];
            let is_moved = |[old, new]: &[Point2; 2]| old.eq_tol(vertex) && old != new;
            let ends = [of(points, vertex)?, of(points, on)?];
            Some((!points.iter().any(is_moved), shape, ends))
        });
        let first = with_vertex.min_by_key(|(is_still, shape, _)| (*is_still, *shape));
        if let Some((false, _, ends)) = first {
            return Some(ends);
        }
        self.shapes_at(on).find_map(|(shape, is_held)| {
            let points = &self.shapes[shape];
            let to = of(points, on)?;
            if let Some(corner) = of(points, vertex) {
                return Some([corner, to]);
            }
            let is_other = |[old, new]: &&[Point2; 2]| {
                !old.eq_tol(on) && !is_off(*old) && (!is_held || is_off(*new))
            };
            let other = points.iter().find(is_other).filter(|_| !is_shared)?;
            Some([other[1], to])
        })
    }
}

/// x の順に並んだ `sorted` のうち、`p` に重なるかもしれないもの。
fn near<T>(sorted: &[T], p: Point2, at: impl Fn(&T) -> Point2) -> &[T] {
    // `eq_len` の幅は両方の値で決まるので、少し広く取る。
    let reach = 2.0 * len_tolerance(p.x, p.x);
    let from = sorted.partition_point(|t| at(t).x < p.x - reach);
    let len = sorted[from..].partition_point(|t| at(t).x <= p.x + reach);
    &sorted[from..from + len]
}

/// 測る点 1 つ。
#[derive(Debug)]
struct Measured {
    at: Point2,
    /// 動いた図形の点に乗っているなら、その動き。
    moved: Option<Moved>,
    /// 動かなかった図形の点にも乗っているか。
    is_kept: bool,
    /// その動かなかった図形が、この寸法のほかの測る点も持っているか。
    is_shared: bool,
    /// 乗っていた図形の点が、無くなったか。
    is_gone: bool,
}

impl Measured {
    /// 図形に付いていった先。
    ///
    /// 動かなかった図形にも乗っている点は、その図形が同じ寸法のほかの点も持っているか、触れただけの図形が
    /// 丸ごと動いたのなら、動かなかった図形のものとする。
    fn to(&self) -> Point2 {
        let stays = |m: &Moved| self.is_shared || (self.is_kept && m.is_whole);
        let by = self
            .moved
            .filter(|m| !stays(m))
            .map_or(Vec2::ZERO, |m| m.by);
        self.at + by
    }
}

/// 寸法の行き先。
#[derive(Debug)]
enum Follow {
    Stays,
    Goes(Dimension),
    /// 測っていた図形は動いたが、どこを測ればよいか決まらない。
    Lost,
}

/// 寸法 1 つと、その測る点。
#[derive(Debug)]
struct Plan {
    id: EntityId,
    dim: Dimension,
    points: Vec<Measured>,
    /// 測る点に触れている、動いた図形が、全部同じだけ平行移動していれば、その動き。
    shift: Option<Vec2>,
}

impl Plan {
    /// 動いた図形を測っていなければ `None`。
    fn new(id: EntityId, dim: Dimension, moves: &Moves) -> Option<Self> {
        let measured = |at| Measured {
            at,
            // 行き先が違えば、端だけ動いた図形を先にする。
            moved: moves
                .at(at)
                .filter_map(|m| m.first_partial)
                .min_by_key(|m| m.order)
                .or_else(|| moves.at(at).map(|m| m.first).min_by_key(|m| m.order)),
            is_kept: false,
            is_shared: false,
            is_gone: moves.is_gone(at),
        };
        let points: Vec<_> = dim.shape.measured_points();
        let points: Vec<_> = points.into_iter().map(measured).collect();
        let is_round = matches!(
            dim.shape,
            DimShape::Radius { .. } | DimShape::Diameter { .. }
        );
        let is_measuring = if is_round {
            !moves.circles.is_empty()
        } else {
            points.iter().any(|p| p.moved.is_some() || p.is_gone)
                || matches!(&points[..], [vertex, a, b] if [a, b].iter().any(|p| moves.side(vertex.at, p).is_some()))
        };
        let moved = || points.iter().flat_map(|p| moves.at(p.at));
        let by = moved().next().map(|m| m.first.by);
        let is_whole = |m: &Place| m.first_partial.is_none() && m.is_together;
        let shift = by.filter(|by| moved().all(|m| is_whole(m) && m.first.by.eq_tol(*by)));
        is_measuring.then_some(Self {
            id,
            dim,
            shift,
            points,
        })
    }

    /// 図形に付いていった後の寸法。
    fn followed(&self, moves: &Moves) -> Follow {
        if let DimShape::Radius { center, on } | DimShape::Diameter { center, on } = self.dim.shape
        {
            let new = follow_circle(&self.dim, center, on, moves);
            return new;
        }
        // どこにも乗らない点（丸めた角や、切った線の元の端を測る点）を置いていくと、図形の形は変わって
        // いないのに値が変わる。
        let is_moved = |p: &Measured| p.moved.is_some();
        let is_own = |p: &Measured| is_moved(p) && !p.is_kept;
        let is_together = self.points.iter().all(|p| is_moved(p) || !p.is_kept)
            && (self.points.iter().any(is_own) || self.points.iter().all(is_moved));
        if let Some(by) = self.shift.filter(|_| is_together) {
            return Follow::Goes(self.dim.translated(by));
        }
        let is_lost = |p: &Measured| p.is_gone && !p.is_kept && !is_moved(p);
        if self.points.iter().any(is_lost) {
            return Follow::Lost;
        }
        if matches!(self.dim.shape, DimShape::Angular { .. }) {
            return follow_angle(&self.dim, &self.points, moves);
        }
        let to: Vec<Point2> = self.points.iter().map(Measured::to).collect();
        Follow::Goes(self.dim.with_measured(&to))
    }
}

/// 動かなかった図形の点にも乗っている測る点に、印を付ける。
///
/// 対象に入っていても動かなかった点（STRETCH で囲まなかった側）は、動かなかった図形の点と同じに扱う。
fn mark_kept(
    plans: &mut [Plan],
    (entities, defs): (&EntityStore, Parts<'_>),
    targets: &BTreeSet<EntityId>,
    (changes, joints): (&[Change], &[Joint<EntityId>]),
) {
    let mut spots = Measuring::new(plans);
    for change in changes {
        let still = change.points.iter().filter(|(old, new)| *new == Some(*old));
        spots.check(plans, still.map(|(old, _)| *old));
    }
    let mut corners: BTreeMap<EntityId, Vec<Point2>> = BTreeMap::new();
    for joint in joints {
        for id in joint.on() {
            corners.entry(id).or_default().push(joint.at);
        }
    }
    for (id, entity) in entities.iter() {
        if !targets.contains(&id) {
            let marks = Marks::of(&entity.geom, defs);
            let corners = corners.get(&id).into_iter().flatten();
            spots.check(plans, marks.still_points().chain(corners.copied()));
        }
    }
}

/// 寸法の測る点を、場所ごとにまとめたもの。1 点に何千もの寸法が集まる図面で、図形ごとに全部を見直さないように持つ。
struct Measuring {
    spots: Spots<Spot>,
    /// もう調べた、図形 1 つの乗っている場所の組。
    checked: BTreeSet<Vec<usize>>,
}

/// 測る点の場所 1 つ。
struct Spot {
    number: usize,
    at: Point2,
    /// ここを測っている寸法と、その何番目の点か。
    measured: Vec<(usize, usize)>,
}

impl Measuring {
    fn new(plans: &[Plan]) -> Self {
        let points = plans.iter().enumerate().flat_map(|(plan, p)| {
            let points = p.points.iter().enumerate();
            points.map(move |(i, m)| (m.at, (plan, i)))
        });
        let mut points: Vec<(Point2, (usize, usize))> = points.collect();
        points.sort_by(|(a, _), (b, _)| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        let places = points.chunk_by(|(a, _), (b, _)| a == b).enumerate();
        let spots = places.map(|(number, here)| Spot {
            number,
            at: here[0].0,
            measured: here.iter().map(|(_, m)| *m).collect(),
        });
        Self {
            spots: Spots::new(spots.collect(), |s| s.at),
            checked: BTreeSet::new(),
        }
    }

    /// 図形 1 つの、動かなかった点 `still` に乗っている測る点に、印を付ける。
    fn check(&mut self, plans: &mut [Plan], still: impl Iterator<Item = Point2>) {
        let on = |p: Point2| {
            let here = self.spots.near(p).filter(move |s| s.at.eq_tol(p));
            here.map(|s| s.number)
        };
        let mut hits: Vec<usize> = still.flat_map(on).collect();
        hits.sort_unstable();
        hits.dedup();
        let spots = self.spots.items();
        let Some(crowded) = hits
            .iter()
            .copied()
            .max_by_key(|s| spots[*s].measured.len())
        else {
            return;
        };
        if self.checked.contains(&hits) {
            return;
        }
        // 1 つの寸法の点が 2 つ乗っていれば、混んだ場所でないほうからも見つかる。
        for spot in hits.iter().filter(|s| **s != crowded) {
            for (plan, _) in &spots[*spot].measured {
                let points = &mut plans[*plan].points;
                let is_here = |at: Point2| hits.iter().any(|s| spots[*s].at == at);
                if points.iter().filter(|m| is_here(m.at)).count() > 1 {
                    for point in points.iter_mut().filter(|m| is_here(m.at)) {
                        point.is_shared = true;
                    }
                }
            }
        }
        for spot in &hits {
            if self.checked.insert(vec![*spot]) {
                for (plan, i) in &spots[*spot].measured {
                    plans[*plan].points[*i].is_kept = true;
                }
            }
        }
        self.checked.insert(hits);
    }
}

/// `ids` の図形に乗っている寸法。`ids` を丸ごと動かしたときに、一緒に動くはずのもの（`ids` に入っているもの、
/// ロックしたレイヤのものは除く）。
///
/// 回転・尺度・鏡像では寸法は付いてこないので、置いていかれるものを知らせるのに使う。
#[must_use]
pub fn dimensions_on(doc: &Document, ids: &[EntityId]) -> Vec<EntityId> {
    let targets: BTreeSet<EntityId> = ids.iter().copied().collect();
    let dims = other_dimensions(doc.entities(), doc.layers(), &targets);
    if dims.is_empty() {
        return Vec::new();
    }
    let joints = Joint::measured(doc.entities(), &dims);
    let watched = joint::with_lines(&targets, &joints);
    let get = |id| doc.entities().get(id).map(|e| &e.geom);
    let limit = limit_of((doc.entities(), doc.definitions()), doc.layers());
    let parts = Parts::new(doc.definitions(), &limit);
    let before = marks_near(&dims, &watched, &get, parts);
    // 動いた量は結果に響かないので、図面の大きさに合わせて、どの点も必ず動く量にする。
    let size = before.iter().flat_map(|m| &m.points);
    let size = size.fold(1.0, |s: f64, (p, _)| s.max(p.x.abs()).max(p.y.abs()));
    let by = Vec2::new(size, 0.0);
    let change = |(id, old): (&EntityId, &Marks)| {
        let by = if targets.contains(id) { by } else { Vec2::ZERO };
        Change::shifted(old, by)
    };
    let mut changes: Vec<Change> = watched.iter().zip(&before).map(change).collect();
    let corners = joints.iter().map(|j| (j, j.shifted(&targets, by)));
    joint::add_all(corners, &mut changes, &watched);
    let tables = (doc.entities(), parts);
    let (moves, plans) = plans(dims, &joints, &changes, &watched, tables);
    let is_left = |p: &&Plan| match p.followed(&moves) {
        Follow::Stays => false,
        Follow::Goes(new) => new != p.dim,
        Follow::Lost => true,
    };
    plans.iter().filter(is_left).map(|p| p.id).collect()
}

/// 半径・直径。円の大きさが変わったら、測る点を新しい円の上へ移し、文字もそのぶん動かす。
fn follow_circle(dim: &Dimension, center: Point2, on: Point2, moves: &Moves) -> Follow {
    let radius = center.dist(on);
    let is_measured = |((c, r), _): &&Circles| c.eq_tol(center) && eq_len(*r, radius);
    let (from, old, to, new) = match moves.circles.iter().find(is_measured) {
        None => return Follow::Stays,
        Some((_, None)) => return Follow::Lost,
        Some(((from, old), Some((to, new)))) => (*from, *old, *to, *new),
    };
    let to = center + (to - from);
    let mut moved = dim.with_measured(&[to, on + (to - center)]);
    if !eq_len(old, new) {
        let out = (on - center) * (new / old - 1.0);
        match &mut moved.shape {
            DimShape::Radius { on, .. } | DimShape::Diameter { on, .. } => *on += out,
            DimShape::Linear { .. } | DimShape::Angular { .. } => {}
        }
        moved.text_at = moved.text_at.map(|p| p + out);
    }
    Follow::Goes(moved)
}

/// 角度。測っている線が動いたなら、動いた後の 2 本の交点を新しい頂点にする。
///
/// 測っている線がどれか分からないとき（線の途中を測っているなど）は、頂点が図形の点なら点ごとに、そうでなければ
/// 線に沿った伸び縮みにだけ付いていく。
fn follow_angle(dim: &Dimension, points: &[Measured], moves: &Moves) -> Follow {
    let [vertex, a, b] = points else {
        return Follow::Stays;
    };
    let sides = [a, b].map(|p| moves.side(vertex.at, p));
    if sides.iter().any(Option::is_some) {
        let [(p, a), (q, b)] = [(sides[0], a), (sides[1], b)]
            .map(|(side, on)| side.unwrap_or([vertex.at, on.to()]))
            .map(|[from, to]| (from, to));
        let (Some(u), Some(v)) = ((a - p).normalized(), (b - q).normalized()) else {
            return Follow::Lost;
        };
        let cross = u.cross(v);
        if eq_angle(cross, 0.0) {
            return Follow::Lost;
        }
        let corner = p + u * ((q - p).cross(v) / cross);
        return Follow::Goes(dim.with_measured(&[corner, a, b]));
    }
    // 頂点を共有する別の線だけが動いた。測っている角は変わっていない。
    if vertex.moved.is_some() && vertex.is_shared {
        return Follow::Stays;
    }
    let is_along = |p: &Measured| {
        let (old, new) = (p.at - vertex.at, p.to() - vertex.at);
        old.dot(new) > 0.0 && eq_len(old.cross(new) / old.len(), 0.0)
    };
    let is_corner = vertex.moved.is_some() || vertex.is_kept;
    if is_corner || (is_along(a) && is_along(b)) {
        Follow::Goes(dim.with_measured(&[vertex.to(), a.to(), b.to()]))
    } else {
        Follow::Lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, MoveEntities, ReplaceGeometries, SetLayerProperties};
    use crate::dimension::DimStyle;
    use crate::entity::Entity;
    use crate::geom::{Circle, Polyline};
    use crate::layer::LayerId;
    use crate::Document;

    pub(super) fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    pub(super) fn line(a: Point2, b: Point2) -> Geometry {
        Geometry::Line(Line::new(a, b))
    }

    pub(super) fn dim(shape: DimShape) -> Geometry {
        Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())))
    }

    pub(super) fn length(a: Point2, b: Point2, line_at: Point2) -> Geometry {
        dim(DimShape::Linear {
            a,
            b,
            angle: None,
            line_at,
        })
    }

    pub(super) fn drawing(shapes: Vec<Geometry>) -> (Document, Vec<EntityId>) {
        let mut doc = Document::new();
        let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
        doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
            .unwrap();
        let ids = doc.entities().ids().collect();
        (doc, ids)
    }

    pub(super) fn follow(doc: &mut Document, inner: impl Command + 'static) {
        doc.apply(Box::new(FollowDimensions::new(Box::new(inner))))
            .unwrap();
    }

    pub(super) fn label(doc: &Document, id: EntityId) -> String {
        match &doc.entities().get(id).unwrap().geom {
            Geometry::Dimension(d) => d.label(),
            other => panic!("寸法のはず: {other:?}"),
        }
    }

    pub(super) fn geoms(doc: &Document) -> Vec<Geometry> {
        doc.entities().iter().map(|(_, e)| e.geom.clone()).collect()
    }

    /// 端を動かすと、その端を測っている寸法の値が変わり、1 回で両方戻る。やり直しても同じ。
    #[test]
    fn a_length_follows_the_end_it_measures() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let elsewhere = length(p(0.0, 5.0), b + Vec2::new(0.0, 5.0), p(0.0, 40.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0)), elsewhere]);
        let before = geoms(&doc);
        let longer = line(a, p(150.0, 0.0));
        follow(&mut doc, ReplaceGeometries::one("GRIP", ids[0], longer));
        assert_eq!(label(&doc, ids[1]), "150");
        assert_eq!(label(&doc, ids[2]), "100", "重なっていない寸法は動かない");
        let after = geoms(&doc);
        doc.undo().unwrap();
        assert_eq!(geoms(&doc), before);
        doc.redo().unwrap();
        assert_eq!(geoms(&doc), after);
    }

    /// 動かない線の端が同じ点に重なっていても、動かした線に付いていく。
    #[test]
    fn the_moved_shape_wins_over_the_ones_left_behind() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let shapes = vec![
            line(b, p(200.0, 0.0)),
            line(a, b),
            length(a, b, p(0.0, 20.0)),
        ];
        let (mut doc, ids) = drawing(shapes);
        let up = Vec2::new(0.0, 30.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], up));
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(d.shape.measured_points(), vec![a + up, b + up]);

        // 同じ操作の対象どうしでも、並びによらず、動いたほうに付いていく。
        doc.undo().unwrap();
        let still = (ids[0], line(b, p(200.0, 0.0)));
        let longer = (ids[1], line(a, p(100.0, 50.0)));
        let both = ReplaceGeometries::new("GRIP", vec![still, longer]);
        follow(&mut doc, both);
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(d.shape.measured_points()[1], p(100.0, 50.0));
    }

    /// 一緒に選んだ寸法は 2 回動かない。
    #[test]
    fn a_dimension_moved_with_its_line_moves_once() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        let by = Vec2::new(7.0, 3.0);
        follow(&mut doc, MoveEntities::new("MOVE", ids.clone(), by));
        let expected = vec![line(a + by, b + by), length(a + by, b + by, p(7.0, 23.0))];
        assert_eq!(geoms(&doc), expected);

        // 線と寸法を一緒に置き換えるときは、渡された形のまま。
        doc.undo().unwrap();
        let shapes = [line(a, p(50.0, 0.0)), length(a, b, p(0.0, 60.0))];
        let both = ids.iter().copied().zip(shapes.clone()).collect();
        follow(&mut doc, ReplaceGeometries::new("GRIP", both));
        assert_eq!(geoms(&doc), shapes);
    }

    /// 円は、中心を動かせば付いていき、大きさを変えれば値が変わる。測る点は円のどこでもよい。
    #[test]
    fn a_circle_carries_its_diameter() {
        let circle = |c, r| Geometry::Circle(Circle::new(c, r));
        let c = p(10.0, 10.0);
        let on = c + Vec2::new(3.0, 4.0);
        let diameter = dim(DimShape::Diameter { center: c, on });
        let (mut doc, ids) = drawing(vec![circle(c, 5.0), diameter]);
        let to = p(30.0, 0.0);
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], circle(to, 10.0)),
        );
        assert_eq!(label(&doc, ids[1]), "φ20");
        let Geometry::Dimension(d) = &doc.entities().get(ids[1]).unwrap().geom else {
            panic!("寸法のはず");
        };
        let points = d.shape.measured_points();
        assert!(
            points[0].eq_tol(to) && points[1].eq_tol(p(36.0, 8.0)),
            "{points:?}"
        );
    }

    /// 角度は、線を傾ければ変わる。頂点が線の端でなくても、延ばした 2 本の新しい交点に移る。
    #[test]
    fn an_angle_follows_the_lines_it_measures() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = |vertex| {
            dim(DimShape::Angular {
                vertex,
                a,
                b,
                arc_at: p(20.0, 20.0),
            })
        };
        let tilted = p(100.0, 100.0);
        let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), angle(o)]);
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], line(o, tilted)),
        );
        assert_eq!(label(&doc, ids[2]), "45°");

        let gap = p(50.0, 0.0);
        let (mut doc, ids) = drawing(vec![line(gap, a), line(o, b), angle(o)]);
        doc.apply(Box::new(crate::command::DeleteEntities::new(
            "ERASE",
            vec![ids[1]],
        )))
        .unwrap();
        follow(
            &mut doc,
            ReplaceGeometries::one("GRIP", ids[0], line(gap, tilted)),
        );
        assert_eq!(label(&doc, ids[2]), "26.6°", "交点は (0, -100)");
        let far = line(gap, p(300.0, 0.0));
        doc.undo().unwrap();
        follow(&mut doc, ReplaceGeometries::one("GRIP", ids[0], far));
        let Geometry::Dimension(d) = &doc.entities().get(ids[2]).unwrap().geom else {
            panic!("寸法のはず");
        };
        assert_eq!(
            d.shape.measured_points()[1],
            p(300.0, 0.0),
            "伸ばすのには付いていく"
        );
    }

    /// 角の丸い矩形の角・ロックしたレイヤ。測る点が重なってしまう動きには、付いていかない。
    #[test]
    fn dimensions_that_cannot_follow_stay() {
        let rect = |w| Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(w, 50.0)));
        let top = length(p(0.0, 50.0), p(100.0, 50.0), p(0.0, 80.0));
        let (mut doc, ids) = drawing(vec![rect(100.0), top]);
        follow(
            &mut doc,
            ReplaceGeometries::one("PROPERTIES", ids[0], rect(80.0)),
        );
        assert_eq!(label(&doc, ids[1]), "80");

        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        let flat = line(a, a);
        let kept = geoms(&doc)[1].clone();
        // 線のほうは、長さ 0 が断られるなら何も変わらない。
        let _ = doc.apply(Box::new(FollowDimensions::new(Box::new(
            ReplaceGeometries::one("GRIP", ids[0], flat),
        ))));
        assert_eq!(geoms(&doc)[1], kept);

        let (mut doc, ids) = drawing(vec![line(a, b), length(a, b, p(0.0, 20.0))]);
        doc.apply(Box::new(
            SetLayerProperties::new(LayerId::ZERO).locked(true),
        ))
        .unwrap();
        let by = Vec2::new(0.0, 5.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
        assert_eq!(geoms(&doc)[1], kept, "ロックしたレイヤ");
    }

    /// 角を共有する隣の図形だけを動かしても、動かない図形の寸法は変わらない（レビューで見つかった）。
    #[test]
    fn a_shape_left_behind_keeps_its_dimension() {
        let room =
            |x: f64, w: f64| Geometry::Polyline(Polyline::rectangle(p(x, 0.0), p(x + w, 2700.0)));
        let top = |x: f64, w: f64| length(p(x, 2700.0), p(x + w, 2700.0), p(x, 3300.0));
        for by in [Vec2::new(500.0, 0.0), Vec2::new(0.0, 300.0)] {
            let shapes = vec![room(0.0, 3600.0), room(3600.0, 2700.0)];
            let dims = vec![top(0.0, 3600.0), top(3600.0, 2700.0)];
            let (mut doc, ids) = drawing([shapes, dims].concat());
            let before = geoms(&doc);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
            assert_eq!(geoms(&doc)[2], before[2], "{by:?}: 部屋 1 の寸法");
            assert_eq!(
                geoms(&doc)[3],
                before[3].translated(by),
                "{by:?}: 部屋 2 の寸法"
            );
        }
        // 仕切りの線を動かすと、その端だけを共有する両隣の寸法は変わる。
        let whole = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(6300.0, 2700.0)));
        let wall = line(p(3600.0, 0.0), p(3600.0, 2700.0));
        let (mut doc, ids) = drawing(vec![whole, wall, top(0.0, 3600.0), top(3600.0, 2700.0)]);
        let by = Vec2::new(400.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(
            (label(&doc, ids[2]), label(&doc, ids[3])),
            ("4000".into(), "2300".into())
        );
    }

    /// つながった線の片方の端だけを引いても、もう片方の寸法は変わらない。
    #[test]
    fn pulling_one_of_two_joined_lines_changes_only_its_dimension() {
        let (a, b, c) = (p(0.0, 0.0), p(100.0, 0.0), p(200.0, 0.0));
        let below = p(0.0, -20.0);
        let shapes = vec![
            line(a, b),
            line(b, c),
            length(a, b, below),
            length(b, c, below),
        ];
        let (mut doc, ids) = drawing(shapes);
        let shorter = line(p(120.0, 0.0), c);
        // 動かない線を対象に入れても（同じ形での置き換え）、動かなかった点として扱う。
        let both = vec![(ids[0], line(a, b)), (ids[1], shorter)];
        follow(&mut doc, ReplaceGeometries::new("GRIP", both));
        assert_eq!(
            (label(&doc, ids[2]), label(&doc, ids[3])),
            ("100".into(), "80".into())
        );
    }

    /// 頂点に集まる 3 本目の線を動かしても、ほかの 2 本の角度は変わらない。
    #[test]
    fn a_third_line_at_the_corner_does_not_pull_the_angle() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = dim(DimShape::Angular {
            vertex: o,
            a,
            b,
            arc_at: p(20.0, 20.0),
        });
        let third = line(o, p(-50.0, -50.0));
        let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), third, angle.clone()]);
        let by = Vec2::new(-10.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[2]], by));
        assert_eq!(geoms(&doc)[3], angle);
        // 測っている線の先に、まっすぐ続く別の線。
        let (mut other, ids) = drawing(vec![
            line(o, a),
            line(o, b),
            line(a, p(200.0, 0.0)),
            angle.clone(),
        ]);
        let lifted = line(p(100.0, 40.0), p(200.0, 90.0));
        follow(&mut other, ReplaceGeometries::one("GRIP", ids[2], lifted));
        assert_eq!(geoms(&other)[3], angle);
        // 角を作る 2 本を一緒に動かせば付いてくる。
        follow(
            &mut doc,
            MoveEntities::new("MOVE", vec![ids[0], ids[1]], by),
        );
        assert_eq!(geoms(&doc)[3], angle.translated(by));
    }

    /// 弧の上に無い四半円点は、図形の点ではない。ドア（円弧）を動かしても、ちょうつがいの反対側の寸法は残る。
    #[test]
    fn a_quadrant_off_the_arc_is_not_a_point_of_it() {
        let hinge = p(100.0, 0.0);
        let quarter = std::f64::consts::FRAC_PI_2;
        let arc = Geometry::Arc(crate::geom::Arc::new(hinge, 80.0, 0.0, quarter));
        let bulge = (quarter / 4.0).tan();
        let mut door = Polyline::rectangle(p(180.0, 0.0), p(100.0, 80.0));
        door.closed = false;
        door.vertices.truncate(2);
        door.vertices[1].point = p(100.0, 80.0);
        door.vertices[0].bulge = bulge;
        for shape in [arc, Geometry::Polyline(door)] {
            let opposite = length(p(20.0, 0.0), p(20.0, 300.0), p(0.0, 0.0));
            let radius = length(hinge, p(180.0, 0.0), p(0.0, -30.0));
            let (mut doc, ids) = drawing(vec![shape, opposite.clone(), radius.clone()]);
            let by = Vec2::new(0.0, 40.0);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
            assert_eq!(geoms(&doc)[1], opposite);
            assert_eq!(geoms(&doc)[2], radius.translated(by), "弧の上の点と中心");
        }
    }

    /// 平行移動では、どこにも乗らない点（丸めた角・切った線の元の端）を置いていかない。値は変わらない。
    #[test]
    fn a_whole_move_never_changes_the_value() {
        let by = Vec2::new(-10.0, 0.0);
        let measured = length(p(0.0, 0.0), p(100.0, 0.0), p(0.0, -20.0));
        // 右下の角だけを丸めた矩形、右端を切った線。どちらも、寸法は元の角までを測っている。
        let mut rounded = Polyline::rectangle(p(0.0, 0.0), p(100.0, 60.0));
        rounded.vertices[1].point = p(90.0, 0.0);
        rounded.vertices.insert(
            2,
            crate::geom::PolyVertex {
                point: p(100.0, 10.0),
                bulge: 0.0,
            },
        );
        for shape in [Geometry::Polyline(rounded), line(p(0.0, 0.0), p(70.0, 0.0))] {
            let (mut doc, ids) = drawing(vec![shape, measured.clone()]);
            assert_eq!(dimensions_on(&doc, &ids[..1]), vec![ids[1]]);
            follow(&mut doc, MoveEntities::new("MOVE", vec![ids[0]], by));
            assert_eq!(geoms(&doc)[1], measured.translated(by));
        }
    }

    /// 測っている線の角に触れた別の線だけを動かしても、値は変わらない。
    #[test]
    fn a_line_touching_the_corner_does_not_pull_the_length() {
        let (a, b) = (p(0.0, 0.0), p(100.0, 0.0));
        let measured = length(a, b, p(0.0, -20.0));
        let other = line(b, p(150.0, 40.0));
        let (mut doc, ids) = drawing(vec![line(a, b), other, measured.clone()]);
        assert_eq!(dimensions_on(&doc, &ids[1..2]), vec![]);
        let by = Vec2::new(20.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(geoms(&doc)[2], measured);
    }

    /// 触れた別の線だけを動かしても、どこにも乗らない点を測る寸法は持っていかれない。
    #[test]
    fn a_touching_line_does_not_carry_a_loose_point() {
        let (a, b) = (p(10.0, 0.0), p(100.0, 0.0));
        let measured = length(p(0.0, 0.0), b, p(0.0, -20.0));
        let (mut doc, ids) = drawing(vec![line(a, b), line(b, p(150.0, 40.0)), measured.clone()]);
        let by = Vec2::new(20.0, 0.0);
        follow(&mut doc, MoveEntities::new("MOVE", vec![ids[1]], by));
        assert_eq!(geoms(&doc)[2], measured);
    }

    /// 線で描いた部屋の左上の角を丸め、右側を伸ばす。右の壁は丸ごと、上の壁は端だけが動く。
    #[test]
    fn stretching_a_room_with_a_round_corner_changes_the_width() {
        let by = Vec2::new(50.0, 0.0);
        let (top, right) = (p(100.0, 60.0), p(100.0, 0.0));
        let walls = |by: Vec2| {
            [
                line(p(10.0, 60.0), top + by),
                line(top + by, right + by),
                line(right + by, p(0.0, 0.0)),
                line(p(0.0, 0.0), p(0.0, 50.0)),
            ]
        };
        for order in [[0, 1, 2, 3], [1, 0, 3, 2]] {
            let old = walls(Vec2::ZERO);
            let mut shapes: Vec<Geometry> = order.iter().map(|i| old[*i].clone()).collect();
            shapes.push(length(p(0.0, 60.0), top, p(0.0, 80.0)));
            let (mut doc, ids) = drawing(shapes);
            let new = walls(by);
            let new = ids.iter().zip(order).map(|(id, i)| (*id, new[i].clone()));
            let cmd = ReplaceGeometries::new("STRETCH", new.collect());
            follow(&mut doc, cmd);
            assert_eq!(label(&doc, ids[4]), "150");
        }
    }

    /// 測っている線を頂点の側の端で引くと、2 本の新しい交点が頂点になる。交点が無くなれば動かさず、数える。
    #[test]
    fn an_angle_moves_to_the_new_crossing() {
        let (o, a, b) = (p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0));
        let angle = dim(DimShape::Angular {
            vertex: o,
            a,
            b,
            arc_at: p(20.0, 20.0),
        });
        for (end, expected, left) in [(p(0.0, 30.0), 106.7, 0), (p(100.0, 50.0), 90.0, 1)] {
            let (mut doc, ids) = drawing(vec![line(o, a), line(o, b), angle.clone()]);
            let new = line(end, a);
            let cmd = ReplaceGeometries::one("GRIP", ids[0], new);
            let cmd = FollowDimensions::new(Box::new(cmd));
            let count = cmd.left();
            doc.apply(Box::new(cmd)).unwrap();
            assert_eq!(count.load(Ordering::Relaxed), left);
            let Geometry::Dimension(d) = &geoms(&doc)[2] else {
                panic!("寸法のはず");
            };
            assert!(
                (d.measured().to_degrees() - expected).abs() < 0.05,
                "{end:?}"
            );
            if left == 1 {
                assert_eq!(geoms(&doc)[2], angle);
            }
        }
    }
}
