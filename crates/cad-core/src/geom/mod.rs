//! 2D ジオメトリのプリミティブ。
//!
//! すべての座標・長さ・角度は `f64`。角度の単位は **ラジアン**。
//! 度数への変換が必要なのは DXF 入出力だけなので、変換は `dxf` モジュールに閉じ込める。
//!
//! 浮動小数点の比較は必ず [`tolerance`] の関数を使うこと。
//! 生の `==` や、閾値をその場に直書きした比較は禁止。

pub mod aabb;
pub mod arc;
pub mod construct;
pub mod corner;
pub mod fill;
pub mod hatch;
pub mod intersect;
pub mod join;
pub mod line;
pub mod offset;
pub mod point;
pub mod polyline;
pub mod region;
pub mod rounded;
pub mod segment;
#[cfg(test)]
pub(crate) mod test_util;
pub mod tolerance;
pub mod trim;
pub mod vertices;
pub mod xline;

pub use aabb::Aabb;
pub use arc::{Arc, Circle};
pub use corner::{CornerChange, CornerKind};
pub use hatch::{Hatch, HatchFill, HatchLine};
pub use line::Line;
pub use offset::{offset, OffsetCorner, Side};
pub use point::{Point2, Vec2};
pub use polyline::{PolyVertex, Polyline};
pub use region::{Gap, RegionError, RegionIndex, RegionShape};
pub use segment::{ArcSegment, Segment};
pub use tolerance::{EPS_ANGLE, EPS_LEN, EPS_REL};
pub use xline::Xline;
