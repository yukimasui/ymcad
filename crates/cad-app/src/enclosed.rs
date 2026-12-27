//! カーソルの所の、線で囲まれた所（HATCH・AREA）。
//!
//! 探すのは `cad_core::geom::RegionIndex`。ここは、図面が同じ間それを使い回し、カーソルを動かす間の
//! 結果を覚える。図面に入らない派生データなので `Session` が持つ（`tools::offset::OffsetCache` と同じ）。
//!
//! ツールは [`Tool::region_asked`] で所の呼び名を返し、`ToolCtx::enclosed` から読む。
//!
//! - 動かしている間 … [`Enclosed::under_cursor`]（アプリが毎フレーム [`Enclosed::follow`] で求めておく）
//! - クリックしたとき … [`Enclosed::find`]（囲まれていない理由も分かる。すき間には印が付く）
//!
//! [`Tool::region_asked`]: crate::tools::Tool::region_asked

use std::borrow::Cow;
use std::cell::RefCell;
use std::panic::resume_unwind;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cad_core::component::shown_parts;
use cad_core::geom::{fill, Gap, Point2, PolyVertex, Polyline, RegionError, RegionIndex, Vec2};
use cad_core::{Document, EntityId, Geometry};

use crate::properties::fmt_short;
use crate::render::Tint;

/// つながっているとみなす、すき間の幅。
const ALLOWED_GAP: f64 = 0.0;
/// 探すのにこれより長くかかったら、次からは、カーソルが止まるまで探さない。
const HEAVY: Duration = Duration::from_millis(16);
/// 線がこれより多ければ、並べるのを別のスレッドに任せる。
const MANY: usize = 20_000;
/// 並べ終わったかを見に行く間隔 [秒]。
const BUILDING_SECONDS: f64 = 0.02;
/// カーソルが止まったとみなす時間 [秒]。
const STILL_SECONDS: f64 = 0.1;

/// 薄く塗って見せる所。
#[derive(Clone, Debug)]
pub struct Tinted {
    pub tint: Rc<Tint>,
    pub kind: TintKind,
}

/// 薄く塗る意味。色で見分ける。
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

/// 閉じた図形（ポリライン・円）なら、その輪。
pub fn closed_ring(geom: &Geometry) -> Option<Polyline> {
    match geom {
        Geometry::Polyline(p) if p.closed && p.can_close() => Some(p.clone()),
        Geometry::Circle(c) => {
            let east = Vec2::new(c.radius, 0.0);
            let half = |p| PolyVertex::new(p, 1.0);
            let ends = vec![half(c.center + east), half(c.center - east)];
            Some(Polyline::with_bulges(ends, true))
        }
        _ => None,
    }
}

/// カーソルの所の、囲まれた所。
#[derive(Debug, Default)]
pub struct Enclosed(RefCell<State>);

/// 別のスレッドで並べている途中。捨てると、やめさせる。
#[derive(Debug)]
struct Building {
    thread: JoinHandle<Option<RegionIndex>>,
    stop: StopOnDrop,
}

/// やめる合図。捨てると出る。
#[derive(Debug, Default)]
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
struct State {
    /// `walls` の図面の版番号。まだ無ければ `None`。
    revision: Option<u64>,
    /// 見えている線を、探せるように並べたもの。
    walls: RegionIndex,
    /// 別のスレッドで並べている、`walls` に入れるもの。
    building: Option<Building>,
    /// 最後に見たカーソルの位置。
    cursor: Option<Point2>,
    /// カーソルが最後に動いた時刻 [秒]。
    moved_at: f64,
    /// `cursor` で、もう探したか。
    is_settled: bool,
    /// `cursor` を囲む所。
    shown: Option<Rc<Tint>>,
    /// 最後のクリックで見つかった、線が届いていない所と、そのときの図面の版番号。
    gap: Option<(u64, Gap)>,
    /// 最後に指した図形と、そのときの図面の版番号。
    figure: Option<(u64, EntityId, Rc<Tint>)>,
    /// 前に探したとき、長くかかったか。
    is_heavy: bool,
    /// 探した回数。
    #[cfg(test)]
    runs: u32,
}

