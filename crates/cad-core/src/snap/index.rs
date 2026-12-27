//! エンティティの境界ボックスを保持する四分木。
//!
//! 10,000 要素規模で線形探索を避けるための空間インデックス。
//! [`Document::revision`](crate::document::Document::revision) が変わるたびに
//! 呼び出し側が作り直す想定（このインデックス自身は変更を追跡しない）。
//!
//! # 実装方針
//!
//! 境界ボックスが分割境界をまたぐ要素は、子ノードへは複製せず親ノードに留める
//! （一般的で単純かつ正しい四分木の実装方針）。`query` は対象領域と交差する
//! ノードすべて（そのようにまたいでいる祖先ノードの要素も含む）を辿って集める。
//! false positive（過剰な候補）は許容するが、false negative（見落とし）は禁止。

use std::ops::Range;

use crate::component::{shown_parts, DefinitionTable, FrameLimit};
use crate::document::Document;
use crate::entity::{Entity, EntityId, Geometry};
use crate::geom::{Aabb, Point2, Segment};
use crate::layer::LayerTable;

/// 1 ノードを子へ分割する条件となる要素数の閾値。
const SPLIT_THRESHOLD: usize = 8;
/// 分割の最大深さ。無限分割を防ぐ。
const MAX_DEPTH: u32 = 8;

/// エンティティの境界ボックスを保持する四分木。
///
/// 節も要素も 1 本の列に並べる。節ごとに入れ物を持つと、10 万図形では入れ物を作るだけで時間が掛かる。
#[derive(Debug)]
pub struct SpatialIndex {
    /// 先頭が根。空の索引には無い。
    nodes: Vec<Node>,
    /// 節ごとにまとめて並べた要素。
    items: Vec<Item>,
    /// 範囲を求めるのに使った、枠にする境目。
    limit: FrameLimit,
}

type Item = (EntityId, Aabb);

#[derive(Debug)]
struct Node {
    /// このノードが担当する空間領域。
    bounds: Aabb,
    /// このノードに留まっている要素（子へ入りきらなかったもの、または葉ノードの全要素）。
    items: Range<usize>,
    /// 子ノード（左下・右下・左上・右上の順）の 1 つ目の番号。`None` なら葉ノード。
    children: Option<usize>,
}

/// 木を作っている途中。
struct Builder {
    nodes: Vec<Node>,
    items: Vec<Item>,
    /// 要素を並べ替えるときの下書き。
    spare: Vec<Item>,
    /// 並べ替える要素の行き先。0 は留まる、1〜4 は子。
    places: Vec<usize>,
}

impl Builder {
    /// 節 `node` の要素が多ければ 4 分割し、子へ入りきる要素を移す。それぞれの中の順は変えない。
    fn split(&mut self, node: usize, depth: u32) {
        let Node {
            bounds, ref items, ..
        } = self.nodes[node];
        let range = items.clone();
        if range.len() <= SPLIT_THRESHOLD || depth >= MAX_DEPTH {
            return;
        }
        let mut counts = [0; 5];
        self.places.clear();
        for (_, bbox) in &self.items[range.clone()] {
            // 境界をまたぐ（または bbox が空の）要素はこのノードに留める。
            let place = child_index_containing(bounds, *bbox).map_or(0, |i| i + 1);
            counts[place] += 1;
            self.places.push(place);
        }
        let mut next = range.start;
        let starts = counts.map(|count| {
            let start = next;
            next += count;
            start
        });
        let mut to = starts;
        for (item, place) in self.items[range.clone()].iter().zip(&self.places) {
            self.spare[to[*place]] = *item;
            to[*place] += 1;
        }
        self.items[range.clone()].copy_from_slice(&self.spare[range.clone()]);

        let first = self.nodes.len();
        self.nodes[node].items = starts[0]..to[0];
        self.nodes[node].children = Some(first);
        for (i, bounds) in quads(bounds).into_iter().enumerate() {
            let items = starts[i + 1]..to[i + 1];
            // 遠くに離れた図形やとても長い線が 1 つあると、残りが 1 つの子に固まり、分ける段数を使い切っても
            // 絞り込めない。固まったら、担当する領域を、中の要素の範囲まで縮める。
            let bounds = if items.len() > range.len() / 8 * 7 {
                around(&self.items[items.clone()])
            } else {
                bounds
            };
            self.nodes.push(Node {
                bounds,
                items,
                children: None,
            });
        }
        for child in first..first + 4 {
            self.split(child, depth + 1);
        }
    }
}

