//! 角の処理を、図形に当てはめる。

use super::{solve, Choice, Corner, CornerKind, Cut, Edge, Join, Keep};
use crate::entity::Geometry;
use crate::error::{CadError, Result};
use crate::geom::tolerance::{gt_len, is_zero_len};
use crate::geom::{Arc, Line, Point2, PolyVertex, Polyline, Segment};

const NO_ROUND: &str = "この角は指定した半径で丸められません";
const NO_CHAMFER: &str = "この角は指定した距離で面取りできません";
const NO_CROSSING: &str = "平行か離れているので、角でつなげません";
const ALREADY_SHARP: &str = "この角は、もうつながっています";
const ALREADY_SMOOTH: &str =
    "もう滑らかにつながっています。丸め直すなら、丸い所の両どなりの辺を指してください";
const STRAIGHT_ONLY: &str = "面取りは、まっすぐな線どうしにだけ使えます";
const CLOSED: &str = "閉じたポリラインの角は、同じポリラインの隣り合う 2 辺を指してください";
const MIDDLE: &str = "ポリラインの途中の辺は、ほかの図形とはつなげません（端の辺なら使えます）";
const SAME_SIDE: &str = "別の辺をクリックしてください";
const NOT_NEIGHBORS: &str = "隣り合う 2 辺を指してください";
const NOT_FOR_THIS: &str = "線分・円弧・円・ポリラインにだけ使えます";

/// 角の処理でどう変わるか。図面は変えない。
///
/// 実行（[`crate::command::CornerEntities`]）と、クリックする前に見せる形の両方が、これを使う。
#[derive(Clone, Debug, PartialEq)]
pub struct CornerChange {
    /// 1 本目の、変わった後の形。
    pub first: Geometry,
    /// 2 本目の、変わった後の形。1 本のポリラインの中の角なら `None`。
    pub second: Option<Geometry>,
    /// 間に挟む図形。ポリラインの中の角（形に含まれる）と、角でつなぐときは `None`。
    pub bridge: Option<Geometry>,
    /// 消える部分。
    pub removed: Vec<Geometry>,
    /// 増える部分（挟むものと、延ばした部分）。
    pub added: Vec<Geometry>,
    /// 収まらずに飛ばした角の数（[`all_corners`]）。
    pub skipped: usize,
}

/// `at` で指した図形を、角の処理の相手にできるか。できなければ理由。
///
/// # Errors
///
/// 種類が合わないときと、`kind` が面取りで、指した辺が円弧のとき。
pub fn can_corner(geom: &Geometry, at: Point2, kind: CornerKind) -> Result<()> {
    let straight = match geom {
        Geometry::Line(_) => true,
        Geometry::Arc(_) | Geometry::Circle(_) => false,
        Geometry::Polyline(p) => {
            let pieces = Pieces::of(p);
            pieces.edges[pieces.nearest(at)?].is_straight()
        }
        _ => return Err(CadError::NotEditable(NOT_FOR_THIS)),
    };
    if !straight && matches!(kind, CornerKind::Chamfer { .. }) {
        return Err(CadError::NotEditable(STRAIGHT_ONLY));
    }
    Ok(())
}

