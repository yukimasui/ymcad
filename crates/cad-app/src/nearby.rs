//! 図面の空間インデックス。拾う（`hover`）とスナップ（`snap`）で、同じ 1 つを使う。
//!
//! 図面が変わるたびに作り直すので、10 万図形で 1 つずつ持つと、作り直すだけで 1 コマに収まらない。
//! 先に要るほうが作り、もう片方は同じ版番号なら使い回す。どちらも引く前に [`NearbyIndex::of`] を
//! 通るので、作り直す時期が片方の都合で決まることは無い。

use std::cell::RefCell;
use std::rc::Rc;

use cad_core::snap::SpatialIndex;
use cad_core::Document;

/// 使い回す索引。写しどうしは中身を共有する。
///
/// 版番号は同じ図面の中でしか比べられないので、図面を入れ替えたら [`Self::clear`] すること（Issue #65）。
#[derive(Clone, Debug, Default)]
pub struct NearbyIndex(Rc<RefCell<Kept>>);

#[derive(Debug, Default)]
struct Kept {
    /// 作ったときの図面の版番号と、索引。
    index: Option<(u64, Rc<SpatialIndex>)>,
    /// 作った回数。
    #[cfg(test)]
    built: usize,
}

impl NearbyIndex {
    /// `doc` の索引。版番号が前と同じなら作り直さない。
    pub fn of(&self, doc: &Document) -> Rc<SpatialIndex> {
        let kept = &mut *self.0.borrow_mut();
        if let Some((_, index)) = kept.index.as_ref().filter(|(r, _)| *r == doc.revision()) {
            return Rc::clone(index);
        }
        // 作っている間、前の索引を持ち続けない。
        kept.index = None;
        let index = Rc::new(SpatialIndex::build(doc));
        kept.index = Some((doc.revision(), Rc::clone(&index)));
        #[cfg(test)]
        {
            kept.built += 1;
        }
        index
    }

    /// 索引を捨てる。
    pub fn clear(&self) {
        self.0.borrow_mut().index = None;
    }

    /// 作った回数。
    #[cfg(test)]
    pub(crate) fn built(&self) -> usize {
        self.0.borrow().built
    }
}
