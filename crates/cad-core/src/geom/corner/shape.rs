//! 角の処理を、図形に当てはめる。

use std::f64::consts::PI;

use super::{beside, crossings, solve, Beside, Choice, Corner, CornerKind, Cut, Edge, Join, Keep};
use crate::entity::Geometry;
use crate::error::{CadError, Result};
use crate::geom::tolerance::{eq_len, gt_len, is_zero_len, lt_len};
use crate::geom::{Arc, Line, Point2, PolyVertex, Polyline, Segment};

pub(super) const NO_ROUND: &str = "この角は丸められません";
pub(super) const NO_CHAMFER: &str = "この角は面取りできません";
pub(super) const PARALLEL_ROUND: &str = "平行な辺は丸められません";
pub(super) const IN_LINE: &str = "一直線に並んだ線は丸められません";
pub(super) const APART: &str =
    "横に重なる所が無い平行な線は、半円でつなげません。端がそろうように延ばしてから指してください";
pub(super) const PARALLEL_CHAMFER: &str = "平行な線は面取りできません";
pub(super) const TOO_LARGE: &str = "半径が大きすぎます。R で小さくしてください";
pub(super) const TOO_SMALL: &str = "半径が小さすぎます。R で大きくしてください";
pub(super) const TOO_FAR: &str = "距離が大きすぎます。D で小さくしてください";
pub(super) const NO_CROSSING: &str = "平行か、延ばしても交わらないので、角でつなげません";
pub(super) const ALREADY_SHARP: &str = "この角は、もうつながっています";
pub(super) const ALREADY_SMOOTH: &str =
    "もう滑らかです。丸め直すなら、丸い所の両どなりの辺を指してください";
pub(super) const SAME_RADIUS: &str =
    "角は、もうこの半径で丸まっています。変えるなら R で半径を指定してください";
pub(super) const SAME_DISTANCE: &str =
    "角は、もうこの距離で面取りしてあります。変えるなら D で距離を指定してください";
pub(super) const STRAIGHT_ONLY: &str = "面取りは、まっすぐな線どうしにだけ使えます";
pub(super) const ROUND_PART: &str = "丸い所は面取りできません。両どなりの辺を指してください";
pub(super) const CLOSED: &str =
    "閉じた形では、隣り合う 2 辺を指してください（線とつなぐなら X で分解）";
pub(super) const MIDDLE: &str =
    "ポリラインの途中の辺は、ほかの図形とはつなげません（端の辺なら使えます）";
pub(super) const SAME_SIDE: &str = "別の辺をクリックしてください";
pub(super) const NOT_NEIGHBORS: &str = "隣り合う 2 辺を指してください";
pub(super) const NOT_FOR_THIS: &str = "線分・円弧・円・ポリラインにだけ使えます";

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
    /// 変わる角の数。
    pub changed: usize,
    /// 収まらずに飛ばした角の数（[`all_corners`]）。
    pub skipped: usize,
    /// 平行な 2 本を半円でつなぐなら、その半径。指定した半径とは違う。
    pub half_circle: Option<f64>,
}

/// 角の相手として指した部分。ポリラインなら、`at` にいちばん近い辺だけ。
///
/// 1 本目に指した所を、2 本目を指すまで見せておくのに使う。
#[must_use]
pub fn picked_part(geom: &Geometry, at: Point2) -> Option<Geometry> {
    let Geometry::Polyline(p) = geom else {
        return Some(geom.clone());
    };
    let pieces = Pieces::of(p);
    let at = pieces.nearest(at).ok()?;
    Some(piece(&pieces.edges[at], None))
}

