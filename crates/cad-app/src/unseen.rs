//! 図形が見えないことを、理由と出し方つきで知らせる文（ADR-0077 の決定 5）。
//!
//! 非表示のレイヤの図形は、描かれないだけで図面にはある。操作の結果が見えない・見えていたものが
//! 消えた・開いたのに足りない、のときに黙っていると、失敗したように見える。文は全部ここで作る。

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use cad_core::component::{
    self, DefinitionId, FrameLimit, Instance, Placement, ShapeCount, ShapeCounter,
};
use cad_core::geom::Point2;
use cad_core::{Document, Entity, EntityId, Geometry, LayerId};

use crate::notice::Notice;

const HOW_TO_SHOW: &str = "出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください";

/// 並べて言うレイヤの数。残りは枚数だけを言う。
const NAMED_LAYERS: usize = 3;

/// コマンドを図面に適用する前の控え。適用した後と比べて、見えなくなったものを見つける。
pub struct Before {
    /// いちばん新しい図形の番号。スロット番号は使い回されないので、これより後ろが、置かれた図形になる。
    newest: Option<u32>,
    /// 対象のうち、インスタンス。ほかの図形は、対象に選べたのなら見えている。
    instances: Vec<(EntityId, Entity)>,
    /// 部品を枠だけで見せる境目。
    limit: FrameLimit,
}

impl Before {
    /// `targets` を対象にするコマンドの、適用の前。
    pub fn new(doc: &Document, targets: impl IntoIterator<Item = EntityId>) -> Self {
        let instance = |id| {
            let entity = doc.entities().get(id)?;
            matches!(entity.geom, Geometry::Instance(_)).then(|| (id, entity.clone()))
        };
        Self {
            newest: doc.entities().ids().last().map(EntityId::index),
            instances: targets.into_iter().filter_map(instance).collect(),
            limit: doc.frame_limit(),
        }
    }

    /// 適用した後の `doc` で増えた図形。
    pub fn created(&self, doc: &Document) -> Vec<EntityId> {
        let ids = doc.entities().ids();
        ids.filter(|id| Some(id.index()) > self.newest).collect()
    }

    /// 適用した後の `doc` で、置いた部品か描いた図形が見えないか、部品を中身に置き換えて見えなくなった
    /// ものか、枠だけになった部品があれば、その案内。
    #[must_use]
    pub fn note(&self, doc: &Document) -> Option<String> {
        self.unseen(doc).or_else(|| self.newly_framed(doc))
    }

    /// 適用した後の `doc` で、枠だけになった部品の案内。軽い部品を置いただけで、前からある重い部品が枠に
    /// 変わることもある（ADR-0093）。取り消し・やり直しの後にも使う。
    pub fn newly_framed(&self, doc: &Document) -> Option<String> {
        let is_new = |id: EntityId| Some(id.index()) > self.newest;
        let limit = doc.frame_limit();
        let may_change = limit != self.limit;
        let (mut now, mut before) = (Framed::new(doc, &limit), Framed::new(doc, &self.limit));
        let framed = doc.entities().iter().filter(|(id, entity)| {
            (is_new(*id) || may_change) && now.has(entity) && (is_new(*id) || !before.has(entity))
        });
        let framed: Vec<_> = framed.map(|(_, entity)| entity).collect();
        name_frames(doc, &framed, &limit)
    }

    fn unseen(&self, doc: &Document) -> Option<String> {
        let entities = doc.entities();
        let created = entities
            .iter()
            .filter(|(id, _)| Some(id.index()) > self.newest);
        let created: Vec<_> = created.collect();
        let replaced = self
            .instances
            .iter()
            .filter(|(id, _)| !entities.contains(*id));
        let replaced: Vec<_> = replaced.map(|(_, entity)| entity).collect();
        if !replaced.is_empty() {
            let created: Vec<_> = created.into_iter().map(|(_, entity)| entity).collect();
            return lost_contents(&replaced, &created, doc);
        }
        match created[..] {
            [(id, part)] if matches!(part.geom, Geometry::Instance(_)) => {
                hidden_part(doc, id, "を置きましたが")
            }
            _ => hidden_drawing(created.iter().map(|(_, entity)| *entity), doc),
        }
    }
}