/// 別々の図形 2 つの角。`pick1`・`pick2` … それぞれの指した所。指した側が残る。
///
/// 線分・円弧と、開いたポリラインの端の辺は、切り詰めるか延ばす。円は切らない。
///
/// # Errors
///
/// 相手にできない図形（[`can_corner`]）、閉じたポリライン、途中の辺、指定した値で成り立つ形が無いとき。
pub fn between(
    first: &Geometry,
    second: &Geometry,
    pick1: Point2,
    pick2: Point2,
    kind: CornerKind,
) -> Result<CornerChange> {
    can_corner(first, pick1, kind)?;
    can_corner(second, pick2, kind)?;
    let (a, b) = (Side::of(first, pick1)?, Side::of(second, pick2)?);
    let allowed = |c: &Corner| a.allows(c.first) && b.allows(c.second);
    let corner = solve(
        &a.edge,
        &b.edge,
        kind,
        Choice::Picks(pick1, pick2),
        &allowed,
    )
    .ok_or(CadError::NotEditable(refusal(kind)))?;
    if matches!(corner.join, Join::Sharp)
        && is_end(&a.edge, corner.first)
        && is_end(&b.edge, corner.second)
    {
        return Err(CadError::NotEditable(ALREADY_SHARP));
    }

    let bridge = match corner.join {
        Join::Sharp => None,
        Join::Straight => Some(Geometry::Line(Line::new(corner.first.at, corner.second.at))),
        Join::Round {
            center,
            radius,
            bulge,
        } => {
            let angle = |p: Point2| (p - center).angle();
            let (from, to) = (angle(corner.first.at), angle(corner.second.at));
            // 円弧の図形はいつも反時計回り。
            let (from, to) = if bulge > 0.0 { (from, to) } else { (to, from) };
            Some(Geometry::Arc(Arc::new(center, radius, from, to)))
        }
    };
    let mut change = CornerChange {
        first: a.cut(first, corner.first),
        second: Some(b.cut(second, corner.second)),
        added: bridge.iter().cloned().collect(),
        bridge,
        removed: Vec::new(),
        skipped: 0,
    };
    change.show_cut(&a.edge, corner.first);
    change.show_cut(&b.edge, corner.second);
    Ok(change)
}

/// 1 本のポリラインの中の角。`pick1`・`pick2` … 角をはさむ 2 辺の、指した所。
///
/// - 隣り合う 2 辺 … その角
/// - 間に 1 辺だけある 2 辺 … 間の辺を取りはずして、作り直す（丸めた角の半径を変える・角に戻す）
/// - 開いたポリラインの両端の辺 … つないで、閉じたポリラインにする
///
/// # Errors
///
/// 同じ辺・離れた辺を指したときと、指定した値で成り立つ形が無いとき。
pub fn within(
    p: &Polyline,
    pick1: Point2,
    pick2: Point2,
    kind: CornerKind,
) -> Result<CornerChange> {
    let mut pieces = Pieces::of(p);
    let (i, j) = (pieces.nearest(pick1)?, pieces.nearest(pick2)?);
    if i == j {
        return Err(CadError::NotEditable(SAME_SIDE));
    }
    if matches!(kind, CornerKind::Chamfer { .. })
        && !(pieces.edges[i].is_straight() && pieces.edges[j].is_straight())
    {
        return Err(CadError::NotEditable(STRAIGHT_ONLY));
    }
    // たどる順に並べた 2 辺。1 本目が後ろの辺なら、2 つの距離も入れ替える。
    let orders = [(i, j, kind), (j, i, kind.swapped())];
    // 角が 2 つある（2 辺だけの閉じた形・四角の向かい合う辺）ときは、指した所に近いほう。
    let by_distance = |a: usize, b: usize| {
        let (end, start) = (pieces.edges[a].end, pieces.edges[b].start);
        end.dist(pick1) + end.dist(pick2) + start.dist(pick1) + start.dist(pick2)
    };
    let nearest = |fits: &dyn Fn(usize, usize) -> bool| {
        orders
            .into_iter()
            .filter(|&(a, b, _)| fits(a, b))
            .min_by(|x, y| by_distance(x.0, x.1).total_cmp(&by_distance(y.0, y.1)))
    };
    let count = pieces.edges.len();
    let step = |a: usize, n: usize| {
        let to = a + n;
        (p.closed || to < count).then_some(to % count)
    };
    let ends = |a: usize, b: usize| !p.closed && a + 1 == count && b == 0;

    let next = |a: usize, b: usize| step(a, 1) == Some(b);
    let corner = nearest(&|a, b| next(a, b) && !pieces.is_smooth(a, b));
    let made = if let Some((a, b, kind)) = corner {
        if kind.is_sharp() {
            return Err(CadError::NotEditable(ALREADY_SHARP));
        }
        pieces.join(a, b, kind, Choice::Joint)
    } else if next(i, j) || next(j, i) {
        return Err(CadError::NotEditable(ALREADY_SMOOTH));
    } else {
        let (across, closing) = (nearest(&|a, b| step(a, 2) == Some(b)), nearest(&ends));
        let meets = across.is_some_and(|(a, b, _)| {
            let (a, b) = (&pieces.edges[a].carrier, &pieces.edges[b].carrier);
            !a.meet(b).is_empty()
        });
        let mut made = None;
        if let Some((a, b, kind)) = across.filter(|_| meets) {
            let between = (a + 1) % count;
            made = pieces.join(a, b, kind, Choice::Across);
            if let Some(change) = &mut made {
                change.removed.push(piece(&pieces.edges[between], None));
                pieces.kept[between] = false;
            }
        }
        // 3 辺の開いた形では、間の辺を外すのと、両端をつなぐのの、成り立つほう。
        if let (None, Some((a, b, kind))) = (&made, closing) {
            made = pieces.join(a, b, kind, Choice::Across);
            pieces.closed = made.is_some();
        }
        if made.is_none() && !meets && (across.is_some() || closing.is_none()) {
            return Err(CadError::NotEditable(NOT_NEIGHBORS));
        }
        made
    };
    let mut change = made.ok_or(CadError::NotEditable(refusal(kind)))?;
    change.first = Geometry::Polyline(pieces.polyline());
    change.first.validate()?;
    Ok(change)
}

