//! カーソル近傍のスナップ候補の検出。

use std::f64::consts::PI;

use crate::component::shown_parts;
use crate::document::Document;
use crate::entity::{EntityId, Geometry};
use crate::geom::intersect::{
    arc_arc, arc_arc_segment, arc_segments, circle_arc, circle_arc_segment, circle_circle,
    line_arc, line_arc_segment, line_circle, line_line, xline_arc, xline_arc_segment, xline_circle,
    xline_line, xline_xline,
};
use crate::geom::tolerance::{gt_len, is_zero_len, lt_len};
use crate::geom::{Aabb, Arc, ArcSegment, Circle, Line, Point2, Polyline, Segment, Vec2, Xline};

use super::index::SpatialIndex;
use super::{SnapBase, SnapCandidate, SnapKind, SnapModes, TangentBy};

/// 1 回の検出の設定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapQuery {
    /// カーソル位置（モデル座標）。
    pub cursor: Point2,
    /// 拾い半径（モデル空間）。呼び出し側が画面 px から換算して渡す。
    pub radius: f64,
    /// 有効なスナップ種類。
    pub modes: SnapModes,
    /// 垂線と接点の元になる点（直前に確定した点）。無ければ、この 2 つは検出しない。
    pub from: Option<SnapBase>,
}

/// 距離の差がほぼ無いとみなす幅の、拾い半径に対する割合。
///
/// 「種類の優先順位で決めるか、近いほうにするか」の境目を決める**操作感の値**で、座標の誤差を吸収する
/// トレランス（[`crate::geom::tolerance`]）とは別のもの。大きくすると端点が隣の点を隠し、小さくすると
/// 重なりかけた点の間で、手ぶれのたびに種類が入れ替わる。
const TIE_RATIO: f64 = 0.2;

/// 直前の点にこれより近い垂線の足は出さない。拾い半径に対する割合で、画面では 2px。[`TIE_RATIO`] と同じく
/// 操作感の値。
///
/// 線の上から引き始めると、その線への垂線の足は始点そのもの（すぐそばから始めたなら、ほぼ始点）になる。
/// 出すと、始点から離れるまで吸い戻されて、短い線が引けない。
const FOOT_GAP_RATIO: f64 = 0.2;

/// カーソル近傍のスナップ候補を検出する。
///
/// 戻り値は「最も良い候補が先頭」の順。良さは次の順で決める（ADR-0055）。
///
/// 1. 図形だけで決まる点（[`SnapKind::is_point`]）、垂線と接点、最近点の順
/// 2. その中では、カーソルに近いほう。いちばん近いものとの差が拾い半径の 2 割以内なら、種類の優先順位
#[must_use]
pub fn detect(doc: &Document, index: &SpatialIndex, q: &SnapQuery) -> Vec<SnapCandidate> {
    let mut found = Found::new(q, q.radius);

    let area = Aabb::new(q.cursor, q.cursor).expanded(q.radius);
    let ids = index.query(area);

    // 交点検出用に、近傍のエンティティを線分/円/円弧へ平坦化して集める
    // （ポリラインは区間ごとに分解する）。
    let mut curves: Vec<(EntityId, Curve)> = Vec::new();

    for id in ids {
        let Some(entity) = doc.entities().get(id) else {
            continue;
        };
        let mut is_shown = false;
        // インスタンスは、見えている中身へ展開する。**候補の `EntityId` はインスタンス自身**なので、
        // スナップしても選択されるのはインスタンス（中身の個別要素ではない）。
        for part in shown_parts(entity, doc.definitions(), doc.layers(), index.frame_limit()) {
            is_shown = true;
            collect_point_candidates(&mut found, id, &part.geom);
            if found.wants(SnapKind::Intersection) {
                push_curves(id, &part.geom, q.cursor, q.radius, area, &mut curves);
            }
        }
        if let (Geometry::Instance(inst), true) = (&entity.geom, is_shown) {
            found.push(id, SnapKind::Insertion, inst.placement.origin);
        }
    }

    collect_intersections(&mut found, area, &curves, |_| true);
    found.best_first()
}

/// 指した図形の交点を探す範囲の、拾い半径に対する割合。画面では、カーソルのまわり 100px。
///
/// ほかの種類は、図形 1 つに数個しか無いので、どんなに遠くても「いちばん近いもの」で通じる。交点は
/// 相手の図形しだいで、長い線には図面の端から端まで並ぶ。画面の外の交点が選ばれても、なぜそこなのか
/// 分からない。探す組の数も抑えられる。
const INTERSECTION_REACH: f64 = 10.0;

/// カーソルが載っている図形（拾い半径の中を通るもの）の候補を検出する。種類を 1 つに絞ったときに使う。
///
/// [`detect`] と違って、**点が拾い半径の外にあってもよい**。大きな円の縁を指して中心を、線のどこかを
/// 指して中点を取るため（ADR-0055）。戻り値は、カーソルに近い順。
///
/// ポリラインは、載っている区間の点だけを見る（図心は全体の点）。長い矩形の上の辺を指して、近くの
/// 短い辺の中点が選ばれないように。交点は、載っている図形とほかの図形のものを
/// [`INTERSECTION_REACH`] の範囲で探す。
#[must_use]
pub fn detect_on_shapes(doc: &Document, index: &SpatialIndex, q: &SnapQuery) -> Vec<SnapCandidate> {
    let mut found = Found::new(q, f64::INFINITY);
    let near = |radius| Aabb::new(q.cursor, q.cursor).expanded(radius);
    for id in index.query(near(q.radius)) {
        let Some(entity) = doc.entities().get(id) else {
            continue;
        };
        let mut is_pointed = false;
        for part in shown_parts(entity, doc.definitions(), doc.layers(), index.frame_limit()) {
            is_pointed |= collect_if_pointed(&mut found, id, &part.geom);
        }
        if let (Geometry::Instance(inst), true) = (&entity.geom, is_pointed) {
            found.push(id, SnapKind::Insertion, inst.placement.origin);
        }
    }

    if found.wants(SnapKind::Intersection) {
        found.reach = q.radius * INTERSECTION_REACH;
        let area = near(found.reach);
        let mut curves = Vec::new();
        for id in index.query(area) {
            let Some(entity) = doc.entities().get(id) else {
                continue;
            };
            for part in shown_parts(entity, doc.definitions(), doc.layers(), index.frame_limit()) {
                push_curves(id, &part.geom, q.cursor, found.reach, area, &mut curves);
            }
        }
        collect_intersections(&mut found, area, &curves, |curve| {
            !gt_len(curve.dist_to(q.cursor), q.radius)
        });
    }
    found.best_first()
}

/// 最も良い候補 1 つ。
#[must_use]
pub fn detect_best(doc: &Document, index: &SpatialIndex, q: &SnapQuery) -> Option<SnapCandidate> {
    detect(doc, index, q).into_iter().next()
}

/// 良い順に並べる（[`detect`] の決まり）。
///
/// 「差が 2 割以内なら同じ」を 2 つずつ比べると、a と b、b と c は同じで a と c は違う、が起きて順番が
/// 決まらない。いちばん近いものからの差で組に分けてから並べる。
fn sort_best_first(candidates: &mut [SnapCandidate], radius: f64) {
    fn tier(kind: SnapKind) -> usize {
        match kind {
            _ if kind.is_point() => 0,
            SnapKind::Nearest => 2,
            _ => 1,
        }
    }
    let mut closest = [f64::INFINITY; 3];
    for c in candidates.iter() {
        let closest = &mut closest[tier(c.kind)];
        *closest = closest.min(c.distance);
    }
    // 差がほぼ無い組の中だけ、種類の優先順位で比べる。
    let key = |c: &SnapCandidate| {
        let tier = tier(c.kind);
        let ties = c.distance <= closest[tier] + radius * TIE_RATIO;
        (tier, !ties, if ties { c.kind.priority() } else { 0 })
    };
    candidates.sort_by(|a, b| {
        key(a)
            .cmp(&key(b))
            .then_with(|| a.distance.total_cmp(&b.distance))
    });
}

/// 見つけた候補を集める先。
struct Found<'a> {
    q: &'a SnapQuery,
    /// カーソルからここまでの点を候補にする。
    reach: f64,
    out: Vec<SnapCandidate>,
}

impl<'a> Found<'a> {
    fn new(q: &'a SnapQuery, reach: f64) -> Self {
        Self {
            q,
            reach,
            out: Vec::new(),
        }
    }

    fn best_first(self) -> Vec<SnapCandidate> {
        let mut out = self.out;
        sort_best_first(&mut out, self.q.radius);
        out
    }

    fn wants(&self, kind: SnapKind) -> bool {
        self.q.modes.is_enabled(kind)
    }

    /// 種類が有効で、[`Self::reach`] 以内なら候補を積む。
    fn push(&mut self, entity: EntityId, kind: SnapKind, point: Point2) {
        let distance = self.q.cursor.dist(point);
        if self.wants(kind) && !gt_len(distance, self.reach) {
            self.out.push(SnapCandidate {
                point,
                kind,
                entity,
                distance,
            });
        }
    }

    /// 種類が有効なときだけ点を求めて積む。
    fn push_all<I: IntoIterator<Item = Point2>>(
        &mut self,
        entity: EntityId,
        kind: SnapKind,
        points: impl FnOnce(&SnapQuery) -> I,
    ) {
        if self.wants(kind) {
            for p in points(self.q) {
                self.push(entity, kind, p);
            }
        }
    }

    /// 直前の点から決まる種類を積む。直前の点が無ければ何もしない。
    fn push_from_base<I: IntoIterator<Item = Point2>>(
        &mut self,
        entity: EntityId,
        kind: SnapKind,
        points: impl FnOnce(Point2) -> I,
    ) {
        if let Some(base) = self.q.from {
            self.push_all(entity, kind, |_| points(base.point));
        }
    }

    /// [`Self::push_from_base`] のうち、直前の点からまっすぐ下ろした足。直前の点と同じ所になるものは除く。
    fn push_feet<I: IntoIterator<Item = Point2>>(
        &mut self,
        entity: EntityId,
        kind: SnapKind,
        points: impl FnOnce(Point2) -> I,
    ) {
        let gap = self.q.radius * FOOT_GAP_RATIO;
        self.push_from_base(entity, kind, |base| {
            let far_enough = move |p: &Point2| p.dist(base) > gap;
            points(base).into_iter().filter(far_enough)
        });
    }
}