/// `at` で指した図形を、角の処理の相手にできるか。できなければ理由。
///
/// # Errors
///
/// 種類が合わないときと、`kind` が面取りで、指した辺が円弧のとき。
pub fn can_corner(geom: &Geometry, at: Point2, kind: CornerKind) -> Result<()> {
    let (straight, why) = match geom {
        Geometry::Line(_) => (true, STRAIGHT_ONLY),
        Geometry::Arc(_) | Geometry::Circle(_) => (false, STRAIGHT_ONLY),
        Geometry::Polyline(p) => {
            let pieces = Pieces::of(p);
            (pieces.edges[pieces.nearest(at)?].is_straight(), ROUND_PART)
        }
        _ => return Err(CadError::NotEditable(NOT_FOR_THIS)),
    };
    if !straight && matches!(kind, CornerKind::Chamfer { .. }) {
        return Err(CadError::NotEditable(why));
    }
    Ok(())
}

/// 別々の図形 2 つの角。`pick1`・`pick2` … それぞれの指した所。指した側が残る。
///
/// 線分・円弧と、開いたポリラインの端の辺は、切り詰めるか延ばす。円は切らない。平行な 2 本の線の丸めは、
/// 半径によらず半円でつなぐ（2 本目を 1 本目の端にそろえる）。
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
    let try_kind = |kind| {
        solve(
            &a.edge,
            &b.edge,
            kind,
            Choice::Picks(pick1, pick2),
            &allowed,
        )
    };
    let corner = try_kind(kind)
        .ok_or_else(|| refusal(&a.edge, &b.edge, kind, &|k| try_kind(k).is_some()))?;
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
        changed: 1,
        skipped: 0,
        half_circle: half_circle(&a.edge, &b.edge, corner.join),
    };
    change.show_cut(&a.edge, corner.first);
    change.show_cut(&b.edge, corner.second);
    Ok(change)
}

/// 1 本のポリラインの中の角。`pick1`・`pick2` … 角をはさむ 2 辺の、指した所。
///
/// - 隣り合う 2 辺 … その角
/// - 間に 1 辺だけある 2 辺 … 間の辺を取りはずして、作り直す（丸めた角の半径を変える・角に戻す）
/// - 開いたポリラインの両端の辺 … つないで、閉じたポリラインにする（平行なら、丸めは半円）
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
        return Err(CadError::NotEditable(ROUND_PART));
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
    let mut tried = None;
    let made = if let Some((a, b, kind)) = corner {
        if kind.is_sharp() {
            return Err(CadError::NotEditable(ALREADY_SHARP));
        }
        tried = Some((a, b, kind, Choice::Joint));
        pieces.join(a, b, kind, Choice::Joint)
    } else if next(i, j) || next(j, i) {
        return Err(CadError::NotEditable(ALREADY_SMOOTH));
    } else {
        let (across, closing) = (nearest(&|a, b| step(a, 2) == Some(b)), nearest(&ends));
        let meets = across
            .is_some_and(|(a, b, _)| !crossings(&pieces.edges[a], &pieces.edges[b]).is_empty());
        let mut made = None;
        if let Some((a, b, kind)) = across.filter(|_| meets) {
            let between = (a + 1) % count;
            tried = Some((a, b, kind, Choice::Across));
            made = pieces.join(a, b, kind, Choice::Across);
            if let Some(change) = &mut made {
                change.removed.push(piece(&pieces.edges[between], None));
                pieces.kept[between] = false;
            }
        }
        // 3 辺の開いた形では、間の辺を外すのと、両端をつなぐのの、成り立つほう。
        if let (None, Some((a, b, kind))) = (&made, closing) {
            // 間の辺を外す形が、値を変えればできるなら、そちらの理由を言う。
            let blocked = |&(a, b, kind, choice): &(usize, usize, CornerKind, Choice)| {
                let fits = |k| pieces.fits(a, b, k, choice);
                scaled(kind, 0.25).any(&fits) || scaled(kind, 4.0).any(&fits)
            };
            tried = tried.filter(blocked).or(Some((a, b, kind, Choice::Close)));
            made = pieces.join(a, b, kind, Choice::Close);
            pieces.closed = made.is_some();
        }
        if made.is_none() && !meets && (across.is_some() || closing.is_none()) {
            return Err(CadError::NotEditable(NOT_NEIGHBORS));
        }
        made
    };
    let Some(mut change) = made else {
        let (a, b, kind, choice) = tried.unwrap_or((i, j, kind, Choice::Across));
        let fits = |k| pieces.fits(a, b, k, choice);
        return Err(refusal(&pieces.edges[a], &pieces.edges[b], kind, &fits));
    };
    change.first = Geometry::Polyline(pieces.polyline());
    change.first.validate()?;
    Ok(change)
}