/// ポリラインの角ぜんぶ。収まらない角は飛ばして数える。滑らかにつながっている所は、角とみなさない。
///
/// たどる順に 1 つずつ決めるので、1 辺に 2 つの角が収まらないときは、先の角だけが変わる。
///
/// # Errors
///
/// 半径・距離が 0 のとき、角が無いとき、1 つも収まらないとき。
pub fn all_corners(p: &Polyline, kind: CornerKind) -> Result<CornerChange> {
    if kind.is_sharp() {
        return Err(CadError::NotEditable(
            "角は、もう尖っています。0 より大きい値を指定してください",
        ));
    }
    let mut pieces = Pieces::of(p);
    let count = pieces.edges.len();
    let mut total = CornerChange {
        first: Geometry::Polyline(p.clone()),
        second: None,
        bridge: None,
        removed: Vec::new(),
        added: Vec::new(),
        skipped: 0,
    };
    let mut corners = 0;
    for a in 0..count {
        let b = (a + 1) % count;
        if (b == 0 && !p.closed) || a == b || pieces.is_smooth(a, b) {
            continue;
        }
        let straight = pieces.edges[a].is_straight() && pieces.edges[b].is_straight();
        if !straight && matches!(kind, CornerKind::Chamfer { .. }) {
            continue;
        }
        corners += 1;
        if let Some(change) = pieces.join(a, b, kind, Choice::Joint) {
            total.removed.extend(change.removed);
            total.added.extend(change.added);
        } else {
            total.skipped += 1;
        }
    }
    if corners == 0 {
        return Err(CadError::NotEditable("処理する角がありません"));
    }
    if corners == total.skipped {
        return Err(CadError::NotEditable(match kind {
            CornerKind::Fillet { .. } => "半径が大きすぎて、どの角も丸められません",
            CornerKind::Chamfer { .. } => "距離が大きすぎて、どの角も面取りできません",
        }));
    }
    total.first = Geometry::Polyline(pieces.polyline());
    total.first.validate()?;
    Ok(total)
}

fn refusal(kind: CornerKind) -> &'static str {
    match kind {
        _ if kind.is_sharp() => NO_CROSSING,
        CornerKind::Fillet { .. } => NO_ROUND,
        CornerKind::Chamfer { .. } => NO_CHAMFER,
    }
}

/// 切り口が、もとの端のままか。円は切らないので、いつでも真。
fn is_end(edge: &Edge, cut: Cut) -> bool {
    edge.sweep.is_none()
        || cut.at.eq_tol(match cut.keep {
            Keep::Start => edge.end,
            Keep::End => edge.start,
        })
}

/// `edge` の、`part`（始点からの長さの範囲と両端の点）の形。`None` なら全部。
fn piece(edge: &Edge, part: Option<(f64, Point2, Point2)>) -> Geometry {
    let (length, from, to) = part.unwrap_or((edge.length(), edge.start, edge.end));
    let start = PolyVertex::new(from, edge.bulge(length));
    Geometry::Polyline(Polyline::with_bulges(vec![start, to.into()], false))
}

