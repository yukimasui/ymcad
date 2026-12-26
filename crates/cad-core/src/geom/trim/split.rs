//! 図形の上の 2 点の間を消す・1 点で 2 つに分ける（BREAK。Issue #129、ADR-0087）。
//!
//! TRIM と同じ「始点からの長さ」で持つ。違うのは、切る所を交わりでなく指した点で決めること。

use super::path::Path;
use super::{can_trim, Geometry, Point2};
use crate::error::{CadError, Result};

/// [`break_between`] の結果。`kept` と `removed` を合わせると元の図形になる。
#[derive(Clone, Debug, PartialEq)]
pub struct Broken {
    /// 残る部分。元の図形をたどる順。
    pub kept: Vec<Geometry>,
    /// 消える部分。
    pub removed: Geometry,
    /// 消える部分の長さ。
    pub length: f64,
}

const NO_LENGTH: CadError = CadError::NotEditable("長さの無い図形は切れません");
const BAD_LENGTH: CadError = CadError::NotEditable("0 より大きい長さを指定してください");
const SAME_PLACE: CadError = CadError::NotEditable("2 点が同じ所です。離れた所を指してください");
const NOTHING_LEFT: CadError = CadError::NotEditable("端から端までなので、全部消えてしまいます");
pub(super) const PAST_END: CadError =
    CadError::NotEditable("消す長さが、図形の端までの長さを超えています");
const AT_END: CadError = CadError::NotEditable("図形の端では、2 つに分かれません");
const NO_SPLIT_CLOSED: CadError =
    CadError::NotEditable("円や閉じた図形は、1 点で切っても 2 つに分かれません");

/// 2 点の間を消せる種類の図形か。できないなら、その理由。
///
/// # Errors
///
/// 切れない種類の図形。
pub fn can_break(geom: &Geometry) -> Result<()> {
    match geom {
        Geometry::Xline(_) => Err(CadError::NotEditable(
            "作図線は切れません（片側だけに限りなく伸びる線は、図形として持てません）",
        )),
        _ => can_trim(geom),
    }
}

/// 一回りしている図形か。2 点の間が 2 つあるので、どちらを消すかを選べる。
#[must_use]
pub fn goes_around(geom: &Geometry) -> bool {
    can_break(geom).is_ok() && Path::of(geom).is_some_and(|path| path.closed)
}

/// `geom` の、`from` と `to` にいちばん近い所の間を消す。端の外を指したら、端まで消す。
///
/// 円と閉じた図形では、短いほうの間を消す。`other_side` なら長いほう。
///
/// # Errors
///
/// 切れない種類の図形・2 点が同じ所・全部消えるとき。
pub fn break_between(
    geom: &Geometry,
    from: Point2,
    to: Point2,
    other_side: bool,
) -> Result<Broken> {
    can_break(geom)?;
    let path = Path::of(geom).ok_or(NO_LENGTH)?;
    let (a, b) = (path.locate(from), path.locate(to));
    if path.closed && is_ahead(&path, a, b) == other_side {
        without(&path, b, a)
    } else {
        without(&path, a, b)
    }
}

/// `geom` の、`from` にいちばん近い所から、`toward` のあるほうへ `length` だけ消す。
///
/// 円と閉じた図形では、短く回って `toward` に着くほうへ進む。`other_side` なら逆へ。
///
/// # Errors
///
/// 切れない種類の図形・長さが 0 以下か、端までの長さを超えるとき・全部消えるとき。
pub fn break_along(
    geom: &Geometry,
    from: Point2,
    toward: Point2,
    length: f64,
    other_side: bool,
) -> Result<Broken> {
    can_break(geom)?;
    let path = Path::of(geom).ok_or(NO_LENGTH)?;
    let total = path.length();
    if !length.is_finite() || length <= path.least {
        return Err(BAD_LENGTH);
    }
    let (a, b) = (path.locate(from), path.locate(toward));
    if path.closed {
        if length >= total - path.least {
            return Err(NOTHING_LEFT);
        }
        return if is_ahead(&path, a, b) == other_side {
            without(&path, (a - length).rem_euclid(total), a)
        } else {
            without(&path, a, (a + length).rem_euclid(total))
        };
    }
    let end = if b >= a { a + length } else { a - length };
    if end < -path.least || end > total + path.least {
        return Err(PAST_END);
    }
    without(&path, a, end.clamp(0.0, total))
}

/// 閉じた形で、`a` から先へ進むほうが `b` に近いか。
fn is_ahead(path: &Path, a: f64, b: f64) -> bool {
    turn(path, a, b) <= path.length() * 0.5
}

/// 閉じた形で、`s` から先へ `e` まで進む長さ。
fn turn(path: &Path, s: f64, e: f64) -> f64 {
    if e >= s {
        e - s
    } else {
        e - s + path.length()
    }
}

/// `s` と `e`（始点からの長さ）の間を消す。閉じた形では、`s` から先へ進んで `e` まで。
fn without(path: &Path, s: f64, e: f64) -> Result<Broken> {
    let total = path.length();
    let (s, e) = (path.snapped(s), path.snapped(e));
    let broken = if path.closed {
        let length = turn(path, s, e);
        if length <= path.least || total - length <= path.least {
            return Err(SAME_PLACE);
        }
        // 継ぎ目をまたぐ部分は、終わりが全長を超える。
        let after = |s: f64, e: f64| if e > s { e } else { e + total };
        Broken {
            kept: vec![path.section(e, after(e, s))],
            removed: path.section(s, after(s, e)),
            length,
        }
    } else {
        let (lo, hi) = (s.min(e), s.max(e));
        if hi - lo <= path.least {
            return Err(SAME_PLACE);
        }
        // 端のすぐそばに、短すぎる切れ端を残さない。
        let hi = if total - hi > path.least { hi } else { total };
        let mut kept = Vec::new();
        if lo > 0.0 {
            kept.push(path.section(0.0, lo));
        }
        if hi < total {
            kept.push(path.section(hi, total));
        }
        if kept.is_empty() {
            return Err(NOTHING_LEFT);
        }
        Broken {
            kept,
            removed: path.section(lo, hi),
            length: hi - lo,
        }
    };
    for part in broken.kept.iter().chain([&broken.removed]) {
        part.validate()?;
    }
    Ok(broken)
}

/// `geom` を、`at` にいちばん近い所で 2 つに分ける。何も消えない。
///
/// # Errors
///
/// 切れない種類の図形・閉じた図形・端を指したとき。
pub fn split_at(geom: &Geometry, at: Point2) -> Result<[Geometry; 2]> {
    can_break(geom)?;
    let path = Path::of(geom).ok_or(NO_LENGTH)?;
    if path.closed {
        return Err(NO_SPLIT_CLOSED);
    }
    let total = path.length();
    let place = path.snapped(path.locate(at));
    if place <= path.least || total - place <= path.least {
        return Err(AT_END);
    }
    let parts = [path.section(0.0, place), path.section(place, total)];
    for part in &parts {
        part.validate()?;
    }
    Ok(parts)
}
