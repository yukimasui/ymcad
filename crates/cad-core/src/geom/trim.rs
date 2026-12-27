//! 図形を交わる所で切る（TRIM）・次に交わる所まで伸ばす（EXTEND）。
//!
//! 図形の種類ごとに書くと、対象と相手の組み合わせの数だけ間違える所が増える。そこで、線分・円弧・円・
//! ポリラインを「線分か円弧の区間の並び」（[`path::Path`]）という 1 つの形に直し、切る所を
//! **始点からの長さ**で持つ。割合（0〜1）で比べると、とても長い線や短い線で許容誤差の意味が変わる。
//!
//! ここの関数は図面を変えない。画面の仮の表示も、コマンドの実行も同じ関数を呼ぶので、見えていたとおりに
//! 切れる。

pub mod lengthen;
pub(super) mod meet;
pub(super) mod path;
pub mod split;
#[cfg(test)]
mod tests;

use super::segment::Segment;
use super::{Aabb, Point2};
use crate::entity::Geometry;
use crate::error::{CadError, Result};

use path::{End, Path};

/// 切る・伸ばす相手になる図形と、その範囲。範囲は、関係の無い図形を先に外すのに使う。
///
/// コンポーネントの配置は、中身に展開してから渡す（定義を引かないので、そのままでは相手にならない）。
#[derive(Clone, Copy, Debug)]
pub struct Edge<'a> {
    /// 形。
    pub geom: &'a Geometry,
    /// `geom` を包む範囲。
    pub bounds: Aabb,
}

/// [`trim`] の結果。`kept` と `removed` を合わせると元の図形になる。
#[derive(Clone, Debug, PartialEq)]
pub struct Trimmed {
    /// 残る部分。元の図形をたどる順。全部消えるなら空。
    pub kept: Vec<Geometry>,
    /// 消える部分。
    pub removed: Vec<Geometry>,
}

/// [`extend`] の結果。
#[derive(Clone, Debug, PartialEq)]
pub struct Extended {
    /// 伸ばした後の図形。
    pub geom: Geometry,
    /// 増えた部分。
    pub added: Vec<Geometry>,
}

/// 交わる図形が無くて切れない。丸ごと消す手があることは、画面の側で足す（キーの名前はここでは決めない）。
pub const NO_CROSSING: CadError = CadError::NotEditable("交わる図形がありません");
const ONE_CROSSING: CadError =
    CadError::NotEditable("円や閉じた図形は、交わる所が 2 つ以上ないと切れません");
const NOTHING_AHEAD: CadError = CadError::NotEditable("この向きに、伸ばす先の図形がありません");
const NO_END: CadError = CadError::NotEditable("円や閉じた図形には、伸ばす端がありません");

/// `target` を、`edges` と交わる所（自分と交わる所も含む）で区切り、`at` のそれぞれにいちばん近い部分を取り除く。
///
/// `at` がいくつあっても、区切り方は切る前の形で決める（なぞって切るときに、順番で結果が変わらない）。
///
/// # Errors
///
/// 切れない種類の図形・交わる所が足りないとき。
pub fn trim<'a>(
    target: &Geometry,
    edges: impl IntoIterator<Item = Edge<'a>>,
    at: &[Point2],
) -> Result<Trimmed> {
    can_trim(target)?;
    let path = Path::of(target).ok_or(NO_CROSSING)?;
    let cuts = path.cuts(edges);
    let total = path.length();
    let bounds: Vec<f64> = if path.closed {
        if cuts.len() < 2 {
            return Err(if cuts.is_empty() {
                NO_CROSSING
            } else {
                ONE_CROSSING
            });
        }
        let seam = cuts[0] + total;
        cuts.into_iter().chain([seam]).collect()
    } else {
        // 端の上だけで交わる線は、全体が 1 つの部分になる。
        if cuts.is_empty() {
            return Err(NO_CROSSING);
        }
        let inner = cuts
            .into_iter()
            .filter(|s| *s > path.least && *s < total - path.least);
        [0.0].into_iter().chain(inner).chain([total]).collect()
    };

    let parts = bounds.len() - 1;
    let mut is_removed = vec![false; parts];
    for p in at {
        let mut s = path.locate(*p);
        if path.closed && s < bounds[0] {
            s += total;
        }
        let after = bounds.partition_point(|b| *b <= s);
        is_removed[after.saturating_sub(1).min(parts - 1)] = true;
    }
    if is_removed.iter().all(|r| *r) {
        return Ok(Trimmed {
            kept: Vec::new(),
            removed: vec![target.clone()],
        });
    }

    // 閉じた形は、扱いが変わる所から数え始める（継ぎ目で 2 つに分けない）。
    let first = if path.closed {
        (0..parts)
            .find(|i| is_removed[*i] != is_removed[(i + parts - 1) % parts])
            .unwrap_or(0)
    } else {
        0
    };
    let mut result = Trimmed {
        kept: Vec::new(),
        removed: Vec::new(),
    };
    let mut i = 0;
    while i < parts {
        let removed = is_removed[(first + i) % parts];
        let from = i;
        while i < parts && is_removed[(first + i) % parts] == removed {
            i += 1;
        }
        let place = |k: usize| {
            let k = first + k;
            if k > parts {
                bounds[k - parts] + total
            } else {
                bounds[k]
            }
        };
        let section = path.section(place(from), place(i));
        // 許容誤差の見落としがあっても、壊れた形を渡さない（図面を変える前に断る）。
        section.validate()?;
        if removed {
            result.removed.push(section);
        } else {
            result.kept.push(section);
        }
    }
    Ok(result)
}