/// `items` を囲む範囲。端の無い図形（作図線）は数えない。
fn around(items: &[Item]) -> Aabb {
    let finite = items.iter().filter(|(_, bbox)| is_finite(bbox));
    finite.fold(Aabb::EMPTY, |acc, (_, bbox)| acc.union(*bbox))
}

fn is_finite(b: &Aabb) -> bool {
    [b.min.x, b.min.y, b.max.x, b.max.y]
        .iter()
        .all(|v| v.is_finite())
}

/// `bounds` を 4 分割した領域（左下・右下・左上・右上の順）。
fn quads(bounds: Aabb) -> [Aabb; 4] {
    let center = bounds.center();
    let (min, max) = (bounds.min, bounds.max);
    [
        Aabb::new(min, center),
        Aabb::new(Point2::new(center.x, min.y), Point2::new(max.x, center.y)),
        Aabb::new(Point2::new(min.x, center.y), Point2::new(center.x, max.y)),
        Aabb::new(center, max),
    ]
}

/// 中心を索引の範囲に入れる、いちばん浅い円弧の中心角 [rad]（約 6 度）。
///
/// 円弧の中心は、弧の長さ / 中心角 だけ離れる。ごく平らな弧（直線を円弧で書き出した DXF など）の中心は
/// 図面のはるか外にあり、1 つ入れただけで四分木の区画が図面全体より大きくなって、絞り込めなくなる。
const MIN_CENTER_SWEEP: f64 = 0.1;

/// スナップする点まで広げた、図形の範囲。円弧の中心は、円弧の範囲の外に出ることがある。
fn snap_bbox(geom: &Geometry, defs: &DefinitionTable) -> Aabb {
    let bbox = geom.bbox(defs);
    let with_center = |bbox: Aabb, sweep: f64, center: Point2| {
        if sweep.abs() < MIN_CENTER_SWEEP {
            bbox
        } else {
            bbox.union_point(center)
        }
    };
    match geom {
        Geometry::Arc(a) => with_center(bbox, a.sweep(), a.center),
        Geometry::Polyline(pl) => pl.segments().fold(bbox, |bbox, s| match s {
            Segment::Arc(a) => with_center(bbox, a.sweep(), a.center()),
            Segment::Line(_) => bbox,
        }),
        // 折り返した中央揃えなどでは、基準点が字の外に出る。
        Geometry::Text(t) => bbox.union_point(t.position),
        // 測る点は、補助線の離れのぶん、線の外にある。外から指す直径の反対側の端も、線の外。
        Geometry::Dimension(d) => d
            .shape
            .measured_points()
            .into_iter()
            .chain(d.line_ends())
            .fold(bbox, Aabb::union_point),
        Geometry::Line(_)
        | Geometry::Circle(_)
        | Geometry::Xline(_)
        | Geometry::Hatch(_)
        | Geometry::Instance(_) => bbox,
    }
}

/// `bbox` が `bounds` を 4 分割したうちのどれか 1 つに完全に収まるなら、その添字を返す。
/// 境界をまたぐ場合、または `bbox` が空か有限でない場合は `None`。
///
/// 子の並びは [`quads`] と対応させること
/// （0: 左下, 1: 右下, 2: 左上, 3: 右上）。
fn child_index_containing(bounds: Aabb, bbox: Aabb) -> Option<usize> {
    // 有限でないものは根に留める。根の領域には入っていない（[`around`]）。
    if bbox.is_empty() || !is_finite(&bbox) {
        return None;
    }
    let center = bounds.center();
    let left = bbox.max.x <= center.x;
    let right = bbox.min.x >= center.x;
    let bottom = bbox.max.y <= center.y;
    let top = bbox.min.y >= center.y;
    match (left, right, bottom, top) {
        (true, false, true, false) => Some(0),
        (false, true, true, false) => Some(1),
        (true, false, false, true) => Some(2),
        (false, true, false, true) => Some(3),
        _ => None,
    }
}

