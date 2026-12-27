//! 図面の文字。
//!
//! 文字は「線の集まり」として扱う。画面・PNG / SVG・PDF・DXF の分解で**同じ形**を使うためで、
//! システムのフォントには頼らない（どのマシンでも同じ見た目になる）。
//!
//! - [`font`] … 1 文字の形（内蔵の線フォント）
//! - [`layout`] … 行に分けて、行ごとの位置を決める
//! - [`Text`] … 図形としての文字（[`crate::Geometry::Text`]）

pub mod font;
mod layout;
mod shape;

pub use layout::{Layout, TextLine};
pub(crate) use shape::readable_angle;
pub use shape::{HAlign, Text, TextAlign, VAlign, COARSE_PX, READABLE_PX};
