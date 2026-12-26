//! 図形を平行にずらした形（OFFSET）。
//!
//! 線分・作図線は平行に、円・円弧は半径を増減する。ポリラインは [`outline`] が受け持つ。

mod outline;
#[cfg(test)]
mod tests;

use super::point::{Point2, Vec2};
use super::segment::Segment;
use super::tolerance::{gt_len, is_zero_len, EPS_ANGLE};
use super::{Arc, Circle, Line, Polyline};
use crate::entity::Geometry;
use crate::error::{CadError, Result};

/// 平行にずらせる距離の上限。図面に置ける座標の上限（DXF の読み込みが壊れた値とみなす大きさ）と同じ。
pub const MAX_DISTANCE: f64 = 1e11;

/// 図形をたどる向きに対して、どちら側か。
///
/// 円と円弧は反時計回りにたどるので、[`Self::Left`] が内側になる。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// 進行方向の左。
    Left,
    /// 進行方向の右。
    Right,
}

impl Side {
    /// 図形から見て `p` のある側。
    ///
    /// `p` が図形の上にあって決められないときと、ずらせない種類の図形なら `None`。
    #[must_use]
    pub fn toward(geom: &Geometry, p: Point2) -> Option<Self> {
        Some(Self::of_sign(Reach::of(geom, p)?.left))
    }

    fn of_sign(left: f64) -> Self {
        if left > 0.0 {
            Self::Left
        } else {
            Self::Right
        }
    }

    fn sign(self) -> f64 {
        match self {
            Self::Left => 1.0,
            Self::Right => -1.0,
        }
    }
}

/// [`MAX_DISTANCE`] を超えたときの理由。
pub const TOO_FAR: &str = "平行にずらす距離が大きすぎて、図面に置けません";

/// 凸の角のつなぎ方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OffsetCorner {
    /// 隣どうしを交わるまで延ばして尖らせる。延ばしても交わらない角と、ほとんど折り返す角は丸くつなぐ。
    #[default]
    Sharp,
    /// 角を中心にした円弧でつなぐ。
    Round,
}

/// 平行にずらせる種類の図形か。できないなら、その理由。
///
/// 画面で図形に乗せたときと、実際にずらすときとで、同じ理由を出すための入り口。
pub fn can_offset(geom: &Geometry) -> Result<()> {
    match geom {
        Geometry::Line(_)
        | Geometry::Xline(_)
        | Geometry::Circle(_)
        | Geometry::Arc(_)
        | Geometry::Polyline(_) => Ok(()),
        Geometry::Instance(_) => Err(CadError::NotEditable(
            "コンポーネントの配置は平行にずらせません（中の図形は、分解するか中身を編集するとずらせます）",
        )),
        Geometry::Text(_) => Err(CadError::NotEditable("文字は平行にずらせません")),
        Geometry::Dimension(_) => Err(CadError::NotEditable("寸法は平行にずらせません")),
        Geometry::Hatch(_) => Err(CadError::NotEditable("塗りは平行にずらせません")),
    }
}

/// [`offset`] の手間の目安。およそ「区間の数 × 距離の届く範囲にある区間の数」で、1 あたり 1 マイクロ秒ほど
/// （リリースビルド）。
///
/// 端から端まで一様に並んだ線として見積もる。渦を巻いた線では多めに出る。
#[must_use]
pub fn workload(geom: &Geometry, distance: f64) -> f64 {
    let Geometry::Polyline(p) = geom else {
        return 1.0;
    };
    #[allow(clippy::cast_precision_loss)] // 頂点の数は 2 の 52 乗よりずっと小さい。
    let n = p.vertex_count() as f64;
    let near = 2.0 * distance / p.bbox().size().len();
    // 広がりの無い線では NaN か無限大になる。`min` は 1 を返す。
    n * (n * near.min(1.0)).max(1.0)
}

/// 図形を `side` の側へ `distance` だけ平行にずらした形。
///
/// ポリラインは、くびれた所で分かれて 2 つ以上になることがある。
///
/// # Errors
///
/// - 距離が正でない・有限でない・[`MAX_DISTANCE`] より大きい
/// - ずらした形が残らない（円の内側へ半径以上、囲みの内側へ幅の半分以上など）
/// - ずらせない種類の図形（[`can_offset`]）
pub fn offset(
    geom: &Geometry,
    distance: f64,
    side: Side,
    corner: OffsetCorner,
) -> Result<Vec<Geometry>> {
    can_offset(geom)?;
    if !distance.is_finite() || !gt_len(distance, 0.0) {
        return Err(CadError::DegenerateGeometry(
            "平行にずらす距離は 0 より大きくしてください",
        ));
    }
    if distance > MAX_DISTANCE {
        return Err(CadError::DegenerateGeometry(TOO_FAR));
    }
    let left = side.sign() * distance;
    // 円と円弧は反時計回りなので、左へずらすと半径が減る。
    let radius = |r: f64| -> Result<f64> {
        let r = r - left;
        if r.is_finite() && gt_len(r, 0.0) {
            Ok(r)
        } else {
            Err(CadError::DegenerateGeometry(
                "内側へずらす距離が半径以上なので、形が残りません",
            ))
        }
    };
    let moved = match geom {
        Geometry::Line(l) => {
            let dir = l
                .dir()
                .ok_or(CadError::DegenerateGeometry("長さ 0 の線分はずらせません"))?;
            vec![Geometry::Line(l.translated(dir.perp() * left))]
        }
        Geometry::Xline(x) => vec![Geometry::Xline(x.translated(x.direction.perp() * left))],
        Geometry::Circle(c) => vec![Geometry::Circle(Circle::new(c.center, radius(c.radius)?))],
        Geometry::Arc(a) => vec![Geometry::Arc(Arc {
            radius: radius(a.radius)?,
            ..*a
        })],
        Geometry::Polyline(p) => {
            // 右へずらすのは、逆にたどって左へずらすのと同じ。向きは元の線にそろえて返す。
            let moved = match side {
                Side::Left => outline::left_of(p, distance, corner),
                Side::Right => outline::left_of(&p.reversed(), distance, corner)
                    .iter()
                    .map(Polyline::reversed)
                    .collect(),
            };
            if moved.is_empty() {
                return Err(CadError::DegenerateGeometry(
                    "この側へこの距離だけずらすと、形が残りません",
                ));
            }
            moved.into_iter().map(Geometry::Polyline).collect()
        }
        // `can_offset` が断っている。
        Geometry::Instance(_) | Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) => {
            Vec::new()
        }
    };
    Ok(moved)
}