impl SpatialIndex {
    /// 図面全体から構築する。見えていない図形は入れず、範囲も見えている図形
    /// （[`shown_parts`](crate::component::shown_parts)）だけで決める。
    ///
    /// スナップする点が図形の範囲の外にあるもの（円弧の中心・インスタンスの基点）は、その点まで範囲を
    /// 広げる（[`snap_bbox`]）。
    #[must_use]
    pub fn build(doc: &Document) -> Self {
        let (defs, layers) = (doc.definitions(), doc.layers());
        let limit = doc.frame_limit();
        let entities = doc.entities().iter();
        let items =
            entities.filter_map(|(id, e)| Some((id, Self::reach(e, defs, layers, &limit)?)));
        Self::from_reaches(items.collect(), limit)
    }

    /// [`Self::build`] で使う `entity` の範囲。見えていなければ `None`。
    #[must_use]
    pub fn reach(
        entity: &Entity,
        defs: &DefinitionTable,
        layers: &LayerTable,
        limit: &FrameLimit,
    ) -> Option<Aabb> {
        let parts = shown_parts(entity, defs, layers, limit);
        let boxes = parts.map(|part| snap_bbox(&part.geom, defs));
        let bbox = boxes.reduce(Aabb::union)?;
        Some(match &entity.geom {
            Geometry::Instance(inst) => bbox.union_point(inst.placement.origin),
            _ => bbox,
        })
    }

    /// 図形ごとの [`Self::reach`] を求めてあるときの [`Self::build`]。`items` は `EntityId` の昇順。
    /// `limit` は、求めるのに使ったもの。
    #[must_use]
    pub fn from_reaches(items: Vec<(EntityId, Aabb)>, limit: FrameLimit) -> Self {
        let root = Node {
            bounds: around(&items),
            items: 0..items.len(),
            children: None,
        };
        let mut builder = Builder {
            nodes: vec![root],
            spare: items.clone(),
            places: Vec::with_capacity(items.len()),
            items,
        };
        builder.split(0, 0);
        Self {
            nodes: builder.nodes,
            items: builder.items,
            limit,
        }
    }

    /// 索引を作った図面の、配置を枠だけで見せる境目（[`Document::frame_limit`]）。候補の図形を見るときは、
    /// 求め直さずにこれを使う。
    #[must_use]
    pub fn frame_limit(&self) -> &FrameLimit {
        &self.limit
    }

    /// 登録されている要素数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 要素が 1 つも無いか。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 指定範囲と bbox が交差する候補を返す（過剰に返してよい＝false positive 可、
    /// false negative は不可）。
    #[must_use]
    pub fn query(&self, area: Aabb) -> Vec<EntityId> {
        let mut out = Vec::new();
        self.visit(area, &mut |items| {
            let near = items.iter().filter(|(_, bbox)| bbox.intersects(&area));
            out.extend(near.map(|(id, _)| *id));
        });
        out
    }

    /// `area` に掛かる節の要素を、節ごとに `f` へ渡す。
    fn visit(&self, area: Aabb, f: &mut impl FnMut(&[Item])) {
        if !self.nodes.is_empty() {
            self.visit_from(0, area, f);
        }
    }

    fn visit_from(&self, node: usize, area: Aabb, f: &mut impl FnMut(&[Item])) {
        let Node {
            ref items,
            children,
            ..
        } = self.nodes[node];
        f(&self.items[items.clone()]);
        let children = children.map_or(0..0, |first| first..first + 4);
        for child in children {
            if self.nodes[child].bounds.intersects(&area) {
                self.visit_from(child, area, f);
            }
        }
    }
}

