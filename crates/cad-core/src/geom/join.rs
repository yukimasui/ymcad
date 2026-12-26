//! 端のつながった線を 1 本にまとめる（JOIN。Issue #129、ADR-0087）。
//!
//! 1. 同じ直線の上で重なる線分は 1 本の線分に、同じ円の上で重なる円弧は 1 つに（[`overlap`]）
//! 2. 端がちょうど 2 つ集まる所をつなぐ。3 つ以上集まる所は、どれとつなぐか決まらないので、輪が閉じる所と
//!    まっすぐ続く線だけをつなぐ（[`forks`]）
//! 3. 残った端を、許すすき間（[`Allowance`]）まで、近いものどうしからつなぐ（[`reach`]）
//!
//! どれとどれがつながるかは、図形の並び順によらない。並び順で決まるのは、まとめた線の向きと、もとの図形の番号だけ。

mod forks;
mod overlap;
mod reach;
#[cfg(test)]
mod tests;

use std::f64::consts::{PI, TAU};

use super::region::{join_width_around, tree::Tree};
use super::tolerance::{eq_angle, len_tolerance};
use super::trim::meet::{along, halves_of_arc, Carrier};
use super::trim::path::{open_polyline, reversed};
use super::{Aabb, Arc, Circle, Gap, Line, Point2, Polyline, Segment};
use crate::entity::Geometry;
use crate::error::{CadError, Result};

use reach::Ends;

/// 1 つの区間で表す円弧の、いちばん大きい中心角。1 周に近いと、ふくらみが発散する。
const MAX_SWEEP: f64 = 1.5 * PI;

/// 離れていてもつなぐ幅。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Allowance {
    /// この幅まで、どこでもつなぐ。
    any: f64,
    /// この幅まで、線の長さに比べてわずかな所だけつなぐ。`any` 以上。
    slight: f64,
}

impl Allowance {
    /// `gap` まで、どこでもつなぐ。
    #[must_use]
    pub fn any(gap: f64) -> Self {
        Self {
            any: gap,
            slight: gap,
        }
    }

    /// `gap` まで。もともと離れている端はつながない。
    #[must_use]
    pub fn slight(gap: f64) -> Self {
        Self::default().and_slight(gap)
    }

    /// これに加えて、わずかに離れた所は `gap` までつなぐ。
    #[must_use]
    pub fn and_slight(self, gap: f64) -> Self {
        Self {
            any: self.any,
            slight: self.slight.max(gap),
        }
    }

    /// つなぐ幅の上限。
    #[must_use]
    pub fn width(self) -> f64 {
        self.slight
    }
}

/// 1 本にまとまった線。
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    /// まとめた形。
    pub geom: Geometry,
    /// もとの図形の番号。小さい順。向きは、先頭の図形に合わせてある。
    pub members: Vec<usize>,
}

/// まとめた結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joined {
    /// 形の変わったもの。
    pub chains: Vec<Chain>,
    /// どれともつながらず、もとのままの図形の番号。
    pub left: Vec<usize>,
    /// すき間をつないだ所。
    pub bridged: Vec<Gap>,
    /// まだ、わずかに離れている所。この中のいちばん広い幅を [`Allowance::and_slight`] で許せば、全部つながって空になる。
    pub apart: Vec<Gap>,
    /// 端が 3 つ以上集まっていて、どれとつなぐか決まらない所。
    pub forks: Vec<Point2>,
}

impl Joined {
    /// まだ離れている所のうち、いちばん広い所。
    #[must_use]
    pub fn widest(&self) -> Option<Gap> {
        let by_width = |a: &&Gap, b: &&Gap| a.width().total_cmp(&b.width());
        self.apart.iter().max_by(by_width).copied()
    }
}

