//! コンポーネントインスタンスの見えている中身と、文字と寸法の範囲のキャッシュ。
//!
//! # なぜ `Document` に入れないか
//!
//! インスタンスをワールド座標の図形列へ展開するのは、パラメータの評価を含むので重い。
//! 描画で毎フレーム必要になるが、**これは派生データなので `Document` には入れない**（ADR-0011）。
//!
//! `Document::revision()` をキーに再構築する。`snap.rs` の [`SpatialIndex`] と
//! まったく同じ仕組みで、
//!
//! - すべてのコマンドがキャッシュの更新を意識しなくてよい
//! - Undo / Redo でも revision が進むので、巻き戻しで自動的に無効化される
//! - **定義やレイヤを変えると revision が進むので、全インスタンスが自動的に追従する**
//!
//! 最後の点が「定義を編集すると全インスタンスが変わる」の実装そのもの。
//! インスタンス側を書き換える処理はどこにも無い。
//!
//! 図面にまだ無い、仮の形のインスタンス（MOVE や INSERT の途中）は、置く前の中身をためておき、
//! カーソルが動くたびに移すだけにする（[`ResolvedInstances::placed`]）。
//!
//! どの中身が見えて、何色で描くかは [`component::shown_parts`] が決める（ADR-0077）。
//!
//! [`SpatialIndex`]: cad_core::snap::index::SpatialIndex

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::parallel;
use crate::render::{Faces, Gpu, GpuDrawing, HatchShapes, Layer};
use cad_core::component::{
    self, DefinitionId, DefinitionTable, FrameLimit, Instance, Look, Placement, ShownPart,
};
use cad_core::geom::{Aabb, Point2};
use cad_core::layer::{LayerTable, LineType};
use cad_core::{AciColor, Document, Entity, EntityId, Geometry};

/// 見えている中身のキャッシュ。
#[derive(Debug, Default)]
pub struct ResolvedInstances {
    /// インスタンスの `EntityId` → 見えている中身（ワールド座標）。
    ///
    /// インスタンス以外のエンティティは入れない（そのまま使えるので不要）。
    /// 何も見えていないインスタンスも入れない。
    map: HashMap<EntityId, Vec<ShownPart<'static>>>,
    /// 見えている図形（塗りだけのものを除く）と、その範囲。字の線や弧をたどって求めるので、描くたびに
    /// 求めると重い。
    lines: Vec<(EntityId, Aabb)>,
    /// 塗りと、塗りの入ったインスタンス。ほかの図形より先に描く。
    hatched: Vec<(EntityId, Aabb)>,
    /// 図面の図形を描いた結果。
    layer: Option<Layer>,
    /// GPU で描くための用意。使わないなら `None`。
    gpu: Option<Arc<Gpu>>,
    /// 図面を GPU に置いたもの。
    on_gpu: GpuDrawing,
    /// 動かしている途中の図形を GPU に置いたもの。
    moving: GpuDrawing,
    /// `layer` を作った回数（テスト用）。
    #[cfg(test)]
    pub(crate) drawn: usize,
    /// 塗りを描くための形。
    hatch_shapes: HatchShapes,
    /// GPU に置く塗りの、台形の控え。
    faces: Faces,
    /// まだ図面に無いインスタンスの、定義とパラメータの上書き → 見えている中身。基点を原点に、等倍・回転なしで
    /// 置いたときの座標。上書きは比べるだけなので、書き出した文字列で持つ（値の `f64` は、そのままでは引けない）。
    loose: HashMap<(DefinitionId, String), Vec<Geometry>>,
    /// `loose` の中身を展開した回数（テスト用）。
    #[cfg(test)]
    pub(crate) expanded: usize,
    /// 作ったときの図面の、配置を枠だけで見せる境目。
    limit: FrameLimit,
    /// キャッシュを作ったときの図面の版番号。
    revision: u64,
    /// まだ一度も作られていないか。
    valid: bool,
    /// いまは描かない図形（[`Self::hide`]）。
    hidden: Option<EntityId>,
    /// 図面のものの代わりに描く配置（[`Self::pose`]）。
    posed: Vec<(EntityId, Instance)>,
}

