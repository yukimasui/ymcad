//! なぞって指す（TRIM / EXTEND。ADR-0060）。
//!
//! 何も無い所から左ドラッグで線を引くと、横切った図形をまとめて切る・伸ばす。ここは、引いた跡と、跡が
//! 横切った図形を貯めるだけで、どう切れるかは知らない（`Session::trace_preview` / `Session::handle_trace`）。

use cad_core::command::Picked;
use cad_core::geom::trim::crossings;
use cad_core::geom::Point2;
use cad_core::{Document, EntityId};

use crate::selection;

/// なぞっている途中の状態。図面には入らない派生データ。
#[derive(Debug)]
pub struct Trace {
    /// 通った点。
    path: Vec<Point2>,
    /// 横切った図形と、それぞれの横切った所（横切った順）。
    picked: Vec<Picked>,
    /// なぞり始めたときの図面の版番号。変わったら続けられない。
    revision: u64,
    /// クリックでなく、なぞりとみなすだけ動いたか。
    pub is_moving: bool,
}

impl Trace {
    /// `from` を押した。
    #[must_use]
    pub fn new(doc: &Document, from: Point2) -> Self {
        Self {
            path: vec![from],
            picked: Vec::new(),
            revision: doc.revision(),
            is_moving: false,
        }
    }

    /// 始めたときと同じ図面か。途中で取り消しなどがあれば、貯めた図形はもう当てにならない。
    #[must_use]
    pub fn is_current(&self, doc: &Document) -> bool {
        self.revision == doc.revision()
    }

    /// `to` まで動いた。`near` は、2 点の間にありうる図形を挙げる（空間インデックス）。
    pub fn move_to(
        &mut self,
        doc: &Document,
        to: Point2,
        near: impl FnOnce(Point2, Point2) -> Vec<EntityId>,
    ) {
        let from = self.path[self.path.len() - 1];
        if from == to {
            return;
        }
        self.path.push(to);
        for id in near(from, to) {
            if !selection::is_editable(doc, id) {
                continue;
            }
            let Some(entity) = doc.entities().get(id) else {
                continue;
            };
            let at = crossings(&entity.geom, from, to);
            if at.is_empty() {
                continue;
            }
            match self.picked.iter_mut().find(|(known, _)| *known == id) {
                Some((_, known)) => known.extend(at),
                None => self.picked.push((id, at)),
            }
        }
    }

    /// 通った点。
    #[must_use]
    pub fn path(&self) -> &[Point2] {
        &self.path
    }

    /// 横切った図形と、それぞれの横切った所。
    #[must_use]
    pub fn picked(&self) -> &[Picked] {
        &self.picked
    }

    /// なぞり終えて、横切った図形を渡す。
    #[must_use]
    pub fn finish(self) -> Vec<Picked> {
        self.picked
    }
}