/// つなげる図形か。
///
/// # Errors
///
/// つなげないなら、その理由。
pub fn can_join(geom: &Geometry) -> Result<()> {
    const CLOSED: CadError = CadError::NotEditable("円や閉じた図形には、つなぐ端がありません");
    match geom {
        Geometry::Line(l) if l.is_degenerate() => {
            Err(CadError::DegenerateGeometry("長さの無い線は、つなげません"))
        }
        Geometry::Line(_) => Ok(()),
        Geometry::Arc(a) if is_full(a) => Err(CLOSED),
        Geometry::Arc(_) => Ok(()),
        Geometry::Circle(_) => Err(CLOSED),
        Geometry::Polyline(p) if p.closed => Err(CLOSED),
        Geometry::Polyline(p) if p.segments().all(|s| s.is_degenerate()) => {
            Err(CadError::DegenerateGeometry("長さの無い線は、つなげません"))
        }
        Geometry::Polyline(_) => Ok(()),
        Geometry::Xline(_) => Err(CadError::NotEditable("作図線には、つなぐ端がありません")),
        Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) => {
            Err(CadError::NotEditable("文字・寸法・塗りは、つなげません"))
        }
        Geometry::Instance(_) => Err(CadError::NotEditable("コンポーネントは、つなげません")),
    }
}

/// `geoms` を、つながる所でまとめる。
///
/// どれも [`can_join`] であること。長さの無いものは [`Joined::left`] へ回る。
#[must_use]
pub fn join(geoms: &[&Geometry], gap: Allowance) -> Joined {
    let ends = geoms.iter().filter_map(|g| ends_of(g)).flatten();
    let near = join_width_around(ends);

    let mut out = Joined::default();
    let (strands, short) = overlap::strands(geoms, near);
    out.left = short;
    // 重なりをまとめて 1 周した円には、もう端が無い。
    let (round, strands): (Vec<Strand>, Vec<Strand>) = strands
        .into_iter()
        .partition(|s| matches!(s.whole, Geometry::Circle(_)));
    out.chains.extend(round.into_iter().map(|s| Chain {
        geom: s.whole,
        members: s.members,
    }));

    let ties = Ends::new(&strands).tie(near, gap);
    out.forks = ties.forks;
    out.apart = ties.apart;

    let mut seen = vec![false; strands.len()];
    for first in 0..strands.len() {
        if seen[first] {
            continue;
        }
        let (run, closed) = run_through(&ties.links, first);
        for (i, _) in &run {
            seen[*i] = true;
        }
        let mut members: Vec<usize> = run
            .iter()
            .flat_map(|(i, _)| strands[*i].members.iter().copied())
            .collect();
        members.sort_unstable();
        let geom = shape(&strands, &run, closed, near);
        // 端が合っていても、行って戻る線のように、閉じた形にならないものがある。
        if members.len() == 1 && geom == strands[first].whole {
            out.left.extend(members);
            continue;
        }
        out.chains.push(Chain { geom, members });
    }
    out.left.sort_unstable();
    out.bridged = ties.bridged;
    out
}

/// 1 周している円弧。
fn is_full(a: &Arc) -> bool {
    eq_angle(a.sweep(), TAU)
}

/// 1 本の線。端は 2 つ。
#[derive(Clone, Debug)]
struct Strand {
    /// 長さのある区間の並び。
    pieces: Vec<Segment>,
    /// 1 つの図形のまま残せるときの形。
    whole: Geometry,
    /// もとの図形の番号。
    members: Vec<usize>,
}

impl Strand {
    fn new(whole: Geometry, members: Vec<usize>) -> Self {
        let pieces: Vec<Segment> = match &whole {
            Geometry::Line(l) => vec![Segment::Line(*l)],
            Geometry::Arc(a) if a.sweep() <= MAX_SWEEP => {
                let bulge = (a.sweep() / 4.0).tan();
                vec![Segment::new(a.start_point(), a.end_point(), bulge)]
            }
            Geometry::Arc(a) => halves_of_arc(a).into(),
            Geometry::Polyline(p) => p.segments().filter(|s| !s.is_degenerate()).collect(),
            _ => Vec::new(),
        };
        Self {
            pieces,
            whole,
            members,
        }
    }

    fn length(&self) -> f64 {
        self.pieces.iter().map(Segment::length).sum()
    }

    fn ends(&self) -> [Point2; 2] {
        [
            self.pieces[0].start(),
            self.pieces[self.pieces.len() - 1].end(),
        ]
    }

    /// `end`（0 が始点、1 が終点）を終わりにした、端の区間。
    fn tip(&self, end: usize) -> Segment {
        if end == 0 {
            reversed(&self.pieces[0])
        } else {
            self.pieces[self.pieces.len() - 1]
        }
    }
}