impl ResolvedInstances {
    /// 空のキャッシュ。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// この図形（打ち直している文字）を、見えていないことにする。仮の形と重なって読めなくなるため。
    pub fn hide(&mut self, id: Option<EntityId>) {
        self.hidden = id;
    }

    /// この配置を、図面のものの代わりに描く。値を引いている間、図面を変えずに形だけを動かすため。
    pub fn pose(&mut self, posed: Vec<(EntityId, Instance)>) {
        if self.posed != posed {
            self.posed = posed;
            self.valid = false;
        }
    }

    /// 図面のものの代わりに描いている配置（テスト用）。
    #[cfg(test)]
    pub fn posed(&self) -> &[(EntityId, Instance)] {
        &self.posed
    }

    /// 見えていないことにしている図形。
    pub fn hidden(&self) -> Option<EntityId> {
        self.hidden
    }

    /// `entity`（図面の `id`）の見えている図形と見た目。
    ///
    /// 中身は [`component::shown_parts`] と同じ。インスタンスは、キャッシュから返す。
    ///
    /// **[`Self::refresh`] を先に呼ぶこと。** ここでは版を確認しない。
    /// 描画ループの中で `&mut self` を取ると、`Document` の借用と衝突して
    /// 毎フレーム複製する羽目になる。更新と読み取りを分けてある。
    pub fn shown<'a>(
        &'a self,
        id: EntityId,
        entity: &'a Entity,
        layers: &LayerTable,
    ) -> impl Iterator<Item = (&'a Geometry, Look)> {
        self.shown_in(id, entity, layers, 0..usize::MAX)
    }

    /// `seen` の、見えている図形のうち `parts` のものと見た目。
    pub fn shown_of<'a>(
        &'a self,
        seen: &Seen<'a>,
        layers: &LayerTable,
    ) -> impl Iterator<Item = (&'a Geometry, Look)> {
        self.shown_in(seen.id, seen.entity, layers, seen.parts.clone())
    }

    /// [`Self::shown`] の、`range` 番目だけ。インスタンスでなければ、いつもその図形 1 つ。
    fn shown_in<'a>(
        &'a self,
        id: EntityId,
        entity: &'a Entity,
        layers: &LayerTable,
        range: Range<usize>,
    ) -> impl Iterator<Item = (&'a Geometry, Look)> {
        let (itself, contents) = match &entity.geom {
            Geometry::Instance(_) => {
                let contents = self.contents(id);
                let end = range.end.min(contents.len());
                (None, &contents[range.start.min(end)..end])
            }
            geom => {
                let is_shown = self.hidden != Some(id);
                let look = is_shown.then(|| Look::of(entity, layers)).flatten();
                (look.map(|look| (geom, look)), &[][..])
            }
        };
        let contents = contents.iter().map(|part| (&*part.geom, part.look));
        itself.into_iter().chain(contents)
    }

    /// インスタンス `id` の見えている中身。
    fn contents(&self, id: EntityId) -> &[ShownPart<'static>] {
        self.map.get(&id).map_or(&[], |parts| parts)
    }

    /// 見えている図形のうち、`area` に掛かるもの（作成順）。塗りだけの図形は入らない。
    ///
    /// [`Self::shown`] と同じく、[`Self::refresh`] の後に呼ぶ。
    pub fn lines_in<'a>(
        &'a self,
        area: &Aabb,
        doc: &'a Document,
    ) -> impl Iterator<Item = (EntityId, &'a Entity)> {
        within(&self.lines, area, doc)
    }

    /// `area` に掛かる、塗りと、塗りの入ったインスタンス（描く順）。
    pub fn hatched_in<'a>(
        &'a self,
        area: &Aabb,
        doc: &'a Document,
    ) -> impl Iterator<Item = (EntityId, &'a Entity)> {
        within(&self.hatched, area, doc)
    }

    /// 図面の図形を描いた結果の控え。
    pub fn layer(&self) -> Option<&Layer> {
        self.layer.as_ref()
    }

    /// 図面の図形を描いた結果を控える。図面が変わったら捨てる。
    pub fn keep_layer(&mut self, layer: Layer) {
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        self.layer = Some(layer);
    }

    /// 描いた結果の控えを捨てる。
    pub fn drop_layer(&mut self) {
        self.layer = None;
    }

    /// 図面が入れ替わった。前の図面のものは捨て、GPU の用意だけを残す。
    pub fn document_replaced(&mut self) {
        *self = Self {
            gpu: self.gpu.take(),
            ..Self::default()
        };
    }

    /// 図面を GPU で描く。`None` なら、今までどおり三角形を egui に渡す。
    pub fn use_gpu(&mut self, gpu: Option<Arc<Gpu>>) {
        self.gpu = gpu;
        self.on_gpu = GpuDrawing::default();
        self.drop_moving();
    }

    /// GPU で描くための用意。
    pub fn gpu(&self) -> Option<Arc<Gpu>> {
        self.gpu.clone()
    }

    /// 図面を GPU に置いたもの（テスト用）。
    #[cfg(test)]
    pub fn on_gpu(&self) -> &GpuDrawing {
        &self.on_gpu
    }

    /// 図面を GPU に置いたものを取り出す。描き終えたら [`Self::put_on_gpu`] で返す。
    pub fn take_on_gpu(&mut self) -> GpuDrawing {
        std::mem::take(&mut self.on_gpu)
    }

    /// [`Self::take_on_gpu`] で取り出したものを返す。
    pub fn put_on_gpu(&mut self, drawing: GpuDrawing) {
        self.on_gpu = drawing;
    }

    /// 動かしている途中の図形を GPU に置いたものを取り出す。描き終えたら [`Self::put_moving`] で返す。
    pub fn take_moving(&mut self) -> GpuDrawing {
        std::mem::take(&mut self.moving)
    }

    /// [`Self::take_moving`] で取り出したものを返す。
    pub fn put_moving(&mut self, drawing: GpuDrawing) {
        self.moving = drawing;
    }

    /// 動かし終えた。
    pub fn drop_moving(&mut self) {
        self.moving = GpuDrawing::default();
    }

    /// 見えている図形を `next` から順に見て、`area` に掛かって `is_shown` のものを、重さの合計が `most` ほどになるまで
    /// 集める。部品は中身の重さを数え、重ければいくつかに分ける。`next` は、次に見る所になる。図面が変わるまで、同じ図形を指す。
    pub fn seen_from<'a>(
        &self,
        kind: HatchedOrLines,
        next: &mut Place,
        area: &Aabb,
        most: usize,
        doc: &'a Document,
        is_shown: impl Fn(EntityId) -> bool,
    ) -> Vec<Seen<'a>> {
        let list = self.list(kind);
        let mut seen = Vec::new();
        let mut total = 0;
        while let Some(&(id, bounds)) = list.get(next.entity).filter(|_| total < most) {
            let entity = (area.intersects(&bounds) && is_shown(id))
                .then(|| doc.entities().get(id))
                .flatten();
            let Some(entity) = entity else {
                *next = next.after();
                continue;
            };
            let from = next.part;
            let (mut parts, mut weight) = (0..1, kind.weight(&entity.geom));
            if matches!(entity.geom, Geometry::Instance(_)) {
                let left = &self.contents(id)[from..];
                let mut count = 0;
                weight = 0;
                while count < left.len() && count.max(weight) < kind.split() {
                    weight += kind.weight(&left[count].geom);
                    count += 1;
                }
                parts = from..from + count;
                next.part = parts.end;
                if count == left.len() {
                    *next = next.after();
                }
            } else {
                *next = next.after();
            }
            let weight = weight.max(1);
            total += weight;
            seen.push(Seen {
                id,
                entity,
                bounds,
                parts,
                weight,
            });
        }
        seen
    }

    /// `next` より先に、もう図形が無いか。
    pub fn is_at_end(&self, kind: HatchedOrLines, next: Place) -> bool {
        next.entity >= self.list(kind).len()
    }

    fn list(&self, kind: HatchedOrLines) -> &[(EntityId, Aabb)] {
        match kind {
            HatchedOrLines::Hatched => &self.hatched,
            HatchedOrLines::Lines => &self.lines,
        }
    }

    /// 図形 `id` の中の、`part` 番目の塗り 1 つ。
    pub fn seen_one<'a>(&self, id: EntityId, part: usize, doc: &'a Document) -> Option<Seen<'a>> {
        Some(Seen {
            id,
            entity: doc.entities().get(id)?,
            bounds: self.hatched.iter().find(|(other, _)| *other == id)?.1,
            parts: part..part + 1,
            weight: 1,
        })
    }

    /// GPU に置く塗りの、台形の控え。
    pub fn faces(&self) -> &Faces {
        &self.faces
    }

    /// 塗りを描くための形を取り出す。描き終えたら [`Self::put_hatch_shapes`] で返す
    /// （描く間は、中身を借りたまま形を作る）。
    pub fn take_hatch_shapes(&mut self) -> HatchShapes {
        std::mem::take(&mut self.hatch_shapes)
    }

    /// [`Self::take_hatch_shapes`] で取り出したものを返す。
    pub fn put_hatch_shapes(&mut self, shapes: HatchShapes) {
        self.hatch_shapes = shapes;
    }

    /// 版が変わっていれば作り直す。
    ///
    /// 描画の前に 1 回呼ぶ。何度呼んでも安い（版の比較だけ）。
    pub fn refresh(&mut self, doc: &Document) {
        if self.valid && self.revision == doc.revision() {
            return;
        }
        self.map.clear();
        self.lines.clear();
        self.hatched.clear();
        self.hatch_shapes.clear();
        self.faces.clear();
        self.layer = None;
        self.on_gpu = GpuDrawing::default();
        self.drop_moving();
        self.loose.clear();
        self.limit = doc.frame_limit();
        let (defs, layers, limit) = (doc.definitions(), doc.layers(), &self.limit);
        let entities: Vec<_> = doc.entities().iter().collect();
        let posed: HashMap<_, _> = self.posed.iter().map(|(id, inst)| (*id, inst)).collect();
        let found = parallel::in_chunks(entities.len(), |range| {
            let mut found = Found::default();
            for (id, entity) in &entities[range] {
                found.add(*id, entity, posed.get(id).copied(), (defs, layers, limit));
            }
            found
        });
        for found in found {
            self.lines.extend(found.lines);
            self.hatched.extend(found.hatched);
            self.map.extend(found.contents);
        }
        self.revision = doc.revision();
        self.valid = true;
    }

    /// まだ図面に無いインスタンス `inst` の、見えている中身。`inst` は、見えているレイヤに置くものとする。
    ///
    /// 展開は、同じ版の図面で同じ定義・同じ値なら 1 回だけ。仮の形は、カーソルが動くたびに描き直すため。
    pub fn placed<'a>(
        &'a mut self,
        inst: &'a Instance,
        doc: &Document,
    ) -> impl Iterator<Item = Geometry> + 'a {
        self.refresh(doc);
        let key = (inst.definition, format!("{:?}", inst.overrides));
        if !self.loose.contains_key(&key) {
            // 色は仮の形の色で描くので、何でもよい。
            let look = Look {
                color: AciColor::WHITE,
                linetype: LineType::Continuous,
            };
            let mut unplaced = Instance::new(inst.definition, Placement::at(Point2::ORIGIN));
            unplaced.overrides.clone_from(&inst.overrides);
            let (defs, layers) = (doc.definitions(), doc.layers());
            let parts = component::shown_contents(&unplaced, look, defs, layers, &self.limit);
            let parts = parts.into_iter().map(|part| part.geom.into_owned());
            self.loose.insert(key.clone(), parts.collect());
            #[cfg(test)]
            {
                self.expanded += 1;
            }
        }
        self.loose[&key]
            .iter()
            .map(|geom| component::place(geom, Point2::ORIGIN, inst.placement))
    }

    /// キャッシュしているインスタンスの数。
    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

