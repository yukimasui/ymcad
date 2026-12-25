//! なぞって指す（TRIM / EXTEND。ADR-0060）。
//!
//! 左ドラッグで線を引くと、押した図形と横切った図形をまとめて切る・伸ばす。ここは、引いた跡と、跡が
//! 横切った図形を貯めるだけで、どう切れるかは知らない（`Session::trace_preview` / `Session::handle_trace`）。

use cad_core::command::Picked;
use cad_core::geom::trim::crossings;
use cad_core::geom::Point2;
use cad_core::{Document, EntityId};

use crate::selection;
use crate::session::Session;
use crate::tools::entity_preview::Boundaries;
use crate::tools::EntityPreview;

/// なぞっている途中の状態。図面には入らない派生データ。
#[derive(Debug)]
pub struct Trace {
    /// 通った点。
    path: Vec<Point2>,
    /// 押した図形と横切った図形。それぞれの、指した所か横切った所（通った順）。
    picked: Vec<Picked>,
    /// なぞり始めたときの図面の版番号。変わったら続けられない。
    revision: u64,
    /// クリックでなく、なぞりとみなすだけ動いたか。
    pub is_moving: bool,
    /// 図形ごとの結果プレビューの控え。何本も横切った後も、新しく横切った図形だけを計算する。
    shown: Vec<Shown>,
    /// 控えたときのコマンドと、`Shift` を押していたか。替わったら計算し直す。
    shown_for: (Option<&'static str>, bool),
}

/// 図形 1 つの結果プレビューの控え。
#[derive(Debug)]
struct Shown {
    /// 計算したときの、横切った所の数。
    crossings: usize,
    preview: Option<EntityPreview>,
}

impl Trace {
    /// `from` を押した。`pressed` は、そこにあった図形。
    #[must_use]
    pub fn new(doc: &Document, from: Point2, pressed: Option<Picked>) -> Self {
        Self {
            path: vec![from],
            picked: pressed.into_iter().collect(),
            revision: doc.revision(),
            is_moving: false,
            shown: Vec::new(),
            shown_for: (None, false),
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

    /// いまなぞり終えたら図面がどう変わるか（`Session::trace_preview` と同じもの）。
    pub fn preview(
        &mut self,
        session: &Session,
        doc: &Document,
        shift: bool,
        boundaries: &mut Boundaries,
    ) -> Option<EntityPreview> {
        let shown_for = (session.active_command(), shift);
        if self.shown_for != shown_for {
            self.shown.clear();
            self.shown_for = shown_for;
        }
        for (i, picked) in self.picked.iter().enumerate() {
            let crossings = picked.1.len();
            if self.shown.get(i).is_some_and(|s| s.crossings == crossings) {
                continue;
            }
            // 切り方は図形ごとに決まるので、1 つずつ求めて並べても、まとめて求めたのと同じになる。
            let preview = session.trace_preview(std::slice::from_ref(picked), doc, boundaries);
            let shown = Shown { crossings, preview };
            match self.shown.get_mut(i) {
                Some(known) => *known = shown,
                None => self.shown.push(shown),
            }
        }
        let parts = self.shown.iter().filter_map(|s| s.preview.clone());
        parts.reduce(|mut all, part| {
            all.removed.extend(part.removed);
            all.added.extend(part.added);
            all
        })
    }

    /// 通った点。
    #[must_use]
    pub fn path(&self) -> &[Point2] {
        &self.path
    }

    /// なぞり終えて、横切った図形を渡す。
    #[must_use]
    pub fn finish(self) -> Vec<Picked> {
        self.picked
    }
}