/// つなぐ端。つなげる図形でなければ無い。
fn ends_of(geom: &Geometry) -> Option<[Point2; 2]> {
    match geom {
        Geometry::Line(l) => Some([l.a, l.b]),
        Geometry::Arc(a) => Some([a.start_point(), a.end_point()]),
        Geometry::Polyline(p) => Some([p.vertices.first()?.point, p.vertices.last()?.point]),
        _ => None,
    }
}

/// 点のまわりの、幅 `reach` の範囲。
fn around(p: Point2, reach: f64) -> Aabb {
    Aabb::new(p, p).expanded(reach)
}

/// `first` を通る 1 本を、端から端まで。`true` は、もとの向きと逆にたどる。
fn run_through(links: &[Option<usize>], first: usize) -> (Vec<(usize, bool)>, bool) {
    let mut run = vec![(first, false)];
    let mut exit = 2 * first + 1;
    while let Some(enter) = links[exit] {
        if enter / 2 == first {
            return (run, true);
        }
        run.push((enter / 2, enter % 2 == 1));
        exit = enter ^ 1;
    }
    let mut before = Vec::new();
    let mut enter = 2 * first;
    while let Some(exit) = links[enter] {
        before.push((exit / 2, exit % 2 == 0));
        enter = exit ^ 1;
    }
    before.reverse();
    before.extend(run);
    (before, false)
}

/// つないだ 1 本の形。
fn shape(strands: &[Strand], run: &[(usize, bool)], closed: bool, near: f64) -> Geometry {
    if let [(only, _)] = run {
        if !closed {
            return strands[*only].whole.clone();
        }
    }
    if let Some(round) = around_one_circle(strands, run, closed, near) {
        return round;
    }
    let mut pieces: Vec<Segment> = Vec::new();
    for (i, backward) in run {
        let own = &strands[*i].pieces;
        let next: Vec<Segment> = if *backward {
            own.iter().rev().map(reversed).collect()
        } else {
            own.clone()
        };
        if pieces.is_empty() {
            pieces = next;
            continue;
        }
        let mut next = next.into_iter();
        if let (Some(a), Some(b)) = (pieces.pop(), next.next()) {
            pieces.extend(connect(a, b, near));
        }
        pieces.extend(next);
    }
    if closed {
        if let Some(made) = close_up(pieces.clone(), near) {
            return Geometry::Polyline(made);
        }
        if let [(only, _)] = run {
            return strands[*only].whole.clone();
        }
    }
    if let [Segment::Line(l)] = &pieces[..] {
        return Geometry::Line(*l);
    }
    Geometry::Polyline(open_polyline(&pieces))
}

/// 端と端を結んだ、閉じた形。中身のある形にならなければ `None`。
fn close_up(mut pieces: Vec<Segment>, near: f64) -> Option<Polyline> {
    if let [only] = pieces[..] {
        // 載っている線を延ばして閉じると 1 周してしまう。まっすぐ結ぶ。
        if only.end().dist(only.start()) <= near {
            return None;
        }
        pieces.push(Segment::new(only.end(), only.start(), 0.0));
    } else {
        let (last, first) = (pieces.pop()?, pieces.remove(0));
        if pieces.is_empty() {
            pieces = close_pair(last, first, near);
        } else {
            let joint = connect(last, first, near);
            // 先頭の辺を始めの位置に残す。
            let (first, before) = joint.split_last()?;
            pieces.insert(0, *first);
            pieces.extend_from_slice(before);
        }
    }
    let mut made = open_polyline(&pieces);
    made.vertices.pop();
    made.closed = true;
    made.can_close().then_some(made)
}

/// 2 つの区間だけで閉じる形。つなぎ目は両端にある。
fn close_pair(last: Segment, first: Segment, near: f64) -> Vec<Segment> {
    // `first` の終わりと `last` の始まりは、もうつないである。
    let joint = connect(last, first, near);
    match &joint[..] {
        [last, bridge @ .., first] => {
            let mut pieces = vec![*first, *last];
            pieces.extend_from_slice(bridge);
            pieces
        }
        _ => vec![first, last],
    }
}