/// 描いた図形 `created` に、非表示のレイヤのものがあれば、その案内。非表示のレイヤは現在のレイヤに
/// できるので、描いても何も出ないことがある。
fn hidden_drawing<'a>(created: impl Iterator<Item = &'a Entity>, doc: &Document) -> Option<String> {
    let layers = doc.layers();
    let hidden = created
        .filter(|e| !matches!(e.geom, Geometry::Instance(_)) && !layers.is_entity_visible(e));
    let by: BTreeSet<_> = hidden.map(|entity| entity.layer).collect();
    if by.is_empty() {
        return None;
    }
    let is_current = by.iter().eq([&layers.current()]);
    Some(format!(
        "描いた図形は、非表示のレイヤ{}{}にあるので見えません。{HOW_TO_SHOW}（Ctrl+Z で取り消し）",
        names(doc, &by),
        if is_current {
            "（現在のレイヤ）"
        } else {
            ""
        }
    ))
}

/// 部品 `replaced` を中身に置き換えて、見えなくなったものがあれば、その案内。`created` は、同じ操作で
/// 図面に入った図形。
fn lost_contents(replaced: &[&Entity], created: &[&Entity], doc: &Document) -> Option<String> {
    if created.is_empty() {
        // 消しただけ。大きな部品の中身を開いてまで比べない。
        return None;
    }
    let (defs, layers) = (doc.definitions(), doc.layers());
    let mut lost = ShapeCount::default();
    let mut rest = created;
    for part in replaced {
        let Some(contents) = contents_among(part, rest, doc) else {
            // 消した・複写した、など。中身は外へ出ていない。
            continue;
        };
        let (contents, after) = rest[contents.start..].split_at(contents.len());
        let of_part = component::count_lost(part, contents.iter().copied(), defs, layers);
        lost.hidden += of_part.hidden;
        lost.hidden_by.extend(of_part.hidden_by);
        rest = after;
    }
    (lost.hidden > 0).then(|| {
        format!(
            "中身の {} 個は、非表示のレイヤ{}にあるので見えません。{HOW_TO_SHOW}（Ctrl+Z で取り消し）",
            lost.hidden,
            names(doc, &lost.hidden_by)
        )
    })
}

/// `created` のうち、部品 `part` の中身が並んでいる所。中身は、定義の順のまま続けて図面に入る。
///
/// 一緒に分解したポリラインの線が間に入ることがあるので、同じレイヤの図形が同じ順に続く所を探す。
/// 見え方を決めるのはレイヤだけなので、たまたま同じ並びの別の図形を指しても、結果は変わらない。
fn contents_among(part: &Entity, created: &[&Entity], doc: &Document) -> Option<Range<usize>> {
    let Geometry::Instance(inst) = &part.geom else {
        return None;
    };
    let defs = doc.definitions();
    let nested = |entity: &Entity| match &entity.geom {
        Geometry::Instance(inst) => Some(inst.definition),
        _ => None,
    };
    let find = |contents: &[Entity]| {
        let same = |(a, b): (&&Entity, &Entity)| a.layer == b.layer && nested(a) == nested(b);
        let len = contents.len();
        if len == 0 {
            // `windows` は、長さ 0 では panic する。
            return None;
        }
        let mut runs = created.windows(len);
        let start = runs.position(|run| run.iter().zip(contents).all(same))?;
        Some(start..start + len)
    };
    // 分解（EXPLODE）は入れ子の中まで開き、編集（EDITCOMP）は入れ子を配置のまま出す。中身が多すぎる部品は、
    // 分解できず、開いても枠しか返らない。
    let exploded = (!component::is_too_large(inst, defs))
        .then(|| find(&component::resolve_entities(inst, defs)))
        .flatten();
    exploded.or_else(|| find(&defs.get(inst.definition)?.entities))
}