impl CornerChange {
    /// `cut` で消える部分か、延びる部分を足す。
    fn show_cut(&mut self, edge: &Edge, cut: Cut) {
        if edge.sweep.is_none() {
            return;
        }
        let gone = edge.length() - edge.kept(cut.keep, cut.at);
        let (from, to) = match cut.keep {
            Keep::Start => (cut.at, edge.end),
            Keep::End => (edge.start, cut.at),
        };
        if gt_len(gone, 0.0) {
            self.removed.push(piece(edge, Some((gone, from, to))));
        } else if gt_len(0.0, gone) {
            self.added.push(piece(edge, Some((-gone, to, from))));
        }
    }
}

/// 別々の図形の角の、1 本ぶん。
struct Side {
    edge: Edge,
    /// 残せる側。ポリラインの端の辺は、続きのある側しか残せない。
    only: Option<Keep>,
}

impl Side {
    fn of(geom: &Geometry, pick: Point2) -> Result<Self> {
        let free = |edge| Ok(Self { edge, only: None });
        match geom {
            Geometry::Line(l) => {
                let edge = Edge::of_segment(&Segment::Line(*l));
                free(edge.ok_or(CadError::DegenerateGeometry("線分の長さが 0 です"))?)
            }
            Geometry::Arc(a) => free(Edge::of_arc(a)),
            Geometry::Circle(c) => free(Edge::of_circle(c)),
            Geometry::Polyline(p) => {
                let pieces = Pieces::of(p);
                let at = pieces.nearest(pick)?;
                let only = match (at, at + 1 == pieces.edges.len()) {
                    _ if p.closed => return Err(CadError::NotEditable(CLOSED)),
                    (0, true) => None,
                    (0, false) => Some(Keep::End),
                    (_, true) => Some(Keep::Start),
                    _ => return Err(CadError::NotEditable(MIDDLE)),
                };
                Ok(Self {
                    edge: pieces.edges[at],
                    only,
                })
            }
            _ => Err(CadError::NotEditable(NOT_FOR_THIS)),
        }
    }

    fn allows(&self, cut: Cut) -> bool {
        self.only.is_none_or(|only| only == cut.keep)
    }

    /// 切った（延ばした）後の図形。向きは変えないので、始点と終点は入れ替わらない。
    fn cut(&self, geom: &Geometry, cut: Cut) -> Geometry {
        match geom {
            Geometry::Line(l) => Geometry::Line(match cut.keep {
                Keep::Start => Line::new(l.a, cut.at),
                Keep::End => Line::new(cut.at, l.b),
            }),
            Geometry::Arc(a) => {
                let angle = (cut.at - a.center).angle();
                let (from, to) = match cut.keep {
                    Keep::Start => (a.start_angle, angle),
                    Keep::End => (angle, a.end_angle),
                };
                Geometry::Arc(Arc::new(a.center, a.radius, from, to))
            }
            Geometry::Polyline(p) => {
                let mut pieces = Pieces::of(p);
                let at = match cut.keep {
                    Keep::Start => pieces.edges.len() - 1,
                    Keep::End => 0,
                };
                pieces.trim(at, cut);
                Geometry::Polyline(pieces.polyline())
            }
            // 円は切らない。
            other => other.clone(),
        }
    }
}

/// ポリラインを辺に分けたもの。長さ 0 の辺は除く（向きが無く、角を作れない）。
struct Pieces {
    edges: Vec<Edge>,
    /// 辺ごとのふくらみ。手を付けない辺は、もとの値のまま返す。
    bulges: Vec<f64>,
    /// 使う辺か。取りはずした辺（前に丸めた角）は偽。
    kept: Vec<bool>,
    /// 次の辺との間に挟んだもの。
    joins: Vec<Option<Join>>,
    closed: bool,
}

