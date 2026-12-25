//! コンポーネントを、DXF の `BLOCK` に直す。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::PI;

use super::{dimension, text};
use crate::component::{Definition, DefinitionId, DefinitionTable, Instance, Placement};
use crate::dimension::Dimension;
use crate::document::Document;
use crate::dxf::encoding::cp932_len;
use crate::dxf::{rad_to_deg, sanitize_layer_name};
use crate::entity::{Entity, Geometry};
use crate::expr::{eval, Value};
use crate::geom::tolerance::{eq_angle, eq_len, wrap_signed};

/// パラメータの個別上書き（[`Instance::overrides`]）。
type Overrides = BTreeMap<String, Value>;

/// 束縛の式を計算した値の並び（計算できないものは `None`）。同じ定義でこれが同じなら、同じ形になる。
type Shape = Vec<Option<u64>>;

/// ブロックの置かれ方のうち、中の寸法の絵が変わるもの。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    scale: f64,
    /// 回転 \[rad\]。(-π, π]。
    turn: f64,
    flipped: bool,
}

type PlacedKey = (u64, u64, bool);

impl Placed {
    /// 図面にじかに置いたもの。
    pub const PLAIN: Self = Self {
        scale: 1.0,
        turn: 0.0,
        flipped: false,
    };

    /// この置かれ方のブロックの中に、`inner` で置いたもの。
    fn then(self, inner: &Placement) -> Self {
        let scale = self.scale * inner.scale;
        let inner_turn = if self.flipped {
            -inner.rotation
        } else {
            inner.rotation
        };
        let turn = wrap_signed(self.turn + inner_turn);
        let plain = |turn| [0.0, PI].into_iter().find(|t| eq_angle(*t, turn));
        Self {
            scale: if eq_len(scale, 1.0) { 1.0 } else { scale },
            turn: plain(turn).unwrap_or(turn),
            flipped: self.flipped != inner.flipped,
        }
    }

    /// 寸法の字を読める向きにするために見る回転。反転した中の字は、ほかの CAD では裏返しになるので、
    /// 向きを直しても読めない（保存のときに知らせる）。
    pub fn text_turn(self) -> f64 {
        if self.flipped {
            0.0
        } else {
            self.turn
        }
    }

    fn key(self) -> PlacedKey {
        (self.scale.to_bits(), self.turn.to_bits(), self.flipped)
    }

    /// 引き伸ばすと画面と同じ大きさ・同じ値になる寸法。
    fn resized(self, dim: &mut Dimension) {
        dim.style.measure_factor *= self.scale;
        dim.style.scale /= self.scale;
    }

    /// ブロックの名前の後ろに付けるもの。
    fn suffix(self) -> String {
        let number = |n| value_text(&Value::Number(n));
        let mut out = String::new();
        if self.scale != 1.0 {
            out += &format!("_x{}", number(self.scale));
        }
        if self.turn != 0.0 {
            out += &format!("_r{}", number(rad_to_deg(self.turn)));
        }
        if self.flipped {
            out.push_str("_m");
        }
        out
    }
}

/// 形と置かれ方ごとの、[`Blocks::settled`] の答え。
type Settled = HashMap<(DefinitionId, Shape, PlacedKey), Placed>;

