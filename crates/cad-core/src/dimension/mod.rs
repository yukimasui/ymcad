//! 図面の寸法。
//!
//! 寸法が持つのは**測る点・寸法線の位置・見た目の数字だけ**で、出す値も線も文字も、そこから毎回作る。
//! だから図形と一緒に伸ばせば値も変わり、値だけが古いまま残ることがない。
//!
//! - [`Dimension`] … 図形としての寸法（[`crate::Geometry::Dimension`]）
//! - [`DimStyle`] … 見た目（文字の高さ・矢印・桁）。名前つきの表ではなく、寸法ごとに値で持つ
//! - [`Dimension::parts`] … 線・円弧・塗り・文字への展開。**画面・SVG・DXF・範囲・拾い・分解の全部が使う**

mod parts;
mod shape;
mod style;

pub use parts::{DimFill, DimParts};
pub use shape::{DimShape, Dimension};
pub use style::{ArrowShape, DimStyle, TextPlace};

#[cfg(test)]
mod tests;