/// 見えている図形の、どちらの一覧か。
#[derive(Debug, Clone, Copy)]
pub enum HatchedOrLines {
    /// 塗りと、塗りの入ったインスタンス。
    Hatched,
    /// 塗りだけのものを除く全部。
    Lines,
}

impl HatchedOrLines {
    /// 点の並びにする手間。線 1 本が 1。塗りは、塗り 1 つが 1。探している種類でなければ 0。
    fn weight(self, geom: &Geometry) -> usize {
        match (self, geom) {
            (Self::Hatched, geom) => usize::from(matches!(geom, Geometry::Hatch(_))),
            (Self::Lines, Geometry::Hatch(_)) => 0,
            // 字 1 つが、数十の点になる。
            (Self::Lines, Geometry::Text(text)) => 1 + 12 * text.content.chars().count(),
            (Self::Lines, Geometry::Dimension(_)) => 25,
            (Self::Lines, Geometry::Circle(_) | Geometry::Arc(_)) => 3,
            (Self::Lines, Geometry::Polyline(polyline)) => polyline.vertices.len().max(1),
            (Self::Lines, _) => 1,
        }
    }

    /// 部品の中身を分ける重さ。
    fn split(self) -> usize {
        match self {
            // 塗りは、1 つずつが重い。
            Self::Hatched => 256,
            Self::Lines => parallel::CHUNK,
        }
    }
}