/// ポリラインの角ぜんぶ。収まらない角は飛ばして数える。
///
/// 前に丸めた所・面取りした所も角とみなし、`kind` が同じ種類なら、半径・距離を変える。違う種類なら、丸い所は
/// そのまま残し、面取りの線はほかの辺と同じに扱う。ほかの、滑らかにつながっている所は、角とみなさない。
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
        changed: 0,
        skipped: 0,
        half_circle: None,
    };
    let cuts = pieces.chamfers(kind);
    // 面取りの線は、角の間に挟んだもの。次の辺との角は無い。
    let is_cut = |i: usize| cuts.iter().any(|c| (c.0 + 1) % count == i);
    let mut same = false;
    for a in 0..count {
        let b = (a + 1) % count;
        if (b == 0 && !p.closed) || a == b || !pieces.kept[a] || is_cut(a) {
            continue;
        }
        // 前に丸めた所・面取りした所は、取りはずして、その先の辺と作り直す。
        let own = match kind {
            CornerKind::Fillet { .. } => pieces.rounding(a),
            CornerKind::Chamfer { .. } => cuts.iter().find(|c| c.0 == a).map(|c| (c.1, c.2)),
        };
        let made = if let Some((next, own)) = own {
            if is_same(own, kind) {
                same = true;
                continue;
            }
            let made = pieces.join(a, next, kind, Choice::Across);
            made.map(|mut change| {
                change.removed.push(piece(&pieces.edges[b], None));
                pieces.kept[b] = false;
                change
            })
        } else if pieces.is_smooth(a, b) {
            continue;
        } else {
            let straight = pieces.edges[a].is_straight() && pieces.edges[b].is_straight();
            if !straight && matches!(kind, CornerKind::Chamfer { .. }) {
                continue;
            }
            pieces.join(a, b, kind, Choice::Joint)
        };
        if let Some(change) = made {
            total.changed += 1;
            total.removed.extend(change.removed);
            total.added.extend(change.added);
        } else {
            total.skipped += 1;
        }
    }
    if total.changed == 0 {
        return Err(CadError::NotEditable(match (total.skipped, kind) {
            (0, CornerKind::Fillet { .. }) if same => SAME_RADIUS,
            (0, CornerKind::Chamfer { .. }) if same => SAME_DISTANCE,
            (0, _) => "処理する角がありません",
            (_, CornerKind::Fillet { .. }) => TOO_LARGE,
            (_, CornerKind::Chamfer { .. }) => TOO_FAR,
        }));
    }
    total.first = Geometry::Polyline(pieces.polyline());
    total.first.validate()?;
    Ok(total)
}

/// もう同じ半径・距離になっているか。
fn is_same(own: CornerKind, kind: CornerKind) -> bool {
    match (own, kind) {
        (CornerKind::Fillet { radius: a }, CornerKind::Fillet { radius: b }) => eq_len(a, b),
        (CornerKind::Chamfer { d1: a, d2: b }, CornerKind::Chamfer { d1, d2 }) => {
            eq_len(a, d1) && eq_len(b, d2)
        }
        _ => false,
    }
}

/// 値を `by` 倍ずつ、だんだん変えたもの。どの向きに変えればできるかを探すのに使う。
fn scaled(kind: CornerKind, by: f64) -> impl Iterator<Item = CornerKind> {
    const STEPS: usize = 10;
    let next = move |kind: &CornerKind| {
        Some(match *kind {
            CornerKind::Fillet { radius } => CornerKind::Fillet {
                radius: radius * by,
            },
            CornerKind::Chamfer { d1, d2 } => CornerKind::Chamfer {
                d1: d1 * by,
                d2: d2 * by,
            },
        })
    };
    std::iter::successors(Some(kind), next).skip(1).take(STEPS)
}

