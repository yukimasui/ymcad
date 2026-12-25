//! 見えている中身の決まり（モジュールの先頭の表）を、マスごとに確かめる。

use super::*;
use crate::component::{resolve_entities, Definition, DefinitionId, Placement};
use crate::geom::{Line, Point2};
use crate::layer::Layer;

const OUTER: AciColor = AciColor(1);
const MIDDLE: AciColor = AciColor(2);
const INNER: AciColor = AciColor(3);
/// 図形ごとの色の指定。
const OWN: AciColor = AciColor(6);

/// 図面に置く側・入れ子の途中・いちばん内側の図形の 3 つのレイヤ。色も線種も違う。
struct Layers {
    table: LayerTable,
    outer: LayerId,
    middle: LayerId,
    inner: LayerId,
}

fn layers() -> Layers {
    let mut table = LayerTable::new();
    let mut add = |name: &str, color, linetype| {
        let mut layer = Layer::new(name, color);
        layer.linetype = linetype;
        table.insert(layer)
    };
    let outer = add("OUTER", OUTER, LineType::Dashed);
    let middle = add("MIDDLE", MIDDLE, LineType::Hidden);
    let inner = add("INNER", INNER, LineType::Center);
    Layers {
        table,
        outer,
        middle,
        inner,
    }
}

impl Layers {
    fn hide(&mut self, id: LayerId) {
        self.table.get_mut(id).expect("あるはず").visible = false;
    }
}

fn line(x: f64) -> Geometry {
    Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x + 1.0, 0.0)))
}

fn entity(geom: Geometry, layer: LayerId, color: ColorSpec) -> Entity {
    let mut entity = Entity::new(geom, layer);
    entity.color = color;
    entity
}

fn placed(definition: DefinitionId, x: f64) -> Geometry {
    let at = Placement::at(Point2::new(x, 0.0));
    Geometry::Instance(Instance::new(definition, at))
}

fn define(defs: &mut DefinitionTable, name: &str, contents: Vec<Entity>) -> DefinitionId {
    defs.insert(Definition::new(name, Point2::ORIGIN, contents))
}

/// 見えている図形の列。隠れているか・範囲があるかの答えが、列と合うことも見る。
fn parts<'a>(
    entity: &'a Entity,
    defs: &DefinitionTable,
    layers: &LayerTable,
) -> Vec<ShownPart<'a>> {
    let parts: Vec<_> = shown_parts(entity, defs, layers).collect();
    let is_empty = match &entity.geom {
        Geometry::Instance(inst) => resolve_entities(inst, defs).is_empty(),
        _ => false,
    };
    let hidden = parts.is_empty() && !is_empty;
    assert_eq!(is_hidden(entity, defs, layers), hidden);
    let shown = !parts.is_empty();
    assert_eq!(shown_bbox(entity, defs, layers).is_some(), shown);
    parts
}

/// `entity` の中身がちょうど 1 つ見えていれば、その見た目。
fn look(entity: &Entity, defs: &DefinitionTable, layers: &LayerTable) -> Option<Look> {
    let parts = parts(entity, defs, layers);
    assert!(parts.len() <= 1, "{parts:?}");
    parts.first().map(|part| part.look)
}

const NONE: ColorSpec = ColorSpec::ByLayer;
const SET: ColorSpec = ColorSpec::Aci(AciColor(5));