/// 図形 1 つぶんの、交点と挿入点のほかの候補を集める。
fn collect_point_candidates(out: &mut Found<'_>, id: EntityId, geom: &Geometry) {
    match geom {
        Geometry::Line(l) => {
            out.push_all(id, SnapKind::Endpoint, |_| [l.a, l.b]);
            out.push_all(id, SnapKind::Midpoint, |_| [l.midpoint()]);
            out.push_feet(id, SnapKind::Perpendicular, |base| {
                perpendicular_foot_on_line(l, base)
            });
            out.push_all(id, SnapKind::Nearest, |q| [l.closest_point(q.cursor)]);
        }
        Geometry::Circle(c) => {
            out.push(id, SnapKind::Center, c.center);
            out.push_all(id, SnapKind::Quadrant, |_| quadrants(c));
            let foot = |base| perpendicular_foot_on_circle(c, base);
            collect_round_from_base(out, id, || *c, foot, Some);
            out.push_all(id, SnapKind::Nearest, |q| [nearest_on_circle(c, q.cursor)]);
        }
        Geometry::Arc(a) => {
            let circle = Circle::new(a.center, a.radius);
            let on_arc = |p: &Point2| a.contains_angle((*p - a.center).angle());
            out.push_all(id, SnapKind::Endpoint, |_| [a.start_point(), a.end_point()]);
            out.push_all(id, SnapKind::Midpoint, |_| [a.mid_point()]);
            out.push(id, SnapKind::Center, a.center);
            out.push_all(id, SnapKind::Quadrant, |_| {
                quadrants(&circle).into_iter().filter(on_arc)
            });
            let foot = |base| perpendicular_foot_on_arc(a, base);
            collect_round_from_base(out, id, || circle, foot, |p| Some(p).filter(on_arc));
            out.push_all(id, SnapKind::Nearest, |q| [nearest_on_arc(a, q.cursor)]);
        }
        // 作図線は無限に伸びるので端点・中点・中心を持たない。
        // 垂線（基準点からの足）と最近点だけを候補にする。
        Geometry::Xline(x) => {
            out.push_feet(id, SnapKind::Perpendicular, |base| [x.closest_point(base)]);
            out.push_all(id, SnapKind::Nearest, |q| [x.closest_point(q.cursor)]);
        }
        Geometry::Polyline(pl) => {
            out.push_all(id, SnapKind::Endpoint, |_| pl.points());
            out.push_all(id, SnapKind::Centroid, |_| pl.centroid());
            out.push_all(id, SnapKind::Nearest, |q| nearest_on_polyline(pl, q.cursor));
            for s in pl.segments() {
                collect_segment_candidates(out, id, &s);
            }
        }
        // 字の線には止まらない（どの字の端かは図面では意味を持たず、候補が多すぎて邪魔になる）。
        Geometry::Text(t) => out.push(id, SnapKind::Insertion, t.position),
        // 測る点と、寸法線の端。並べて付ける寸法を、同じ線の上にそろえられる。
        Geometry::Dimension(d) => {
            out.push_all(id, SnapKind::Endpoint, |_| {
                d.shape.measured_points().into_iter().chain(d.line_ends())
            });
        }
        // 輪の頂点だけ。模様の線や縁の途中に止まると、下にある線を拾うのに邪魔になる。
        Geometry::Hatch(h) => {
            out.push_all(id, SnapKind::Endpoint, |_| {
                h.loops.iter().flat_map(Polyline::points)
            });
        }
        Geometry::Instance(_) => unreachable!("detect が、見えている中身へ展開してから渡す"),
    }
}

/// カーソルが `geom` に載っていれば、その候補を集めて真。
fn collect_if_pointed(out: &mut Found<'_>, id: EntityId, geom: &Geometry) -> bool {
    let (cursor, radius) = (out.q.cursor, out.q.radius);
    let is_near = |distance: f64| !gt_len(distance, radius);
    let is_pointed = match geom {
        Geometry::Line(l) => is_near(l.dist_to(cursor)),
        Geometry::Circle(c) => is_near(c.dist_to(cursor)),
        Geometry::Arc(a) => is_near(a.dist_to(cursor)),
        Geometry::Xline(x) => is_near(x.dist_to(cursor)),
        Geometry::Text(t) => is_near(t.dist_to(cursor)),
        Geometry::Dimension(d) => is_near(d.dist_to(cursor)),
        // 塗りの中ではなく、縁に載せたとき。
        Geometry::Hatch(h) => is_near(h.dist_to_edge(cursor)),
        Geometry::Polyline(pl) => {
            let mut is_pointed = false;
            for s in pl.segments().filter(|s| is_near(s.dist_to(cursor))) {
                is_pointed = true;
                out.push_all(id, SnapKind::Endpoint, |_| [s.start(), s.end()]);
                collect_segment_candidates(out, id, &s);
            }
            if is_pointed {
                out.push_all(id, SnapKind::Centroid, |_| pl.centroid());
            }
            return is_pointed;
        }
        Geometry::Instance(_) => unreachable!("見えている中身へ展開してから渡す"),
    };
    if is_pointed {
        collect_point_candidates(out, id, geom);
    }
    is_pointed
}

/// ポリラインの区間 1 つの、端点と最近点のほかの候補。
fn collect_segment_candidates(out: &mut Found<'_>, id: EntityId, s: &Segment) {
    out.push_all(id, SnapKind::Midpoint, |_| [s.midpoint()]);
    match s {
        Segment::Line(l) => {
            out.push_feet(id, SnapKind::Perpendicular, |base| {
                perpendicular_foot_on_line(l, base)
            });
        }
        // 円弧の区間は、円弧の図形と同じように拾える。
        Segment::Arc(a) => collect_arc_segment_candidates(out, id, a),
    }
}

/// ポリラインの円弧の区間の、中心・四半円点・垂線・接点。
fn collect_arc_segment_candidates(out: &mut Found<'_>, id: EntityId, a: &ArcSegment) {
    // 平らな円弧では、中心と半径から求めた点は誤差が大きい。弧の上のパラメータへ直して求め直す。
    let on_arc = |p: Point2| {
        let t = a.closest_param(p);
        in_unit_range(t).then(|| a.point_at(t.clamp(0.0, 1.0)))
    };
    let circle = || Circle::new(a.center(), a.radius());
    out.push_all(id, SnapKind::Center, |_| [a.center()]);
    out.push_all(id, SnapKind::Quadrant, |_| {
        quadrants(&circle()).into_iter().filter_map(on_arc)
    });
    let foot = |base| perpendicular_foot_on_arc_segment(a, base);
    collect_round_from_base(out, id, circle, foot, on_arc);
}

/// 円・円弧の、直前の点から決まる点（垂線の足と接点）。
///
/// `foot` は垂線の足を求める。`on_arc` は円周の上の点を受け取り、描いてある範囲の外なら `None` を返す。
///
/// 中心から円を広げている間（[`TangentBy::Circle`]）は、接する所が垂線の足と重なる。円どうしで知りたいのは
/// 接するかどうかなので、接点のほうだけを出す（接点を切っていれば垂線）。
fn collect_round_from_base(
    out: &mut Found<'_>,
    id: EntityId,
    circle: impl FnOnce() -> Circle,
    foot: impl FnOnce(Point2) -> Option<Point2>,
    on_arc: impl Fn(Point2) -> Option<Point2>,
) {
    let by = out.q.from.and_then(|from| from.tangent);
    match by.filter(|_| out.wants(SnapKind::Tangent)) {
        Some(TangentBy::Circle) => out.push_feet(id, SnapKind::Tangent, |base| {
            let points = touching_points(&circle(), base);
            points.into_iter().filter_map(on_arc)
        }),
        by => {
            out.push_feet(id, SnapKind::Perpendicular, foot);
            if by == Some(TangentBy::Line) {
                out.push_from_base(id, SnapKind::Tangent, |base| {
                    let points = tangent_points(&circle(), base);
                    points.into_iter().filter_map(on_arc)
                });
            }
        }
    }
}

/// 円の右・上・左・下の点。
fn quadrants(c: &Circle) -> [Point2; 4] {
    let r = c.radius;
    // 角度から求めると、上下の点の x が中心からわずかにずれる。
    [(r, 0.0), (0.0, r), (-r, 0.0), (0.0, -r)].map(|(x, y)| c.center + Vec2::new(x, y))
}

/// `base` から円へ引いた 2 本の接線が触れる点。`base` が円の内側か円周の上なら無い。
fn tangent_points(c: &Circle, base: Point2) -> Vec<Point2> {
    let to_base = base - c.center;
    let distance = to_base.len();
    if c.is_degenerate() || !gt_len(distance, c.radius) {
        return Vec::new();
    }
    let spread = (c.radius / distance).acos();
    [spread, -spread]
        .map(|turn| c.point_at_angle(to_base.angle() + turn))
        .to_vec()
}

/// `base` を中心とする円が `c` に接する所。近い側と遠い側の 2 つ。中心どうしが同じなら無い。
///
/// `base` から引いた線を直径とする円が `c` に接する所も、同じ 2 つになる。
fn touching_points(c: &Circle, base: Point2) -> Vec<Point2> {
    if c.is_degenerate() || is_zero_len(base.dist(c.center)) {
        return Vec::new();
    }
    let near = (base - c.center).angle();
    [near, near + PI].map(|a| c.point_at_angle(a)).to_vec()
}

/// パラメータ `t` が `[0, 1]` にトレランス込みで収まるか（線分の範囲判定用）。
///
/// `geom::intersect` の同名の内部ヘルパーと同じ考え方。あちらは非公開なので
/// ここで作り直す。
fn in_unit_range(t: f64) -> bool {
    !lt_len(t, 0.0) && !gt_len(t, 1.0)
}

/// 線分 `l` への `base` からの垂線の足。垂線の足が線分の範囲外なら `None`。
fn perpendicular_foot_on_line(l: &Line, base: Point2) -> Option<Point2> {
    let t = l.closest_param(base);
    if in_unit_range(t) {
        Some(l.point_at(t))
    } else {
        None
    }
}