/// `a` の終わりから `b` の始まりへつなぐ。2 つか、同じ線の続きなら 1 つ、間を埋めたなら 3 つの区間。
fn connect(a: Segment, b: Segment, near: f64) -> Vec<Segment> {
    let (from, to) = (a.end(), b.start());
    let width = from.dist(to);
    if width <= near {
        return merged(&a, &b, near).map_or_else(|| vec![a, b], |one| vec![one]);
    }
    // 2 本の載っている線が、すぐそばで出会うなら、そこを角にする。
    if let (Some(on_a), Some(on_b)) = (Carrier::of(&a), Carrier::of(&b)) {
        let corner = on_a
            .meet(&on_b)
            .into_iter()
            .flatten()
            .filter(|p| p.dist(from) <= width && p.dist(to) <= width)
            .min_by(|p, q| (p.dist(from) + p.dist(to)).total_cmp(&(q.dist(from) + q.dist(to))));
        let ends = corner.and_then(|p| Some((ending_at(&a, p)?, ending_at(&reversed(&b), p)?)));
        if let Some((a, b)) = ends {
            return vec![a, reversed(&b)];
        }
        // 同じ線の先にあるなら、そこまで伸ばして 1 つにする。
        if on_a.offset(to).abs() <= near && along(&a, to) > a.length() {
            if let Some(one) = ending_at(&a, to).and_then(|a| merged(&a, &b, near)) {
                return vec![one];
            }
        }
    }
    vec![a, Segment::new(from, to, 0.0), b]
}

/// 始まりと載っている線をそのままに、終わりを `to`（線の上の点）にした区間。
fn ending_at(s: &Segment, to: Point2) -> Option<Segment> {
    let least = len_tolerance(s.length(), s.length());
    match s {
        Segment::Line(l) => (along(s, to) > least).then(|| Segment::new(l.a, to, 0.0)),
        Segment::Arc(a) => {
            let turn = a.sweep() * a.closest_param(to);
            let is_drawn = turn.signum() == a.sweep().signum() && turn.abs() <= MAX_SWEEP;
            (is_drawn && a.closest_param(to) * a.length() > least)
                .then(|| Segment::new(a.start(), to, (turn / 4.0).tan()))
        }
    }
}

/// `b` が `a` と同じ線の続きなら、1 つにした区間。
fn merged(a: &Segment, b: &Segment, near: f64) -> Option<Segment> {
    let onward = a.end_direction()?.dot(b.start_direction()?) > 0.0;
    match (a, b) {
        (Segment::Line(l), Segment::Line(m)) if onward => {
            let whole = Line::new(l.a, m.b);
            let on = whole.dir()?.cross(l.b - l.a).abs() <= near;
            on.then_some(Segment::Line(whole))
        }
        (Segment::Arc(l), Segment::Arc(m)) if onward && (l.bulge() > 0.0) == (m.bulge() > 0.0) => {
            let sweep = l.sweep() + m.sweep();
            let on = |s: &Segment, other: &Segment| {
                Carrier::of(s).is_some_and(|c| {
                    [other.start(), other.midpoint(), other.end()]
                        .iter()
                        .all(|p| c.offset(*p).abs() <= near)
                })
            };
            let same = if l.length() >= m.length() {
                on(a, b)
            } else {
                on(b, a)
            };
            (same && sweep.abs() <= MAX_SWEEP)
                .then(|| Segment::new(l.start(), m.end(), (sweep / 4.0).tan()))
        }
        _ => None,
    }
}

/// 同じ円の円弧だけがつながったものは、円弧か円にする。
fn around_one_circle(
    strands: &[Strand],
    run: &[(usize, bool)],
    closed: bool,
    near: f64,
) -> Option<Geometry> {
    let arc = |(i, _): &(usize, bool)| match &strands[*i].whole {
        Geometry::Arc(a) => Some(*a),
        _ => None,
    };
    let backward = run[0].1;
    let arcs: Vec<Arc> = run.iter().map(arc).collect::<Option<_>>()?;
    let longest = arcs
        .iter()
        .max_by(|a, b| a.length().total_cmp(&b.length()))?;
    let is_one = run.iter().all(|(_, b)| *b == backward)
        && arcs
            .iter()
            .all(|a| overlap::is_same_circle(longest, a, near));
    if !is_one {
        return None;
    }
    if closed {
        return Some(Geometry::Circle(Circle::new(
            longest.center,
            longest.radius,
        )));
    }
    let (mut first, mut last) = (arcs[0], arcs[arcs.len() - 1]);
    if backward {
        std::mem::swap(&mut first, &mut last);
    }
    Some(Geometry::Arc(Arc::new(
        longest.center,
        longest.radius,
        first.start_angle,
        last.end_angle,
    )))
}
