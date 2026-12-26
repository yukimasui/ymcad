//! カーソルの所の、線で囲まれた所（HATCH・AREA）。
//!
//! 探すのは `cad_core::geom::RegionIndex`。ここは、図面が同じ間それを使い回し、カーソルを動かす間の
//! 結果を覚える。図面に入らない派生データなので `Session` が持つ（`tools::offset::OffsetCache` と同じ）。
//!
//! ツールは [`Tool::aims_at_region`] を真にして、`ToolCtx::enclosed` から読む。
//!
//! - 動かしている間 … [`Enclosed::under_cursor`]（アプリが毎フレーム [`Enclosed::follow`] で求めておく）
//! - クリックしたとき … [`Enclosed::find`]（囲まれていない理由も分かる。すき間には印が付く）
//!
//! [`Tool::aims_at_region`]: crate::tools::Tool::aims_at_region

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cad_core::component::shown_parts;
use cad_core::geom::region::Gap;
use cad_core::geom::{fill, Point2, RegionError, RegionIndex};
use cad_core::Document;

use crate::properties::fmt_short;
use crate::render::Tint;

/// つながっているとみなす、すき間の幅。
const ALLOWED_GAP: f64 = 0.0;
/// 探すのにこれより長くかかったら、次からは、カーソルが止まるまで探さない。
const HEAVY: Duration = Duration::from_millis(16);
/// カーソルが止まったとみなす時間 [秒]。
const STILL_SECONDS: f64 = 0.1;

/// 薄く塗って見せる所。
#[derive(Clone, Debug)]
pub struct Tinted {
    pub tint: Rc<Tint>,
    pub kind: TintKind,
}

/// 薄く塗る意味。色で見分ける。
// HATCH は模様そのものを見せるので使わない。使うのは AREA（Issue #126）。それが入ったら `allow` を外す。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TintKind {
    /// クリックすると決まる所。
    Pointed,
    /// もう決めた所。
    Added,
    /// 引いた所。
    Removed,
}

/// 囲まれた所が見つからない理由。開いている所には、印の丸だけでは大きさが分からないので、幅を添える。
pub fn refusal(why: &RegionError) -> String {
    match why {
        RegionError::Open { gap: Some(gap) } => format!("{why}（幅 {}）", fmt_short(gap.width())),
        _ => why.to_string(),
    }
}

/// カーソルの所の、囲まれた所。
#[derive(Debug, Default)]
pub struct Enclosed(RefCell<State>);

#[derive(Debug, Default)]
struct State {
    /// 見えている線と、そのときの図面の版番号。
    walls: Option<(u64, RegionIndex)>,
    /// 最後に見たカーソルの位置。
    cursor: Option<Point2>,
    /// カーソルが最後に動いた時刻 [秒]。
    moved_at: f64,
    /// `cursor` で、もう探したか。
    is_settled: bool,
    /// `cursor` を囲む所。
    shown: Option<Rc<Tint>>,
    /// 最後のクリックで見つかった、線が届いていない所。
    gap: Option<Gap>,
    /// 前に探したとき、長くかかったか。
    is_heavy: bool,
    /// 探した回数。
    #[cfg(test)]
    runs: u32,
}

impl State {
    /// `doc` の線。図面が変わっていれば並べ直し、前の図面の結果を捨てる。
    fn walls(&mut self, doc: &Document) -> &mut RegionIndex {
        let is_fresh = |(revision, _): &(u64, RegionIndex)| *revision == doc.revision();
        if !self.walls.as_ref().is_some_and(is_fresh) {
            self.forget_results();
            self.walls = None;
        }
        let build = || {
            let (defs, layers) = (doc.definitions(), doc.layers());
            let entities = doc.entities().iter();
            let parts = entities.flat_map(|(_, entity)| shown_parts(entity, defs, layers));
            let shapes: Vec<_> = parts.map(|part| part.geom).collect();
            (
                doc.revision(),
                RegionIndex::new(shapes.iter().map(|g| &**g)),
            )
        };
        &mut self.walls.get_or_insert_with(build).1
    }

    fn forget_results(&mut self) {
        self.shown = None;
        self.gap = None;
        self.is_settled = false;
    }
}

impl Enclosed {
    /// 覚えているものを全部捨てる。図面を入れ替えたときと、使うコマンドが終わったときに呼ぶ。
    pub fn clear(&self) {
        self.0.take();
    }

    /// カーソルを追って、囲まれた所を求め直す。毎フレーム呼ぶ。`now` は時刻 [秒]。
    ///
    /// 重い図面で、カーソルが止まるのを待っているなら、あと何秒で探すかを返す。
    pub fn follow(&self, cursor: Option<Point2>, doc: &Document, now: f64) -> Option<f64> {
        let state = &mut *self.0.borrow_mut();
        state.walls(doc);
        let Some(at) = cursor else {
            state.cursor = None;
            state.shown = None;
            state.is_settled = false;
            return None;
        };
        if state.cursor != Some(at) {
            state.cursor = Some(at);
            state.moved_at = now;
            // 同じ囲みの中を動く間は、探し直さない。
            let still_inside = |tint: &Rc<Tint>| fill::is_inside(tint.loops(), at);
            state.is_settled = state.shown.as_ref().is_some_and(still_inside);
            if !state.is_settled {
                state.shown = None;
            }
        }
        if state.is_settled {
            return None;
        }
        let wait = state.moved_at + STILL_SECONDS - now;
        if state.is_heavy && wait > 0.0 {
            return Some(wait);
        }
        let started = Instant::now();
        let found = state.walls(doc).preview(at, ALLOWED_GAP);
        state.is_heavy = started.elapsed() > HEAVY;
        state.shown = found.map(|shape| Rc::new(Tint::new(shape.into_loops())));
        state.is_settled = true;
        #[cfg(test)]
        {
            state.runs += 1;
        }
        None
    }

    /// カーソルの所の、囲まれた所。まだ探していなければ `None`。
    pub fn under_cursor(&self) -> Option<Rc<Tint>> {
        self.0.borrow().shown.clone()
    }

    /// `at` を囲む所。見つからず、線の間が開いていれば、次に探すまでそこに印を付ける。
    ///
    /// # Errors
    ///
    /// 線の上か、囲まれていないとき。
    pub fn find(&self, at: Point2, doc: &Document) -> Result<Rc<Tint>, RegionError> {
        let state = &mut *self.0.borrow_mut();
        let found = state.walls(doc).find(at, ALLOWED_GAP);
        state.gap = match &found {
            Err(RegionError::Open { gap }) => *gap,
            _ => None,
        };
        found.map(|shape| Rc::new(Tint::new(shape.into_loops())))
    }

    /// 印を付けておく、線が届いていない所。
    pub fn gap(&self) -> Option<Gap> {
        self.0.borrow().gap
    }

    /// 探した回数。
    #[cfg(test)]
    pub(crate) fn runs(&self) -> u32 {
        self.0.borrow().runs
    }
}

#[cfg(test)]
mod tests;