/// `target` の、`at` のそれぞれに近い側の端を、次に `edges`（か自分のほかの区間）と交わる所まで伸ばす。
///
/// 円弧は同じ円の上を、もう片方の端に届く手前まで伸ばす。
///
/// # Errors
///
/// 伸ばせない種類の図形・どの端も、伸ばす先に何も無いとき。
pub fn extend<'a>(
    target: &Geometry,
    edges: impl IntoIterator<Item = Edge<'a>> + Clone,
    at: &[Point2],
) -> Result<Extended> {
    can_extend(target)?;
    let path = Path::of(target).ok_or(NOTHING_AHEAD)?;
    if path.closed {
        return Err(NO_END);
    }
    let near_end = |p: &Point2| path.locate(*p) > path.length() * 0.5;
    let mut result = Extended {
        geom: target.clone(),
        added: Vec::new(),
    };
    for end in [End::Last, End::First] {
        if !at.iter().any(|p| near_end(p) == (end == End::Last)) {
            continue;
        }
        let grown = Path::of(&result.geom).and_then(|now| now.extended(end, edges.clone()));
        if let Some((geom, added)) = grown {
            result.geom = geom;
            result.added.push(added);
        }
    }
    if result.added.is_empty() {
        return Err(NOTHING_AHEAD);
    }
    result.geom.validate()?;
    Ok(result)
}

/// 線分 `a`–`b`（なぞった跡の 1 区間）が `target` を横切る点。切れない種類の図形は空。
#[must_use]
pub fn crossings(target: &Geometry, a: Point2, b: Point2) -> Vec<Point2> {
    let stroke = Segment::new(a, b, 0.0);
    if stroke.is_degenerate() || (can_trim(target).is_err() && can_extend(target).is_err()) {
        return Vec::new();
    }
    Path::of(target).map_or_else(Vec::new, |path| path.crossed_by(&stroke))
}

/// 切れる種類の図形か。できないなら、その理由。
///
/// # Errors
///
/// 切れない種類の図形。
pub fn can_trim(geom: &Geometry) -> Result<()> {
    match geom {
        Geometry::Line(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Polyline(_) => {
            Ok(())
        }
        Geometry::Xline(_) => Err(CadError::NotEditable("作図線は切れません")),
        Geometry::Text(_) => Err(CadError::NotEditable("文字は切れません")),
        Geometry::Dimension(_) => Err(CadError::NotEditable("寸法は切れません")),
        Geometry::Hatch(_) => Err(CadError::NotEditable("塗りは切れません")),
        Geometry::Instance(_) => Err(CadError::NotEditable(
            "コンポーネントの配置は切れません（中の図形は、分解するか中身を編集すると切れます）",
        )),
    }
}

/// 伸ばせる種類の図形か。できないなら、その理由。
///
/// # Errors
///
/// 伸ばせない種類の図形。
pub fn can_extend(geom: &Geometry) -> Result<()> {
    match geom {
        Geometry::Line(_) | Geometry::Arc(_) => Ok(()),
        Geometry::Polyline(p) if !p.closed => Ok(()),
        Geometry::Circle(_) | Geometry::Polyline(_) => Err(NO_END),
        Geometry::Xline(_) => Err(CadError::NotEditable(
            "作図線は、もともと端が無いので伸ばせません",
        )),
        Geometry::Text(_) => Err(CadError::NotEditable("文字は伸ばせません")),
        Geometry::Dimension(_) => Err(CadError::NotEditable(
            "寸法は、測る点のつまみを動かして伸ばします",
        )),
        Geometry::Hatch(_) => Err(CadError::NotEditable("塗りは伸ばせません")),
        Geometry::Instance(_) => Err(CadError::NotEditable(
            "コンポーネントの配置は伸ばせません（中の図形は、分解するか中身を編集すると伸ばせます）",
        )),
    }
}
