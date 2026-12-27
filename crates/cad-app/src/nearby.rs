//! 図面の空間インデックス。拾う（`hover`）とスナップ（`snap`）で、同じ 1 つを使う。
//!
//! 図面が変わるたびに作り直すので、10 万図形で 1 つずつ持つと、作り直すだけで 1 コマに収まらない。
//! 先に要るほうが作り、もう片方は同じ版番号なら使い回す。どちらも引く前に [`NearbyIndex::of`] を
//! 通るので、作り直す時期が片方の都合で決まることは無い。

use std::cell::RefCell;
use std::rc::Rc;

use cad_core::snap::SpatialIndex;
use cad_core::Document;

use crate::parallel;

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
        let index = Rc::new(build(doc));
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

/// [`SpatialIndex::build`] と同じ索引。図形の範囲を求める所を手分けする。
fn build(doc: &Document) -> SpatialIndex {
    let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
    let entities: Vec<_> = doc.entities().iter().collect();
    let items = parallel::in_chunks(entities.len(), |range| {
        let near = entities[range].iter();
        near.filter_map(|(id, e)| Some((*id, SpatialIndex::reach(e, defs, layers, &limit)?)))
            .collect::<Vec<_>>()
    });
    SpatialIndex::from_reaches(items.into_iter().flatten().collect(), limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parallel::CHUNK;
    use crate::test_util::drawings::{drawing, side, Contents};
    use crate::test_util::Lcg;
    use cad_core::geom::{Aabb, Point2};

    /// 手分けして作った索引が、1 つずつ作った索引と、並びまで同じものを返すこと。
    #[test]
    fn it_finds_the_same_as_an_index_built_one_by_one() {
        for contents in Contents::ALL {
            let count = u32::try_from(2 * CHUNK + 100).expect("小さい");
            let doc = drawing(contents, count, 21);
            let (shared, single) = (NearbyIndex::default().of(&doc), SpatialIndex::build(&doc));
            assert_eq!(shared.len(), single.len(), "{contents:?}");
            let mut rng = Lcg::new(4);
            for _ in 0..200 {
                let mut within = || rng.next_f64(0.0, side(count));
                let area = Aabb::new(
                    Point2::new(within(), within()),
                    Point2::new(within(), within()),
                );
                assert_eq!(shared.query(area), single.query(area), "{contents:?}");
            }
        }
    }
}