/// 図面の部品 `id` が全部隠れているか、中に図形が無いか、多すぎて枠だけなら、「「名前」`what_was_done`、
/// 見えません」という案内。
#[must_use]
pub fn hidden_part(doc: &Document, id: EntityId, what_was_done: &str) -> Option<String> {
    let entity = doc.entities().get(id)?;
    if let Some(part) = empty_part(doc, entity) {
        return Some(format!(
            "「{part}」{what_was_done}、中に図形が無いので見えません（Ctrl+Z で取り消し）"
        ));
    }
    if let Some(why) = why_framed(doc, entity, &doc.frame_limit()) {
        let part = part_name(doc, entity)?;
        return Some(format!("「{part}」{what_was_done}、{why}で表示しています"));
    }
    let (part, why) = why_hidden(doc, entity, "置いたレイヤ")?;
    Some(format!(
        "「{part}」{what_was_done}、{why}。{HOW_TO_SHOW}（Ctrl+Z で取り消し）"
    ))
}

/// コンポーネント `def` を現在のレイヤに置いても、何も見えないなら、置く前に言う文。
#[must_use]
pub fn before_placing(doc: &Document, def: DefinitionId) -> Option<String> {
    let instance = Instance::new(def, Placement::at(Point2::ORIGIN));
    let entity = Entity::new(Geometry::Instance(instance), doc.layers().current());
    let placed = doc.entities().iter().map(|(_, e)| e);
    let with_it = placed.chain(std::iter::once(&entity));
    let limit = FrameLimit::of(with_it, doc.definitions(), doc.layers());
    if let Some(why) = why_framed(doc, &entity, &limit) {
        let part = part_name(doc, &entity)?;
        return Some(format!("「{part}」は、{why}で表示します"));
    }
    let (part, why) = why_hidden(doc, &entity, "現在のレイヤ")?;
    Some(format!("「{part}」は、置いても、{why}。{HOW_TO_SHOW}"))
}

/// コンポーネント `def` の中に図形が無いので、置くのを断る文。置いても見えず、クリックでも選べない。
#[must_use]
pub fn empty_refusal(doc: &Document, def: DefinitionId) -> Option<String> {
    let instance = Instance::new(def, Placement::at(Point2::ORIGIN));
    let entity = Entity::new(Geometry::Instance(instance), LayerId::ZERO);
    empty_part(doc, &entity).map(nothing_inside)
}

/// [`empty_refusal`] の文。
#[must_use]
pub fn nothing_inside(name: &str) -> String {
    format!("「{name}」は、中に図形が無いので、置いても見えません")
}

/// `ids` のうち、中に図形の無い部品を置いたものの数。
#[must_use]
pub fn count_empty(doc: &Document, ids: impl IntoIterator<Item = EntityId>) -> usize {
    let mut counter = ShapeCounter::new(doc.definitions(), doc.layers());
    let entities = ids.into_iter().filter_map(|id| doc.entities().get(id));
    let parts = entities.filter(|e| matches!(e.geom, Geometry::Instance(_)));
    parts.filter(|e| counter.count(e).total == 0).count()
}

/// `entity` が部品なら、その名前。
fn part_name<'d>(doc: &'d Document, entity: &Entity) -> Option<&'d str> {
    let Geometry::Instance(inst) = &entity.geom else {
        return None;
    };
    Some(&doc.definitions().get(inst.definition)?.name)
}

