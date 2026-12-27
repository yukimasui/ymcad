//! ほかの図面（またはクリップボード）の図形を、それに要るものごと写す（ADR-0064）。
//!
//! 図形は、レイヤ・グループ・コンポーネント定義を ID で指している。ID は図面ごとに違うので、図形だけを
//! 写しても意味が通らない。要るものを一緒に写し、**名前**で突き合わせて貼り先の ID に付け替える。
//!
//! | 要るもの | 貼り先に同じ名前があるとき | 無いとき |
//! |---|---|---|
//! | レイヤ | 貼り先のレイヤを使う（色・線種も貼り先のもの） | 写す |
//! | コンポーネント定義 | 中身も同じなら、それを使う。違えば別の名前で写す | 写す |
//! | グループ | — （いつも新しい名前で作る。別のまとまりなので） | — |
//!
//! 図面の設定（これから置く寸法の見た目・現在レイヤ）は写さない。

use std::collections::{BTreeMap, BTreeSet};

use super::{Command, Created, EditCtx, SetLayerProperties};
use crate::component::{would_create_cycle, Definition, DefinitionId, DefinitionTable, ParamDecl};
use crate::document::Document;
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::expr::{Expr, ParamType, Value};
use crate::geom::{HatchFill, Vec2};
use crate::group::{Group, GroupId};
use crate::layer::{Layer, LayerId, LayerTable};

/// `ids` の図形と、それに要るレイヤ・グループ・定義だけの図面を作る。
///
/// 履歴も保存先も無い。レイヤ `"0"` はいつもある。
///
/// # Errors
///
/// 図形が無い、参照先が壊れている場合。
pub fn extract(doc: &Document, ids: &[EntityId]) -> Result<Document> {
    let mut out = Document::new();
    let paste = PasteEntities::new("COPYCLIP", doc, ids, Vec2::ZERO)?;
    out.apply(Box::new(paste))?;
    // はじめからあるので、写しても元の色にはならない。貼り先と色を比べるのに要る（`layer_changes`）。
    if let Some(zero) = doc.layers().get(LayerId::ZERO) {
        let set = SetLayerProperties::new(LayerId::ZERO);
        let set = set.color(zero.color).linetype(zero.linetype);
        out.apply(Box::new(set))?;
    }
    out.clear_history();
    out.mark_saved(None);
    Ok(out)
}

/// コンポーネントを中身まで展開したときの重さ。図形・配置・頂点・文字・束縛の式の項・選択肢を、1 つずつ
/// 数える。`limit` を超えたら数えるのをやめて `None`。
///
/// 図形の数だけでは足りない。頂点の多いポリラインや、束縛の多い定義を並べると、数百 KB のファイルでも、展開に何 GB も
/// 何十秒もかかる。入れ子は 1 段ごとに掛け算で増えるので、展開せずに、定義ごとの重さを内側から足していく。
/// 中身が空の定義も、並べた数だけたどることになるので数える。
#[must_use]
pub fn expanded_weight(doc: &Document, limit: usize) -> Option<usize> {
    let entities = || doc.entities().iter().map(|(_, e)| e);
    weigh(entities, doc.definitions(), limit)
}

/// `ids` の図形だけの、[`expanded_weight`]。
#[must_use]
pub fn weight_of(doc: &Document, ids: &[EntityId], limit: usize) -> Option<usize> {
    let entities = || ids.iter().filter_map(|id| doc.entities().get(*id));
    weigh(entities, doc.definitions(), limit)
}

fn weigh<'a, I: Iterator<Item = &'a Entity>>(
    entities: impl Fn() -> I,
    defs: &DefinitionTable,
    limit: usize,
) -> Option<usize> {
    let mut weights: BTreeMap<DefinitionId, usize> = BTreeMap::new();
    for id in needed_definitions(entities(), defs) {
        let Some(def) = defs.get(id) else { continue };
        let own = evaluation_weight(def);
        let weight = weight_with(own, &def.entities, &weights, limit);
        // 重くても、配置が無ければ展開しない。使うところで `limit` を超える。
        weights.insert(id, weight.unwrap_or(usize::MAX));
    }
    weight_with(0, entities(), &weights, limit)
}