/// 円 `c` の中心から `base` を通る直線が円周と交わる点。`base` が中心なら `None`。
fn perpendicular_foot_on_circle(c: &Circle, base: Point2) -> Option<Point2> {
    if is_zero_len(base.dist(c.center)) {
        return None;
    }
    let angle = (base - c.center).angle();
    Some(c.point_at_angle(angle))
}

/// 円弧 `a` の中心から `base` を通る直線が弧と交わる点。
/// `base` が中心の場合、または交点が掃引範囲外の場合は `None`。
fn perpendicular_foot_on_arc(a: &Arc, base: Point2) -> Option<Point2> {
    if is_zero_len(base.dist(a.center)) {
        return None;
    }
    let angle = (base - a.center).angle();
    if a.contains_angle(angle) {
        Some(Circle::new(a.center, a.radius).point_at_angle(angle))
    } else {
        None
    }
}

/// ポリラインの円弧の区間 `a` への `base` からの垂線の足。
/// `base` が中心の場合、または足が区間の範囲外の場合は `None`。
fn perpendicular_foot_on_arc_segment(a: &ArcSegment, base: Point2) -> Option<Point2> {
    if is_zero_len(base.dist(a.center())) {
        return None;
    }
    let t = a.closest_param(base);
    in_unit_range(t).then(|| a.point_at(t.clamp(0.0, 1.0)))
}

/// カーソルから円への最近点。
///
/// カーソルがちょうど中心と一致する場合、方向は不定だが `atan2(0, 0) = 0` により
/// 角度 0 の点を返す（NaN にはならない、決定的な挙動）。
fn nearest_on_circle(c: &Circle, cursor: Point2) -> Point2 {
    c.point_at_angle((cursor - c.center).angle())
}

/// カーソルから円弧への最近点。円としての最近点が掃引範囲外なら、
/// より近い方の端点にクランプする。
fn nearest_on_arc(a: &Arc, cursor: Point2) -> Point2 {
    let angle = (cursor - a.center).angle();
    if a.contains_angle(angle) {
        Circle::new(a.center, a.radius).point_at_angle(angle)
    } else {
        let sp = a.start_point();
        let ep = a.end_point();
        if !gt_len(cursor.dist(sp), cursor.dist(ep)) {
            sp
        } else {
            ep
        }
    }
}

/// カーソルからポリラインへの最近点。区間を持たない（頂点 0〜1）場合は `None`。
fn nearest_on_polyline(pl: &Polyline, cursor: Point2) -> Option<Point2> {
    let mut best: Option<(Point2, f64)> = None;
    for s in pl.segments() {
        let p = s.closest_point(cursor);
        let d = cursor.dist(p);
        best = match best {
            Some((_, bd)) if !gt_len(d, bd) => Some((p, d)),
            Some(b) => Some(b),
            None => Some((p, d)),
        };
    }
    best.map(|(p, _)| p)
}

/// 交点検出のために平坦化した図形。ポリラインは区間ごとの `Line` / `ArcSegment` になる。
#[derive(Clone, Copy, Debug)]
enum Curve {
    Line(Line),
    Circle(Circle),
    Arc(Arc),
    /// ポリラインの円弧の区間。`Arc`（中心・半径）へ直すと、平らな弧で交点がずれる
    /// （[`crate::geom::segment`]）ので、そのまま持つ。
    ArcSegment(ArcSegment),
    Xline(Xline),
}

impl Curve {
    /// 範囲。作図線は `area` の中だけで見る。
    fn bbox(&self, area: Aabb) -> Aabb {
        match self {
            Self::Line(l) => l.bbox(),
            Self::Circle(c) => c.bbox(),
            Self::Arc(a) => a.bbox(),
            Self::ArcSegment(a) => a.bbox(),
            Self::Xline(_) => area,
        }
    }

    fn dist_to(&self, p: Point2) -> f64 {
        match self {
            Self::Line(l) => l.dist_to(p),
            Self::Circle(c) => c.dist_to(p),
            Self::Arc(a) => a.dist_to(p),
            Self::ArcSegment(a) => a.dist_to(p),
            Self::Xline(x) => x.dist_to(p),
        }
    }
}

/// 図形を [`Curve`] へ平坦化して `out` に積む。`area` は、カーソルから `reach` の範囲。
///
/// 交点は組み合わせの数だけ計算する。カーソルに届かない線は候補になりえないので外す
/// （頂点の多い等高線どうしが重なる所で、マウスを動かすたびに何十万回も計算しないため）。
fn push_curves(
    id: EntityId,
    geom: &Geometry,
    cursor: Point2,
    reach: f64,
    area: Aabb,
    out: &mut Vec<(EntityId, Curve)>,
) {
    let curve = match geom {
        Geometry::Line(l) => Curve::Line(*l),
        Geometry::Circle(c) => Curve::Circle(*c),
        Geometry::Arc(a) => Curve::Arc(*a),
        Geometry::Xline(x) => Curve::Xline(*x),
        Geometry::Polyline(pl) => {
            for s in pl.segments().filter(|s| area.intersects(&s.bbox())) {
                out.push((
                    id,
                    match s {
                        Segment::Line(l) => Curve::Line(l),
                        Segment::Arc(a) => Curve::ArcSegment(a),
                    },
                ));
            }
            return;
        }
        // 字の線・寸法・塗りは交点の相手にしない。
        Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) => return,
        Geometry::Instance(_) => unreachable!("detect が、見えている中身へ展開してから渡す"),
    };
    if !gt_len(curve.dist_to(cursor), reach) {
        out.push((id, curve));
    }
}

/// 2 つの [`Curve`] の交点。
fn curve_intersect(a: &Curve, b: &Curve) -> Vec<Point2> {
    match (a, b) {
        (Curve::Line(l1), Curve::Line(l2)) => line_line(l1, l2),
        (Curve::Line(l), Curve::Circle(c)) | (Curve::Circle(c), Curve::Line(l)) => {
            line_circle(l, c)
        }
        (Curve::Line(l), Curve::Arc(ar)) | (Curve::Arc(ar), Curve::Line(l)) => line_arc(l, ar),
        (Curve::Circle(c1), Curve::Circle(c2)) => circle_circle(c1, c2),
        (Curve::Circle(c), Curve::Arc(ar)) | (Curve::Arc(ar), Curve::Circle(c)) => {
            circle_arc(c, ar)
        }
        (Curve::Arc(a1), Curve::Arc(a2)) => arc_arc(a1, a2),
        (Curve::Xline(x), Curve::Line(l)) | (Curve::Line(l), Curve::Xline(x)) => xline_line(x, l),
        (Curve::Xline(x), Curve::Circle(c)) | (Curve::Circle(c), Curve::Xline(x)) => {
            xline_circle(x, c)
        }
        (Curve::Xline(x), Curve::Arc(ar)) | (Curve::Arc(ar), Curve::Xline(x)) => xline_arc(x, ar),
        (Curve::Xline(x1), Curve::Xline(x2)) => xline_xline(x1, x2),
        (Curve::ArcSegment(s), Curve::Line(l)) | (Curve::Line(l), Curve::ArcSegment(s)) => {
            line_arc_segment(l, s)
        }
        (Curve::ArcSegment(s), Curve::Circle(c)) | (Curve::Circle(c), Curve::ArcSegment(s)) => {
            circle_arc_segment(c, s)
        }
        (Curve::ArcSegment(s), Curve::Arc(ar)) | (Curve::Arc(ar), Curve::ArcSegment(s)) => {
            arc_arc_segment(ar, s)
        }
        (Curve::ArcSegment(s), Curve::Xline(x)) | (Curve::Xline(x), Curve::ArcSegment(s)) => {
            xline_arc_segment(x, s)
        }
        (Curve::ArcSegment(s1), Curve::ArcSegment(s2)) => arc_segments(s1, s2),
    }
}

