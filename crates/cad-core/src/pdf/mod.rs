//! 図面を紙に置いて、PDF か SVG にする（自前。依存ゼロ。ADR-0066）。
//!
//! 3 段に分けてある。どれも純粋な関数で、ファイルもプリンタも触らない。
//!
//! 1. [`Placed`] … 紙のどこに、どの尺度で置くか（紙に合わせる計算と、はみ出しの判定）
//! 2. [`Sheet`] … 図面をたどって、紙の上の「線と塗り」の列にする。画面の見本もこの列から描くので、
//!    見本と出てくる紙が食い違わない
//! 3. [`write`] … 列を PDF（1 ページ）にする。[`write_svg`] … 同じ列を SVG にする
//!
//! 紙の座標は左下が原点、右と上が正、単位は mm。図面の 1 単位は 1mm と読む。

mod place;
mod sheet;
mod svg;
mod write;

pub use place::{suggest, Fitting, Paper, PlaceError, Placed, Ratio, Zoom, PAPERS, RATIOS};
pub use sheet::{Ink, Mark, MarkKind, Pen, Sheet, Step};
pub use svg::{write_svg, SvgSize};
pub use write::write;

#[cfg(test)]
mod tests;