impl Pieces {
    fn of(p: &Polyline) -> Self {
        let sides = p.segments().zip(&p.vertices);
        let (edges, bulges): (Vec<Edge>, Vec<f64>) = sides
            .filter_map(|(s, v)| Some((Edge::of_segment(&s)?, v.bulge)))
            .unzip();
        Self {
            bulges,
            kept: vec![true; edges.len()],
            joins: vec![None; edges.len()],
            edges,
            closed: p.closed,
        }
    }

    /// `at` にいちばん近い辺。
    fn nearest(&self, at: Point2) -> Result<usize> {
        let distance = |e: &Edge| {
            let along = e.along(at).clamp(0.0, e.length());
            let on = match e.carrier {
                super::Carrier::Line(p, d) => p + d * ((e.start - p).dot(d) + along),
                super::Carrier::Circle(c, r) => {
                    let turn = along / r * e.sweep.unwrap_or(1.0).signum();
                    c + (e.start - c).rotated(turn)
                }
            };
            at.dist(on)
        };
        (0..self.edges.len())
            .min_by(|x, y| distance(&self.edges[*x]).total_cmp(&distance(&self.edges[*y])))
            .ok_or(CadError::DegenerateGeometry("ポリラインの長さが 0 です"))
    }

    /// 2 辺が、角にならずに滑らかにつながっているか。
    fn is_smooth(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.edges[a], &self.edges[b]);
        // 円弧の向きは半径の長さを持つので、そろえてから比べる。
        let unit = |v: crate::geom::Vec2| v.normalized();
        match (unit(a.heading(a.end)), unit(b.heading(b.start))) {
            (Some(before), Some(after)) => {
                is_zero_len(before.cross(after)) && before.dot(after) > 0.0
            }
            _ => false,
        }
    }

    fn trim(&mut self, at: usize, cut: Cut) {
        let edge = &mut self.edges[at];
        let kept = edge.kept(cut.keep, cut.at).max(0.0);
        if let super::Carrier::Circle(_, r) = edge.carrier {
            edge.sweep = edge.sweep.map(|s| (kept / r).copysign(s));
        }
        match cut.keep {
            Keep::Start => edge.end = cut.at,
            Keep::End => edge.start = cut.at,
        }
        self.bulges[at] = edge.bulge(kept);
    }

    /// 辺 `a` の終わりと辺 `b` の始まりの間に角を作る。成り立たなければ、何も変えずに `None`。
    fn join(
        &mut self,
        a: usize,
        b: usize,
        kind: CornerKind,
        choice: Choice,
    ) -> Option<CornerChange> {
        let Corner {
            first,
            second,
            join,
        } = solve(&self.edges[a], &self.edges[b], kind, choice, &|_| true)?;
        let mut change = CornerChange {
            first: piece(&self.edges[a], None),
            second: None,
            bridge: None,
            removed: Vec::new(),
            added: Vec::new(),
            skipped: 0,
        };
        if !matches!(join, Join::Sharp) {
            let start = PolyVertex::new(first.at, join.bulge());
            let bridge = Polyline::with_bulges(vec![start, second.at.into()], false);
            change.added.push(Geometry::Polyline(bridge));
        }
        change.show_cut(&self.edges[a], first);
        change.show_cut(&self.edges[b], second);
        self.trim(a, first);
        self.trim(b, second);
        self.joins[a] = Some(join);
        Some(change)
    }

    /// 1 本のポリラインに戻す。
    fn polyline(&self) -> Polyline {
        let mut vertices = Vec::with_capacity(self.edges.len() * 2);
        let mut last = None;
        for (i, edge) in self.edges.iter().enumerate().filter(|(i, _)| self.kept[*i]) {
            // 角がちょうど辺の長さを使い切ったら、長さ 0 の辺は残さない。
            if gt_len(edge.length(), 0.0) {
                vertices.push(PolyVertex::new(edge.start, self.bulges[i]));
            }
            if let Some(join @ (Join::Straight | Join::Round { .. })) = self.joins[i] {
                vertices.push(PolyVertex::new(edge.end, join.bulge()));
            }
            last = Some(edge.end);
        }
        if !self.closed {
            vertices.extend(last.map(PolyVertex::from));
        }
        Polyline::with_bulges(vertices, self.closed)
    }
}
