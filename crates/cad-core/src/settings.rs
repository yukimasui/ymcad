//! 図面 1 つに 1 組だけの設定（ADR-0069）。

use crate::dimension::DimStyle;

/// 図面の設定。
///
/// 現在レイヤはここに無い。図形の見え方を変えないので、取り消しの 1 手にしない（ADR-0082）。
/// ここにあるものは、変えると次に置く図形が変わるので、[`SetDrawingSettings`](crate::command::SetDrawingSettings)
/// で変える。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawingSettings {
    /// これから置く寸法の見た目。`None` は、まだ決めていない（最初の寸法を置くときに、いまの表示に
    /// 合う尺度に決める）。
    pub dim_style: Option<DimStyle>,
}
