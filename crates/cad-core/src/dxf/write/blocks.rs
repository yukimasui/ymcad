//! コンポーネントを、DXF の `BLOCK` に直す。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::{dimension, text};
use crate::component::{Definition, DefinitionId, DefinitionTable, Instance};
use crate::document::Document;
use crate::dxf::encoding::cp932_len;
use crate::dxf::sanitize_layer_name;
use crate::entity::{Entity, Geometry};
use crate::expr::{eval, Value};
use crate::geom::tolerance::eq_len;

/// パラメータの個別上書き（[`Instance::overrides`]）。
type Overrides = BTreeMap<String, Value>;

/// 束縛の式を計算した値の並び（計算できないものは `None`）。同じ定義でこれが同じなら、同じ形になる。
type Shape = Vec<Option<u64>>;

/// 書き出す `BLOCK` 1 つ。
pub(super) struct Block<'a> {
    pub definition: &'a Definition,
    /// 値を当てはめた中身。
    pub entities: Cow<'a, [Entity]>,
    /// 名前の元。`扉` か、値を変えた形なら `扉_幅300`。重なりはまだ見ていない。
    pub name: String,
    /// 値か倍率を変えた形か。
    pub is_variant: bool,
    /// このブロックが置かれる倍率。寸法の入っているものだけ、倍率ごとに分ける（ほかは 1）。
    pub scale: f64,
}

/// 書き出す `BLOCK` の全部（ADR-0076）。
///
/// R12 の `INSERT` はパラメータを持てない。そこで、`BLOCK` の中身は**値を当てはめた形**にして、値を変えて
/// 置いたものには、その形の `BLOCK` を別に作る。同じ形になる置き方は、1 つの `BLOCK` を指す。
pub(super) struct Blocks<'a> {
    definitions: &'a DefinitionTable,
    /// ファイルに書く順。定義の順で、値を変えた形は元の形のすぐ後ろ。
    blocks: Vec<Block<'a>>,
    /// 定義の元の形が何番目か。
    base: HashMap<DefinitionId, usize>,
    /// 値を変えた形が、元の形のいくつ後ろか。元と同じ形なら 0。
    offsets: HashMap<(DefinitionId, Shape), usize>,
    /// 中（入れ子の中も）に寸法のある定義。
    measured: HashSet<DefinitionId>,
    /// 倍率つきで置かれる、寸法のある形が何番目か。
    scaled: HashMap<(DefinitionId, Shape, u64), usize>,
}

impl<'a> Blocks<'a> {
    pub fn new(doc: &'a Document) -> Self {
        let definitions = doc.definitions();
        // 定義の中のインスタンスの上書きは式ではなく値なので、図面の図形と全部の定義の中身を
        // 1 回ずつ見れば、使われている形は出尽くす。
        let placed = doc.entities().iter().map(|(_, entity)| entity);
        let nested = definitions.iter().flat_map(|(_, def)| &def.entities);
        let mut placed_with: HashMap<DefinitionId, Vec<&Overrides>> = HashMap::new();
        for entity in placed.chain(nested) {
            if let Geometry::Instance(Instance {
                definition,
                overrides,
                ..
            }) = &entity.geom
            {
                if !overrides.is_empty() {
                    placed_with.entry(*definition).or_default().push(overrides);
                }
            }
        }

        let mut out = Self {
            definitions,
            blocks: Vec::new(),
            base: HashMap::new(),
            offsets: HashMap::new(),
            measured: text::definitions_with(definitions, dimension::is_dimension),
            scaled: HashMap::new(),
        };
        for (id, def) in definitions.iter() {
            let first = out.blocks.len();
            out.base.insert(id, first);
            let unchanged = Overrides::new();
            let variants = placed_with.remove(&id).unwrap_or_default();
            for overrides in std::iter::once(&unchanged).chain(variants) {
                let offset = out.blocks.len() - first;
                let key = (id, shape(def, overrides));
                if out.offsets.contains_key(&key) {
                    continue;
                }
                out.offsets.insert(key, offset);
                out.blocks.push(Block {
                    definition: def,
                    entities: contents(def, overrides),
                    name: name_with_values(def, overrides),
                    is_variant: offset > 0,
                    scale: 1.0,
                });
            }
        }
        if !out.measured.is_empty() {
            out.add_scaled(doc);
        }
        out
    }