impl State {
    /// `doc` の線を並べる。図面が変わっていなければ何もしない。変わっていれば、前の図面の結果を捨てる。
    ///
    /// 線が多ければ、線の写しを別のスレッドへ渡して並べる。`cursor` があれば、そこを探すところまで
    /// 任せる。並べている間に図面が変わったら、やめさせて捨てる。
    fn prepare(&mut self, cursor: Option<Point2>, doc: &Document) {
        if self.revision == Some(doc.revision()) {
            return;
        }
        self.forget_results();
        self.revision = Some(doc.revision());
        self.building = None;
        self.walls = RegionIndex::default();
        let (defs, layers) = (doc.definitions(), doc.layers());
        let entities = doc.entities().iter();
        let parts = entities.flat_map(|(_, entity)| shown_parts(entity, defs, layers));
        let shapes: Vec<_> = parts.map(|part| part.geom).collect();
        if shapes.len() < MANY {
            self.walls = RegionIndex::new(shapes.iter().map(|g| &**g));
            return;
        }
        let shapes: Vec<_> = shapes.into_iter().map(Cow::into_owned).collect();
        let stop = StopOnDrop::default();
        let signal = Arc::clone(&stop.0);
        let thread = std::thread::spawn(move || {
            RegionIndex::new_unless(&signal, &shapes, cursor, ALLOWED_GAP)
        });
        self.building = Some(Building { thread, stop });
    }

    /// 線を並べ終えているか。
    fn is_ready(&mut self) -> bool {
        let is_finished = |building: &Building| building.thread.is_finished();
        if self.building.as_ref().is_some_and(is_finished) {
            self.wait();
        }
        self.building.is_none()
    }

    /// 線を並べ終えるまで待つ。
    fn wait(&mut self) {
        if let Some(Building { thread, stop }) = self.building.take() {
            let built = thread.join().unwrap_or_else(|why| resume_unwind(why));
            self.walls = built.expect("まだ、やめさせていない");
            drop(stop);
        }
    }

    fn forget_results(&mut self) {
        self.shown = None;
        self.gap = None;
        self.is_settled = false;
    }
}

impl Enclosed {
    /// 覚えているものを全部捨てる。図面を入れ替えたときに呼ぶ。
    pub fn clear(&self) {
        self.0.take();
    }

    /// 使うコマンドが終わった。すき間の印のほかを捨てる。
    ///
    /// 印は、線を直しに行くときの目当てになるので、図面が変わるまで残す（Issue #156）。
    pub fn rest(&self, revision: u64) {
        let state = &mut *self.0.borrow_mut();
        let gap = state.gap.filter(|(of, _)| *of == revision);
        *state = State {
            gap,
            ..State::default()
        };
    }

    /// カーソルを追って、囲まれた所を求め直す。毎フレーム呼ぶ。`now` は時刻 [秒]。
    ///
    /// 重い図面で、線を並べ終わるかカーソルが止まるのを待っているなら、あと何秒で見に来るかを返す。
    pub fn follow(&self, cursor: Option<Point2>, doc: &Document, now: f64) -> Option<f64> {
        let state = &mut *self.0.borrow_mut();
        state.prepare(cursor, doc);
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
        if !state.is_ready() {
            return Some(BUILDING_SECONDS);
        }
        let wait = state.moved_at + STILL_SECONDS - now;
        if state.is_heavy && wait > 0.0 {
            return Some(wait);
        }
        let started = Instant::now();
        let found = state.walls.preview(at, ALLOWED_GAP);
        state.is_heavy = started.elapsed() > HEAVY;
        state.shown = found.map(|shape| Rc::new(Tint::of_region(shape)));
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
        state.prepare(None, doc);
        state.wait();
        let found = state.walls.find(at, ALLOWED_GAP);
        state.gap = match &found {
            Err(RegionError::Open { gap }) => gap.map(|gap| (doc.revision(), gap)),
            _ => None,
        };
        found.map(|shape| Rc::new(Tint::of_region(shape)))
    }

    /// カーソルの所が囲まれていないと分かったか。まだ探していなければ偽。
    pub fn is_open(&self) -> bool {
        let state = self.0.borrow();
        state.is_settled && state.shown.is_none()
    }

    /// 図形 `id` の輪 `loops` を塗る形。同じ図形を指している間は使い回す。
    pub fn tint_of(&self, id: EntityId, doc: &Document, loops: Vec<Polyline>) -> Rc<Tint> {
        let state = &mut *self.0.borrow_mut();
        match &state.figure {
            Some((revision, of, tint)) if (*revision, *of) == (doc.revision(), id) => {
                Rc::clone(tint)
            }
            _ => {
                let tint = Rc::new(Tint::new(loops));
                state.figure = Some((doc.revision(), id, Rc::clone(&tint)));
                tint
            }
        }
    }

    /// すき間の印を消す。
    pub fn forget_gap(&self) {
        self.0.borrow_mut().gap = None;
    }

    /// 印を付けておく、線が届いていない所。
    pub fn gap(&self) -> Option<Gap> {
        self.0.borrow().gap.map(|(_, gap)| gap)
    }

    /// 探した回数。
    #[cfg(test)]
    pub(crate) fn runs(&self) -> u32 {
        self.0.borrow().runs
    }
}

#[cfg(test)]
mod tests;
