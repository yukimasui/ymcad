//! 選んだ図形の値を履歴に出す（LIST。Issue #126）。図面は変えない。

use cad_core::component::DefinitionTable;
use cad_core::expr::Value;
use cad_core::layer::ColorSpec;
use cad_core::{Document, Entity, Geometry};

use super::area::area_text;
use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::properties::{self, fmt_short, fmt_trimmed, Kind};
use crate::properties_text;
use crate::selection_totals::Totals;

/// 1 つずつ値を出す図形の数。これより多ければ、種類ごとの数と合計だけにする（履歴が埋まる）。
const MOST_ONE_BY_ONE: usize = 5;
/// 文字の中身を出す長さ。
const MOST_CONTENT_CHARS: usize = 40;

/// LIST。
#[derive(Debug, Default, Clone)]
pub struct ListTool;

impl Tool for ListTool {
    fn name(&self) -> &'static str {
        "LIST"
    }

    fn prompt(&self) -> String {
        "値を見る図形を選択 [前回の選択(P)/最後の図形(L)] (Enter で確定):".to_owned()
    }

    fn selection_prompt(&self) -> Option<String> {
        Some(self.prompt())
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, _input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        let entities = ctx.doc.entities();
        let shapes: Vec<&Entity> = ctx
            .selection
            .iter()
            .filter_map(|id| entities.get(id))
            .collect();
        let text = if shapes.len() <= MOST_ONE_BY_ONE {
            let each = shapes.iter().map(|e| one(ctx.doc, e));
            each.collect::<Vec<_>>().join("\n")
        } else {
            summary(&shapes)
        };
        StepOutcome::AnswerAndFinish(text)
    }
}

/// 図形 1 つ。1 行目に種類・レイヤ・色・線種、2 行目に値、コンポーネントの配置なら 3 行目にパラメータ。
fn one(doc: &Document, entity: &Entity) -> String {
    let layers = doc.layers();
    let layer = layers.get(entity.layer).map_or("?", |l| l.name.as_str());
    let color = layers.resolve_color(entity).0;
    let whose = match entity.color {
        ColorSpec::ByLayer => "（レイヤの色）",
        ColorSpec::Aci(_) => "",
    };
    let linetype = layers.resolve_linetype(entity).label();
    let group = entity.group.and_then(|id| doc.groups().get(id));
    let group = group.map_or(String::new(), |g| format!("・グループ「{}」", g.name));
    let kind = properties::kind_of(&entity.geom).label();
    let values = values(entity, doc.definitions());
    let parameters = parameters(entity, doc.definitions())
        .map_or(String::new(), |p| format!("\n  パラメータ: {p}"));
    format!(
        "{kind}: レイヤ「{layer}」・色 {color} 番{whose}・線種 {linetype}{group}\n  {values}{parameters}"
    )
}

/// コンポーネントの配置の、パラメータの今の値。パラメータが無ければ `None`。
fn parameters(entity: &Entity, defs: &DefinitionTable) -> Option<String> {
    let Geometry::Instance(instance) = &entity.geom else {
        return None;
    };
    let definition = defs.get(instance.definition)?;
    let env = definition.param_env(&instance.overrides);
    let each = definition.params.iter().map(|p| {
        let value = match env.get(&p.name) {
            Some(Value::Number(n)) => fmt_short(*n),
            Some(Value::Choice(choice)) => choice.clone(),
            Some(value @ Value::Bool(_)) => value.to_string(),
            None => "（値を決められません）".to_owned(),
        };
        format!("{} {value}", p.name)
    });
    Some(each.collect::<Vec<_>>().join("  ")).filter(|text| !text.is_empty())
}

/// プロパティパネルの値を 1 行に並べる。X と Y は、そのまま打てる `x,y` の形にまとめる。
///
/// 見た目の設定（文字の揃え、寸法の矢印と値の書き方）は出さない。
fn values(entity: &Entity, defs: &DefinitionTable) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(content) = properties_text::content(&entity.geom).filter(|c| !c.is_empty()) {
        let line = content.replace('\n', " ");
        parts.push(format!(
            "中身「{}」",
            crate::app::ellipsize(&line, MOST_CONTENT_CHARS)
        ));
    }
    let items = properties::items_with(&entity.geom, defs, fmt_trimmed);
    let mut items = items.into_iter().peekable();
    while let Some(item) = items.next() {
        let point = item.label.strip_suffix(" X");
        let y = point
            .and_then(|name| items.next_if(|next| next.label.strip_suffix(" Y") == Some(name)));
        parts.push(match (point, y) {
            (Some(name), Some(y)) => format!("{name} {},{}", item.value, y.value),
            // 「尺度 1:100」。
            _ if item.label.ends_with(':') => format!("{}{}", item.label, item.value),
            _ => format!("{} {}", item.label, item.value),
        });
    }
    parts.join("  ")
}

/// 種類ごとの数と合計。
fn summary(shapes: &[&Entity]) -> String {
    let mut kinds = std::collections::BTreeMap::<Kind, (usize, Totals)>::new();
    let mut all = Totals::default();
    for entity in shapes {
        let (count, totals) = kinds.entry(properties::kind_of(&entity.geom)).or_default();
        *count += 1;
        totals.add(&entity.geom);
        all.add(&entity.geom);
    }
    let mut lines = vec![format!("図形 {} 個{}", shapes.len(), totals_text(&all))];
    // 1 種類だけなら、合計は 1 行目と同じ。
    let only_one = kinds.len() == 1;
    lines.extend(kinds.iter().map(|(kind, (count, totals))| {
        let totals = if only_one {
            String::new()
        } else {
            totals_text(totals)
        };
        format!("  {} {count} 個{totals}", kind.label())
    }));
    lines.push(format!(
        "（{MOST_ONE_BY_ONE} 個までなら、1 つずつの値が出ます）"
    ));
    lines.join("\n")
}

fn totals_text(totals: &Totals) -> String {
    let length = totals
        .length()
        .map(|l| format!("  長さの合計 {}", fmt_short(l)));
    let area = totals.area().map(|area| match area {
        Ok(area) => format!("  面積の合計 {}", area_text(area)),
        Err(_) => format!("  面積 計算できない図形が {} 個", totals.unmeasured),
    });
    [length, area].into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 計算できない図形があれば、合計の代わりにその数を言う。
    #[test]
    fn unmeasured_shapes_are_told_instead_of_a_partial_total() {
        let mut totals = Totals {
            closed: 2,
            area: 300.0,
            ..Totals::default()
        };
        assert_eq!(totals_text(&totals), "  面積の合計 300");
        totals.unmeasured = 1;
        assert_eq!(totals_text(&totals), "  面積 計算できない図形が 1 個");
    }
}