/// 表のマス全部。色 2（自分の指定の有無）× レイヤ 2 × 外の色の指定 2 × 表示。
#[test]
fn every_cell_of_the_table() {
    let (own, five) = (ColorSpec::Aci(OWN), AciColor(5));
    // 中身は INNER にあるか、中身の色、外の色、出る色、出る線種。
    let cells = [
        (false, NONE, NONE, OUTER, LineType::Dashed),
        (false, NONE, SET, five, LineType::Dashed),
        (false, own, NONE, OWN, LineType::Dashed),
        (false, own, SET, OWN, LineType::Dashed),
        (true, NONE, NONE, INNER, LineType::Center),
        (true, NONE, SET, INNER, LineType::Center),
        (true, own, NONE, OWN, LineType::Center),
        (true, own, SET, OWN, LineType::Center),
    ];
    for (on_inner, color, outer_color, expected, linetype) in cells {
        let what = format!("INNER {on_inner}・中身の色 {color:?}・外の色 {outer_color:?}");
        let mut l = layers();
        let mut defs = DefinitionTable::new();
        let layer = if on_inner { l.inner } else { LayerId::ZERO };
        let def = define(&mut defs, "部品", vec![entity(line(0.0), layer, color)]);
        let instance = entity(placed(def, 0.0), l.outer, outer_color);

        let shown = Look {
            color: expected,
            linetype,
        };
        assert_eq!(look(&instance, &defs, &l.table), Some(shown), "{what}");

        // レイヤ 0 を隠しても、中身は外に従うので出たまま。
        l.hide(LayerId::ZERO);
        assert_eq!(look(&instance, &defs, &l.table), Some(shown), "{what}");

        l.hide(l.inner);
        let still = (!on_inner).then_some(shown);
        assert_eq!(look(&instance, &defs, &l.table), still, "{what}");

        let mut l = layers();
        l.hide(l.outer);
        assert_eq!(look(&instance, &defs, &l.table), None, "{what}: 外が非表示");
    }
}

/// 入れ子では、内側の「外」は、1 つ外側のインスタンスを同じ表で解いた見た目になる。
#[test]
fn nested_contents_follow_the_look_of_the_instance_around_them() {
    let five = AciColor(5);
    // 途中のインスタンスは MIDDLE にあるか、その色、レイヤ 0 の中身に出る色、線種。
    let cells = [
        (false, NONE, OUTER, LineType::Dashed),
        (false, SET, five, LineType::Dashed),
        (true, NONE, MIDDLE, LineType::Hidden),
        (true, SET, five, LineType::Hidden),
    ];
    for (on_middle, color, expected, linetype) in cells {
        let what = format!("MIDDLE {on_middle}・途中の色 {color:?}");
        let mut l = layers();
        let mut defs = DefinitionTable::new();
        let contents = vec![
            entity(line(0.0), LayerId::ZERO, NONE),
            entity(line(5.0), l.inner, NONE),
        ];
        let inner = define(&mut defs, "内", contents);
        let layer = if on_middle { l.middle } else { LayerId::ZERO };
        let middle = vec![entity(placed(inner, 10.0), layer, color)];
        let outer = define(&mut defs, "外", middle);
        let instance = entity(placed(outer, 100.0), l.outer, NONE);

        let follows = Look {
            color: expected,
            linetype,
        };
        let own = Look {
            color: INNER,
            linetype: LineType::Center,
        };
        let shown = |parts: Vec<ShownPart<'_>>| -> Vec<(Geometry, Look)> {
            let parts = parts.into_iter();
            parts.map(|p| (p.geom.into_owned(), p.look)).collect()
        };
        let both = [(line(110.0), follows), (line(115.0), own)];
        assert_eq!(shown(parts(&instance, &defs, &l.table)), both, "{what}");

        l.hide(l.inner);
        let first = [(line(110.0), follows)];
        assert_eq!(shown(parts(&instance, &defs, &l.table)), first, "{what}");

        // 途中のインスタンスが見えなければ、自分のレイヤが見えている中身も出ない。
        let mut l = layers();
        l.hide(l.middle);
        let seen = if on_middle { &[][..] } else { &both[..] };
        assert_eq!(shown(parts(&instance, &defs, &l.table)), seen, "{what}");
    }
}