    /// 寸法のあるコンポーネントを倍率つきで置いたものに、その倍率のブロックを足す。
    ///
    /// 画面（[`crate::component::place`]）では、値は置いた大きさになり、文字の大きさは変わらない。`INSERT` の
    /// 倍率は絵をそのまま引き伸ばすので、数字が合わず、文字も大きくなる。そこで、引き伸ばすと画面と同じに
    /// なる見た目にしておく。
    fn add_scaled(&mut self, doc: &Document) {
        let mut left = Vec::new();
        let mut add = |entity: &Entity, outer: f64| {
            if let Geometry::Instance(i) = &entity.geom {
                left.push((i.clone(), outer));
            }
        };
        doc.entities().iter().for_each(|(_, e)| add(e, 1.0));
        let inside = self.blocks.iter().flat_map(|b| b.entities.iter());
        inside.for_each(|e| add(e, 1.0));

        while let Some((instance, outer)) = left.pop() {
            let id = instance.definition;
            let (Some(scale), Some(def)) =
                (self.scale_of(&instance, outer), self.definitions.get(id))
            else {
                continue;
            };
            let key = (id, shape(def, &instance.overrides), scale.to_bits());
            if self.scaled.contains_key(&key) {
                continue;
            }
            let mut entities = contents(def, &instance.overrides).into_owned();
            for entity in &mut entities {
                match &mut entity.geom {
                    Geometry::Dimension(d) => {
                        d.style.measure_factor *= scale;
                        d.style.scale /= scale;
                    }
                    Geometry::Instance(i) => left.push((i.clone(), scale)),
                    _ => {}
                }
            }
            self.scaled.insert(key, self.blocks.len());
            let name = name_with_values(def, &instance.overrides);
            self.blocks.push(Block {
                definition: def,
                entities: Cow::Owned(entities),
                name: format!("{name}_x{}", value_text(&Value::Number(scale))),
                is_variant: true,
                scale,
            });
        }
    }

    /// 倍率ごとに分けるブロックの倍率。分けなくてよければ `None`。`outer` は、入っているブロックの倍率。
    fn scale_of(&self, instance: &Instance, outer: f64) -> Option<f64> {
        let scale = outer * instance.placement.scale;
        let is_split = self.measured.contains(&instance.definition) && !eq_len(scale, 1.0);
        is_split.then_some(scale)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Block<'a>> {
        self.blocks.iter()
    }

    /// 倍率 `outer` のブロック（図面にじかに置くなら 1）の中の `instance` が指す `BLOCK` が何番目か。
    /// 定義が見つからなければ `None`。
    pub fn index_of(&self, instance: &Instance, outer: f64) -> Option<usize> {
        let id = instance.definition;
        if let Some(scale) = self.scale_of(instance, outer) {
            let shape = shape(self.definitions.get(id)?, &instance.overrides);
            return self.scaled.get(&(id, shape, scale.to_bits())).copied();
        }
        let base = *self.base.get(&id)?;
        if instance.overrides.is_empty() {
            return Some(base);
        }
        let shape = shape(self.definitions.get(id)?, &instance.overrides);
        Some(base + self.offsets.get(&(id, shape))?)
    }
}

/// 値を当てはめた中身。画面に出る形（[`crate::component::resolve`]）と同じ決まり。
fn contents<'a>(def: &'a Definition, overrides: &Overrides) -> Cow<'a, [Entity]> {
    if def.bindings.is_empty() {
        return Cow::Borrowed(&def.entities);
    }
    Cow::Owned(def.evaluated_entities(&def.param_env(overrides)))
}

fn shape(def: &Definition, overrides: &Overrides) -> Shape {
    if def.bindings.is_empty() {
        return Shape::new();
    }
    let env = def.param_env(overrides);
    let values = def.bindings.iter().map(|b| eval(&b.expr, &env));
    values
        .map(|v| v.ok()?.as_number().map(f64::to_bits))
        .collect()
}

/// `扉_幅300` のように、変えた値を足した名前。長すぎるものは、足さずに定義の名前のまま。
fn name_with_values(def: &Definition, overrides: &Overrides) -> String {
    /// R12 の名前の長さの上限。
    const MAX_LEN: usize = 31;

    let want = shape(def, overrides);
    let mut name = def.name.clone();
    let mut left = overrides.clone();
    for param in &def.params {
        let Some(value) = left.remove(&param.name) else {
            continue;
        };
        // 外しても同じ形になる値（既定値と同じ値・形に効かない値・範囲の外の値）は入れない。
        if shape(def, &left) != want {
            name += &format!("_{}{}", param.name, value_text(&value));
            left.insert(param.name.clone(), value);
        }
    }
    if cp932_len(&sanitize_layer_name(&name)) > MAX_LEN {
        return def.name.clone();
    }
    name
}

/// 名前に入れる値。数は小数点の下 4 桁までにして、`299.99999999999994` のようにしない。
fn value_text(value: &Value) -> String {
    match value {
        Value::Number(n) => {
            let short = format!("{n:.4}");
            match short.trim_end_matches('0').trim_end_matches('.') {
                // 丸めると 0 になる小さな値を、0 とは書かない。
                "0" | "-0" => n.to_string(),
                short => short.to_owned(),
            }
        }
        Value::Choice(choice) => choice.clone(),
        Value::Bool(_) => value.to_string(),
    }
}