/// `start` に、定義ごとの重さ `weights` で `entities` を展開したときの重さを足す。`limit` を超えたら `None`。
fn weight_with<'a>(
    start: usize,
    entities: impl IntoIterator<Item = &'a Entity>,
    weights: &BTreeMap<DefinitionId, usize>,
    limit: usize,
) -> Option<usize> {
    let within = |sum: usize| (sum <= limit).then_some(sum);
    entities.into_iter().try_fold(within(start)?, |sum, e| {
        let more = match &e.geom {
            Geometry::Polyline(polyline) => polyline.vertices.len(),
            Geometry::Text(text) => text.content.chars().count(),
            Geometry::Dimension(d) => d.text.as_ref().map_or(0, |t| t.chars().count()),
            Geometry::Hatch(h) => {
                let corners: usize = h.loops.iter().map(|l| l.vertices.len()).sum();
                let dashes: usize = match &h.fill {
                    HatchFill::Solid => 0,
                    HatchFill::Lines(lines) => lines.iter().map(|l| 1 + l.dashes.len()).sum(),
                };
                corners + dashes
            }
            Geometry::Instance(i) => {
                let values = i
                    .overrides
                    .iter()
                    .map(|(k, v)| name_weight(k) + value_weight(v));
                let contents = weights.get(&i.definition).copied().unwrap_or(0);
                contents.saturating_add(values.sum())
            }
            Geometry::Line(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Xline(_) => 0,
        };
        within(sum.saturating_add(more).saturating_add(1))
    })
}

/// 配置 1 つごとに、`def` の式を求める重さ。束縛が無ければ、式は求めない。
fn evaluation_weight(def: &Definition) -> usize {
    if def.bindings.is_empty() {
        return 0;
    }
    let bindings = def.bindings.iter().map(|b| expr_weight(&b.expr));
    let params = def.params.iter();
    let params = params.map(|p| name_weight(&p.name) + choices_weight(p) + expr_weight(&p.default));
    // 既定値は、参照先が決まるまで後回しにして見直すので、並びしだいで数の 2 乗だけ見る。見るだけなら軽い。
    let passes = def.params.len().saturating_mul(def.params.len()) / 16;
    bindings.chain(params).fold(passes, usize::saturating_add)
}

/// 値が選択肢にあるかは、配置ごとに先頭から探すので、選択肢の数だけ重い。
fn choices_weight(param: &ParamDecl) -> usize {
    match &param.ty {
        ParamType::Choice(options) => options.len(),
        ParamType::Number | ParamType::Bool => 0,
    }
}

/// 式の項の数。段数は [`Document`] に入る前に限られているので、再帰でたどる。
fn expr_weight(expr: &Expr) -> usize {
    let inner = match expr {
        Expr::Literal(value) => return value_weight(value),
        Expr::Var(name) => return name_weight(name),
        Expr::Unary(_, a) | Expr::Call1(_, a) => expr_weight(a),
        Expr::Binary(_, a, b) | Expr::Call2(_, a, b) => expr_weight(a) + expr_weight(b),
        Expr::If {
            cond,
            then,
            otherwise,
        } => expr_weight(cond) + expr_weight(then) + expr_weight(otherwise),
    };
    inner + 1
}

fn value_weight(value: &Value) -> usize {
    match value {
        Value::Choice(name) => name_weight(name),
        Value::Number(_) | Value::Bool(_) => 1,
    }
}

/// 式を求めるたびに写す名前。ふつうの長さなら 1。
fn name_weight(name: &str) -> usize {
    1 + name.len() / 64
}

/// 別の図面の図形を写す。
#[derive(Debug)]
pub struct PasteEntities {
    name: &'static str,
    /// 写す図形。レイヤ・グループ・定義は、写し元の ID のまま。
    entities: Vec<Entity>,
    layers: Vec<(LayerId, Layer)>,
    /// 内側から外側の順。
    definitions: Vec<(DefinitionId, Definition)>,
    groups: BTreeSet<GroupId>,
    /// 編集中の定義。これを含むものは写せない。
    inside: Option<DefinitionId>,

    new_layers: Created<Layer>,
    new_definitions: Created<Definition>,
    new_groups: Created<Group>,
    new_entities: Created<Entity>,
}

/// 定義 1 つの行き先。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// 貼り先にある、中身も同じもの。
    Existing(DefinitionId),
    /// この名前で新しく作る。
    New(String),
}