/// 角を作れない理由と、次にすること。`fits` … 別の値ならできるか。
fn refusal(a: &Edge, b: &Edge, kind: CornerKind, fits: &dyn Fn(CornerKind) -> bool) -> CadError {
    let fillet = matches!(kind, CornerKind::Fillet { .. });
    let pick = |round, cut| if fillet { round } else { cut };
    let beside = beside(a, b);
    let is_smooth = a.carrier.kisses(&b.carrier);
    CadError::NotEditable(if fillet && beside == Beside::Apart {
        APART
    } else if kind.is_sharp() {
        NO_CROSSING
    } else if beside == Beside::InLine {
        pick(IN_LINE, PARALLEL_CHAMFER)
    } else if beside != Beside::Neither {
        pick(PARALLEL_ROUND, PARALLEL_CHAMFER)
    } else if scaled(kind, 0.25).any(fits) {
        pick(TOO_LARGE, TOO_FAR)
    } else if is_smooth && !a.carrier.kisses_outside(&b.carrier) {
        // とても大きい半径なら、丸めの誤差だけの短い弧ができる。大きくしてもつながらない。外側で触れる 2 円だけは、
        // 両方を包む大きい弧で丸められる。
        ALREADY_SMOOTH
    } else if fillet && scaled(kind, 4.0).any(fits) {
        TOO_SMALL
    } else if is_smooth {
        ALREADY_SMOOTH
    } else {
        pick(NO_ROUND, NO_CHAMFER)
    })
}