/// 近傍のエンティティ組の交点候補を集める。異なるエンティティ同士のみを対象にする
/// （同一エンティティの隣接セグメント同士が端点で「交わる」ことを交点として扱わないため）。
///
/// 範囲が離れた組は計算しない。大きく引いて見ると、カーソルのまわりに何千もの図形が入る。
///
/// 少なくとも片方が `is_pointed` の組だけを見て、候補はその図形のものにする。
fn collect_intersections(
    out: &mut Found<'_>,
    area: Aabb,
    curves: &[(EntityId, Curve)],
    is_pointed: impl Fn(&Curve) -> bool,
) {
    /// 範囲を広げる幅の、拾い半径に対する割合。端でぎりぎり触れる組を落とさないための余裕。
    const MARGIN_RATIO: f64 = 0.001;

    let margin = out.q.radius * MARGIN_RATIO;
    let mut boxed: Vec<(Aabb, EntityId, Curve, bool)> = curves
        .iter()
        .map(|(id, curve)| {
            let bbox = curve.bbox(area).expanded(margin);
            (bbox, *id, *curve, is_pointed(curve))
        })
        .collect();
    boxed.sort_by(|a, b| a.0.min.x.total_cmp(&b.0.min.x));
    for (i, (box_a, id_a, a, pointed_a)) in boxed.iter().enumerate() {
        let overlapping = boxed[i + 1..]
            .iter()
            .take_while(|(box_b, ..)| box_b.min.x <= box_a.max.x)
            .filter(|(box_b, id_b, _, pointed_b)| {
                id_a != id_b && (*pointed_a || *pointed_b) && box_a.intersects(box_b)
            });
        for (_, id_b, b, _) in overlapping {
            let id = if *pointed_a { id_a } else { id_b };
            for p in curve_intersect(a, b) {
                out.push(*id, SnapKind::Intersection, p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::AddEntities;
    use crate::entity::Entity;
    use crate::geom::tolerance::eq_len;
    use crate::geom::PolyVertex;
    use crate::layer::LayerId;
    use crate::snap::test_util::Lcg;
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    use std::time::{Duration, Instant};

    fn line_entity(a: (f64, f64), b: (f64, f64)) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1))),
            LayerId::ZERO,
        )
    }

    fn circle_entity(center: (f64, f64), r: f64) -> Entity {
        Entity::new(
            Geometry::Circle(Circle::new(Point2::new(center.0, center.1), r)),
            LayerId::ZERO,
        )
    }

    fn arc_entity(center: (f64, f64), r: f64, start: f64, end: f64) -> Entity {
        Entity::new(
            Geometry::Arc(Arc::new(Point2::new(center.0, center.1), r, start, end)),
            LayerId::ZERO,
        )
    }

    fn polyline_entity(verts: &[(f64, f64)], closed: bool) -> Entity {
        Entity::new(
            Geometry::Polyline(Polyline::new(
                verts.iter().map(|&(x, y)| Point2::new(x, y)).collect(),
                closed,
            )),
            LayerId::ZERO,
        )
    }

    fn doc_with(entities: Vec<Entity>) -> Document {
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many("TEST", entities)))
            .unwrap();
        doc
    }

    fn q(cursor: (f64, f64), radius: f64) -> SnapQuery {
        SnapQuery {
            cursor: Point2::new(cursor.0, cursor.1),
            radius,
            modes: SnapModes::all(),
            from: None,
        }
    }

    fn q_with_from(cursor: (f64, f64), radius: f64, from: (f64, f64)) -> SnapQuery {
        SnapQuery {
            from: Some(Point2::new(from.0, from.1).into()),
            ..q(cursor, radius)
        }
    }

    fn contains_point(cands: &[SnapCandidate], kind: SnapKind, p: (f64, f64)) -> bool {
        let p = Point2::new(p.0, p.1);
        cands.iter().any(|c| c.kind == kind && c.point.eq_tol(p))
    }

    // ---- 基本の候補生成 -----------------------------------------------------

    #[test]
    fn endpoint_on_line() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Endpoint, (0.0, 0.0)));
    }

    #[test]
    fn midpoint_on_line() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Midpoint, (5.0, 0.0)));
    }

    #[test]
    fn endpoint_on_arc() {
        let a = Arc::new(Point2::ORIGIN, 5.0, 0.0, PI);
        let doc = doc_with(vec![Entity::new(Geometry::Arc(a), LayerId::ZERO)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Endpoint, (5.0, 0.0)));
        let cands2 = detect(&doc, &idx, &q((-5.1, 0.1), 5.0));
        assert!(contains_point(&cands2, SnapKind::Endpoint, (-5.0, 0.0)));
    }

    #[test]
    fn midpoint_on_arc() {
        let a = Arc::new(Point2::ORIGIN, 5.0, 0.0, PI);
        let doc = doc_with(vec![Entity::new(Geometry::Arc(a), LayerId::ZERO)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.1, 5.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Midpoint, (0.0, 5.0)));
    }

    #[test]
    fn center_on_arc() {
        let doc = doc_with(vec![arc_entity((3.0, 4.0), 5.0, 0.0, PI)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((3.1, 4.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Center, (3.0, 4.0)));
    }

    #[test]
    fn center_on_circle() {
        let doc = doc_with(vec![circle_entity((2.0, 2.0), 3.0)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((2.1, 2.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Center, (2.0, 2.0)));
    }

    #[test]
    fn circle_has_no_endpoint_or_midpoint_candidates() {
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 5.0)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.0, 0.0), 5.0));
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Endpoint));
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Midpoint));
    }

    #[test]
    fn endpoint_on_polyline_every_vertex() {
        let doc = doc_with(vec![polyline_entity(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)],
            false,
        )]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((10.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Endpoint, (10.0, 0.0)));
    }

    #[test]
    fn midpoint_on_polyline_each_segment() {
        let doc = doc_with(vec![polyline_entity(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)],
            false,
        )]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Midpoint, (5.0, 0.0)));
        let cands2 = detect(&doc, &idx, &q((10.1, 5.1), 5.0));
        assert!(contains_point(&cands2, SnapKind::Midpoint, (10.0, 5.0)));
    }

    #[test]
    fn candidates_outside_radius_are_excluded() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        // カーソルは端点から半径よりずっと遠い。
        let cands = detect(&doc, &idx, &q((0.0, 0.0), 100.0));
        assert!(!cands.is_empty());
        let cands_far = detect(&doc, &idx, &q((0.0, 1000.0), 1.0));
        assert!(cands_far.is_empty());
    }

    // ---- 優先順位 -----------------------------------------------------------

    #[test]
    fn detect_orders_by_priority_when_coincident_distance() {
        // 端点かつ (別の要素の) 中心が同じ座標に重なるケース。
        let doc = doc_with(vec![
            line_entity((0.0, 0.0), (10.0, 0.0)),
            circle_entity((0.0, 0.0), 3.0),
        ]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.0, 0.0), 1.0));
        assert!(cands.len() >= 2);
        // 先頭は Endpoint（Center より優先度が高い）。
        assert_eq!(cands[0].kind, SnapKind::Endpoint);
    }

    #[test]
    fn detect_best_returns_first_of_detect() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let query = q((0.1, 0.1), 5.0);
        let all = detect(&doc, &idx, &query);
        let best = detect_best(&doc, &idx, &query);
        assert_eq!(best, all.into_iter().next());
    }

    #[test]
    fn modes_disable_specific_kind() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let mut modes = SnapModes::all();
        modes.set(SnapKind::Endpoint, false);
        let query = SnapQuery {
            cursor: Point2::new(0.1, 0.1),
            radius: 5.0,
            modes,
            from: None,
        };
        let cands = detect(&doc, &idx, &query);
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Endpoint));
    }

    // ---- 交点 -----------------------------------------------------------

    #[test]
    fn intersection_line_line() {
        let doc = doc_with(vec![
            line_entity((0.0, 0.0), (10.0, 10.0)),
            line_entity((0.0, 10.0), (10.0, 0.0)),
        ]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.1, 5.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Intersection, (5.0, 5.0)));
    }

    #[test]
    fn intersection_line_circle() {
        let doc = doc_with(vec![
            line_entity((-10.0, 0.0), (10.0, 0.0)),
            circle_entity((0.0, 0.0), 5.0),
        ]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((5.1, 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Intersection, (5.0, 0.0)));
    }

    #[test]
    fn intersection_circle_circle() {
        let doc = doc_with(vec![
            circle_entity((-1.0, 0.0), 2.0),
            circle_entity((1.0, 0.0), 2.0),
        ]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.0, 1.7), 5.0));
        assert!(cands.iter().any(|c| c.kind == SnapKind::Intersection));
    }

    #[test]
    fn intersection_line_arc() {
        // 上半円の円弧と、それを貫く水平線分。
        let doc = doc_with(vec![
            arc_entity((0.0, 0.0), 5.0, 0.0, PI),
            line_entity((-10.0, 3.0), (10.0, 3.0)),
        ]);
        let idx = SpatialIndex::build(&doc);
        let x = (25.0_f64 - 9.0).sqrt(); // r=5, y=3 -> x=4
        let cands = detect(&doc, &idx, &q((x + 0.1, 3.1), 5.0));
        assert!(cands.iter().any(|c| c.kind == SnapKind::Intersection
            && eq_len(c.point.y, 3.0)
            && c.point.x > 0.0));
    }

    #[test]
    fn intersection_skips_same_entity_adjacent_segments() {
        // 同一ポリラインの隣接セグメントの共有端点は Intersection として重複計上しない。
        let doc = doc_with(vec![polyline_entity(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)],
            false,
        )]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((10.1, 0.1), 5.0));
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Intersection));
    }

    // ---- 垂線 -----------------------------------------------------------

    #[test]
    fn perpendicular_none_when_from_is_none() {
        let doc = doc_with(vec![line_entity((0.0, -10.0), (0.0, 10.0))]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.1, 0.1), 5.0));
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Perpendicular));
    }

    #[test]
    fn perpendicular_foot_on_line_within_segment() {
        let doc = doc_with(vec![line_entity((0.0, -10.0), (0.0, 10.0))]);
        let idx = SpatialIndex::build(&doc);
        let query = q_with_from((0.1, 5.1), 5.0, (5.0, 5.0));
        let cands = detect(&doc, &idx, &query);
        assert!(contains_point(&cands, SnapKind::Perpendicular, (0.0, 5.0)));
    }

    #[test]
    fn perpendicular_skipped_when_foot_outside_segment() {
        // 線分は y in [-10, 10]。基準点 (5, 100) からの垂線の足は (0, 100) で範囲外。
        let doc = doc_with(vec![line_entity((0.0, -10.0), (0.0, 10.0))]);
        let idx = SpatialIndex::build(&doc);
        let query = SnapQuery {
            cursor: Point2::new(0.0, 100.0),
            radius: 200.0,
            modes: SnapModes::all(),
            from: Some(Point2::new(5.0, 100.0).into()),
        };
        let cands = detect(&doc, &idx, &query);
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Perpendicular));
    }

    #[test]
    fn perpendicular_on_circle() {
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 5.0)]);
        let idx = SpatialIndex::build(&doc);
        let query = q_with_from((5.1, 0.1), 5.0, (20.0, 0.0));
        let cands = detect(&doc, &idx, &query);
        assert!(contains_point(&cands, SnapKind::Perpendicular, (5.0, 0.0)));
    }

    #[test]
    fn perpendicular_on_arc() {
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 5.0, 0.0, PI)]);
        let idx = SpatialIndex::build(&doc);
        let query = q_with_from((0.1, 5.1), 5.0, (0.0, 20.0));
        let cands = detect(&doc, &idx, &query);
        assert!(contains_point(&cands, SnapKind::Perpendicular, (0.0, 5.0)));
    }

    #[test]
    fn perpendicular_on_arc_skipped_outside_sweep() {
        // 下半分方向 (0,-20) からの垂線の足は (0,-5) だが、上半円の弧の掃引範囲外。
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 5.0, 0.0, PI)]);
        let idx = SpatialIndex::build(&doc);
        let query = SnapQuery {
            cursor: Point2::new(0.0, -5.0),
            radius: 5.0,
            modes: SnapModes::all(),
            from: Some(Point2::new(0.0, -20.0).into()),
        };
        let cands = detect(&doc, &idx, &query);
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Perpendicular));
    }

    #[test]
    fn perpendicular_skipped_when_base_is_circle_center() {
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 5.0)]);
        let idx = SpatialIndex::build(&doc);
        let query = q_with_from((5.0, 0.0), 5.0, (0.0, 0.0));
        let cands = detect(&doc, &idx, &query);
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Perpendicular));
    }

    #[test]
    fn perpendicular_on_polyline_segment() {
        let doc = doc_with(vec![polyline_entity(&[(0.0, -10.0), (0.0, 10.0)], false)]);
        let idx = SpatialIndex::build(&doc);
        let query = q_with_from((0.1, 5.1), 5.0, (5.0, 5.0));
        let cands = detect(&doc, &idx, &query);
        assert!(contains_point(&cands, SnapKind::Perpendicular, (0.0, 5.0)));
    }

    // ---- 最近点 -----------------------------------------------------------

    #[test]
    fn nearest_on_line() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((3.0, 2.0), 5.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (3.0, 0.0)));
    }

    #[test]
    fn nearest_on_circle() {
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 5.0)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((10.0, 0.0), 6.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (5.0, 0.0)));
    }

    #[test]
    fn nearest_on_arc_clamps_to_sweep() {
        // 上半円弧。カーソルが下方向 (掃引範囲外) にあると、最近点は近い方の端点にクランプされる。
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 5.0, 0.0, PI)]);
        let idx = SpatialIndex::build(&doc);
        // 円としての最近点は (5,0) 付近の方向だが、下方向 (5, -1) からは
        // 掃引範囲外なので端点 (5, 0) にクランプされるはず。
        let cands = detect(&doc, &idx, &q((6.0, -0.5), 5.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (5.0, 0.0)));
    }

    #[test]
    fn nearest_on_arc_inside_sweep_projects_normally() {
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 5.0, 0.0, PI)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.0, 10.0), 6.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (0.0, 5.0)));
    }

    #[test]
    fn nearest_on_polyline() {
        let doc = doc_with(vec![polyline_entity(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)],
            false,
        )]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((3.0, 2.0), 5.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (3.0, 0.0)));
    }

    // ---- レイヤ・空文書 -----------------------------------------------------

    #[test]
    fn invisible_layer_entity_produces_no_candidates() {
        use crate::layer::{AciColor, Layer};

        #[derive(Debug)]
        struct AddHiddenLayer {
            name: &'static str,
        }
        impl crate::command::Command for AddHiddenLayer {
            fn execute(
                &mut self,
                ctx: &mut crate::command::EditCtx<'_>,
            ) -> crate::error::Result<()> {
                let id = ctx.add_layer(Layer::new(self.name, AciColor::WHITE));
                ctx.layer_mut(id)?.visible = false;
                Ok(())
            }
            fn undo(&mut self, _ctx: &mut crate::command::EditCtx<'_>) -> crate::error::Result<()> {
                Ok(())
            }
            fn name(&self) -> &'static str {
                "TEST_HIDDEN_LAYER"
            }
        }

        let mut doc = Document::new();
        doc.apply(Box::new(AddHiddenLayer { name: "HIDDEN" }))
            .unwrap();
        let hidden = doc.layers().by_name("HIDDEN").unwrap();
        let mut e = line_entity((0.0, 0.0), (10.0, 0.0));
        e.layer = hidden;
        doc.apply(Box::new(AddEntities::one("LINE", e))).unwrap();

        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.0, 0.0), 5.0));
        assert!(cands.is_empty());
    }

    /// インスタンスは、見えている中身だけにスナップする。隠したレイヤの中身は、端点も中心も、ほかの図形との
    /// 交点も出ない。
    #[test]
    fn only_the_shown_contents_of_an_instance_are_found() {
        use crate::command::{AddLayer, DefineComponent, InsertInstance, SetLayerProperties};
        use crate::component::Placement;
        use crate::layer::AciColor;

        // 作図線 x = 20 は、置いた先の線分とも円とも交わる。
        let mut doc = doc_with(vec![Entity::new(
            Geometry::Xline(Xline::vertical(Point2::new(20.0, 0.0))),
            LayerId::ZERO,
        )]);
        doc.apply(Box::new(AddLayer::new("寸法", AciColor::WHITE)))
            .unwrap();
        let notes = doc.layers().by_name("寸法").unwrap();
        let mut circle = circle_entity((10.0, 5.0), 2.0);
        circle.layer = notes;
        // 円は 2 本の線分の間にあるので、隠しても、見えている中身の範囲には入っている。
        let contents = vec![
            line_entity((5.0, 0.0), (15.0, 0.0)),
            line_entity((5.0, 10.0), (15.0, 10.0)),
            circle,
        ];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).unwrap();
        let part = doc.definitions().by_name("部品").unwrap();
        let at = Placement::at(Point2::new(10.0, 0.0));
        let insert = InsertInstance::new("INSERT", part, at, LayerId::ZERO);
        doc.apply(Box::new(insert)).unwrap();

        let found = |doc: &Document, kind, at: (f64, f64)| {
            let idx = SpatialIndex::build(doc);
            contains_point(&detect(doc, &idx, &q(at, 0.5)), kind, at)
        };
        let of_the_line = [
            (SnapKind::Endpoint, (15.0, 0.0)),
            (SnapKind::Intersection, (20.0, 0.0)),
        ];
        let of_the_circle = [
            (SnapKind::Center, (20.0, 5.0)),
            (SnapKind::Intersection, (20.0, 7.0)),
        ];
        for (kind, at) in of_the_line.into_iter().chain(of_the_circle) {
            assert!(found(&doc, kind, at), "{kind:?} {at:?}");
        }
        doc.apply(Box::new(SetLayerProperties::new(notes).visible(false)))
            .unwrap();
        for (kind, at) in of_the_line {
            assert!(found(&doc, kind, at), "見えている線分の {kind:?}");
        }
        for (kind, at) in of_the_circle {
            assert!(!found(&doc, kind, at), "隠した円の {kind:?}");
        }
    }

    #[test]
    fn detect_on_empty_document_returns_empty() {
        let doc = Document::new();
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.0, 0.0), 5.0));
        assert!(cands.is_empty());
    }

    #[test]
    fn radius_zero_only_matches_exact_point() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (10.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        let exact = detect(&doc, &idx, &q((0.0, 0.0), 0.0));
        assert!(contains_point(&exact, SnapKind::Endpoint, (0.0, 0.0)));

        // カーソルが線分から離れていれば（Nearest も含めて）半径 0 では何も拾わない。
        // (0.5, 0.0) のように線上の点を選ぶと Nearest がカーソルそのものを
        // 距離 0 で拾ってしまうため、意図的に線分から外れた点を使う。
        let miss = detect(&doc, &idx, &q((0.5, 1.0), 0.0));
        assert!(miss.is_empty());
    }

    #[test]
    fn large_coordinates_detection() {
        let doc = doc_with(vec![line_entity((1e6, 1e6), (1e6 + 10.0, 1e6))]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((1e6 + 0.1, 1e6 + 0.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Endpoint, (1e6, 1e6)));
    }

    #[test]
    fn arc_start_and_end_points_use_perpendicular_direction() {
        // sanity: `FRAC_PI_2` を使った 1/4 円でも中点・端点が正しく出ること。
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 4.0, 0.0, FRAC_PI_2)]);
        let idx = SpatialIndex::build(&doc);
        let cands = detect(&doc, &idx, &q((0.1, 4.1), 5.0));
        assert!(contains_point(&cands, SnapKind::Endpoint, (0.0, 4.0)));
    }

    // ---- ランダム化・大量データ ---------------------------------------------

    #[test]
    fn randomized_nearest_is_always_within_radius() {
        let mut rng = Lcg::new(99);
        let mut entities = Vec::new();
        for _ in 0..100 {
            let x = rng.next_f64(-500.0, 500.0);
            let y = rng.next_f64(-500.0, 500.0);
            entities.push(line_entity((x, y), (x + 10.0, y)));
        }
        let doc = doc_with(entities);
        let idx = SpatialIndex::build(&doc);

        for _ in 0..20 {
            let cursor = (rng.next_f64(-500.0, 500.0), rng.next_f64(-500.0, 500.0));
            let cands = detect(&doc, &idx, &q(cursor, 50.0));
            for c in &cands {
                assert!(!gt_len(c.distance, 50.0), "半径外の候補が混入した: {c:?}");
            }
        }
    }

    /// 性能確認（受け入れ基準）: 10,000 エンティティに対して 1 回の検出が
    /// 平均 16ms 未満であること。
    ///
    /// デバッグビルドは最適化が効かないため実測値は悲観的（release よりかなり遅い）。
    /// アサーションは複数回の平均で判定しており、単発のブレでは落ちない。
    #[test]
    fn snap_detection_meets_frame_budget() {
        let mut rng = Lcg::new(2024);
        let mut entities = Vec::with_capacity(10_000);
        for i in 0..10_000u32 {
            let cx = rng.next_f64(-1e5, 1e5);
            let cy = rng.next_f64(-1e5, 1e5);
            let geom = match i % 4 {
                0 => Geometry::Line(Line::new(
                    Point2::new(cx, cy),
                    Point2::new(cx + 10.0, cy + 10.0),
                )),
                1 => Geometry::Circle(Circle::new(Point2::new(cx, cy), 5.0)),
                2 => Geometry::Arc(Arc::new(Point2::new(cx, cy), 5.0, 0.0, PI)),
                _ => Geometry::Polyline(Polyline::new(
                    vec![
                        Point2::new(cx, cy),
                        Point2::new(cx + 5.0, cy),
                        Point2::new(cx + 5.0, cy + 5.0),
                    ],
                    false,
                )),
            };
            entities.push(Entity::new(geom, LayerId::ZERO));
        }
        let doc = doc_with(entities);
        let index = SpatialIndex::build(&doc);
        assert_eq!(index.len(), 10_000);

        let iterations = 100u32;
        let mut total = Duration::ZERO;
        for _ in 0..iterations {
            let cursor = (rng.next_f64(-1e5, 1e5), rng.next_f64(-1e5, 1e5));
            let query = SnapQuery {
                cursor: Point2::new(cursor.0, cursor.1),
                radius: 50.0,
                modes: SnapModes::all(),
                from: Some(Point2::new(cursor.0 - 20.0, cursor.1).into()),
            };
            let start = Instant::now();
            let _ = detect(&doc, &index, &query);
            total += start.elapsed();
        }
        let avg = total / iterations;
        println!("snap detect average over {iterations} iterations: {avg:?}");
        assert!(
            avg.as_millis() < 16,
            "average snap detection took {avg:?}, expected < 16ms"
        );
    }

    // ---- ポリラインの円弧の区間 ------------------------------------------------

    fn bent_entity(verts: &[(f64, f64, f64)], closed: bool) -> Entity {
        let vertices = verts
            .iter()
            .map(|&(x, y, bulge)| PolyVertex::new(Point2::new(x, y), bulge))
            .collect();
        Entity::new(
            Geometry::Polyline(Polyline::with_bulges(vertices, closed)),
            LayerId::ZERO,
        )
    }

    /// 原点を中心にした半径 5 の半円（下側）と、右端から上へ伸びる線。
    fn hook() -> Entity {
        bent_entity(
            &[(-5.0, 0.0, 1.0), (5.0, 0.0, 0.0), (5.0, 10.0, 0.0)],
            false,
        )
    }

    /// 端点・中点・中心が、円弧の図形と同じように拾える。中点は弦でなく弧の上。
    #[test]
    fn points_of_a_polyline_arc_are_found() {
        let doc = doc_with(vec![hook()]);
        let idx = SpatialIndex::build(&doc);
        let near = |x: f64, y: f64| detect(&doc, &idx, &q((x, y), 1.0));
        assert!(contains_point(
            &near(-4.9, 0.1),
            SnapKind::Endpoint,
            (-5.0, 0.0)
        ));
        assert!(contains_point(
            &near(5.1, 0.1),
            SnapKind::Endpoint,
            (5.0, 0.0)
        ));
        assert!(contains_point(
            &near(0.1, -5.1),
            SnapKind::Midpoint,
            (0.0, -5.0)
        ));
        assert!(contains_point(
            &near(5.1, 4.9),
            SnapKind::Midpoint,
            (5.0, 5.0)
        ));
        let at_center = near(0.1, 0.1);
        assert!(contains_point(&at_center, SnapKind::Center, (0.0, 0.0)));
        assert!(
            !at_center.iter().any(|c| c.kind == SnapKind::Midpoint),
            "弦の中点は拾わない: {at_center:?}"
        );
    }

    #[test]
    fn nearest_and_perpendicular_reach_the_polyline_arc() {
        let doc = doc_with(vec![hook()]);
        let idx = SpatialIndex::build(&doc);
        // 3:4:5 の向きの、弧のすぐ外。
        let cands = detect(&doc, &idx, &q((3.3, -4.4), 1.0));
        assert!(contains_point(&cands, SnapKind::Nearest, (3.0, -4.0)));
        // 内側の点からの垂線の足。中心から見た向きの弧の上。
        let cands = detect(&doc, &idx, &q_with_from((3.0, -4.2), 1.0, (0.6, -0.8)));
        assert!(contains_point(&cands, SnapKind::Perpendicular, (3.0, -4.0)));
        // 弧の無い側（上）へは垂線が無い。直線の区間への垂線だけが残る。
        let cands = detect(&doc, &idx, &q_with_from((5.0, 3.0), 9.0, (0.0, 3.0)));
        let feet: Vec<_> = cands
            .iter()
            .filter(|c| c.kind == SnapKind::Perpendicular)
            .map(|c| c.point)
            .collect();
        assert_eq!(feet, vec![Point2::new(5.0, 3.0)]);
        // 基準点が中心なら、弧への足は決まらない。
        let cands = detect(&doc, &idx, &q_with_from((0.0, -5.0), 1.0, (0.0, 0.0)));
        assert!(!cands.iter().any(|c| c.kind == SnapKind::Perpendicular));
    }

    /// 円弧の区間と、線分・円・円弧・作図線・別のポリラインの円弧の区間との交点。
    #[test]
    fn polyline_arcs_intersect_every_kind() {
        let y = 18.75_f64.sqrt();
        let xline = Xline::new(Point2::new(100.0, -3.0), Vec2::X).expect("非ゼロ");
        for (other, at, what) in [
            (
                line_entity((-10.0, -3.0), (0.0, -3.0)),
                (-4.0, -3.0),
                "線分",
            ),
            (circle_entity((5.0, 0.0), 5.0), (2.5, -y), "円"),
            (arc_entity((5.0, 0.0), 5.0, PI, 0.0), (2.5, -y), "円弧"),
            (
                Entity::new(Geometry::Xline(xline), LayerId::ZERO),
                (4.0, -3.0),
                "作図線",
            ),
            (
                bent_entity(&[(0.0, 0.0, 1.0), (10.0, 0.0, 0.0)], false),
                (2.5, -y),
                "ポリライン",
            ),
        ] {
            for swapped in [false, true] {
                let mut pair = vec![hook(), other.clone()];
                if swapped {
                    pair.reverse();
                }
                let doc = doc_with(pair);
                let idx = SpatialIndex::build(&doc);
                let cands = detect(&doc, &idx, &q((at.0 + 0.1, at.1 + 0.1), 0.5));
                assert!(
                    contains_point(&cands, SnapKind::Intersection, at),
                    "{what}（順番を入れ替え: {swapped}）: {cands:?}"
                );
            }
        }
    }

    /// 頂点の多いポリラインどうしが重なっていても、カーソルに届く区間だけで交点を求める。
    #[test]
    fn dense_polylines_do_not_slow_down_intersections() {
        // 半径 5 の弧が 2000 個つながった波線を 2 本、横にずらして重ねる。
        let wave = |shift: f64| {
            let vertices: Vec<_> = (0..2001_u32)
                .map(|i| {
                    let bulge = if i % 2 == 0 { 0.5 } else { -0.5 };
                    (f64::from(i) * 8.0 + shift, 0.0, bulge)
                })
                .collect();
            bent_entity(&vertices, false)
        };
        let doc = doc_with(vec![wave(0.0), wave(3.0)]);
        let idx = SpatialIndex::build(&doc);
        let start = Instant::now();
        let cands = detect(&doc, &idx, &q((8000.0, 0.5), 5.0));
        let elapsed = start.elapsed();
        assert!(
            cands.iter().any(|c| c.kind == SnapKind::Intersection),
            "交点が見つかるはず"
        );
        // 全部の組（400 万）を計算すると、デバッグビルドで数秒かかる。
        assert!(elapsed.as_millis() < 200, "{elapsed:?} かかった");
    }

    // ---- 図心・四半円点・挿入点・接点と、選び方（ADR-0055） ----------------------

    /// `kind` の候補の点。
    fn points_of(doc: &Document, kind: SnapKind, query: SnapQuery) -> Vec<Point2> {
        let query = SnapQuery {
            modes: SnapModes::only(kind),
            ..query
        };
        let found = detect(doc, &SpatialIndex::build(doc), &query);
        assert!(found.iter().all(|c| c.kind == kind), "{found:?}");
        found.into_iter().map(|c| c.point).collect()
    }

    fn assert_points(got: &[Point2], want: &[(f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}（期待: {want:?}）");
        for (x, y) in want {
            let want = Point2::new(*x, *y);
            assert!(
                got.iter().any(|p| p.eq_tol(want)),
                "{want:?} が無い: {got:?}"
            );
        }
    }

    /// 図心と中心は、線から離れていても重心・中心のそばなら拾える。線のそばでは拾わない。
    #[test]
    fn the_centroid_is_found_far_from_the_lines() {
        let square = polyline_entity(
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)],
            true,
        );
        let doc = doc_with(vec![square, circle_entity((300.0, 0.0), 80.0)]);
        let at = |kind, x, y| points_of(&doc, kind, q((x, y), 5.0));
        assert_points(&at(SnapKind::Centroid, 52.0, 31.0), &[(50.0, 30.0)]);
        assert_points(&at(SnapKind::Centroid, 50.0, 1.0), &[]);
        assert_points(&at(SnapKind::Center, 302.0, 1.0), &[(300.0, 0.0)]);
        assert_points(&at(SnapKind::Center, 380.0, 0.0), &[]);
    }

    #[test]
    fn an_open_polyline_has_no_centroid_to_snap_to() {
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let doc = doc_with(vec![polyline_entity(&corners, false)]);
        let got = points_of(&doc, SnapKind::Centroid, q((5.0, 5.0), 50.0));
        assert_points(&got, &[]);
    }

    #[test]
    fn quadrants_are_the_four_points_on_the_axes() {
        let all = [(15.0, 0.0), (10.0, 5.0), (5.0, 0.0), (10.0, -5.0)];
        let query = q((10.0, 0.0), 50.0);
        let circle = doc_with(vec![circle_entity((10.0, 0.0), 5.0)]);
        let got = points_of(&circle, SnapKind::Quadrant, query);
        assert_points(&got, &all);
        // 上下の点の x は、中心とビット単位で同じ。
        assert_eq!(got.iter().filter(|p| p.x == 10.0).count(), 2);

        // 円弧は、描いてある範囲の中だけ。端点と重なるものも含む。
        let arc = doc_with(vec![arc_entity((10.0, 0.0), 5.0, FRAC_PI_4, PI)]);
        let got = points_of(&arc, SnapKind::Quadrant, query);
        assert_points(&got, &[(10.0, 5.0), (5.0, 0.0)]);

        // ポリラインの円弧の区間も同じ。右から左への、下へふくらむ半円と、それを閉じる弦。
        let bent = doc_with(vec![Entity::new(
            Geometry::Polyline(Polyline::with_bulges(
                vec![
                    PolyVertex::new(Point2::new(5.0, 0.0), 1.0),
                    PolyVertex::new(Point2::new(15.0, 0.0), 0.0),
                ],
                true,
            )),
            LayerId::ZERO,
        )]);
        let got = points_of(&bent, SnapKind::Quadrant, query);
        assert_points(&got, &[(5.0, 0.0), (10.0, -5.0), (15.0, 0.0)]);
    }

    /// 接点。`from` から見た線が半径と直角になり、直前の点が無い・円の内側・円周の上なら出ない。
    #[test]
    fn tangent_points_touch_the_circle_at_right_angles() {
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 3.0)]);
        let everywhere = |from| SnapQuery {
            from,
            ..q((0.0, 0.0), 50.0)
        };
        let from = |x, y| everywhere(Some(Point2::new(x, y).into()));
        let got = points_of(&doc, SnapKind::Tangent, from(5.0, 0.0));
        assert_points(&got, &[(1.8, 2.4), (1.8, -2.4)]);
        for none in [
            everywhere(None),
            from(1.0, 1.0),
            from(3.0, 0.0),
            from(0.0, 0.0),
        ] {
            assert_points(&points_of(&doc, SnapKind::Tangent, none), &[]);
        }

        // 円弧は、描いてある範囲の中だけ。ポリラインの円弧の区間も同じ。
        let bent = PolyVertex::new(Point2::new(3.0, 0.0), 1.0);
        let end = PolyVertex::new(Point2::new(-3.0, 0.0), 0.0);
        for upper_half in [
            arc_entity((0.0, 0.0), 3.0, 0.0, PI),
            Entity::new(
                Geometry::Polyline(Polyline::with_bulges(vec![bent, end], false)),
                LayerId::ZERO,
            ),
        ] {
            let doc = doc_with(vec![upper_half]);
            let got = points_of(&doc, SnapKind::Tangent, from(5.0, 0.0));
            assert_points(&got, &[(1.8, 2.4)]);
        }
    }

    /// 円を引いている間の接点は、できる円が実際に触れる所。近い側と遠い側があり、垂線は重ねて出さない。
    #[test]
    fn a_circle_being_drawn_touches_the_target_at_its_tangent_points() {
        let from = |x, y| {
            Some(SnapBase {
                point: Point2::new(x, y),
                tangent: Some(TangentBy::Circle),
            })
        };
        let at = |doc: &Document, kind, base| {
            let query = SnapQuery {
                from: base,
                ..q((0.0, 0.0), 50.0)
            };
            points_of(doc, kind, query)
        };
        let target = Circle::new(Point2::ORIGIN, 30.0);
        let doc = doc_with(vec![circle_entity((0.0, 0.0), 30.0)]);
        // 外から・中から。
        for (x, y) in [(120.0, 50.0), (-7.0, 11.0)] {
            let points = at(&doc, SnapKind::Tangent, from(x, y));
            assert_eq!(points.len(), 2, "{points:?}");
            let center = Point2::new(x, y);
            // 円どうしが接するのは、中心の間が、半径の和（外から）か差（中から）のとき。
            let touches = |drawn: &Circle| {
                let apart = drawn.center.dist(target.center);
                let (r, target) = (drawn.radius, target.radius);
                eq_len(apart, r + target) || eq_len(apart, (r - target).abs())
            };
            for p in points {
                assert!(eq_len(p.dist(target.center), target.radius), "縁の上");
                assert!(touches(&Circle::new(center, center.dist(p))), "{p:?}");
                // 直径の端から引いた円も、同じ所で触れる。
                let by_diameter = Circle::new(center.lerp(p, 0.5), center.dist(p) / 2.0);
                assert!(touches(&by_diameter), "2P: {p:?}");
            }
        }
        // 中心が同じ円には触れない。相手の円周の上から引けば、反対側だけ。
        assert_points(&at(&doc, SnapKind::Tangent, from(0.0, 0.0)), &[]);
        let across = at(&doc, SnapKind::Tangent, from(30.0, 0.0));
        assert_points(&across, &[(-30.0, 0.0)]);

        // 円弧は、描いてある範囲の中だけ。
        let upper = doc_with(vec![arc_entity((0.0, 0.0), 30.0, 0.0, PI)]);
        let got = at(&upper, SnapKind::Tangent, from(0.0, -40.0));
        assert_points(&got, &[(0.0, 30.0)]);

        // 種類を絞らなければ、同じ所を「接点」とだけ言う。接点を切っていれば垂線。
        let mut query = SnapQuery {
            from: from(100.0, 0.0),
            ..q((29.0, 8.0), 9.0)
        };
        let index = SpatialIndex::build(&doc);
        query.modes.set(SnapKind::Quadrant, false);
        let kinds = |query: &SnapQuery| -> Vec<_> {
            let found = detect(&doc, &index, query).into_iter();
            found.map(|c| c.kind).collect()
        };
        assert_eq!(kinds(&query), [SnapKind::Tangent, SnapKind::Nearest]);
        query.modes.set(SnapKind::Tangent, false);
        assert_eq!(kinds(&query), [SnapKind::Perpendicular, SnapKind::Nearest]);
        // 接点が決まらない引き方なら、どこにも出さない。
        query.modes = SnapModes::only(SnapKind::Tangent);
        query.from = from(100.0, 0.0).map(|base| SnapBase {
            tangent: None,
            ..base
        });
        assert_eq!(kinds(&query), []);
    }

    /// 線の上（か、すぐそば）から引き始めたとき、始点と同じ所になる垂線の足は出さない。
    #[test]
    fn a_perpendicular_foot_at_the_start_point_is_left_out() {
        let slanted = Line::new(Point2::new(-300.0, -100.0), Point2::new(500.0, 200.0));
        let shapes = [
            Geometry::Line(slanted),
            Geometry::Xline(Xline::vertical(Point2::ORIGIN)),
            Geometry::Circle(Circle::new(Point2::new(-40.0, 0.0), 40.0)),
        ];
        let starts = [slanted.point_at(0.37), Point2::ORIGIN, Point2::ORIGIN];
        for (geom, start) in shapes.into_iter().zip(starts) {
            let doc = doc_with(vec![Entity::new(geom.clone(), LayerId::ZERO)]);
            let index = SpatialIndex::build(&doc);
            let feet = |off: f64| {
                let query = SnapQuery {
                    modes: SnapModes::only(SnapKind::Perpendicular),
                    from: Some((start + Vec2::new(off, 0.0)).into()),
                    ..q((start.x, start.y), 10.0)
                };
                detect(&doc, &index, &query).len()
            };
            assert_eq!([feet(0.0), feet(1.0)], [0, 0], "{geom:?}");
            assert_eq!(feet(9.0), 1, "離れて始めれば出る: {geom:?}");
        }
    }

    /// 回したインスタンスの中の円の四半円点は、図面の軸に対しての 4 点。挿入点は、中身から離れていても
    /// 拾え、中身が全部隠れていれば出ない。
    #[test]
    fn an_instance_offers_its_insertion_point_and_quadrants_on_the_drawing_axes() {
        use crate::command::{DefineComponent, InsertInstance, SetLayerProperties};
        use crate::component::Placement;

        let mut doc = Document::new();
        let contents = vec![circle_entity((100.0, 0.0), 5.0)];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).unwrap();
        let part = doc.definitions().by_name("部品").unwrap();
        let placement = Placement::new(Point2::new(20.0, 0.0), FRAC_PI_4, 1.0, false).unwrap();
        let insert = InsertInstance::new("INSERT", part, placement, LayerId::ZERO);
        doc.apply(Box::new(insert)).unwrap();

        let center = Point2::new(20.0, 0.0) + Vec2::polar(FRAC_PI_4, 100.0);
        let near_center = q((center.x, center.y), 6.0);
        let got = points_of(&doc, SnapKind::Quadrant, near_center);
        assert_points(
            &got,
            &[
                (center.x + 5.0, center.y),
                (center.x - 5.0, center.y),
                (center.x, center.y + 5.0),
                (center.x, center.y - 5.0),
            ],
        );
        let at_base = q((21.0, 1.0), 5.0);
        assert_points(
            &points_of(&doc, SnapKind::Insertion, at_base),
            &[(20.0, 0.0)],
        );
        doc.apply(Box::new(
            SetLayerProperties::new(LayerId::ZERO).visible(false),
        ))
        .unwrap();
        assert_points(&points_of(&doc, SnapKind::Insertion, at_base), &[]);
    }

    /// 円弧の中心は、円弧の範囲の外にあっても拾える。
    #[test]
    fn the_center_of_a_short_arc_is_found() {
        let doc = doc_with(vec![arc_entity((0.0, 0.0), 50.0, 0.0, 0.5)]);
        let got = points_of(&doc, SnapKind::Center, q((1.0, 1.0), 5.0));
        assert_points(&got, &[(0.0, 0.0)]);
    }

    // ---- 指した図形の点（種類を 1 つに絞ったとき） -------------------------------

    /// `cursor` で指した図形の `kind` の点を、近い順に。拾い半径は 5。
    fn on_shapes(
        doc: &Document,
        kind: SnapKind,
        cursor: (f64, f64),
        from: Option<SnapBase>,
    ) -> Vec<Point2> {
        let query = SnapQuery {
            modes: SnapModes::only(kind),
            from,
            ..q(cursor, 5.0)
        };
        let found = detect_on_shapes(doc, &SpatialIndex::build(doc), &query);
        assert!(found.iter().all(|c| c.kind == kind), "{found:?}");
        found.into_iter().map(|c| c.point).collect()
    }

    /// 線や円のどこを指しても、その図形の点が取れる。何も無い所では取れない。
    #[test]
    fn pointing_at_a_shape_reaches_its_far_points() {
        let doc = doc_with(vec![
            line_entity((0.0, 0.0), (1000.0, 0.0)),
            circle_entity((0.0, 1000.0), 500.0),
        ]);
        let at = |kind, x, y| on_shapes(&doc, kind, (x, y), None);
        assert_points(&at(SnapKind::Midpoint, 100.0, 3.0), &[(500.0, 0.0)]);
        assert_points(&at(SnapKind::Center, 503.0, 1000.0), &[(0.0, 1000.0)]);
        // 端は 2 つとも候補で、近いほうが先。
        let ends = at(SnapKind::Endpoint, 700.0, -3.0);
        assert_points(&ends, &[(0.0, 0.0), (1000.0, 0.0)]);
        assert!(ends[0].eq_tol(Point2::new(1000.0, 0.0)));
        // 円の右上を指すと、右と上が先。
        let quadrants = at(SnapKind::Quadrant, 480.0, 1140.0);
        assert!(quadrants[0].eq_tol(Point2::new(500.0, 1000.0)));

        for (kind, x, y) in [
            (SnapKind::Midpoint, 100.0, 6.0),
            (SnapKind::Center, 300.0, 1000.0),
            (SnapKind::Center, 100.0, 0.0),
        ] {
            assert_points(&at(kind, x, y), &[]);
        }

        // 直前の点から決まるもの。
        let from = Some(Point2::new(0.0, 200.0).into());
        let touch = on_shapes(&doc, SnapKind::Tangent, (300.0, 600.0), from);
        assert_eq!(touch.len(), 2);
        assert!(touch[0].x > 0.0, "指した側の接点: {touch:?}");
        let foot = on_shapes(&doc, SnapKind::Perpendicular, (800.0, 0.0), from);
        assert_points(&foot, &[(0.0, 0.0)]);
    }

    /// ポリラインは、指した区間の点。近くのほかの辺の点を選ばない。図心は全体のもの。
    #[test]
    fn pointing_at_a_polyline_takes_the_points_of_that_segment() {
        let corners = [(0.0, 0.0), (400.0, 0.0), (400.0, 20.0), (0.0, 20.0)];
        let doc = doc_with(vec![polyline_entity(&corners, true)]);
        let at = |kind| on_shapes(&doc, kind, (30.0, 21.0), None);
        // 左の辺の中点 (0,10) のほうが近い。
        assert_points(&at(SnapKind::Midpoint), &[(200.0, 20.0)]);
        assert_points(&at(SnapKind::Endpoint), &[(0.0, 20.0), (400.0, 20.0)]);
        assert_points(&at(SnapKind::Centroid), &[(200.0, 10.0)]);
    }

    /// 交点は、指した図形のものを、拾い半径の 10 倍まで。指していない図形どうしの交点は取らない。
    #[test]
    fn pointing_at_a_line_reaches_its_crossings_nearby() {
        let doc = doc_with(vec![
            line_entity((0.0, 0.0), (1000.0, 0.0)),
            line_entity((40.0, -100.0), (40.0, 100.0)),
            line_entity((70.0, -100.0), (70.0, 100.0)),
            // 指す線とは交わらず、(40,20) で縦線と交わる。
            line_entity((30.0, 20.0), (50.0, 20.0)),
        ]);
        let at = |x| on_shapes(&doc, SnapKind::Intersection, (x, 0.0), None);
        assert_points(&at(25.0), &[(40.0, 0.0), (70.0, 0.0)]);
        assert_points(&at(115.0), &[(70.0, 0.0)]);
        assert_points(&at(125.0), &[]);
    }

    /// インスタンスは、中身のどれかを指せば、その中身の点と挿入点が取れる。
    #[test]
    fn pointing_at_an_instance_reaches_its_origin_and_parts() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;

        let mut doc = Document::new();
        let contents = vec![
            circle_entity((100.0, 0.0), 50.0),
            circle_entity((400.0, 0.0), 50.0),
        ];
        let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).unwrap();
        let part = doc.definitions().by_name("部品").unwrap();
        let placement = Placement::at(Point2::new(1000.0, 0.0));
        let insert = InsertInstance::new("INSERT", part, placement, LayerId::ZERO);
        doc.apply(Box::new(insert)).unwrap();

        let at = |kind, x| on_shapes(&doc, kind, (x, 0.0), None);
        assert_points(&at(SnapKind::Insertion, 1450.0), &[(1000.0, 0.0)]);
        assert_points(&at(SnapKind::Center, 1450.0), &[(1400.0, 0.0)]);
        assert_points(&at(SnapKind::Insertion, 1250.0), &[]);
    }

    /// 円弧の中心は、ポリラインの浅い区間でも、インスタンスの中でも、範囲の外で拾える。ごく平らなものは
    /// 索引を広げすぎるので、中心のそばでは拾わない（弧を指せば取れる）。
    #[test]
    fn centers_outside_the_shape_are_found_except_for_very_flat_arcs() {
        use crate::command::{DefineComponent, InsertInstance};
        use crate::component::Placement;

        let bent = |bulge| {
            let start = PolyVertex::new(Point2::new(-10.0, 0.0), bulge);
            let end = PolyVertex::new(Point2::new(10.0, 0.0), 0.0);
            let bent = Polyline::with_bulges(vec![start, end], false);
            Entity::new(Geometry::Polyline(bent), LayerId::ZERO)
        };
        let center =
            |bulge| match Segment::new(Point2::new(-10.0, 0.0), Point2::new(10.0, 0.0), bulge) {
                Segment::Arc(a) => a.center(),
                Segment::Line(l) => panic!("円弧のはず: {l:?}"),
            };
        let at = |doc: &Document, c: Point2| points_of(doc, SnapKind::Center, q((c.x, c.y), 1.0));

        let shallow = center(0.05);
        assert!(shallow.y > 90.0, "前提: 範囲のずっと外 {shallow:?}");
        let doc = doc_with(vec![bent(0.05)]);
        assert_points(&at(&doc, shallow), &[(shallow.x, shallow.y)]);

        let mut doc = Document::new();
        let define = DefineComponent::new("COMPONENT", "弧", Point2::ORIGIN, vec![bent(0.05)]);
        doc.apply(Box::new(define)).unwrap();
        let part = doc.definitions().by_name("弧").unwrap();
        let placement = Placement::at(Point2::new(500.0, 0.0));
        let insert = InsertInstance::new("INSERT", part, placement, LayerId::ZERO);
        doc.apply(Box::new(insert)).unwrap();
        let moved = shallow + Vec2::new(500.0, 0.0);
        assert_points(&at(&doc, moved), &[(moved.x, moved.y)]);

        let flat = center(0.001);
        let doc = doc_with(vec![bent(0.001)]);
        assert_points(&at(&doc, flat), &[]);
        let pointed = on_shapes(&doc, SnapKind::Center, (0.0, 0.0), None);
        assert_points(&pointed, &[(flat.x, flat.y)]);
    }

    /// 点どうしは近いほうが勝つ。差が拾い半径の 2 割までなら、種類の優先順位で決まる。
    #[test]
    fn the_closer_point_wins_unless_the_distances_are_about_the_same() {
        // 端点 (0,0) と中心 (6,0) の間を動く。拾い半径 10 なので、差が 2 を超えたら近いほう。
        let line = line_entity((0.0, 0.0), (-50.0, 0.0));
        let doc = doc_with(vec![line, circle_entity((6.0, 0.0), 100.0)]);
        let idx = SpatialIndex::build(&doc);
        for (x, kind) in [
            (0.0, SnapKind::Endpoint),
            (3.0, SnapKind::Endpoint),
            (3.9, SnapKind::Endpoint),
            (4.1, SnapKind::Center),
            (6.0, SnapKind::Center),
        ] {
            let best = detect_best(&doc, &idx, &q((x, 0.0), 10.0)).unwrap();
            assert_eq!(best.kind, kind, "x = {x}");
        }
    }

    /// 垂線・接点は点が 1 つも無いときだけ、最近点はそれも無いときだけ先頭に来る。遠い点でも勝つ。
    #[test]
    fn points_come_before_perpendicular_and_nearest() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (100.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);
        for (cursor, from, kind) in [
            ((9.0, 0.0), 9.0, SnapKind::Endpoint),
            ((25.0, 1.0), 27.0, SnapKind::Perpendicular),
            ((25.0, 1.0), 80.0, SnapKind::Nearest),
        ] {
            let query = q_with_from(cursor, 10.0, (from, 30.0));
            let best = detect_best(&doc, &idx, &query).unwrap();
            assert_eq!(best.kind, kind, "{cursor:?}");
        }
    }

    /// 並べ方が、比べる順番によらない（「ほぼ同じ」は推移的でないので、2 つずつ比べると決まらない）。
    #[test]
    fn the_order_does_not_depend_on_the_order_of_the_drawing() {
        let doc = doc_with(vec![line_entity((0.0, 0.0), (1.0, 0.0))]);
        let entity = doc.entities().iter().next().unwrap().0;
        let mut rng = Lcg::new(117);
        let candidate = |rng: &mut Lcg| SnapCandidate {
            point: Point2::ORIGIN,
            kind: SnapKind::all()[usize::try_from(rng.next_u32() >> 16).unwrap() % 10],
            entity,
            distance: rng.next_f64(0.0, 10.0),
        };
        for _ in 0..200 {
            let mut a: Vec<_> = (0..30).map(|_| candidate(&mut rng)).collect();
            let mut b: Vec<_> = a.iter().rev().copied().collect();
            sort_best_first(&mut a, 10.0);
            sort_best_first(&mut b, 10.0);
            assert_eq!(a, b);
        }
    }

    /// 範囲が離れた組を飛ばしても、全部の組を調べたのと同じ交点が見つかる。
    #[test]
    fn skipping_distant_pairs_misses_no_intersection() {
        let mut rng = Lcg::new(55);
        let mut at = |half: f64| (rng.next_f64(-half, half), rng.next_f64(-half, half));
        let mut entities = vec![Entity::new(
            Geometry::Xline(Xline::vertical(Point2::ORIGIN)),
            LayerId::ZERO,
        )];
        for _ in 0..20 {
            entities.push(line_entity(at(50.0), at(50.0)));
            entities.push(circle_entity(at(50.0), 8.0));
            entities.push(arc_entity(at(50.0), 12.0, 1.0, 4.0));
            entities.push(polyline_entity(&[at(50.0), at(50.0), at(50.0)], false));
        }
        let doc = doc_with(entities);
        let query = q((3.0, -2.0), 30.0);
        let mut curves = Vec::new();
        for (id, e) in doc.entities().iter() {
            let everywhere = Aabb::new(query.cursor, query.cursor).expanded(1.0e4);
            push_curves(id, &e.geom, query.cursor, 1.0e4, everywhere, &mut curves);
        }
        let mut want = Vec::new();
        for (i, (id_a, a)) in curves.iter().enumerate() {
            for (id_b, b) in &curves[i + 1..] {
                if id_a != id_b {
                    let near = |p: &Point2| !gt_len(p.dist(query.cursor), query.radius);
                    want.extend(curve_intersect(a, b).into_iter().filter(near));
                }
            }
        }
        let got = points_of(&doc, SnapKind::Intersection, query);
        assert!(want.len() > 100, "{}", want.len());
        assert_eq!(got.len(), want.len());
        for p in want {
            assert!(got.iter().any(|g| g.eq_tol(p)), "{p:?} が無い");
        }
    }
}