/// レイヤ 0 でない中身は、分解する前と後で、形も見た目も同じ。
#[test]
fn contents_off_layer_zero_look_the_same_after_exploding() {
    for hide_inner in [false, true] {
        let mut l = layers();
        if hide_inner {
            l.hide(l.inner);
        }
        let mut defs = DefinitionTable::new();
        let contents = vec![
            entity(line(0.0), l.inner, NONE),
            entity(line(2.0), l.middle, SET),
        ];
        let inner = define(&mut defs, "内", contents);
        let contents = vec![
            entity(line(4.0), l.middle, NONE),
            entity(placed(inner, 10.0), l.middle, SET),
            entity(line(6.0), l.inner, SET),
        ];
        let outer = define(&mut defs, "外", contents);
        let instance = entity(placed(outer, 100.0), l.outer, ColorSpec::Aci(OWN));

        let Geometry::Instance(inst) = &instance.geom else {
            unreachable!()
        };
        let exploded = resolve_entities(inst, &defs);
        assert_eq!(exploded.len(), 4);
        let after: Vec<_> = exploded
            .iter()
            .flat_map(|e| parts(e, &defs, &l.table))
            .collect();
        assert_eq!(after.len(), if hide_inner { 2 } else { 4 });
        assert_eq!(parts(&instance, &defs, &l.table), after);
    }
}

/// 中身の無いインスタンスは、何も見えないが、隠れているのでもない。空のものだけを入れ子にしても同じ。
#[test]
fn an_instance_without_contents_is_not_hidden() {
    let mut l = layers();
    let mut defs = DefinitionTable::new();
    let empty = define(&mut defs, "空", Vec::new());
    let nested = vec![entity(placed(empty, 0.0), l.inner, NONE)];
    let nested = define(&mut defs, "空の入れ子", nested);
    l.hide(l.inner);
    for def in [empty, nested] {
        let instance = entity(placed(def, 0.0), l.outer, NONE);
        assert_eq!(parts(&instance, &defs, &l.table), []);
        assert!(!is_hidden(&instance, &defs, &l.table));
        // 定義が見つからなくても、同じように扱う。
        assert_eq!(parts(&instance, &DefinitionTable::new(), &l.table), []);
    }
}

/// 図形をインスタンスに置き換えても、[`layer_to_replace`] のレイヤに置けば、どの図形の見た目も変わらない。
#[test]
fn replacing_shapes_with_an_instance_keeps_their_looks() {
    let l = layers();
    let on = [LayerId::ZERO, l.outer, l.middle];
    let colors = [ColorSpec::ByLayer, ColorSpec::Aci(OWN)];
    let shapes = on.map(|layer| colors.map(|color| entity(line(0.0), layer, color)));
    let shapes = shapes.concat();
    // 6 つの図形から選ぶ、全部の組み合わせ。
    for chosen in 1_usize..1 << shapes.len() {
        let is_chosen = |i: &usize| chosen & (1 << i) != 0;
        let contents: Vec<_> = (0..shapes.len()).filter(is_chosen).collect();
        let contents: Vec<_> = contents.iter().map(|i| shapes[*i].clone()).collect();
        let before: Vec<_> = contents.iter().map(|e| Look::of(e, &l.table)).collect();

        let layer = layer_to_replace(&contents);
        let used: Vec<_> = contents.iter().map(|e| e.layer).collect();
        assert_eq!(
            layer.is_none(),
            !used.contains(&LayerId::ZERO) && used.contains(&l.outer) && used.contains(&l.middle)
        );
        let mut defs = DefinitionTable::new();
        let part = define(&mut defs, "PART", contents);
        // 決まらなければ、どこに置いてもよい。
        let placed = entity(
            placed(part, 0.0),
            layer.unwrap_or(l.inner),
            ColorSpec::ByLayer,
        );
        let after: Vec<_> = parts(&placed, &defs, &l.table)
            .iter()
            .map(|part| Some(part.look))
            .collect();
        assert_eq!(after, before, "{used:?}");
    }
}