/// 平行な 2 本を半円でつなぐなら、その半径。
fn half_circle(a: &Edge, b: &Edge, join: Join) -> Option<f64> {
    match join {
        Join::Round { radius, .. } if beside(a, b) != Beside::Neither => Some(radius),
        _ => None,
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
    ///
    /// 座標が 6 桁ほどに丸められた図面（DXF など）では、向きはわずかにずれるが、線と円は触れたままなので、
    /// 触れているかでも見る。
    fn is_smooth(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.edges[a], &self.edges[b]);
        // 円弧の向きは半径の長さを持つので、そろえてから比べる。
        let unit = |v: crate::geom::Vec2| v.normalized();
        match (unit(a.heading(a.end)), unit(b.heading(b.start))) {
            (Some(before), Some(after)) => {
                before.dot(after) > 0.0
                    && (is_zero_len(before.cross(after)) || a.carrier.kisses(&b.carrier))
            }
            _ => false,
        }
    }

    /// 辺 `a` の次と、その次の辺。
    fn next_two(&self, a: usize) -> Option<(usize, usize)> {
        let count = self.edges.len();
        let step = |i: usize| (self.closed || i + 1 < count).then_some((i + 1) % count);
        let middle = step(a)?;
        Some((middle, step(middle)?))
    }

    /// 前に面取りした所。手前の辺・その先の辺・いまの距離の組。
    ///
    /// 面取りの線は、形だけでは、もとからある辺と見分けられない。次のどちらかのときだけ、面取りとみなす。
    ///
    /// - 距離が、いま指定した距離と同じ
    /// - 閉じた形の 1 つおきの辺が、どれも同じ距離の面取りに見える（全部の角を面取りした形）。どちらの組も
    ///   そう見えれば、短いほう。正八角形のように長さも同じ形は、面取りした形とはみなさない
    fn chamfers(&self, kind: CornerKind) -> Vec<(usize, usize, CornerKind)> {
        let CornerKind::Chamfer { d1, d2 } = kind else {
            return Vec::new();
        };
        let count = self.edges.len();
        let is_pair = |(a, b): (f64, f64), (c, d): (f64, f64)| {
            (eq_len(a, c) && eq_len(b, d)) || (eq_len(a, d) && eq_len(b, c))
        };
        let cuts: Vec<Option<(f64, f64)>> = (0..count)
            .map(|a| {
                let (middle, next) = self.next_two(a)?;
                self.chamfer(a, middle, next)
            })
            .collect();
        // `first` から 1 つおきの辺の次が、全部同じ面取りか。
        let alternate = |first: usize| {
            let mut found = cuts.iter().skip(first).step_by(2);
            let one = cuts.get(first).copied().flatten();
            one.is_some_and(|one| found.all(|c| c.is_some_and(|c| is_pair(c, one))))
        };
        let is_even = self.closed && count.is_multiple_of(2);
        let length = |first: usize| {
            let sides = self.edges.iter().skip(first).step_by(2);
            sides.map(Edge::length).sum::<f64>()
        };
        let every = [0, 1].into_iter().filter(|_| is_even).find(|&first| {
            // 面取りの線は、手前の辺 `first` の次から 1 つおき。
            let is_only = !alternate(1 - first) || lt_len(length(1 - first), length(first));
            alternate(first) && is_only
        });
        let found = (0..count).filter_map(|a| {
            let own = cuts[a]?;
            let is_one = every.map_or_else(|| is_pair(own, (d1, d2)), |first| a % 2 == first);
            let (_, next) = self.next_two(a)?;
            let own = CornerKind::Chamfer {
                d1: own.0,
                d2: own.1,
            };
            is_one.then_some((a, next, own))
        });
        found.collect()
    }

    /// 辺 `middle` を、両どなりの辺の角の面取りとみたときの、角からの距離。面取りに見えなければ `None`。
    fn chamfer(&self, a: usize, middle: usize, next: usize) -> Option<(f64, f64)> {
        let (before, after) = (&self.edges[a], &self.edges[next]);
        let is_straight = [a, middle, next]
            .iter()
            .all(|i| self.edges[*i].is_straight());
        if !is_straight || a == next {
            return None;
        }
        let [x] = crossings(before, after)[..] else {
            return None;
        };
        let distances = (before.along(x) - before.length(), -after.along(x));
        (gt_len(distances.0, 0.0) && gt_len(distances.1, 0.0)).then_some(distances)
    }

    /// 辺 `a` の次が、2 本の線の間の丸い所（前に丸めた角）なら、その先の辺と、いまの半径。
    fn rounding(&self, a: usize) -> Option<(usize, CornerKind)> {
        /// これより鋭い角（30 度）の丸みは、少し先細りの長穴の端かもしれない。
        const SHARP: f64 = PI / 6.0;
        let (middle, next) = self.next_two(a)?;
        let (before, after) = (&self.edges[a], &self.edges[next]);
        let super::Carrier::Circle(_, radius) = self.edges[middle].carrier else {
            return None;
        };
        // 平行な線の間の半円は、角ではない。
        let turn = self.edges[middle].sweep?.abs();
        let corner = before.is_straight()
            && after.is_straight()
            && !crossings(before, after).is_empty()
            && turn < PI;
        // 先細りの長穴の端も、角ではない。もとの角が、両どなりのどちらの辺の長さよりも先にある。
        let ahead = radius * (turn / 2.0).tan();
        let is_slot = PI - turn < SHARP && ahead > before.length().max(after.length());
        let is_smooth = self.is_smooth(a, middle) && self.is_smooth(middle, next);
        (next != a && corner && !is_slot && is_smooth)
            .then_some((next, CornerKind::Fillet { radius }))
    }

    /// 辺 `a` の終わりと辺 `b` の始まりの間に、角を作れるか。
    fn fits(&self, a: usize, b: usize, kind: CornerKind, choice: Choice) -> bool {
        solve(&self.edges[a], &self.edges[b], kind, choice, &|_| true).is_some()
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
            changed: 1,
            skipped: 0,
            half_circle: half_circle(&self.edges[a], &self.edges[b], join),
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
