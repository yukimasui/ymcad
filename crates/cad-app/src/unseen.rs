//! 図形が見えないことを、理由と出し方つきで知らせる文（ADR-0077 の決定 5）。
//!
//! 非表示のレイヤの図形は、描かれないだけで図面にはある。操作の結果が見えない・見えていたものが
//! 消えた・開いたのに足りない、のときに黙っていると、失敗したように見える。文は全部ここで作る。

use std::collections::BTreeSet;

use cad_core::component::{self, ShapeCount};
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
        }
    }

    /// 適用した後の `doc` で、置いた部品が見えないか、部品を中身に置き換えて見えなくなったものがあれば、
    /// その案内。
    #[must_use]
    pub fn note(&self, doc: &Document) -> Option<String> {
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
            return lost_contents(&replaced, created.iter().map(|(_, entity)| *entity), doc);
        }
        match created[..] {
            [(id, _)] => hidden_part(doc, id, "を置きましたが"),
            _ => None,
        }
    }
}

/// 部品 `replaced` を中身 `contents` に置き換えて、見えなくなったものがあれば、その案内。
/// 前から隠れていたものは数えない。
fn lost_contents<'a>(
    replaced: &[&Entity],
    contents: impl Iterator<Item = &'a Entity>,
    doc: &Document,
) -> Option<String> {
    let (defs, layers) = (doc.definitions(), doc.layers());
    let before = component::count_shapes(replaced.iter().copied(), defs, layers);
    let after = component::count_shapes(contents, defs, layers);
    let lost = after.hidden.checked_sub(before.hidden).filter(|n| *n > 0)?;
    let newly: BTreeSet<_> = after.hidden_by.difference(&before.hidden_by).collect();
    let by = if newly.is_empty() {
        after.hidden_by.iter().collect()
    } else {
        newly
    };
    Some(format!(
        "中身の {lost} 個は、非表示のレイヤ{}にあるので見えません。{HOW_TO_SHOW}（Ctrl+Z で取り消し）",
        names(doc, by)
    ))
}

/// 図面の部品 `id` が全部隠れていれば、「「名前」`what_was_done`、見えません」という案内。
#[must_use]
pub fn hidden_part(doc: &Document, id: EntityId, what_was_done: &str) -> Option<String> {
    let entity = doc.entities().get(id)?;
    let (defs, layers) = (doc.definitions(), doc.layers());
    let Geometry::Instance(inst) = &entity.geom else {
        return None;
    };
    if !component::is_hidden(entity, defs, layers) {
        return None;
    }
    let part = &defs.get(inst.definition)?.name;
    let by = component::count_shapes([entity], defs, layers).hidden_by;
    let inner: Vec<_> = by.iter().filter(|id| **id != entity.layer).collect();
    let mut hiding = Vec::new();
    if inner.len() < by.len() {
        hiding.push(format!("置いたレイヤ{}", names(doc, [&entity.layer])));
    }
    if !inner.is_empty() {
        hiding.push(format!("中身のレイヤ{}", names(doc, inner)));
    }
    Some(format!(
        "「{part}」{what_was_done}、{}が非表示なので見えません。{HOW_TO_SHOW}（Ctrl+Z で取り消し）",
        hiding.join("と、")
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
    let count = |entity| component::count_shapes([entity], defs, layers);
    let (mut entire, mut all, mut inside) = (0, ShapeCount::default(), 0);
    for counted in entities.map(count) {
        all.total += counted.total;
        all.hidden += counted.hidden;
        if counted.hidden == counted.total {
            entire += usize::from(counted.total > 0);
        } else {
            inside += counted.hidden;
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
        if all.hidden * 2 >= all.total {
            notice.warn(&line);
        } else {
            notice.add(&line);
        }
    }
}

/// 「「壁」「家具」」。多ければ「ほか 2 枚」でまとめる。
fn names<'a>(doc: &Document, layers: impl IntoIterator<Item = &'a LayerId>) -> String {
    let layers = layers.into_iter().filter_map(|id| doc.layers().get(*id));
    let names: Vec<_> = layers.map(|layer| format!("「{}」", layer.name)).collect();
    let (named, rest) = names.split_at(names.len().min(NAMED_LAYERS));
    let mut text = named.concat();
    if !rest.is_empty() {
        text.push_str(&format!("ほか {} 枚", rest.len()));
    }
    text
}