impl Default for SpatialIndex {
    /// 空のインデックス。[`SpatialIndex::build`] を空の [`Document`] に対して
    /// 呼んだ場合と等価で、まだインデックスを一度も構築していない状態の
    /// プレースホルダとして使う（呼び出し側は `Document::revision()` を見て
    /// 実際のインデックスに差し替える）。
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            items: Vec::new(),
            limit: FrameLimit::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テスト用の空の定義テーブル。
    ///
    /// インスタンスを含まない図形の `bbox` / `dist_to` は定義を引かないので、
    /// 空でよい。インスタンスを扱うテストは `component` 側にある。
    fn defs() -> DefinitionTable {
        DefinitionTable::new()
    }
    use crate::command::AddEntities;
    use crate::entity::{Entity, Geometry};
    use crate::geom::{Circle, Line, Polyline, Vec2, Xline};
    use crate::layer::{AciColor, Layer, LayerId};
    use crate::snap::test_util::Lcg;

    fn point_entity(p: Point2) -> Entity {
        Entity::new(Geometry::Circle(Circle::new(p, 1.0)), LayerId::ZERO)
    }

    fn add_all(doc: &mut Document, entities: Vec<Entity>) {
        doc.apply(Box::new(AddEntities::many("CIRCLE", entities)))
            .unwrap();
    }

    /// ブルートフォースで bbox が `area` と交差するエンティティを列挙する（テスト用の正解実装）。
    fn brute_force_query(doc: &Document, area: Aabb) -> Vec<EntityId> {
        doc.entities()
            .iter()
            .filter(|(_, e)| doc.layers().is_entity_visible(e))
            .filter(|(_, e)| e.bbox(&defs()).intersects(&area))
            .map(|(id, _)| id)
            .collect()
    }

    #[test]
    fn default_is_equivalent_to_building_an_empty_document() {
        let idx = SpatialIndex::default();
        assert_eq!(idx.len(), 0);
        assert!(idx.is_empty());
        let area = Aabb::new(Point2::new(-100.0, -100.0), Point2::new(100.0, 100.0));
        assert!(idx.query(area).is_empty());
    }