/// 見えている図形の一覧の、どこまで見たか。
#[derive(Debug, Clone, Copy, Default)]
pub struct Place {
    entity: usize,
    /// 部品なら、中身の何番目か。
    part: usize,
}

impl Place {
    /// 次の図形の頭。
    fn after(self) -> Self {
        Self {
            entity: self.entity + 1,
            part: 0,
        }
    }
}

/// 見えている図形と、その範囲。
#[derive(Debug, Clone)]
pub struct Seen<'a> {
    pub id: EntityId,
    pub entity: &'a Entity,
    pub bounds: Aabb,
    /// 部品なら、受け持つ中身の番号。中身の多い部品は、いくつかに分ける。
    pub parts: Range<usize>,
    /// 点の並びにする手間（[`HatchedOrLines::weight`]）の合計。少なくとも 1。
    pub weight: usize,
}

/// 図面の一部から求めたもの。それぞれ [`ResolvedInstances`] の `lines`・`hatched`・`map` に入る。
#[derive(Default)]
struct Found {
    lines: Vec<(EntityId, Aabb)>,
    hatched: Vec<(EntityId, Aabb)>,
    contents: Vec<(EntityId, Vec<ShownPart<'static>>)>,
}

impl Found {
    /// `posed` … `entity` の配置の代わりに描くもの。
    fn add(
        &mut self,
        id: EntityId,
        entity: &Entity,
        posed: Option<&Instance>,
        (defs, layers, limit): (&DefinitionTable, &LayerTable, &FrameLimit),
    ) {
        let Some(outer) = Look::of(entity, layers) else {
            return;
        };
        let inst = match &entity.geom {
            Geometry::Instance(inst) => posed.unwrap_or(inst),
            Geometry::Hatch(h) => {
                self.hatched.push((id, h.bbox()));
                return;
            }
            geom => {
                self.lines.push((id, geom.bbox(defs)));
                return;
            }
        };
        let parts = component::shown_contents(inst, outer, defs, layers, limit);
        let boxes = parts.iter().map(|part| part.geom.bbox(defs));
        let Some(bounds) = boxes.reduce(Aabb::union) else {
            return;
        };
        if parts.iter().any(|p| matches!(*p.geom, Geometry::Hatch(_))) {
            self.hatched.push((id, bounds));
        }
        self.lines.push((id, bounds));
        self.contents.push((id, parts));
    }
}

/// `list` のうち、`area` に掛かるもの。
fn within<'a>(
    list: &'a [(EntityId, Aabb)],
    area: &Aabb,
    doc: &'a Document,
) -> impl Iterator<Item = (EntityId, &'a Entity)> {
    let area = *area;
    let seen = list
        .iter()
        .filter(move |(_, bounds)| area.intersects(bounds));
    seen.filter_map(|(id, _)| Some((*id, doc.entities().get(*id)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{AddEntities, DefineComponent, InsertInstance, SetDefinitionContents};
    use cad_core::component::Placement;
    use cad_core::geom::{Line, Point2};
    use cad_core::{LayerId, Text};

    fn line(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x + 1.0, 0.0))),
            LayerId::ZERO,
        )
    }

    /// 線分 1 本を含む定義と、その配置を 1 つ持つ図面。
    fn doc_with_one_instance() -> (Document, EntityId) {
        let mut doc = Document::new();
        doc.apply(Box::new(DefineComponent::new(
            "COMPONENT",
            "部品",
            Point2::ORIGIN,
            vec![line(0.0)],
        )))
        .expect("定義を作れるはず");
        let def = doc.definitions().by_name("部品").expect("作ったはず");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::new(10.0, 0.0)),
            LayerId::ZERO,
        )))
        .expect("配置できるはず");
        let id = doc.entities().ids().next().expect("1 件あるはず");
        (doc, id)
    }

    /// 更新したキャッシュから、`id` の見えている図形を取り出す。
    fn shown<'a>(
        cache: &'a mut ResolvedInstances,
        doc: &'a Document,
        id: EntityId,
        area: Aabb,
    ) -> Vec<(&'a Geometry, Look)> {
        cache.refresh(doc);
        let mut seen = cache.lines_in(&area, doc);
        let entity = seen.find(|(seen, _)| *seen == id).map(|(_, e)| e);
        entity.map_or(Vec::new(), |e| cache.shown(id, e, doc.layers()).collect())
    }

    /// 見えている中身が、置いた先の座標と見た目で、キャッシュから返る。範囲に掛からなければ返らない。
    #[test]
    fn instance_resolves_to_its_contents() {
        let (doc, id) = doc_with_one_instance();
        let mut cache = ResolvedInstances::new();

        let resolved = shown(&mut cache, &doc, id, Aabb::UNBOUNDED);
        let entity = doc.entities().get(id).expect("あるはず");
        let parts =
            component::shown_parts(entity, doc.definitions(), doc.layers(), &doc.frame_limit());
        let expected: Vec<_> = parts.map(|p| (p.geom.into_owned(), p.look)).collect();
        assert_eq!(expected.len(), 1, "中身は線分 1 本");
        let resolved: Vec<_> = resolved.into_iter().map(|(g, l)| (g.clone(), l)).collect();
        assert_eq!(resolved, expected);

        // 基点 (0,0) の定義を (10,0) へ置いたので、線分は x が 10 から 11 まで。
        let area = |x| Aabb::new(Point2::new(x, -1.0), Point2::new(x + 1.0, 1.0));
        assert_eq!(shown(&mut cache, &doc, id, area(10.5)).len(), 1);
        assert_eq!(shown(&mut cache, &doc, id, area(0.0)).len(), 0);
    }

    /// 重い文字は、図形の数が少なくても、いくつかに分けて手分けする。部品の中でも。
    #[test]
    fn many_letters_are_heavier_than_lines() {
        let (mut doc, _) = doc_with_one_instance();
        let def = doc.definitions().by_name("部品").expect("作った");
        let note = Text::new(Point2::ORIGIN, 1.0, "部品番号1234");
        let notes = vec![Entity::new(Geometry::Text(note), LayerId::ZERO); 200];
        let contents = SetDefinitionContents::new("EDITCOMP", def, Point2::ORIGIN, notes.clone());
        doc.apply(Box::new(contents)).expect("差し替えられる");
        doc.apply(Box::new(AddEntities::many("TEST", notes)))
            .expect("足せる");
        let mut cache = ResolvedInstances::new();
        cache.refresh(&doc);
        let mut next = Place::default();
        let area = Aabb::UNBOUNDED;
        let kind = HatchedOrLines::Lines;
        let seen = cache.seen_from(kind, &mut next, &area, usize::MAX, &doc, |_| true);
        assert!(cache.is_at_end(kind, next));
        assert!(seen.iter().map(|s| s.weight).sum::<usize>() > 10 * parallel::CHUNK);
        assert!(seen.iter().all(|s| s.weight < 2 * parallel::CHUNK));
        let part = seen.iter().filter(|s| s.id == seen[0].id);
        assert_eq!(part.map(|s| s.parts.len()).sum::<usize>(), 200);
    }

    /// 少しずつ見ていっても、部品の中身を、抜かさず、2 度は数えず、順に全部見る。
    #[test]
    fn a_large_part_is_seen_in_pieces_without_gaps() {
        let (mut doc, _) = doc_with_one_instance();
        let def = doc.definitions().by_name("部品").expect("作った");
        let lines: Vec<_> = (0..5_003).map(|i| line(f64::from(i))).collect();
        let contents = SetDefinitionContents::new("EDITCOMP", def, Point2::ORIGIN, lines);
        doc.apply(Box::new(contents)).expect("差し替えられる");
        let around = vec![line(0.0), line(1.0)];
        doc.apply(Box::new(AddEntities::many("TEST", around)))
            .expect("足せる");
        let mut cache = ResolvedInstances::new();
        cache.refresh(&doc);
        let kind = HatchedOrLines::Lines;
        for most in [1, 700, 2_000, 9_000, usize::MAX] {
            let (mut next, mut seen) = (Place::default(), Vec::new());
            while !cache.is_at_end(kind, next) {
                let area = Aabb::UNBOUNDED;
                let found = cache.seen_from(kind, &mut next, &area, most, &doc, |_| true);
                assert!(!found.is_empty(), "{most}: 進まない");
                let weight: usize = found.iter().map(|s| s.weight).sum();
                assert!(weight < most.saturating_add(2_000), "{most}: {weight}");
                for part in &found {
                    let shapes = cache.shown_of(part, doc.layers());
                    seen.extend(shapes.map(|(geom, _)| std::ptr::from_ref(geom)));
                }
            }
            let all = doc.entities().iter();
            let all = all.flat_map(|(id, e)| cache.shown(id, e, doc.layers()));
            let all: Vec<_> = all.map(|(geom, _)| std::ptr::from_ref(geom)).collect();
            assert_eq!(all.len(), 5_005);
            assert!(seen == all, "{most}");
            assert!(cache
                .seen_from(kind, &mut next, &Aabb::UNBOUNDED, most, &doc, |_| true)
                .is_empty());
        }
    }

    /// **版が同じ間は作り直さないこと。**
    ///
    /// `snap.rs` の `index_is_reused_while_revision_is_unchanged` と同型。
    #[test]
    fn cache_is_reused_while_revision_is_unchanged() {
        let (doc, _) = doc_with_one_instance();
        let mut cache = ResolvedInstances::new();

        cache.refresh(&doc);
        let rev = cache.revision;
        cache.refresh(&doc);
        assert_eq!(cache.revision, rev, "版が同じなら再構築しない");
        assert_eq!(rev, doc.revision());
    }

    /// **定義を編集すると全インスタンスが追従すること。**
    ///
    /// インスタンス側を書き換える処理はどこにも無く、
    /// 版が進んでキャッシュが捨てられることだけで実現している。
    #[test]
    fn editing_the_definition_updates_the_instance() {
        let (mut doc, id) = doc_with_one_instance();
        let mut cache = ResolvedInstances::new();
        assert_eq!(shown(&mut cache, &doc, id, Aabb::UNBOUNDED).len(), 1);

        // 定義の中身を線分 2 本に差し替える。
        let def = doc.definitions().by_name("部品").expect("あるはず");
        doc.apply(Box::new(cad_core::command::SetDefinitionContents::new(
            "EDITCOMP",
            def,
            Point2::ORIGIN,
            vec![line(0.0), line(5.0)],
        )))
        .expect("差し替えられるはず");

        assert_eq!(
            shown(&mut cache, &doc, id, Aabb::UNBOUNDED).len(),
            2,
            "インスタンスに触っていないのに中身が増える"
        );
    }

    /// Undo でキャッシュが無効化されること。
    #[test]
    fn undo_invalidates_the_cache() {
        let (mut doc, _) = doc_with_one_instance();
        let mut cache = ResolvedInstances::new();
        assert_eq!(cache.len(), 0, "まだ作られていない");
        cache.refresh(&doc);
        assert_eq!(cache.len(), 1);

        doc.undo().expect("配置を取り消せるはず");
        cache.refresh(&doc);
        assert_eq!(cache.len(), 0, "配置が消えたらキャッシュからも消える");
    }

    /// インスタンス以外はキャッシュに入らず、図面のものがそのまま返ること。
    ///
    /// 展開が要らないものを持つと、無駄に複製したうえ版ごとに作り直すことになる。
    #[test]
    fn plain_geometry_is_not_cached() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::one("LINE", line(0.0))))
            .expect("追加できるはず");
        let id = doc.entities().ids().next().expect("あるはず");

        let mut cache = ResolvedInstances::new();
        let resolved = shown(&mut cache, &doc, id, Aabb::UNBOUNDED);
        let entity = doc.entities().get(id).expect("あるはず");
        assert!(matches!(resolved[..], [(geom, _)] if std::ptr::eq(geom, &entity.geom)));
        assert_eq!(cache.len(), 0, "線分はキャッシュに入らない");
    }
}