/// 部品 `entity` が、中身が多すぎて枠だけになるなら（ADR-0093）、「〜枠だけ」。`limit` は、枠にする境目。
fn why_framed(doc: &Document, entity: &Entity, limit: &FrameLimit) -> Option<String> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let is_framed = |limit: &FrameLimit| component::is_shown_as_frame(entity, defs, layers, limit);
    if !is_framed(limit) {
        return None;
    }
    if !is_framed(&FrameLimit::default()) {
        return Some("図面にある部品の中身が、合わせて多すぎるので、枠だけ".to_owned());
    }
    let shapes = component::count_shapes([entity], defs, layers).total;
    // 頂点の多い折れ線や長い文字は、図形 1 つでも重い。数だけを言うと、多く見えないことがある。
    let but = if shapes > component::MAX_CONTENTS {
        ""
    } else {
        "。頂点や文字の多いものは、多めに数えます"
    };
    let shapes = roughly(shapes);
    Some(format!("中身が多すぎるので（図形は{shapes}{but}）、枠だけ"))
}

/// 枠だけで見せる部品を見分ける。見えている配置なら、枠になるかは定義で決まるので、定義ごとに 1 回だけ数える。
struct Framed<'d> {
    doc: &'d Document,
    limit: &'d FrameLimit,
    known: BTreeMap<DefinitionId, bool>,
}

impl<'d> Framed<'d> {
    fn new(doc: &'d Document, limit: &'d FrameLimit) -> Self {
        Self {
            doc,
            limit,
            known: BTreeMap::new(),
        }
    }

    fn has(&mut self, entity: &Entity) -> bool {
        let Geometry::Instance(inst) = &entity.geom else {
            return false;
        };
        let (defs, layers) = (self.doc.definitions(), self.doc.layers());
        let is_framed = || component::is_shown_as_frame(entity, defs, layers, self.limit);
        layers.is_entity_visible(entity)
            && *self.known.entry(inst.definition).or_insert_with(is_framed)
    }
}

/// 枠だけの部品を指したとき・選んだときに言う文。対角線のある四角が何か、開いたときの案内を見逃しても分かるように。
///
/// カーソルの横に出すので、個数などの詳しいことは言わない（開いたときに言っている）。
#[must_use]
pub fn about_frame(doc: &Document, entity: &Entity, limit: &FrameLimit) -> Option<String> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let name = part_name(doc, entity)?;
    component::is_shown_as_frame(entity, defs, layers, limit)
        .then(|| format!("「{name}」は、中身が多いので枠だけで表示しています"))
}

/// 枠だけの部品 `framed` を、「「名前」など 3 個の部品は、〜枠だけで表示しています」と言う。無ければ `None`。
fn name_frames(doc: &Document, framed: &[&Entity], limit: &FrameLimit) -> Option<String> {
    let first = framed.first()?;
    let (why, name) = (why_framed(doc, first, limit)?, part_name(doc, first)?);
    let others = match framed.len() {
        1 => String::new(),
        n => format!("など {n} 個の部品"),
    };
    Some(format!("「{name}」{others}は、{why}で表示しています"))
}

/// 「約 120 万個」のように、桁の多い数を読みやすくしたもの。
fn roughly(count: usize) -> String {
    const MAN: usize = 10_000;
    const OKU: usize = MAN * MAN;
    match count {
        0..MAN => format!("{count} 個"),
        MAN..OKU => format!("約 {} 万個", count / MAN),
        _ if count / OKU < MAN => format!("約 {} 億個", count / OKU),
        _ => "1 兆個以上".to_owned(),
    }
}

/// 開いた図面に、中身が多すぎて枠だけになる部品があれば、案内に足す。
///
/// 描けていないのに黙っていると、読み込みに失敗したように見える。
pub fn explain_frames(notice: &mut Notice, doc: &Document) {
    let limit = doc.frame_limit();
    let mut frames = Framed::new(doc, &limit);
    let entities = doc.entities().iter().map(|(_, entity)| entity);
    let framed: Vec<_> = entities.filter(|entity| frames.has(entity)).collect();
    if let Some(note) = name_frames(doc, &framed, &limit) {
        notice.warn(&format!(
            "{note}。中身は無くなっていません（保存しても残ります。印刷は枠だけです）"
        ));
    }
}