impl PasteEntities {
    /// `source` の図形 `ids` を `delta` だけずらして写す。重なりの順は、写し元のまま。
    ///
    /// # Errors
    ///
    /// 図形が無い場合 [`CadError::EntityNotFound`]。図形やコンポーネントの中身のレイヤ・定義が
    /// 写し元に無い場合も断る。
    pub fn new(
        name: &'static str,
        source: &Document,
        ids: &[EntityId],
        delta: Vec2,
    ) -> Result<Self> {
        let ids: BTreeSet<EntityId> = ids.iter().copied().collect();
        if ids.is_empty() {
            return Err(CadError::EntityNotFound);
        }
        let mut entities = Vec::with_capacity(ids.len());
        for id in ids {
            let entity = source.entities().get(id).ok_or(CadError::EntityNotFound)?;
            entities.push(entity.translated(delta));
        }

        let defs = source.definitions();
        let definitions = needed_definitions(entities.iter(), defs)
            .into_iter()
            .map(|id| {
                Ok((
                    id,
                    defs.get(id).ok_or(CadError::DefinitionNotFound)?.clone(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;

        let inner = definitions.iter().flat_map(|(_, d)| &d.entities);
        let layers: BTreeSet<LayerId> = entities.iter().chain(inner).map(|e| e.layer).collect();
        let layers = layers
            .into_iter()
            .map(|id| {
                let layer = source.layers().get(id).ok_or(CadError::LayerNotFound)?;
                Ok((id, layer.clone()))
            })
            .collect::<Result<Vec<_>>>()?;

        // まとまりの 1 つだけを選んで写したときは、1 つだけのグループを作らない。
        let mut members: BTreeMap<GroupId, usize> = BTreeMap::new();
        for group in entities.iter().filter_map(|e| e.group) {
            *members.entry(group).or_default() += 1;
        }
        members.retain(|_, n| *n >= 2);
        let groups: BTreeSet<GroupId> = members.into_keys().collect();
        for e in &mut entities {
            e.group = e.group.filter(|g| groups.contains(g));
        }

        Ok(Self {
            name,
            entities,
            layers,
            definitions,
            groups,
            inside: None,
            new_layers: Created::new(),
            new_definitions: Created::new(),
            new_groups: Created::new(),
            new_entities: Created::new(),
        })
    }

    /// 定義 `editing` の編集中に写す。`editing` を含むコンポーネントがあれば断る（書き戻すと、自分を
    /// 含む定義になる）。
    #[must_use]
    pub fn inside(mut self, editing: Option<DefinitionId>) -> Self {
        self.inside = editing;
        self
    }

    /// 写した図形の ID。適用の前と、取り消した後は空。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        self.new_entities.ids()
    }

    /// `doc` へ写すと名前が変わるコンポーネントを `(元の名前, 新しい名前)` で返す。図面は変えない。
    ///
    /// # Errors
    ///
    /// 写せない場合（[`Self::inside`]）。
    pub fn renames(&self, doc: &Document) -> Result<Vec<(String, String)>> {
        let places = self.places(doc.definitions(), doc.layers())?;
        let renamed = self.definitions.iter().filter_map(|(id, def)| {
            let Some(Place::New(name)) = places.get(id) else {
                return None;
            };
            (*name != def.name).then(|| (def.name.clone(), name.clone()))
        });
        Ok(renamed.collect())
    }

    /// 同じ名前で色か線種の違うレイヤが `doc` にあるものを、`(写すレイヤ, doc のレイヤ)` で返す。写した図形は
    /// `doc` のほうの見た目になる。
    #[must_use]
    pub fn layer_changes<'a>(&'a self, doc: &'a Document) -> Vec<(&'a Layer, &'a Layer)> {
        let layers = doc.layers();
        let pairs = self.layers.iter().filter_map(|(_, ours)| {
            let theirs = layers.by_name(&ours.name).and_then(|id| layers.get(id));
            theirs.map(|theirs| (ours, theirs))
        });
        pairs
            .filter(|(a, b)| (a.color, a.linetype) != (b.color, b.linetype))
            .collect()
    }

    /// 定義ごとの行き先。
    fn places(
        &self,
        target: &DefinitionTable,
        layers: &LayerTable,
    ) -> Result<BTreeMap<DefinitionId, Place>> {
        let layer_names: BTreeMap<LayerId, &str> = self
            .layers
            .iter()
            .map(|(id, layer)| (*id, layer.name.as_str()))
            .collect();
        // 写すものの元の名前。付け替える名前には使わない（写すものどうしで重なる）。
        let taken: BTreeSet<&str> = self
            .definitions
            .iter()
            .map(|(_, d)| d.name.as_str())
            .collect();
        let mut made: BTreeSet<String> = BTreeSet::new();
        let mut places = BTreeMap::new();
        for (id, def) in &self.definitions {
            let same = |other: DefinitionId| {
                let is_same_layer = |ours, theirs| {
                    let theirs = layers.get(theirs).map(|l| l.name.as_str());
                    theirs.is_some() && layer_names.get(&ours).copied() == theirs
                };
                target
                    .get(other)
                    .is_some_and(|other| is_same(def, other, &places, is_same_layer))
            };
            // 前に別の名前で写したことがあれば、それを使う（貼るたびに増やさない）。
            let mut name = def.name.clone();
            let mut n = 1u32;
            let place = loop {
                match target.by_name(&name) {
                    Some(other) if same(other) => break Place::Existing(other),
                    None if n == 1 || !(taken.contains(name.as_str()) || made.contains(&name)) => {
                        break Place::New(name);
                    }
                    _ => {
                        n += 1;
                        name = format!("{}_{n}", def.name);
                    }
                }
            };
            match &place {
                Place::New(name) => {
                    made.insert(name.clone());
                }
                // 写す図形は、どの定義も（直接・間接に）使っている。
                Place::Existing(existing) => {
                    if let Some(editing) = self.inside {
                        if would_create_cycle(editing, *existing, target) {
                            let name = |id| target.get(id).map(|d| d.name.clone());
                            return Err(CadError::DefinitionCycle {
                                outer: name(editing).unwrap_or_default(),
                                inner: name(*existing).unwrap_or_default(),
                            });
                        }
                    }
                }
            }
            places.insert(*id, place);
        }
        Ok(places)
    }

    /// 順に足す。途中で失敗したら、呼び出し側が巻き戻す。
    fn add(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let places = self.places(ctx.definitions(), ctx.layers())?;

        let mut ids = Ids::default();
        for (from, layer) in &self.layers {
            let to = match ctx.layers().by_name(&layer.name) {
                Some(id) => id,
                None => self.new_layers.add(ctx, layer.clone())?,
            };
            ids.layers.insert(*from, to);
        }
        // 1 つごとに `next_default_name` を呼ぶと、毎回 1 から数え直す。
        let mut n = 0u32;
        for from in &self.groups {
            let name = loop {
                n += 1;
                let name = format!("グループ{n}");
                if ctx.groups().by_name(&name).is_none() {
                    break name;
                }
            };
            let to = self.new_groups.add(ctx, Group::new(name))?;
            ids.groups.insert(*from, to);
        }
        for (from, def) in &self.definitions {
            let to = match &places[from] {
                Place::Existing(id) => *id,
                Place::New(name) => {
                    let mut def = def.clone();
                    def.name.clone_from(name);
                    for e in &mut def.entities {
                        ids.apply(e)?;
                    }
                    self.new_definitions.add(ctx, def)?
                }
            };
            ids.definitions.insert(*from, to);
        }
        for entity in &self.entities {
            let mut entity = entity.clone();
            ids.apply(&mut entity)?;
            self.new_entities.add(ctx, entity)?;
        }
        Ok(())
    }

    fn remove(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.new_entities.remove_all(ctx)?;
        // 外側の定義から。作ったのと逆の順に取り除く。
        self.new_definitions.remove_all(ctx)?;
        self.new_groups.remove_all(ctx)?;
        self.new_layers.remove_all(ctx)
    }
}

impl Command for PasteEntities {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.add(ctx).inspect_err(|_| {
            let _ = self.remove(ctx);
        })
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.remove(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// 写し元の ID → 貼り先の ID。
#[derive(Default)]
struct Ids {
    layers: BTreeMap<LayerId, LayerId>,
    groups: BTreeMap<GroupId, GroupId>,
    definitions: BTreeMap<DefinitionId, DefinitionId>,
}

impl Ids {
    fn apply(&self, entity: &mut Entity) -> Result<()> {
        entity.layer = *self
            .layers
            .get(&entity.layer)
            .ok_or(CadError::LayerNotFound)?;
        entity.group = entity.group.and_then(|g| self.groups.get(&g).copied());
        if let Geometry::Instance(i) = &mut entity.geom {
            i.definition = *self
                .definitions
                .get(&i.definition)
                .ok_or(CadError::DefinitionNotFound)?;
        }
        Ok(())
    }
}

/// `entities` が使う定義。入れ子の中のものも入れて、**内側から外側の順**に並べる。
///
/// 再帰ではなく手元の列で辿る。入れ子の深いファイルでもスタックを溢れさせない。循環は無い前提だが、
/// あっても終わる。
fn needed_definitions<'a>(
    entities: impl Iterator<Item = &'a Entity>,
    defs: &DefinitionTable,
) -> Vec<DefinitionId> {
    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    // (定義, 中身をもう積んだか)
    let mut stack: Vec<(DefinitionId, bool)> = entities
        .filter_map(definition_of)
        .map(|id| (id, false))
        .collect();
    stack.reverse();
    while let Some((id, is_open)) = stack.pop() {
        if is_open {
            order.push(id);
            continue;
        }
        if !seen.insert(id) {
            continue;
        }
        stack.push((id, true));
        let contents = defs.get(id).map_or(&[][..], |d| &d.entities);
        stack.extend(
            contents
                .iter()
                .rev()
                .filter_map(definition_of)
                .map(|id| (id, false)),
        );
    }
    order
}

/// 図形がインスタンスなら、参照している定義。
fn definition_of(entity: &Entity) -> Option<DefinitionId> {
    match &entity.geom {
        Geometry::Instance(i) => Some(i.definition),
        _ => None,
    }
}

/// 写す定義 `ours` と、貼り先の定義 `theirs` の中身が同じか。名前は見ない。
///
/// 中の配置は、`places` でその定義と突き合わせ済みのものどうしなら同じとみなす。レイヤは名前で比べる。
fn is_same(
    ours: &Definition,
    theirs: &Definition,
    places: &BTreeMap<DefinitionId, Place>,
    is_same_layer: impl Fn(LayerId, LayerId) -> bool,
) -> bool {
    let is_same_geom = |a: &Geometry, b: &Geometry| match (a, b) {
        (Geometry::Instance(a), Geometry::Instance(b)) => {
            places.get(&a.definition) == Some(&Place::Existing(b.definition))
                && a.placement == b.placement
                && a.overrides == b.overrides
        }
        _ => a == b,
    };
    ours.origin == theirs.origin
        && ours.params == theirs.params
        && ours.bindings == theirs.bindings
        && ours.entities.len() == theirs.entities.len()
        && ours.entities.iter().zip(&theirs.entities).all(|(a, b)| {
            is_same_layer(a.layer, b.layer) && a.color == b.color && is_same_geom(&a.geom, &b.geom)
        })
}

#[cfg(test)]
mod tests;
