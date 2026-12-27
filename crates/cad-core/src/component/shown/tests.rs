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
    let parts: Vec<_> = shown_parts(entity, defs, layers, &FrameLimit::default()).collect();
    let is_empty = match &entity.geom {
        Geometry::Instance(inst) => resolve_entities(inst, defs).is_empty(),
        _ => false,
    };
    let hidden = parts.is_empty() && !is_empty;
    assert_eq!(is_hidden(entity, defs, layers), hidden);
    let shown = !parts.is_empty();
    assert_eq!(
        shown_bbox(entity, defs, layers, &FrameLimit::default()).is_some(),
        shown
    );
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
/// 現在レイヤが非表示・ロック中でも、置いたインスタンスは見えていて編集できる。
#[test]
fn replacing_shapes_with_an_instance_keeps_their_looks() {
    let mut l = layers();
    let on = [LayerId::ZERO, l.outer, l.middle];
    let colors = [ColorSpec::ByLayer, ColorSpec::Aci(OWN)];
    let shapes = on.map(|layer| colors.map(|color| entity(line(0.0), layer, color)));
    let shapes = shapes.concat();
    for (visible, locked) in [(true, false), (false, false), (true, true)] {
        let current = l.table.get_mut(l.inner).expect("現在レイヤ");
        (current.visible, current.locked) = (visible, locked);
        // 6 つの図形から選ぶ、全部の組み合わせ。
        for chosen in 1_usize..1 << shapes.len() {
            let is_chosen = |i: &usize| chosen & (1 << i) != 0;
            let contents: Vec<_> = (0..shapes.len()).filter(is_chosen).collect();
            let contents: Vec<_> = contents.iter().map(|i| shapes[*i].clone()).collect();
            let before: Vec<_> = contents.iter().map(|e| Look::of(e, &l.table)).collect();

            let used: Vec<_> = contents.iter().map(|e| e.layer).collect();
            let layer = layer_to_replace(&contents, l.inner, &l.table).expect("空ではない");
            // 決まらないときだけ、使える現在レイヤ。
            let is_free = !used.contains(&LayerId::ZERO)
                && used.contains(&l.outer)
                && used.contains(&l.middle);
            assert_eq!(layer == l.inner, is_free && visible && !locked, "{used:?}");

            let mut defs = DefinitionTable::new();
            let part = define(&mut defs, "PART", contents);
            let placed = entity(placed(part, 0.0), layer, ColorSpec::ByLayer);
            assert!(l.table.is_entity_editable(&placed));
            let after = parts(&placed, &defs, &l.table);
            let after: Vec<_> = after.iter().map(|part| Some(part.look)).collect();
            assert_eq!(after, before, "{used:?}");
        }
    }
}

/// 図形の数・見えない数・隠しているレイヤ。レイヤ 0 の中身は、外のレイヤが隠す。
#[test]
fn hidden_shapes_are_counted_with_the_layers_that_hide_them() {
    let mut l = layers();
    let mut defs = DefinitionTable::new();
    let on = |layer, geom| entity(geom, layer, ColorSpec::ByLayer);
    let shapes = vec![on(LayerId::ZERO, line(0.0)), on(l.inner, line(1.0))];
    let part = define(&mut defs, "PART", shapes);
    let nested = on(l.middle, placed(part, 0.0));
    let outer = define(
        &mut defs,
        "OUTER",
        vec![nested, on(LayerId::ZERO, line(2.0))],
    );
    let empty = define(&mut defs, "EMPTY", Vec::new());
    let drawing = [
        on(l.outer, placed(outer, 0.0)),
        on(l.outer, placed(empty, 0.0)),
        on(LayerId::ZERO, line(3.0)),
    ];
    let mut counts = |hidden: &[LayerId]| {
        for id in [LayerId::ZERO, l.outer, l.middle, l.inner] {
            l.table.get_mut(id).expect("あるはず").visible = !hidden.contains(&id);
        }
        let counted = count_shapes(&drawing, &defs, &l.table);
        assert_eq!(counted.total, 4);
        let shown = drawing.iter().map(|e| parts(e, &defs, &l.table).len());
        assert_eq!(counted.hidden, 4 - shown.sum::<usize>());
        (counted.hidden, Vec::from_iter(counted.hidden_by))
    };
    let (outer, middle, inner) = (l.outer, l.middle, l.inner);
    assert_eq!(counts(&[]), (0, vec![]));
    assert_eq!(counts(&[inner]), (1, vec![inner]));
    assert_eq!(counts(&[middle]), (2, vec![middle]));
    assert_eq!(counts(&[outer, inner]), (3, vec![outer, inner]));
    // 図面に直接置いたものだけが、レイヤ 0 で隠れる。
    assert_eq!(counts(&[LayerId::ZERO]), (1, vec![LayerId::ZERO]));
}

/// 中身に置き換えて見えなくなった図形だけを数える。前から隠れていたものも、同時に見えるようになったものも
/// 数に入らない。入れ子を配置のまま出しても（編集）、中身まで開いても（分解）、同じように数える。
#[test]
fn only_the_shapes_that_vanish_are_lost() {
    let mut l = layers();
    let mut defs = DefinitionTable::new();
    let on = |layer, geom| entity(geom, layer, ColorSpec::ByLayer);
    let shapes = vec![on(LayerId::ZERO, line(0.0)), on(l.inner, line(1.0))];
    let part = define(&mut defs, "PART", shapes);
    let nested = on(l.middle, placed(part, 0.0));
    let one_level = vec![nested, on(LayerId::ZERO, line(2.0))];
    let outer = define(&mut defs, "OUTER", one_level.clone());
    let instance = on(l.outer, placed(outer, 0.0));
    let Geometry::Instance(inst) = &instance.geom else {
        unreachable!("置いた部品");
    };
    let opened = resolve_entities(inst, &defs);

    let zero = LayerId::ZERO;
    for (hidden, by_edit, by_explode) in [
        (&[][..], 0, 0),
        (&[zero], 1, 2),
        (&[l.middle], 0, 0),
        (&[l.inner], 0, 0),
        (&[zero, l.middle], 1, 1),
    ] {
        for id in [zero, l.outer, l.middle, l.inner] {
            l.table.get_mut(id).expect("あるはず").visible = !hidden.contains(&id);
        }
        for (contents, expected) in [(&one_level, by_edit), (&opened, by_explode)] {
            let lost = count_lost(&instance, contents, &defs, &l.table);
            assert_eq!((lost.total, lost.hidden), (3, expected), "{hidden:?}");
            let by = if expected > 0 { vec![zero] } else { vec![] };
            assert_eq!(Vec::from_iter(lost.hidden_by), by, "{hidden:?}");
        }
    }
}
