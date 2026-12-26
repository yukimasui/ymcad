//! 端を、載っている線に沿って動かして長さを変える（LENGTHEN。Issue #129、ADR-0087）。

use super::path::{ahead_of, End, Path};
use super::{can_extend, Geometry, Point2};
use crate::error::{CadError, Result};
use crate::geom::segment::Segment;

/// 長さの決め方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// 端を `point` へ動かす。線から離れていれば、線の上のいちばん近い所。
    To {
        /// 指した所。
        point: Point2,
        /// ポリラインの端の辺より手前の辺を指したとみなす、辺からの距離。
        near: f64,
    },
    /// 足す長さ。負なら縮める。
    By(f64),
    /// 全体の長さ。
    Total(f64),
}

/// [`lengthen`] の結果。
#[derive(Clone, Debug, PartialEq)]
pub struct Lengthened {
    /// 長さを変えた後の図形。
    pub geom: Geometry,
    /// 増えた部分。
    pub added: Option<Geometry>,
    /// 消えた部分。
    pub removed: Option<Geometry>,
    /// 変えた後の、全体の長さ。
    pub length: f64,
    /// 増えた長さ。縮めたら負。
    pub by: f64,
}

const SAME_LENGTH: CadError = CadError::NotEditable("長さが変わりません");
const TOO_SHORT: CadError = CadError::NotEditable("これ以上は縮められません（長さが無くなります）");
const FULL_TURN: CadError = CadError::NotEditable("1 周を超えるので、伸ばせません");
const NO_LENGTH: CadError = CadError::NotEditable("長さの無い図形は、伸ばす向きが決まりません");
const NO_END: CadError =
    CadError::NotEditable("円や閉じた図形には端が無いので、長さは変えられません");

/// ポリラインの円弧の辺を伸ばせる限り。1 周に近いと、ふくらみが無限大に近づいて座標が狂う。
const MOST_OF_A_TURN: f64 = 0.99;

/// 長さを変えられる種類の図形か。できないなら、その理由。
///
/// # Errors
///
/// 端の無い図形・線でない図形。
pub fn can_lengthen(geom: &Geometry) -> Result<()> {
    match geom {
        Geometry::Circle(_) | Geometry::Polyline(_) => can_extend(geom).map_err(|_| NO_END),
        _ => can_extend(geom),
    }
}

/// 図形の長さ。長さを変えられない図形は `None`。
#[must_use]
pub fn length_of(geom: &Geometry) -> Option<f64> {
    can_lengthen(geom).ok()?;
    Path::of(geom).map(|path| path.length())
}

/// `geom` の、`pick` に近い側の端を動かして長さを変える。もう片方の端は動かない。
///
/// # Errors
///
/// 端の無い図形・長さが無くなるか 1 周を超えるとき・長さが変わらないとき。
pub fn lengthen(geom: &Geometry, pick: Point2, reach: Reach) -> Result<Lengthened> {
    can_lengthen(geom)?;
    let path = Path::of(geom).ok_or(NO_LENGTH)?;
    if path.closed {
        return Err(NO_END);
    }
    let total = path.length();
    let end = if path.locate(pick) > total * 0.5 {
        End::Last
    } else {
        End::First
    };
    let (own, tip) = path.tip(end);
    let by = match reach {
        Reach::By(by) => by,
        Reach::Total(length) => length - total,
        Reach::To { point, near } => reached(&path, end, own, &tip, point, near),
    };
    if !by.is_finite() || total + by <= path.least {
        return Err(TOO_SHORT);
    }
    if by.abs() <= path.least {
        return Err(SAME_LENGTH);
    }

    let (geom, added, removed) = if by > 0.0 {
        let room = match geom {
            Geometry::Polyline(_) => {
                path.room_ahead(&tip) - (1.0 - MOST_OF_A_TURN) * circle_of(&tip)
            }
            _ => path.room_ahead(&tip) - path.least,
        };
        if by >= room {
            return Err(FULL_TURN);
        }
        let exact = ahead_by(&tip, by);
        // 吸い付いた点へ伸ばすときは、計算し直した点でなく、その点そのものにする。
        let to = match reach {
            Reach::To { point, .. } if point.dist(exact) <= path.tol => point,
            _ => exact,
        };
        let (geom, added) = path.grown_to(end, to, by).ok_or(NO_END)?;
        (geom, Some(added), None)
    } else {
        let (kept, gone) = match end {
            End::Last => {
                let at = path.snapped(total + by);
                (path.section(0.0, at), path.section(at, total))
            }
            End::First => {
                let at = path.snapped(-by);
                (path.section(at, total), path.section(0.0, at))
            }
        };
        (kept, None, Some(gone))
    };
    geom.validate()?;
    Ok(Lengthened {
        geom,
        added,
        removed,
        length: total + by,
        by,
    })
}

/// 円弧の区間の、円周の長さ。直線なら 0。
fn circle_of(s: &Segment) -> f64 {
    match s {
        Segment::Line(_) => 0.0,
        Segment::Arc(a) => std::f64::consts::TAU * a.radius(),
    }
}

/// 区間の終わりから `by` だけ先の点。
fn ahead_by(tip: &Segment, by: f64) -> Point2 {
    match tip {
        // 割合に直すと、水平な線をちょうどの長さだけ伸ばしても端数が出る。
        Segment::Line(l) => l.dir().map_or(l.b, |dir| l.b + dir * by),
        Segment::Arc(_) => tip.point_at((tip.length() + by) / tip.length()),
    }
}

/// 端を `p` へ動かすと増える長さ。
fn reached(path: &Path, end: End, own: usize, tip: &Segment, p: Point2, near: f64) -> f64 {
    let ahead = ahead_of(tip, p);
    // 円弧では、描いてある所を指すと、先へ回り込んだ長さが返る。
    let by = if ahead > path.room_ahead(tip) {
        ahead - circle_of(tip)
    } else {
        ahead
    };
    let shown = ahead_by(tip, by);
    let beside = path.locate_beside(own, p);
    match beside {
        Some((at, dist)) if dist <= near && dist < shown.dist(p) => match end {
            End::First => -at,
            End::Last => at - path.length(),
        },
        // 端の辺の手前は、辺が無くなる所まで。
        Some(_) => by.max(-tip.length()),
        None => by,
    }
}