/// `entity` が、中に図形の無い部品なら、その名前。
fn empty_part<'d>(doc: &'d Document, entity: &Entity) -> Option<&'d str> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let Geometry::Instance(inst) = &entity.geom else {
        return None;
    };
    let is_empty = component::count_shapes([entity], defs, layers).total == 0;
    let part = defs.get(inst.definition).filter(|_| is_empty)?;
    Some(&part.name)
}

/// 部品 `entity` が全部隠れていれば、名前と「〜が非表示なので見えません」。`its_layer` は、部品を置いた
/// レイヤの呼び方。
fn why_hidden<'d>(
    doc: &'d Document,
    entity: &Entity,
    its_layer: &str,
) -> Option<(&'d str, String)> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let Geometry::Instance(inst) = &entity.geom else {
        return None;
    };
    if !component::is_hidden(entity, defs, layers) {
        return None;
    }
    let by = component::count_shapes([entity], defs, layers).hidden_by;
    let inner: Vec<_> = by.iter().filter(|id| **id != entity.layer).collect();
    let mut hiding = Vec::new();
    if inner.len() < by.len() {
        hiding.push(format!("{its_layer}{}", names(doc, [&entity.layer])));
    }
    if !inner.is_empty() {
        hiding.push(format!("中身のレイヤ{}", names(doc, inner)));
    }
    let part = defs.get(inst.definition)?.name.as_str();
    Some((
        part,
        format!("{}が非表示なので見えません", hiding.join("と、")),
    ))
}

/// 開いた図面に、非表示のレイヤの図形があれば、足りないのではなく見えていないだけであることと、出し方を
/// 案内に足す。
///
/// 半分以上が見えない図面は、読み込みに失敗したように見えるので、見落とさないように警告の色で言う。
pub fn explain_opened(notice: &mut Notice, doc: &Document) {
    let (defs, layers) = (doc.definitions(), doc.layers());
    // 文字だけのブロックの配置のように、何も描かないものは数えない（`count_shapes` でも 0 個）。
    let entities = doc.entities().iter().map(|(_, entity)| entity);
    let mut counter = ShapeCounter::new(defs, layers);
    let count = |entity| counter.count(entity);
    let (mut entire, mut all, mut inside) = (0, ShapeCount::default(), 0);
    for counted in entities.map(count) {
        all.total = all.total.saturating_add(counted.total);
        all.hidden = all.hidden.saturating_add(counted.hidden);
        if counted.hidden == counted.total {
            entire += usize::from(counted.total > 0);
        } else {
            inside = counted.hidden.saturating_add(inside);
        }
    }
    let mut lines = Vec::new();
    if entire > 0 {
        lines.push(format!(
            "非表示のレイヤに図形が {entire} 個あります。{HOW_TO_SHOW}"
        ));
    }
    if inside > 0 {
        lines.push(if entire > 0 {
            format!("コンポーネントの中にも、非表示のレイヤの図形が {inside} 個あります")
        } else {
            format!(
                "コンポーネントの中に、非表示のレイヤの図形が {inside} 個あります。{HOW_TO_SHOW}"
            )
        });
    }
    for line in lines {
        if all.hidden >= all.total - all.hidden {
            notice.warn(&line);
        } else {
            notice.add(&line);
        }
    }
}

/// 「「壁」「家具」」。多ければ「ほか 2 枚」でまとめる。
pub fn names<'a>(doc: &Document, layers: impl IntoIterator<Item = &'a LayerId>) -> String {
    let layers = layers.into_iter().filter_map(|id| doc.layers().get(*id));
    let names: Vec<_> = layers.map(|layer| format!("「{}」", layer.name)).collect();
    let (named, rest) = names.split_at(names.len().min(NAMED_LAYERS));
    let mut text = named.concat();
    if !rest.is_empty() {
        text.push_str(&format!("ほか {} 枚", rest.len()));
    }
    text
}