/// 書き出す `BLOCK` 1 つ。
pub(super) struct Block<'a> {
    pub definition: &'a Definition,
    /// 値を当てはめた中身。
    pub entities: Cow<'a, [Entity]>,
    /// 名前の元。`扉` か、値を変えた形なら `扉_幅300`。重なりはまだ見ていない。
    pub name: String,
    /// 値か置かれ方を変えた形か。
    pub is_variant: bool,
    /// このブロックの置かれ方。寸法の入っているものだけ、絵が変わるごとに分ける。
    pub placed: Placed,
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
    /// 寸法のある形を、その置かれ方で置いたときに指すものが何番目か。
    placed: HashMap<(DefinitionId, Shape, PlacedKey), usize>,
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
            placed: HashMap::new(),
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
                    placed: Placed::PLAIN,
                });
            }
        }
        if !out.measured.is_empty() {
            out.add_placed(doc);
        }
        out
    }

    /// 寸法のあるコンポーネントを、倍率つきや逆さまに置いたものに、そのためのブロックを足す。
    ///
    /// 画面（[`crate::component::place`]）では、値は置いた大きさになり、文字の大きさは変わらず、読める向きに
    /// 並ぶ。`INSERT` は絵をそのまま引き伸ばして回すので、数字が合わず、逆さまの `66` は `99` に読める。
    /// そこで、置くと画面と同じになる絵にしておく。
    fn add_placed(&mut self, doc: &Document) {
        let mut left = Vec::new();
        let mut add = |entity: &Entity| {
            if let Geometry::Instance(i) = &entity.geom {
                left.push((i.clone(), Placed::PLAIN));
            }
        };
        doc.entities().iter().for_each(|(_, e)| add(e));
        let inside = self.blocks.iter().flat_map(|b| b.entities.iter());
        inside.for_each(add);

        let mut settled = Settled::new();
        while let Some((instance, outer)) = left.pop() {
            let id = instance.definition;
            let Some(def) = self.definitions.get(id) else {
                continue;
            };
            let raw = outer.then(&instance.placement);
            let shape = shape(def, &instance.overrides);
            let key = (id, shape.clone(), raw.key());
            if !self.measured.contains(&id) || self.placed.contains_key(&key) {
                continue;
            }
            let placed = self.settled(&instance, raw, &mut settled);
            let same = (id, shape, placed.key());
            let known = if placed == Placed::PLAIN {
                self.plain_index(&instance)
            } else {
                self.placed.get(&same).copied()
            };
            if let Some(index) = known {
                self.placed.insert(key, index);
                continue;
            }
            let mut entities = contents(def, &instance.overrides).into_owned();
            for entity in &mut entities {
                match &mut entity.geom {
                    Geometry::Dimension(d) => placed.resized(d),
                    Geometry::Instance(i) => left.push((i.clone(), placed)),
                    _ => {}
                }
            }
            self.placed.insert(key, self.blocks.len());
            self.placed.insert(same, self.blocks.len());
            self.blocks.push(Block {
                definition: def,
                entities: Cow::Owned(entities),
                name: name_with_values(def, &instance.overrides) + &placed.suffix(),
                is_variant: true,
                placed,
            });
        }
    }

    /// `placed` で置いた `instance` の中の寸法が、回していないときか 180 度回したときと同じ絵なら、その
    /// 置かれ方。いろいろな向きに置いただけで、同じ中身のブロックが並ばないようにする。
    fn settled(&self, instance: &Instance, placed: Placed, known: &mut Settled) -> Placed {
        let id = instance.definition;
        let Some(def) = self.definitions.get(id) else {
            return Placed::PLAIN;
        };
        let key = (id, shape(def, &instance.overrides), placed.key());
        if let Some(found) = known.get(&key) {
            return *found;
        }
        let entities = contents(def, &instance.overrides);
        let mut is_same = |other: Placed| {
            entities.iter().all(|entity| match &entity.geom {
                Geometry::Dimension(d) => {
                    let mut d = d.clone();
                    placed.resized(&mut d);
                    has_same_text(&d, other.text_turn(), placed.text_turn())
                }
                Geometry::Instance(i) if self.measured.contains(&i.definition) => {
                    self.settled(i, other.then(&i.placement), known)
                        == self.settled(i, placed.then(&i.placement), known)
                }
                _ => true,
            })
        };
        let candidates = [0.0, PI].map(|turn| Placed {
            turn,
            flipped: false,
            ..placed
        });
        let found = candidates.into_iter().find(|c| is_same(*c));
        let found = found.unwrap_or(placed);
        known.insert(key, found);
        found
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Block<'a>> {
        self.blocks.iter()
    }

    /// `outer` のブロック（図面にじかに置くなら [`Placed::PLAIN`]）の中の `instance` が指す `BLOCK` が
    /// 何番目か。定義が見つからなければ `None`。
    pub fn index_of(&self, instance: &Instance, outer: Placed) -> Option<usize> {
        let id = instance.definition;
        if !self.measured.contains(&id) {
            return self.plain_index(instance);
        }
        let shape = shape(self.definitions.get(id)?, &instance.overrides);
        let key = (id, shape, outer.then(&instance.placement).key());
        self.placed.get(&key).copied()
    }

    /// 置かれ方を見ないときに指すもの。
    fn plain_index(&self, instance: &Instance) -> Option<usize> {
        let id = instance.definition;
        let base = *self.base.get(&id)?;
        if instance.overrides.is_empty() {
            return Some(base);
        }
        let shape = shape(self.definitions.get(id)?, &instance.overrides);
        Some(base + self.offsets.get(&(id, shape))?)
    }
}

/// `a` と `b` のどちらの回転で置いても、字の場所と向きが同じになるか。
fn has_same_text(dim: &Dimension, a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let [a, b] = [a, b].map(|turn| dim.parts_for_turn(turn).text);
    a.position.eq_tol(b.position) && eq_angle(a.rotation, b.rotation)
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
