//! 図形を指す段階の結果プレビュー（Issue #34 段階 2、ADR-0043・ADR-0060）。
//!
//! TRIM / EXTEND で、クリックしたら**消える部分**・**伸びる部分**をクリック前に見せる。結果は `cad-core` の
//! `geom::trim` を副作用なしで呼んで求める。実行（`TrimEntities` / `ExtendEntities`）と同じ関数・同じ相手
//! （[`CutEdges`]）を使うので、プレビューとクリックの結果は一致する。
//!
//! # キャッシュ
//!
//! 相手の一覧は、見えている図形をすべて（コンポーネントの配置は中身に展開して）複製するので、
//! [`Boundaries`] が版番号を鍵に持ち回す。乗せた図形が替わっても作り直さない。版番号は図面をまたいで
//! 比べられない（#65）ので、図面を入れ替えたら持ち主（`hover::Hover`）ごと捨てる。

use cad_core::command::CutEdges;
use cad_core::{Document, Geometry};

use super::ToolCtx;

/// クリックしたら図面がどう変わるか（図形を指す段階の結果プレビュー）。
///
/// `Document` には入らない派生データ。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityPreview {
    /// 消える部分（TRIM）。赤の破線で描く。
    pub removed: Vec<Geometry>,
    /// 増える部分（EXTEND の伸びる部分）。ラバーバンドと同じ琥珀色の破線で描く。
    pub added: Vec<Geometry>,
    /// 今の線に代わって残る形（JOIN でつないだ線）。下の線を消して、琥珀色の実線で描く。
    pub made: Vec<Geometry>,
}

/// [`Tool::entity_preview`](super::Tool::entity_preview) に渡す文脈。
///
/// 図面の読み取り（[`ToolCtx`]）と、切る・伸ばす相手のキャッシュを持つ。
pub struct PreviewCtx<'a> {
    /// 図面と選択など。ツールの `step` に渡すものと同じ。
    pub tool: ToolCtx<'a>,
    boundaries: &'a mut Boundaries,
}

impl<'a> PreviewCtx<'a> {
    /// 文脈を作る。
    pub fn new(tool: ToolCtx<'a>, boundaries: &'a mut Boundaries) -> Self {
        Self { tool, boundaries }
    }

    /// TRIM / EXTEND の相手。前と同じ図面なら作り直さない。
    pub fn edges(&mut self) -> &CutEdges {
        self.boundaries.of(self.tool.doc)
    }
}

/// 切る・伸ばす相手のキャッシュ。鍵は版番号。
///
/// 版番号は同じ図面の中でしか比べられないので、図面を入れ替えたら捨てること（#65）。
#[derive(Debug, Default)]
pub struct Boundaries {
    revision: Option<u64>,
    edges: CutEdges,
    /// 作り直した回数（使い回しのテスト用）。
    #[cfg(test)]
    pub(crate) built: usize,
}

impl Boundaries {
    /// `doc` の相手の一覧。版番号が前と同じなら作り直さない。
    pub fn of(&mut self, doc: &Document) -> &CutEdges {
        if self.revision != Some(doc.revision()) {
            self.edges = CutEdges::of(doc);
            self.revision = Some(doc.revision());
            #[cfg(test)]
            {
                self.built += 1;
            }
        }
        &self.edges
    }
}

#[cfg(test)]
mod tests;