    #[test]
    fn build_empty_document_has_zero_len() {
        let doc = Document::new();
        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 0);
        assert!(idx.is_empty());
    }

    #[test]
    fn query_on_empty_document_returns_empty() {
        let doc = Document::new();
        let idx = SpatialIndex::build(&doc);
        let area = Aabb::new(Point2::new(-100.0, -100.0), Point2::new(100.0, 100.0));
        assert!(idx.query(area).is_empty());
    }

    #[test]
    fn build_single_entity() {
        let mut doc = Document::new();
        add_all(&mut doc, vec![point_entity(Point2::new(5.0, 5.0))]);
        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 1);
        assert!(!idx.is_empty());

        let hit = idx.query(Aabb::new(Point2::new(0.0, 0.0), Point2::new(10.0, 10.0)));
        assert_eq!(hit.len(), 1);
    }

    #[test]
    fn query_misses_far_away_area() {
        let mut doc = Document::new();
        add_all(&mut doc, vec![point_entity(Point2::new(0.0, 0.0))]);
        let idx = SpatialIndex::build(&doc);

        let far = Aabb::new(Point2::new(1000.0, 1000.0), Point2::new(1001.0, 1001.0));
        assert!(idx.query(far).is_empty());
    }

    /// テスト専用: レイヤを追加して非表示にするコマンド。
    ///
    /// レイヤの変更は [`crate::command::EditCtx`] 経由でしか行えないため、
    /// 最小のコマンドとして定義する（Undo は使わないので no-op でよい）。
    #[derive(Debug)]
    struct AddHiddenLayer {
        name: &'static str,
    }
    impl crate::command::Command for AddHiddenLayer {
        fn execute(&mut self, ctx: &mut crate::command::EditCtx<'_>) -> crate::error::Result<()> {
            let id = ctx.add_layer(Layer::new(self.name, AciColor::WHITE));
            ctx.layer_mut(id)?.visible = false;
            Ok(())
        }
        fn undo(&mut self, _ctx: &mut crate::command::EditCtx<'_>) -> crate::error::Result<()> {
            Ok(())
        }
        fn name(&self) -> &'static str {
            "TEST_HIDDEN_LAYER"
        }
    }

    #[test]
    fn build_skips_invisible_layer_entities() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddHiddenLayer { name: "HIDDEN" }))
            .unwrap();
        let hidden = doc.layers().by_name("HIDDEN").expect("直前に作成したはず");

        let visible_entity = point_entity(Point2::new(0.0, 0.0));
        let hidden_entity = Entity::new(
            Geometry::Circle(Circle::new(Point2::new(0.0, 0.0), 1.0)),
            hidden,
        );
        add_all(&mut doc, vec![visible_entity, hidden_entity]);

        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 1, "非表示レイヤの要素は入らないこと");
    }

    #[test]
    fn all_entities_at_one_point_does_not_panic() {
        let mut doc = Document::new();
        let entities: Vec<_> = (0..50)
            .map(|_| point_entity(Point2::new(3.0, 3.0)))
            .collect();
        add_all(&mut doc, entities);

        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 50);

        let area = Aabb::new(Point2::new(2.0, 2.0), Point2::new(4.0, 4.0));
        let hit = idx.query(area);
        assert_eq!(hit.len(), 50, "全件がヒットするはず");
    }

    #[test]
    fn empty_bbox_entity_does_not_crash_and_never_matches() {
        let mut doc = Document::new();
        let empty_polyline = Entity::new(
            Geometry::Polyline(Polyline::new(vec![], false)),
            LayerId::ZERO,
        );
        let normal = point_entity(Point2::new(0.0, 0.0));
        add_all(&mut doc, vec![empty_polyline, normal]);

        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 2);

        let area = Aabb::new(Point2::new(-1000.0, -1000.0), Point2::new(1000.0, 1000.0));
        let hit = idx.query(area);
        // 空 bbox のエンティティはどんな範囲とも交差しないので 1 件だけヒットする。
        assert_eq!(hit.len(), 1);
    }

    #[test]
    fn large_coordinates_are_found() {
        let mut doc = Document::new();
        add_all(&mut doc, vec![point_entity(Point2::new(1e6, -1e6))]);
        let idx = SpatialIndex::build(&doc);

        let area = Aabb::new(
            Point2::new(1e6 - 10.0, -1e6 - 10.0),
            Point2::new(1e6 + 10.0, -1e6 + 10.0),
        );
        assert_eq!(idx.query(area).len(), 1);
    }

    #[test]
    fn query_boundary_touching_area_is_included() {
        let mut doc = Document::new();
        add_all(&mut doc, vec![point_entity(Point2::new(10.0, 10.0))]);
        let idx = SpatialIndex::build(&doc);

        // 要素の bbox は (9,9)-(11,11)。ちょうど角で接する範囲。
        let area = Aabb::new(Point2::new(11.0, 11.0), Point2::new(20.0, 20.0));
        assert_eq!(idx.query(area).len(), 1);
    }

    #[test]
    fn deep_split_still_finds_correct_entities() {
        // 分割閾値・最大深さを超える件数を密集させて分割を強制する。
        let mut doc = Document::new();
        let mut rng = Lcg::new(7);
        let entities: Vec<_> = (0..500)
            .map(|_| {
                point_entity(Point2::new(
                    rng.next_f64(-50.0, 50.0),
                    rng.next_f64(-50.0, 50.0),
                ))
            })
            .collect();
        add_all(&mut doc, entities);

        let idx = SpatialIndex::build(&doc);
        assert_eq!(idx.len(), 500);

        let area = Aabb::new(Point2::new(-5.0, -5.0), Point2::new(5.0, 5.0));
        let mut got = idx.query(area);
        got.sort();
        let mut expected = brute_force_query(&doc, area);
        expected.sort();

        // superset であること(過剰候補は許容するので contains で確認)。
        for id in &expected {
            assert!(got.contains(id));
        }
    }

    /// 作図線・とても長い線・遠くに離れた図形が混ざっても、ほかの図形を絞り込める（Issue #61）。
    /// 混ぜても、引くたびに調べる数が、全部の図形の 5% に収まること。
    #[test]
    fn one_endless_or_distant_shape_does_not_defeat_the_index() {
        const SIDE: u32 = 100;
        let grid = || {
            let at = |n: u32| Point2::new(f64::from(n % SIDE * 10), f64::from(n / SIDE * 10));
            (0..SIDE * SIDE).map(move |n| point_entity(at(n)))
        };
        let far = 1.0e9;
        let line = |a, b| Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO);
        let odd = [
            Vec::new(),
            vec![Entity::new(
                Geometry::Xline(Xline::horizontal(Point2::new(0.0, 505.0))),
                LayerId::ZERO,
            )],
            vec![line(Point2::new(-far, 0.0), Point2::new(far, 7.0))],
            vec![point_entity(Point2::new(far, far))],
            vec![
                point_entity(Point2::new(far, far)),
                point_entity(Point2::new(-far / 1000.0, 0.0)),
                line(Point2::ORIGIN, Point2::new(0.0, far / 10.0)),
            ],
        ];
        let looked = odd.map(|odd| {
            let mut doc = Document::new();
            add_all(&mut doc, odd.into_iter().chain(grid()).collect());
            let index = SpatialIndex::build(&doc);
            let mut looked = 0;
            for n in 0..50_u32 {
                let at = Point2::new(f64::from(n * 19 % 990), f64::from(n * 37 % 990));
                let area = Aabb::new(at, at + Vec2::new(8.0, 8.0));
                index.visit(area, &mut |items| looked += items.len());
                let mut found = index.query(area);
                found.sort_unstable();
                assert_eq!(found, brute_force_query(&doc, area));
            }
            looked
        });
        let every = 50 * (SIDE * SIDE) as usize;
        for looked in looked {
            assert!(looked < every / 20, "{looked} / {every}");
        }
    }

    /// 四分木の核心的な正しさ: どんな範囲・どんな配置でもブルートフォースの
    /// 結果を包含する（false negative が無い）こと。
    #[test]
    fn randomized_query_is_superset_of_brute_force() {
        let mut rng = Lcg::new(12345);
        let mut doc = Document::new();

        let mut entities = Vec::new();
        for i in 0..2000u32 {
            let x = rng.next_f64(-1000.0, 1000.0);
            let y = rng.next_f64(-1000.0, 1000.0);
            if i % 3 == 0 {
                entities.push(Entity::new(
                    Geometry::Line(Line::new(
                        Point2::new(x, y),
                        Point2::new(x + rng.next_f64(-20.0, 20.0), y + rng.next_f64(-20.0, 20.0)),
                    )),
                    LayerId::ZERO,
                ));
            } else {
                entities.push(point_entity(Point2::new(x, y)));
            }
        }
        add_all(&mut doc, entities);
        let idx = SpatialIndex::build(&doc);

        for _ in 0..30 {
            let cx = rng.next_f64(-1000.0, 1000.0);
            let cy = rng.next_f64(-1000.0, 1000.0);
            let half = rng.next_f64(1.0, 200.0);
            let area = Aabb::new(
                Point2::new(cx - half, cy - half),
                Point2::new(cx + half, cy + half),
            );

            let mut got = idx.query(area);
            got.sort();
            got.dedup();
            let mut expected = brute_force_query(&doc, area);
            expected.sort();

            for id in &expected {
                assert!(
                    got.contains(id),
                    "四分木が見落とした: {id:?}, area={area:?}"
                );
            }
        }
    }
}