/// ずらした形が `p` を通る距離。
///
/// 端の外や凸の角の外では、図形までの距離ではなく、延ばした線までの距離になる
/// （線分の端より先を指しても、そこを通る平行線になる）。
///
/// `p` が図形の上にあるときと、ずらせない種類の図形なら `None`。
#[must_use]
pub fn distance_through(geom: &Geometry, p: Point2, corner: OffsetCorner) -> Option<f64> {
    let reach = Reach::of(geom, p)?;
    let distance = match corner {
        OffsetCorner::Sharp => reach.sharp,
        OffsetCorner::Round => reach.round,
    };
    (distance.is_finite() && gt_len(distance, 0.0)).then_some(distance)
}

/// 図形から見た点の位置。
#[derive(Clone, Copy, Debug)]
struct Reach {
    /// 正なら左、負なら右。大きさに意味は無い。
    left: f64,
    /// 角を尖らせるとき・丸めるときに、点を通る距離。
    sharp: f64,
    round: f64,
}

impl Reach {
    fn new(left: f64, distance: f64) -> Option<Self> {
        (left != 0.0 && !left.is_nan()).then_some(Self {
            left,
            sharp: distance,
            round: distance,
        })
    }

    fn of(geom: &Geometry, p: Point2) -> Option<Self> {
        match geom {
            Geometry::Line(Line { a, b }) => {
                let left = (*b - *a).normalized()?.cross(p - *a);
                Self::new(left, left.abs())
            }
            Geometry::Xline(x) => {
                let left = x.direction.cross(p - x.origin);
                Self::new(left, left.abs())
            }
            Geometry::Circle(Circle { center, radius })
            | Geometry::Arc(Arc { center, radius, .. }) => {
                let left = radius - p.dist(*center);
                Self::new(left, left.abs())
            }
            Geometry::Polyline(line) => Self::of_polyline(line, p),
            Geometry::Instance(_)
            | Geometry::Text(_)
            | Geometry::Dimension(_)
            | Geometry::Hatch(_) => None,
        }
    }

    fn of_polyline(line: &Polyline, p: Point2) -> Option<Self> {
        let segments: Vec<Segment> = line.segments().filter(|s| !s.is_degenerate()).collect();
        let n = segments.len();
        let near = |s: &Segment| s.closest_point(p);
        let i = (0..n).min_by(|a, b| {
            p.dist(near(&segments[*a]))
                .total_cmp(&p.dist(near(&segments[*b])))
        })?;
        let foot = near(&segments[i]);
        let distance = p.dist(foot);

        // いちばん近いのが区間の端なら、そこでつながる 2 本を両方見る。
        let at_end = is_zero_len(foot.dist(segments[i].end()));
        let at_start = is_zero_len(foot.dist(segments[i].start()));
        let (before, after) = if at_end {
            (Some(i), (i + 1 < n || line.closed).then(|| (i + 1) % n))
        } else if at_start {
            ((i > 0 || line.closed).then(|| (i + n - 1) % n), Some(i))
        } else {
            let left = lean(&segments[i], p);
            return Self::new(left, distance);
        };
        let (Some(before), Some(after)) = (before, after) else {
            // 開いた線の端の先。端の区間を延ばした線までの距離になる。
            let left = lean(&segments[i], p);
            return Self::new(left, left.abs());
        };

        let (first, second) = (&segments[before], &segments[after]);
        let (into, out) = (first.end_direction()?, second.start_direction()?);
        let turn = into.cross(out);
        let left = if turn.abs() <= EPS_ANGLE {
            into.cross(p - foot)
        } else {
            // 角がいちばん近いのは、すき間のできる側（曲がる向きと反対）だけ。
            -turn
        };
        let mut reach = Self::new(left, distance)?;
        // 尖らせた角の先は、延ばした 2 本の線の、遠いほうに乗る。
        let sharp = lean(first, p).abs().max(lean(second, p).abs());
        if sharp <= distance && distance <= outline::MAX_REACH * sharp {
            reach.sharp = sharp;
        }
        Some(reach)
    }
}

/// 端の外まで延ばした区間から `p` までの距離。左が正。
fn lean(s: &Segment, p: Point2) -> f64 {
    match s {
        Segment::Line(l) => l.dir().map_or(0.0, |d: Vec2| d.cross(p - l.a)),
        Segment::Arc(a) => {
            let t = a.closest_param(p);
            let chord = a.chord().vector();
            let dir = chord.rotated((t - 0.5) * a.sweep()) / chord.len();
            dir.cross(p - a.point_at(t))
        }
    }
}
