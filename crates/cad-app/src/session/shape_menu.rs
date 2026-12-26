//! 右クリックのメニューからの、ポリラインの頂点の増減と開閉（Issue #129、ADR-0087）。

use cad_core::command::ReplaceWithParts;
use cad_core::geom::vertices::{add_vertex, close, edge_at, open_at, remove_vertex};
use cad_core::geom::{Point2, Polyline};
use cad_core::{CadError, Document, EntityId, Geometry};

use super::Session;
use crate::grips::{self, Handle};
use crate::selection::Picker;
use crate::tools::offset::reason;

/// メニューからの操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeAct {
    /// 指した所に頂点を足す。
    AddVertex,
    /// 指した頂点を消す。
    RemoveVertex,
    /// 端と端を結んで閉じる。
    Close,
    /// 指した辺を消して開く。
    Open,
}

/// メニューを開いたとき指していたポリライン。
#[derive(Clone, Copy, Debug)]
pub(super) struct PointedPath {
    id: EntityId,
    at: Point2,
    /// 頂点の上なら、その番号。
    vertex: Option<usize>,
}

/// ポリラインの項目のうち、いま使えるもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // 項目ごとの有効・無効で、組み合わせに意味は無い。
pub struct PathMenu {
    /// 閉じているか。
    pub is_closed: bool,
    /// 頂点を足せるか。
    pub can_add: bool,
    /// 頂点を消せるか。
    pub can_remove: bool,
    /// 開閉を切り替えられるか。
    pub can_toggle: bool,
}

/// 頂点の番号が変わると、式が別の頂点に効くか、黙って消える（#55）。
const BOUND: &str =
    "式で動くポリラインの頂点は、増やしたり減らしたりできません（式が別の頂点に効くため）";

impl PointedPath {
    /// `model` を右クリックしたときに指しているポリライン。選んであるもののグリップを先に見る。
    pub(super) fn find(
        session: &Session,
        model: Point2,
        tolerance: f64,
        doc: &Document,
        picker: &mut dyn Picker,
    ) -> Option<Self> {
        let shown = session.grips(doc, tolerance);
        let grip = grips::hit(&shown, model, tolerance).map(|group| group.representative());
        let on_path = grip.filter(|g| {
            matches!(
                g.handle,
                Handle::Vertex(_) | Handle::Edge(_) | Handle::Bulge(_)
            )
        });
        let id = match &on_path {
            Some(g) => g.id,
            None => picker.pick(doc, model, tolerance)?,
        };
        let path = polyline(id, doc)?;
        let dists = path.points().map(|p| p.dist(model)).enumerate();
        let nearest = dists.min_by(|a, b| a.1.total_cmp(&b.1));
        let vertex = match on_path.map(|g| g.handle) {
            Some(Handle::Vertex(i)) => Some(i),
            Some(_) => None,
            None => nearest.filter(|(_, d)| *d <= tolerance).map(|(i, _)| i),
        };
        Some(Self {
            id,
            // 辺の真ん中のグリップの上なら、ちょうど真ん中。
            at: on_path.map_or(model, |g| g.at),
            vertex,
        })
    }

    /// 操作した後の形。
    fn after(self, act: ShapeAct, path: &Polyline) -> cad_core::Result<Polyline> {
        const NOT_HERE: CadError = CadError::NotEditable("ここではできません");
        match (act, self.vertex) {
            (ShapeAct::AddVertex, None) => add_vertex(path, self.at),
            (ShapeAct::RemoveVertex, Some(i)) => remove_vertex(path, i),
            (ShapeAct::Close, _) => close(path),
            (ShapeAct::Open, None) => open_at(path, edge_at(path, self.at).ok_or(NOT_HERE)?),
            _ => Err(NOT_HERE),
        }
    }
}

fn polyline(id: EntityId, doc: &Document) -> Option<&Polyline> {
    match &doc.entities().get(id)?.geom {
        Geometry::Polyline(p) => Some(p),
        _ => None,
    }
}

impl Session {
    /// メニューに出すポリラインの項目。ポリラインを指していなければ `None`。
    #[must_use]
    pub fn path_menu(&self, doc: &Document) -> Option<PathMenu> {
        let pointed = self.menu_path?;
        let path = polyline(pointed.id, doc)?;
        let can = |act| pointed.after(act, path).is_ok();
        Some(PathMenu {
            is_closed: path.closed,
            can_add: can(ShapeAct::AddVertex),
            can_remove: can(ShapeAct::RemoveVertex),
            can_toggle: can(if path.closed {
                ShapeAct::Open
            } else {
                ShapeAct::Close
            }),
        })
    }

    /// メニューからの、ポリラインの操作。
    pub fn menu_shape_act(&mut self, act: ShapeAct, doc: &mut Document) {
        let Some(pointed) = self.menu_path.take() else {
            return;
        };
        let Some(path) = polyline(pointed.id, doc) else {
            return;
        };
        let made = match pointed.after(act, path) {
            Ok(made) => made,
            Err(e) => return self.cmdline.error(reason(&e)),
        };
        let renumbers = act == ShapeAct::Open || made.vertices.len() != path.vertices.len();
        if renumbers && self.editing().is_some_and(|e| e.is_bound(doc, pointed.id)) {
            return self.cmdline.error(BOUND);
        }
        let (name, done) = match act {
            ShapeAct::AddVertex => ("ADDVERTEX", "頂点を足しました"),
            ShapeAct::RemoveVertex => ("REMOVEVERTEX", "頂点を消しました"),
            ShapeAct::Close => ("CLOSE", "ポリラインを閉じました"),
            ShapeAct::Open => ("OPEN", "辺を消して、ポリラインを開きました"),
        };
        let before = doc.revision();
        let cmd = ReplaceWithParts::new(name, pointed.id, vec![Geometry::Polyline(made)]);
        self.apply_external(Box::new(cmd), doc);
        if doc.revision() != before {
            self.cmdline.info(done);
        }
    }
}
