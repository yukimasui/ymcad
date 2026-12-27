//! 続けて置いた狭い寸法の、数字の場所（ADR-0069 の決定 7）。
//!
//! 狭くて数字の入らない寸法は、数字を寸法線の続きに置く。その先へ次の寸法を続けると、数字が隣の範囲の上に乗り、
//! 隣の値に読める。次を置いたときに、前の数字を自分の範囲の真ん中へ上げる。

use cad_core::dimension::{DimShape, Dimension, TextPlace};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Point2, Vec2};
use cad_core::{Document, EntityId, Geometry};

/// 上げる段の数。これだけ探しても空いていなければ、いちばん上に置く。
const TIERS: u8 = 3;

/// 数字の占める四角を、寸法線に沿う向きと、それに直角な向きで測ったもの。
#[derive(Clone, Copy)]
struct Room {
    center: Vec2,
    half: Vec2,
}

impl Room {
    /// 続けて 1 つの数に読めるか。重なっていなくても、寸法線に沿う間が `letter`（字 1 つ分）より狭ければ、
    /// 「3」と「25」が「325」に見える。
    fn runs_into(&self, other: &Self, letter: f64) -> bool {
        let apart = other.center - self.center;
        let reach = self.half + other.half;
        apart.x.abs() < reach.x + letter && apart.y.abs() < reach.y
    }
}

/// 同じ高さに並んだ寸法を測る軸。`u` は寸法線の向き。
struct Row {
    origin: Point2,
    u: Vec2,
}

impl Row {
    fn local(&self, p: Point2) -> Vec2 {
        let from = p - self.origin;
        Vec2::new(from.dot(self.u), from.dot(self.u.perp()))
    }

    /// 寸法線の両端の、低いほうと高いほう。この軸の上に無い寸法では `None`。
    fn span(&self, dim: &Dimension) -> Option<[f64; 2]> {
        if !matches!(dim.shape, DimShape::Linear { .. }) {
            return None;
        }
        let [a, b] = dim.line_ends().map(|p| self.local(p));
        let is_level = eq_len(a.y, 0.0) && eq_len(b.y, 0.0);
        is_level.then(|| [a.x.min(b.x), a.x.max(b.x)])
    }

    /// 数字の四角。
    fn room(&self, dim: &Dimension) -> Room {
        let text = dim.parts().text;
        let layout = text.layout();
        let (width, height) = (layout.width(), block(dim, layout.lines.len()));
        let along = Vec2::from_angle(text.rotation);
        let (x, y) = (along.dot(self.u).abs(), along.cross(self.u).abs());
        Room {
            center: self.local(text.position),
            half: Vec2::new(width * x + height * y, width * y + height * x) * 0.5,
        }
    }
}

/// `lines` 行の数字の高さ。行の間も含めて、1 行ずつの高さに離れを足して数える。
fn block(dim: &Dimension, lines: usize) -> f64 {
    let style = &dim.style;
    let mut height = -style.text_gap;
    for _ in 0..lines {
        height += style.text_height + style.text_gap;
    }
    height * style.scale
}

/// `new` を置くと、その上に数字が乗る寸法を、数字を上げた形で返す。
///
/// 手で動かした数字と、ロックしたレイヤのものは変えない。
pub(super) fn raised(doc: &Document, new: &Dimension) -> Vec<(EntityId, Geometry)> {
    let [from, to] = new.line_ends();
    let Some(u) = (to - from).normalized() else {
        return Vec::new();
    };
    let row = Row { origin: from, u };
    let Some(span) = row.span(new) else {
        return Vec::new();
    };
    let new_room = row.room(new);
    let is_outside = |x: f64, [low, high]: [f64; 2]| x < low || high < x;
    let letter = new.style.text_height * new.style.scale;
    let is_new_narrow = is_outside(new_room.center.x, span);

    let same_row = doc.entities().iter().filter_map(|(id, e)| {
        let Geometry::Dimension(dim) = &e.geom else {
            return None;
        };
        let layers = doc.layers();
        let at = row.span(dim).filter(|_| layers.is_entity_visible(e))?;
        Some((id, dim, at, layers.is_entity_editable(e)))
    });
    let mut others: Vec<_> = same_row
        .map(|(id, dim, at, can_edit)| (id, dim, at, can_edit, row.room(dim)))
        .collect();

    let mut out = Vec::new();
    for i in 0..others.len() {
        let (id, dim, at, can_edit, room) = others[i];
        let touches = eq_len(at[1], span[0]) || eq_len(at[0], span[1]);
        let is_toward = (room.center.x > at[1]) == (span[0] >= at[0]);
        let is_over = is_outside(room.center.x, at) && is_toward && touches;
        let is_misread = is_new_narrow || room.runs_into(&new_room, letter);
        if !(can_edit && is_over && is_misread && dim.text_at.is_none()) {
            continue;
        }
        let taken = |room: &Room| {
            let rest = others.iter().enumerate().filter(|(k, _)| *k != i);
            let mut rest = rest.map(|(_, other)| &other.4).chain([&new_room]);
            rest.any(|other| room.runs_into(other, letter))
        };
        let dim = raise(dim, &row, at, room.half, taken);
        others[i].4 = row.room(&dim);
        out.push((id, Geometry::Dimension(Box::new(dim))));
    }
    out
}

/// 数字を、寸法線の外側（測る点と反対の側）の、空いている段へ上げた形。補助線の先を越えた所に置く。
fn raise(
    dim: &Dimension,
    row: &Row,
    [low, high]: [f64; 2],
    half: Vec2,
    is_taken: impl Fn(&Room) -> bool,
) -> Dimension {
    let style = &dim.style;
    let measured = dim.shape.measured_points();
    let side: f64 = measured.iter().take(2).map(|p| row.local(*p).y).sum();
    let side = if side > 0.0 { -1.0 } else { 1.0 };
    let gap = style.text_gap * style.scale;
    let first = style.ext_overrun * style.scale + gap + half.y;
    let step = 2.0 * (half.y + gap);
    let room_at = |tier: u8| Room {
        center: Vec2::new(
            f64::midpoint(low, high),
            side * (first + f64::from(tier) * step),
        ),
        half,
    };
    let mut tiers = (0..TIERS).map(room_at);
    let room = tiers.find(|room| !is_taken(room));
    let room = room.unwrap_or_else(|| room_at(TIERS - 1));
    let center = row.origin + row.u * room.center.x + row.u.perp() * room.center.y;
    // 線の上に置く数字は、真ん中ではなく足もとで決める。
    let foot = match style.text_place {
        TextPlace::Above => {
            let up = Vec2::from_angle(dim.parts().text.rotation).perp();
            center - up * (gap + half.y)
        }
        TextPlace::Between | TextPlace::Level => center,
    };
    dim.with_text_at(foot)
}
