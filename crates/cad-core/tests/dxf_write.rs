//! DXF の書き出しが、ほかの CAD で同じに見える形になっていること（ADR-0076）。
//!
//! 名前と文字コードの検査は `src/dxf/write/names.rs` にある。
//!
//! トレランスのマジックナンバー禁止規約はこのファイルにも適用される。

use std::collections::{HashMap, HashSet};
use std::f64::consts::FRAC_PI_2;

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteEntities, InsertInstance,
    SetBinding, SetDefinitionParams, SetLayerProperties,
};
use cad_core::component::{resolve, Binding, ParamDecl, Slot, Value};
use cad_core::dxf::{read, write};
use cad_core::expr::{parse, ParamType};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};
use cad_core::layer::LineType;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{
    AciColor, ColorSpec, DefinitionId, DimShape, DimStyle, Dimension, Document, Entity, EntityId,
    Geometry, Instance, LayerId, Placement, Text,
};

// ---- 図面を組み立てるヘルパー -------------------------------------------------

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(a: Point2, b: Point2) -> Geometry {
    Geometry::Line(Line::new(a, b))
}

fn add_layer(doc: &mut Document, name: &str, color: u8) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name, AciColor(color))))
        .unwrap();
    doc.layers().by_name(name).unwrap()
}

/// 名前が ASCII だけで、線種は実線だけ、コンポーネントの無い図面。図形の種類は全部ある。
fn plain() -> Document {
    let mut doc = Document::new();
    let wall = add_layer(&mut doc, "Wall", 1);
    let grid = add_layer(&mut doc, "grid line-1", 5);
    doc.apply(Box::new(
        SetLayerProperties::new(grid).visible(false).locked(true),
    ))
    .unwrap();
    let xline = Xline::new(p(1.0, 2.0), Vec2::new(3.0, 4.0)).unwrap();
    let open = Polyline::new(vec![p(0.0, 0.0), p(1.0, 2.0), p(3.0, 1.0)], false);
    let bent = vec![
        PolyVertex::new(p(20.0, 0.0), 0.0),
        PolyVertex::new(p(26.0, 0.0), 1.0),
        PolyVertex::new(p(26.0, 4.0), -0.25),
        PolyVertex::new(p(20.0, 4.0), 1.0 / 3.0),
    ];
    let mut entities = vec![
        Entity::new(line(p(-0.1, 0.0), p(10.0, 1.0 / 3.0)), LayerId::ZERO),
        Entity::new(Geometry::Circle(Circle::new(p(5.0, 5.0), 2.5)), wall),
        Entity::new(Geometry::Arc(Arc::new(p(1.0, 1.0), 3.0, 0.25, 2.75)), wall),
        Entity::new(Geometry::Xline(xline), grid),
        Entity::new(Geometry::Polyline(open), LayerId::ZERO),
        Entity::new(Geometry::Polyline(Polyline::with_bulges(bent, true)), wall),
    ];
    entities[1].color = ColorSpec::Aci(AciColor(4));
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().take(2).collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "ring", ids)))
        .unwrap();
    doc
}

/// [`plain`] に、パラメータの無いコンポーネントと、それを入れ子にしたものを足した図面。
fn plain_with_components() -> Document {
    let mut doc = plain();
    let wall = doc.layers().by_name("Wall").unwrap();
    let door = vec![
        Entity::new(line(p(0.0, 0.0), p(4.0, 0.0)), wall),
        Entity::new(
            Geometry::Circle(Circle::new(p(2.0, 0.0), 1.0)),
            LayerId::ZERO,
        ),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "Door",
        p(1.0, 0.0),
        door,
    )))
    .unwrap();
    let door = doc.definitions().by_name("Door").unwrap();
    let turned = Placement::new(p(8.0, 0.0), 0.5, 2.0, true).unwrap();
    let place = |at| Geometry::Instance(Instance::new(door, at));
    let unit = vec![
        Entity::new(place(turned), LayerId::ZERO),
        Entity::new(place(Placement::at(p(0.0, 5.0))), wall),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "unit A",
        Point2::ORIGIN,
        unit,
    )))
    .unwrap();
    let unit = doc.definitions().by_name("unit A").unwrap();
    let turned = Placement::new(p(50.0, 10.0), 1.25, 0.5, true).unwrap();
    for (def, at, layer) in [
        (door, Placement::at(p(30.0, 0.0)), wall),
        (unit, turned, LayerId::ZERO),
    ] {
        doc.apply(Box::new(InsertInstance::new("INSERT", def, at, layer)))
            .unwrap();
    }
    doc
}

/// グループコードと値の組。
fn pairs(text: &str) -> Vec<(i32, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let (pairs, []) = lines.as_chunks::<2>() else {
        panic!("行の数が奇数")
    };
    let pairs = pairs.iter();
    pairs.map(|[code, v]| (code.parse().unwrap(), *v)).collect()
}

// ---- 前の書き方と同じであること -------------------------------------------------

/// 変える理由の無い図面は、足した `$CLAYER`・`$HANDSEED` のほかは、ADR-0076 より前の書き手とバイト単位で同じ。
#[test]
fn a_plain_drawing_is_written_as_before() {
    let before = include_str!("data/plain_before_adr0076.dxf");
    let after = write::write_to_string(&plain()).bytes().into_owned();
    let after = String::from_utf8(after).unwrap();
    // 図形は 6 個で、番号は 1 から 6 まで。
    let added = "9\n$CLAYER\n8\n0\n9\n$HANDSEED\n5\n7\n";
    let (head, tail) = after.split_once(added).unwrap();
    assert_eq!(format!("{head}{tail}"), before);
}

/// 値を変えていないコンポーネントは、番号（グループコード 5 と `$HANDSEED`）と `$CLAYER` のほかは前と同じ。
#[test]
fn components_are_written_as_before_except_for_handles() {
    let before = include_str!("data/components_before_adr0076.dxf");
    let after = write::write_to_string(&plain_with_components()).text;
    let without_handles = |text| {
        let mut pairs = pairs(text);
        pairs.retain(|(code, v)| *code != 5 && *v != "$HANDSEED");
        if let Some(at) = pairs.iter().position(|(_, v)| *v == "$CLAYER") {
            assert_eq!(pairs.remove(at + 1), (8, "0"));
            pairs.remove(at);
        }
        pairs
    };
    assert_eq!(without_handles(&after), without_handles(before));
}

/// 現在レイヤは `$CLAYER` に、レイヤの表と同じ書き方の名前で書く。読むと、そのレイヤが現在レイヤになる。
#[test]
fn the_current_layer_is_written_as_clayer() {
    // DXF では、名前の書き方が変わるものも。
    for name in ["WALL", "壁 outer", "a|é"] {
        let mut doc = plain();
        let layer = add_layer(&mut doc, name, 1);
        doc.set_current_layer(layer).unwrap();
        let text = write::write_to_string(&doc).text;
        let pairs = pairs(&text);
        let at = pairs.iter().position(|(_, v)| *v == "$CLAYER").unwrap();
        let (code, written) = pairs[at + 1];
        assert_eq!(code, 8);
        let listed = pairs.windows(2).any(|w| w == [(0, "LAYER"), (2, written)]);
        assert!(listed, "{name}: {written}");

        let opened = read::read_from_str(&text).unwrap().document;
        let current = opened.layers().get(opened.layers().current()).unwrap();
        assert_eq!(current.color, AciColor(1), "{name}: {}", current.name);
    }
}

// ---- 番号（グループコード 5） ---------------------------------------------------

/// 番号はファイルの中で重ならず、`$HANDSEED` はどの番号よりも大きい。図面の図形の番号は変わらない。
#[test]
fn handles_are_unique_in_the_file() {
    let doc = plain_with_components();
    let text = write::write_to_string(&doc).text;
    let handles = |text| {
        let codes = pairs(text).into_iter().filter(|(code, _)| *code == 5);
        let handles = codes.map(|(_, v)| u64::from_str_radix(v, 16).unwrap());
        handles.collect::<Vec<_>>()
    };
    let all = handles(&text);
    assert_eq!(all.len(), 1 + 4 + doc.entities().len());
    assert_eq!(all.iter().max(), Some(&all[0]), "$HANDSEED: {all:?}");
    assert_eq!(
        all.iter().collect::<HashSet<_>>().len(),
        all.len(),
        "{all:?}"
    );
    let (_, entities) = text.split_once("\nENTITIES\n0\n").unwrap();
    let ids = doc.entities().ids();
    let want: Vec<u64> = ids.map(|id| u64::from(id.index()) + 1).collect();
    assert_eq!(handles(&format!("0\n{entities}")), want);
}

// ---- 文字コード ----------------------------------------------------------------

/// ファイルに書くのは、名乗っている文字コードのバイト列。`text`（UTF-8）を書いても ymcad では読めるので、
/// 読み戻すだけでは間違いに気づけない。
#[test]
fn files_are_written_in_the_declared_code_page() {
    let mut doc = Document::new();
    add_layer(&mut doc, "壁", 1);
    let name = format!("ymcad_dxf_code_page_{}.dxf", std::process::id());
    let path = std::env::temp_dir().join(name);
    write::write_to_file(&doc, &path).unwrap();
    let written = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();

    let report = write::write_to_string(&doc);
    assert_eq!(written, *report.bytes());
    assert_ne!(written, report.text.as_bytes());
}

// ---- 線種 --------------------------------------------------------------------

/// レイヤの線種を変える。
fn set_linetype(doc: &mut Document, layer: &str, linetype: LineType) {
    let id = doc.layers().by_name(layer).unwrap();
    let set = SetLayerProperties::new(id).linetype(linetype);
    doc.apply(Box::new(set)).unwrap();
}

/// `LAYER` の表より前にある表の中身。グループコード 0 ごとに 1 行。
fn tables_before_layers(text: &str) -> Vec<String> {
    let pairs = pairs(text).into_iter();
    let tables = pairs.skip_while(|pair| *pair != (2, "TABLES")).skip(1);
    let mut lines: Vec<String> = Vec::new();
    for (code, value) in tables.take_while(|pair| *pair != (2, "LAYER")) {
        if code == 0 {
            lines.push(value.to_owned());
        } else {
            *lines.last_mut().unwrap() += &format!(" {code}={value}");
        }
    }
    lines
}

/// 使っている線種を、レイヤの表より前に定義する。刻みは AutoCAD のミリ用の標準と同じ。
#[test]
fn linetypes_in_use_are_defined_before_the_layers() {
    let solid = "LTYPE 2=CONTINUOUS 70=0 3=Solid line 72=65 73=0 40=0.000000000000";
    let dashed = "LTYPE 2=DASHED 70=0 3=Dashed __ __ __ __ __ __ 72=65 73=2 40=19.050000000000 \
                  49=12.700000000000 49=-6.350000000000";
    let center = "LTYPE 2=CENTER 70=0 3=Center ____ _ ____ _ ____ _ 72=65 73=4 40=50.800000000000 \
                  49=31.750000000000 49=-6.350000000000 49=6.350000000000 49=-6.350000000000";
    let hidden = "LTYPE 2=HIDDEN 70=0 3=Hidden _ _ _ _ _ _ _ _ _ 72=65 73=2 40=9.525000000000 \
                  49=6.350000000000 49=-3.175000000000";

    let mut doc = plain();
    set_linetype(&mut doc, "Wall", LineType::Hidden);
    let text = write::write_to_string(&doc).text;
    assert_eq!(
        tables_before_layers(&text),
        ["TABLE 2=LTYPE 70=2", solid, hidden, "ENDTAB", "TABLE"]
    );

    set_linetype(&mut doc, "0", LineType::Dashed);
    set_linetype(&mut doc, "grid line-1", LineType::Center);
    let text = write::write_to_string(&doc).text;
    assert_eq!(
        tables_before_layers(&text),
        [
            "TABLE 2=LTYPE 70=4",
            solid,
            dashed,
            center,
            hidden,
            "ENDTAB",
            "TABLE"
        ]
    );
    // 刻みの倍率。この図面の対角線は 28 ほど。
    let scale = "\n9\n$LTSCALE\n40\n0.010000000000\n";
    let (header, _) = text.split_once("\nENDSEC\n").unwrap();
    assert!(header.contains(scale), "{header}");
}

// ---- 値を変えて置いたコンポーネント ----------------------------------------------

/// 定義する。`params` と束縛（図形の番号・どの値か・式）つき。
fn define(
    doc: &mut Document,
    name: &str,
    entities: Vec<Geometry>,
    params: Vec<ParamDecl>,
    bindings: &[(usize, Slot, &str)],
) -> DefinitionId {
    let entities = entities.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let define = DefineComponent::new("C", name, Point2::ORIGIN, entities.collect());
    doc.apply(Box::new(define)).unwrap();
    let id = doc.definitions().by_name(name).unwrap();
    doc.apply(Box::new(SetDefinitionParams::new("P", id, params)))
        .unwrap();
    for (entity, slot, expr) in bindings {
        let binding = Binding::new(*entity, *slot, parse(expr).unwrap());
        doc.apply(Box::new(SetBinding::new("B", id, binding)))
            .unwrap();
    }
    id
}

/// 幅のぶんの長さの線分と、半幅の半分の半径の円。`反転` で逆向きになる。`種別` は形に効かない。
///
/// 中身の図形そのもの（長さ 1 の線分）は、既定値を当てはめた形とも違う。
fn define_door(doc: &mut Document, name: &str, width: f64) -> DefinitionId {
    let kinds = vec!["引違い".to_owned(), "開き".to_owned()];
    let params = vec![
        ParamDecl::number("幅", width).with_range(1.0, 1000.0),
        ParamDecl::boolean("反転", false),
        ParamDecl::choice("種別", kinds).unwrap(),
        ParamDecl {
            name: "半幅".to_owned(),
            ty: ParamType::Number,
            default: parse("幅 / 2").unwrap(),
            range: None,
        },
    ];
    let shapes = vec![
        line(p(0.0, 0.0), p(1.0, 0.0)),
        Geometry::Circle(Circle::new(p(2.0, 0.0), 1.0)),
    ];
    let length = (0, Slot::LineBx, "if 反転 then -幅 else 幅");
    let radius = (1, Slot::CircleR, "半幅 / 2");
    define(doc, name, shapes, params, &[length, radius])
}

type Values<'a> = &'a [(&'a str, Value)];

fn instance(def: DefinitionId, at: Placement, values: Values<'_>) -> Geometry {
    let mut instance = Instance::new(def, at);
    let values = values
        .iter()
        .map(|(name, v)| ((*name).to_owned(), v.clone()));
    instance.overrides = values.collect();
    Geometry::Instance(instance)
}

/// 値を変えて 1 つ置く。
fn place(doc: &mut Document, def: DefinitionId, values: Values<'_>) {
    let geom = instance(def, Placement::at(Point2::ORIGIN), values);
    let entity = Entity::new(geom, LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("INSERT", entity)))
        .unwrap();
}

fn number(v: f64) -> Value {
    Value::Number(v)
}

fn open_kind() -> Value {
    Value::Choice("開き".to_owned())
}

/// 図面に置いたインスタンスの、画面に出る形。
fn shapes(doc: &Document) -> Vec<Vec<Geometry>> {
    let entities = doc.entities().iter();
    let instances = entities.filter_map(|(_, e)| match &e.geom {
        Geometry::Instance(i) => Some(resolve(i, doc.definitions())),
        _ => None,
    });
    instances.collect()
}

fn same(a: &Geometry, b: &Geometry) -> bool {
    match (a, b) {
        (Geometry::Line(a), Geometry::Line(b)) => a.a.eq_tol(b.a) && a.b.eq_tol(b.b),
        (Geometry::Circle(a), Geometry::Circle(b)) => {
            a.center.eq_tol(b.center) && eq_len(a.radius, b.radius)
        }
        _ => false,
    }
}

/// 書いて読み戻しても、置いたインスタンスの形が 1 つずつ同じ。読み戻したブロックの名前を返す。
fn block_names_after_round_trip(doc: &Document) -> Vec<String> {
    let bytes = write::write_to_string(doc).bytes().into_owned();
    let (report, _) = read::read_from_bytes(&bytes).unwrap();
    assert_eq!(report.warnings, Vec::<String>::new());
    let loaded = report.document;
    let (before, after) = (shapes(doc), shapes(&loaded));
    assert_eq!(before.len(), after.len());
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(b).all(|(a, b)| same(a, b)), "{a:?} と {b:?}");
    }
    let names = loaded.definitions().iter().map(|(_, d)| d.name.clone());
    names.collect()
}

/// 値のどの組み合わせで、どう置いても（入れ子でも）、画面と同じ形になる。
#[test]
fn placed_components_keep_their_shape() {
    let mut doc = Document::new();
    let door = define_door(&mut doc, "扉", 4.0);
    let widths = [None, Some(300.0), Some(450.5)];
    let turned = Placement::new(p(7.0, -3.0), 0.7, 2.5, true).unwrap();
    for (width, flip, half, at) in widths.into_iter().flat_map(|width| {
        let places = [Placement::at(p(10.0, 20.0)), turned];
        let rest = places.map(|at| [(false, None, at), (true, None, at), (true, Some(9.0), at)]);
        rest.into_iter()
            .flatten()
            .map(move |(flip, half, at)| (width, flip, half, at))
    }) {
        let mut values = Vec::new();
        values.extend(width.map(|w| ("幅", number(w))));
        values.extend(flip.then_some(("反転", Value::Bool(true))));
        values.extend(half.map(|h| ("半幅", number(h))));
        // そのまま置いたものと、別のコンポーネントの中に置いたもの。幅 77 は、中にしか無い。
        let direct = instance(door, at, &values);
        let name = format!("組{}", doc.definitions().len());
        let gap = vec![ParamDecl::number("間隔", 5.0)];
        let inner = instance(door, turned, &[("幅", number(77.0))]);
        let pair = vec![direct.clone(), inner];
        let pair = define(&mut doc, &name, pair, gap, &[(0, Slot::InstanceX, "間隔")]);
        let entities = [
            direct,
            instance(pair, at, &[]),
            instance(pair, turned, &[("間隔", number(80.0))]),
        ];
        let entities = entities.map(|g| Entity::new(g, LayerId::ZERO));
        doc.apply(Box::new(AddEntities::many("INSERT", entities.to_vec())))
            .unwrap();
    }
    // 扉は、幅 3 通り × (そのまま・反転・反転と半幅) と、幅 77。組は 18 個が 2 通りずつ。
    assert_eq!(block_names_after_round_trip(&doc).len(), 3 * 3 + 1 + 18 * 2);
}

/// 大文字と小文字だけが違う名前のコンポーネントが、開いたときに 1 つの形にまとまらない。
#[test]
fn names_that_differ_only_in_case_do_not_merge_shapes() {
    let mut doc = Document::new();
    // `ø` と `Ø` は cp932 に無いので、ファイルの中では `\U+00F8` と `\U+00D8`。
    for (name, length) in [("穴ø10", 200.0), ("穴Ø10", 300.0)] {
        let hole = vec![line(p(0.0, 0.0), p(length, 0.0))];
        let hole = define(&mut doc, name, hole, Vec::new(), &[]);
        place(&mut doc, hole, &[]);
    }
    assert_eq!(block_names_after_round_trip(&doc), ["穴ø10", "穴Ø10_2"]);
}

/// 既定値を後から変えた定義も、値を変えていない配置が画面と同じ形になる。
#[test]
fn a_changed_default_is_written_as_seen_on_screen() {
    let mut doc = Document::new();
    let door = define_door(&mut doc, "扉", 4.0);
    let mut params = doc.definitions().get(door).unwrap().params.clone();
    params[0].default = parse("300").unwrap();
    doc.apply(Box::new(SetDefinitionParams::new("P", door, params)))
        .unwrap();
    place(&mut doc, door, &[]);
    assert!(same(&shapes(&doc)[0][0], &line(p(0.0, 0.0), p(300.0, 0.0))));
    assert_eq!(block_names_after_round_trip(&doc), ["扉"]);
}

/// 足すブロックは、使われている形ごとに 1 つ。値を変えていなければ 1 つも足さない。
#[test]
fn one_block_for_each_shape_in_use() {
    let mut doc = Document::new();
    let door = define_door(&mut doc, "扉", 4.0);
    // どれも元と同じ形: 値なし・既定値と同じ値・形に効かない値・範囲の外の値。
    for values in [
        &[][..],
        &[("幅", number(4.0))],
        &[("種別", open_kind())],
        &[("幅", number(5000.0))],
    ] {
        place(&mut doc, door, values);
    }
    assert_eq!(block_names_after_round_trip(&doc), ["扉"]);

    for _ in 0..10 {
        place(&mut doc, door, &[("幅", number(300.0))]);
    }
    // 形に効かない値だけが違うものも、同じブロックを指す。
    place(
        &mut doc,
        door,
        &[("幅", number(300.0)), ("種別", open_kind())],
    );
    assert_eq!(block_names_after_round_trip(&doc), ["扉", "扉_幅300"]);

    // 使われなくなった形は書かない。
    let ids = doc.entities().ids().collect();
    doc.apply(Box::new(DeleteEntities::new("ERASE", ids)))
        .unwrap();
    assert_eq!(block_names_after_round_trip(&doc), ["扉"]);
}

/// 値を変えた形のブロックは、定義の順のまま元の形のすぐ後ろに置き、変えた値を名前に足す。
#[test]
fn block_names_say_which_values_were_changed() {
    let mut doc = Document::new();
    let door = define_door(&mut doc, "扉", 4.0);
    let long = define_door(&mut doc, "とても長い名前のコンポーネント", 4.0);
    define_door(&mut doc, "扉 幅12.5", 4.0);
    let flip = ("反転", Value::Bool(true));
    let width = |w| ("幅", number(w));
    let below_300 = 300.0 - 300.0 * f64::EPSILON;
    assert!(below_300 < 300.0);
    for values in [
        &[width(300.0)][..],
        std::slice::from_ref(&flip),
        // 宣言の順に並ぶ（上書きは名前の順に入っている）。
        &[flip.clone(), width(300.0), ("半幅", number(7.0))],
        // 300 と見分けられない値も、形は違う。
        &[width(below_300)],
        // 「扉_幅12.5」は、ほかの定義の名前。
        &[width(12.5)],
        &[("半幅", number(-0.000_01))],
    ] {
        place(&mut doc, door, values);
    }
    let kinds = vec!["引違い".to_owned(), "開き".to_owned()];
    let kind = ParamDecl::choice("種別", kinds).unwrap();
    let swing = (0, Slot::LineBy, "if 種別 == '開き' then 1 else 0");
    let window = vec![line(p(0.0, 0.0), p(1.0, 0.0))];
    let window = define(&mut doc, "窓", window, vec![kind], &[swing]);
    place(&mut doc, window, &[("種別", open_kind())]);
    // 31 バイトを超える名前になるなら、番号だけにする。
    place(&mut doc, long, &[width(300.0)]);
    place(&mut doc, long, &[width(301.0)]);
    assert_eq!(
        block_names_after_round_trip(&doc),
        [
            "扉",
            "扉_幅300",
            "扉_反転真",
            "扉_幅300_反転真_半幅7",
            "扉_幅300_2",
            "扉_幅12.5_2",
            "扉_半幅-0.00001",
            "とても長い名前のコンポーネント",
            "とても長い名前のコンポーネント_2",
            "とても長い名前のコンポーネント_3",
            "扉_幅12.5",
            "窓",
            "窓_種別開き",
        ]
    );
}

// ---- 文字（ADR-0074） ----------------------------------------------------------

fn with_texts(texts: impl IntoIterator<Item = Text>) -> Document {
    let mut doc = Document::new();
    let texts = texts.into_iter().map(Geometry::Text);
    let entities = texts.map(|text| Entity::new(text, LayerId::ZERO)).collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .unwrap();
    doc
}

/// 書き出したファイルの、`TEXT` ごとのグループコードと値。
fn written_texts(file: &str) -> Vec<HashMap<i32, String>> {
    let mut texts: Vec<HashMap<i32, String>> = Vec::new();
    let mut in_text = false;
    for (code, value) in pairs(file) {
        if code == 0 {
            in_text = value == "TEXT";
            if in_text {
                texts.push(HashMap::new());
            }
        } else if in_text {
            texts.last_mut().unwrap().insert(code, value.to_owned());
        }
    }
    texts
}

fn point(text: &HashMap<i32, String>, x: i32) -> Point2 {
    p(text[&x].parse().unwrap(), text[&(x + 10)].parse().unwrap())
}

/// 1 行の文字は、9 通りの揃えと基準点がそのまま書かれる。
#[test]
fn a_single_line_keeps_its_alignment() {
    for (h, code_h) in [
        (HAlign::Left, "0"),
        (HAlign::Center, "1"),
        (HAlign::Right, "2"),
    ] {
        for (v, code_v) in [
            (VAlign::Baseline, "0"),
            (VAlign::Middle, "2"),
            (VAlign::Top, "3"),
        ] {
            let text = Text {
                rotation: 0.5,
                align: TextAlign::new(h, v),
                width_factor: 0.8,
                ..Text::new(p(3.0, 4.0), 2.5, "Room 1")
            };
            let start = text.to_model(text.layout().lines[0].origin);
            let report = write::write_to_string(&with_texts([text.clone()]));
            assert!(report.warnings.is_empty(), "{:?}", report.warnings);
            let [written] = &written_texts(&report.text)[..] else {
                panic!("TEXT は 1 つのはず");
            };
            assert!(eq_len(point(written, 10).dist(start), 0.0), "{h:?} {v:?}");
            let code = |c| written.get(&c).map_or("0", String::as_str);
            assert_eq!((code(72), code(73)), (code_h, code_v));
            // 左揃え・ベースラインのほかは、基準点を 11 / 21 から読む。
            let anchor = if (code_h, code_v) == ("0", "0") {
                10
            } else {
                11
            };
            assert!(
                eq_len(point(written, anchor).dist(text.position), 0.0),
                "{h:?} {v:?}"
            );
            assert_eq!(written[&1], "Room 1");
            for (c, want) in [(40, 2.5), (41, 0.8), (50, 0.5_f64.to_degrees())] {
                assert!(
                    eq_len(written[&c].parse().unwrap(), want),
                    "{c}: {}",
                    written[&c]
                );
            }
        }
    }
}

/// 何行もある文字は、見える行ごとの `TEXT` になる。場所は画面の行と同じで、番号は重ならない。
#[test]
fn every_line_is_written_where_it_is_drawn() {
    let note = Text {
        rotation: 0.5,
        align: TextAlign::new(HAlign::Right, VAlign::Middle),
        wrap_width: Some(9.0),
        ..Text::new(p(30.0, 4.0), 2.0, "aaaa bbbb\n\nc")
    };
    let doc = with_texts([note.clone(), Text::new(p(0.0, 0.0), 1.0, "x")]);
    let report = write::write_to_string(&doc);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("何行もある文字 1 個"));
    let written = written_texts(&report.text);
    let layout = note.layout();
    let rows: Vec<_> = layout
        .lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(written.len(), 4);
    for (row, text) in rows.iter().zip(&written) {
        assert_eq!(text[&1], row.text);
        assert!(eq_len(point(text, 10).dist(note.to_model(row.origin)), 0.0));
        // 右揃えの基準点は、行の右端。
        let end = note.to_model(Point2::new(0.0, row.origin.y));
        assert!(eq_len(point(text, 11).dist(end), 0.0));
        assert_eq!((&text[&72][..], &text[&73][..]), ("2", "0"));
    }
    let handles: HashSet<_> = written.iter().map(|t| t[&5].as_str()).collect();
    assert_eq!(handles.len(), 4);
    let seed = pairs(&report.text)
        .into_iter()
        .find(|(c, _)| *c == 5)
        .unwrap();
    let number = |v: &str| u64::from_str_radix(v, 16).unwrap();
    assert!(handles.iter().all(|h| number(h) < number(seed.1)));
}

/// 中身は名前と同じ文字コードで書く。読む側が別の字に直す並びは、もとの字のまま読まれるように書く。
#[test]
fn contents_use_the_code_page_and_escapes() {
    for (content, want, page) in [
        ("100%", "100%", None),
        ("φ30 ±0.5", "φ30 %%p0.5", Some("ANSI_932")),
        ("45° ⌀8", "45%%d %%c8", None),
        ("%%d", "%%%%%%d", None),
        ("5%°", "5%%%%%d", None),
        ("a^b", "a^ b", None),
        (r"\U+5BF8 C:\x", r"\U+005CU+5BF8 C:\x", None),
        // どの文字コードにも無い字。
        ("寸𠮷", r"寸\U+D842\U+DFB7", Some("ANSI_932")),
    ] {
        let report = write::write_to_string(&with_texts([Text::new(p(0.0, 0.0), 1.0, content)]));
        let written = written_texts(&report.text);
        assert_eq!(written[0][&1], want, "{content}");
        let all = pairs(&report.text);
        let at = all.iter().position(|(_, v)| *v == "$DWGCODEPAGE");
        assert_eq!(at.map(|i| all[i + 1].1), page, "{content}");
    }
}

/// 書体の表は、文字が（コンポーネントの中にだけでも）あるときに書く。反転した部品の文字は知らせる。
#[test]
fn texts_inside_components_are_written() {
    let mut doc = Document::new();
    let label = Entity::new(
        Geometry::Text(Text::new(p(1.0, 0.0), 1.0, "Door")),
        LayerId::ZERO,
    );
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "Door",
        p(0.0, 0.0),
        vec![label],
    )))
    .unwrap();
    let door = doc.definitions().by_name("Door").unwrap();
    for flipped in [false, true] {
        let at = Placement::new(p(5.0, 0.0), 0.0, 1.0, flipped).unwrap();
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            door,
            at,
            LayerId::ZERO,
        )))
        .unwrap();
    }
    let report = write::write_to_string(&doc);
    assert_eq!(written_texts(&report.text).len(), 1);
    assert_eq!(
        report.text.matches("\nSTYLE\n").count(),
        2,
        "{}",
        report.text
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("反転して置いたコンポーネント 1 個"));
    assert!(!write::write_to_string(&plain()).text.contains("STYLE"));
}

/// 1 行が R12 の上限（書くときの文字コードで 255 バイト）を超えると知らせる。折り返せば収まる。
#[test]
fn rows_over_the_limit_are_reported() {
    // シフト JIS では 1 字 2 バイト、無い字は `\U+XXXX`。
    for (content, wrap_width, is_long) in [
        ("x".repeat(255), None, false),
        ("x".repeat(256), None, true),
        ("図".repeat(127), None, false),
        ("図".repeat(128), None, true),
        ("한".repeat(37), None, true),
        ("図".repeat(128), Some(100.0), false),
    ] {
        let text = Text {
            wrap_width,
            ..Text::new(p(0.0, 0.0), 1.0, content.as_str())
        };
        let warnings = write::write_to_string(&with_texts([text])).warnings;
        let reported = warnings.iter().any(|w| w.contains("長い行 1 本"));
        assert_eq!(reported, is_long, "{content} {warnings:?}");
    }
}

// ---- 寸法（ADR-0068） ----------------------------------------------------------

fn dimension(shape: DimShape) -> Dimension {
    Dimension::new(shape, DimStyle::default())
}

/// 画面に出る寸法の数字と、その場所・高さ・向き。
fn labels(doc: &Document) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for geom in shapes(doc).into_iter().flatten() {
        let text = match geom {
            Geometry::Dimension(d) => d.parts().text,
            Geometry::Text(text) => text,
            _ => continue,
        };
        let (at, up) = (text.position, Vec2::from_angle(text.rotation));
        let numbers = [at.x, at.y, text.height, up.x, up.y];
        // `-0.000` と `0.000` を分けない。
        let numbers = numbers.map(|v| format!("{:.5}", v + 0.0).replace("-0.00000", "0.00000"));
        out.push((text.content, numbers.join(" ")));
    }
    out
}

/// (`x`, 0) から幅 50 の、水平な寸法。
fn width_50(x: f64) -> Dimension {
    dimension(DimShape::Linear {
        a: p(x, 0.0),
        b: p(x + 50.0, 0.0),
        angle: Some(0.0),
        line_at: p(x, 10.0),
    })
}

fn boxed(d: Dimension) -> Geometry {
    Geometry::Dimension(Box::new(d))
}

/// 書き出したファイルの `kind` ごとのグループコードと値。
fn records(file: &str, kind: &str) -> Vec<HashMap<i32, String>> {
    let mut found: Vec<HashMap<i32, String>> = Vec::new();
    let mut is_in = false;
    for (code, value) in pairs(file) {
        if code == 0 {
            is_in = value == kind;
            if is_in {
                found.push(HashMap::new());
            }
        } else if is_in {
            found.last_mut().unwrap().insert(code, value.to_owned());
        }
    }
    found
}

/// 測る点と種類を書くので、ほかの CAD でも寸法として読める。同じ見た目は 1 つの `DIMSTYLE` を使う。
#[test]
fn dimensions_are_written_with_their_points_and_style() {
    let (vertex, a, b) = (p(0.0, 0.0), p(20.0, 0.0), p(0.0, 20.0));
    let mut noted = width_50(0.0);
    noted.text = Some("4-<> 穴\nあけ".to_owned());
    noted.text_at = Some(p(10.0, 10.0));
    let mut large = dimension(DimShape::Radius {
        center: p(1.0, 2.0),
        on: p(11.0, 2.0),
    });
    large.style.scale = 100.0;
    let angular = |arc_at| {
        dimension(DimShape::Angular {
            vertex,
            a,
            b,
            arc_at,
        })
    };
    let dims = [
        noted,
        dimension(DimShape::Linear {
            a: p(0.0, 0.0),
            b: p(30.0, 40.0),
            angle: None,
            line_at: p(-8.0, 6.0),
        }),
        large,
        dimension(DimShape::Diameter {
            center: p(1.0, 2.0),
            on: p(11.0, 2.0),
        }),
        angular(p(10.0, 10.0)),
        angular(p(-10.0, -10.0)),
    ];
    let mut doc = Document::new();
    let entities = dims.map(|d| Entity::new(boxed(d), LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("TEST", entities.to_vec())))
        .unwrap();
    let report = write::write_to_string(&doc);
    let found = records(&report.text, "DIMENSION");
    let kinds: Vec<&str> = found.iter().map(|d| d[&70].as_str()).collect();
    assert_eq!(kinds, ["128", "1", "4", "3", "5", "5"]);
    let blocks: Vec<&str> = found.iter().map(|d| d[&2].as_str()).collect();
    assert_eq!(blocks, ["*D1", "*D2", "*D3", "*D4", "*D5", "*D6"]);
    let styles: Vec<&str> = found.iter().map(|d| d[&3].as_str()).collect();
    assert_eq!(
        styles,
        ["YMCAD", "YMCAD", "YMCAD_2", "YMCAD", "YMCAD", "YMCAD"]
    );
    assert_eq!(found[0][&1], "4-<> 穴\\Pあけ");
    assert!(!found[1].contains_key(&1), "値は測らせる");
    for (at, code, want) in [
        (0, 10, p(50.0, 10.0)),
        (0, 14, p(50.0, 0.0)),
        (1, 10, p(22.0, 46.0)),
        (1, 13, p(0.0, 0.0)),
        (2, 10, p(1.0, 2.0)),
        (2, 15, p(11.0, 2.0)),
        (3, 10, p(-9.0, 2.0)),
        (3, 15, p(11.0, 2.0)),
        // 角度は、弧の始まりの側から反時計回りに書く。
        (4, 13, a),
        (4, 14, b),
        (5, 13, b),
        (5, 14, a),
    ] {
        let got = point(&found[at], code);
        assert!(got.eq_tol(want), "{at} の {code}: {got:?}");
    }
    let table = records(&report.text, "DIMSTYLE");
    let scales = table.iter().map(|s| s[&40].parse::<f64>().unwrap());
    assert_eq!(scales.collect::<Vec<_>>(), [1.0, 100.0]);
    assert!(report.warnings.iter().any(|w| w.contains("寸法 6 個")));

    // 絵のブロックには、画面と同じ線が入っている。
    let loaded = read::read_from_bytes(&report.bytes()).unwrap().0.document;
    let (before, after) = (doc.bbox(), loaded.bbox());
    assert!(eq_len(before.min.x, after.min.x) && eq_len(before.max.y, after.max.y));
}

/// 倍率つきで置いたコンポーネント（入れ子も）の中の寸法が、画面と同じ数字と文字の大きさになる。
#[test]
fn dimensions_in_scaled_components_look_the_same() {
    let mut doc = Document::new();
    let inner = define(&mut doc, "in", vec![boxed(width_50(0.0))], vec![], &[]);
    let at = |x, scale| Placement::new(p(x, 0.0), 0.3, scale, false).unwrap();
    let nested = vec![
        instance(inner, at(0.0, 3.0), &[]),
        instance(inner, at(200.0, 0.5), &[]),
        line(p(0.0, 0.0), p(1.0, 0.0)),
    ];
    let outer = define(&mut doc, "out", nested, vec![], &[]);
    for placed in [
        instance(outer, at(0.0, 1.0), &[]),
        instance(outer, at(500.0, 2.0), &[]),
        instance(inner, at(900.0, 1.0), &[]),
        instance(inner, at(900.0, 6.0), &[]),
    ] {
        let entity = Entity::new(placed, LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("INSERT", entity)))
            .unwrap();
    }
    let before = labels(&doc);
    let values: Vec<&str> = before.iter().map(|(v, _)| v.as_str()).collect();
    assert_eq!(values, ["150", "25", "300", "50", "50", "300"]);
    let report = write::write_to_string(&doc);
    let loaded = read::read_from_bytes(&report.bytes()).unwrap().0.document;
    let after = labels(&loaded);
    let content = |list: &[(String, String)]| -> Vec<String> {
        list.iter().map(|(v, _)| v.clone()).collect()
    };
    assert_eq!(content(&before), content(&after));
    assert_eq!(before, after);
}

/// 回して置いたコンポーネントの中の数字も、開き直すと画面と同じ場所・同じ向きになる（逆さまの 66 は 99 に
/// 読める）。絵の変わらない向きでは、ブロックを増やさない。
#[test]
fn dimensions_in_turned_components_read_the_same_way() {
    let mut doc = Document::new();
    let mut radius = dimension(DimShape::Radius {
        center: p(0.0, 0.0),
        on: p(4.0, 0.0),
    });
    radius.text_at = Some(p(9.0, 5.0));
    let flat = define(&mut doc, "flat", vec![boxed(width_50(0.0))], vec![], &[]);
    let leader = define(&mut doc, "leader", vec![boxed(radius)], vec![], &[]);
    let at = |x, turn: f64, scale, flipped| {
        Placement::new(p(x, 0.0), turn.to_radians(), scale, flipped).unwrap()
    };
    let nested = vec![
        instance(flat, at(0.0, 170.0, 1.0, false), &[]),
        instance(leader, at(60.0, 0.0, 1.0, false), &[]),
    ];
    let outer = define(&mut doc, "outer", nested, vec![], &[]);
    let turns = [
        0.0, 20.0, 89.0, 90.0, 91.0, 170.0, 180.0, 269.0, 270.0, 271.0,
    ];
    let mut x = 0.0;
    let mut place = |doc: &mut Document, definition, turn, scale, flipped| {
        x += 500.0;
        let geom = instance(definition, at(x, turn, scale, flipped), &[]);
        let entity = Entity::new(geom, LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("INSERT", entity)))
            .unwrap();
    };
    for turn in turns {
        place(&mut doc, flat, turn, 1.0, false);
    }
    let blocks = |doc: &Document| {
        let file = write::write_to_string(doc).text;
        let names = records(&file, "BLOCK").into_iter().map(|b| b[&2].clone());
        names.filter(|n| n.starts_with("FLAT")).collect::<Vec<_>>()
    };
    let is_same_when_opened = |doc: &Document| {
        let report = write::write_to_string(doc);
        let loaded = read::read_from_bytes(&report.bytes()).unwrap().0.document;
        assert_eq!(labels(doc), labels(&loaded));
    };
    is_same_when_opened(&doc);
    assert_eq!(blocks(&doc), ["FLAT", "FLAT_R180"]);
    for turn in turns {
        place(&mut doc, leader, turn, 1.0, false);
        place(&mut doc, outer, turn, 2.0, false);
    }
    is_same_when_opened(&doc);

    // 反転したものは、ほかの CAD では字が裏返るので向きを直さない。数字は残らず書く。
    for turn in turns {
        place(&mut doc, outer, turn, 2.0, true);
    }
    let report = write::write_to_string(&doc);
    let loaded = read::read_from_bytes(&report.bytes()).unwrap().0.document;
    let numbers = |doc: &Document| labels(doc).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
    assert_eq!(numbers(&doc), numbers(&loaded));
}

/// 横と縦の寸法がある部品を 10 度ずつ回して並べても、ブロックは違う絵の数（4 つ）だけ。
#[test]
fn turned_components_with_the_same_picture_share_a_block() {
    let mut doc = Document::new();
    let upright = dimension(DimShape::Linear {
        a: p(0.0, 0.0),
        b: p(0.0, 30.0),
        angle: Some(FRAC_PI_2),
        line_at: p(-10.0, 0.0),
    });
    let both = vec![boxed(width_50(0.0)), boxed(upright)];
    let part = define(&mut doc, "part", both, vec![], &[]);
    let inside = Placement::new(p(5.0, 5.0), 0.0, 1.0, false).unwrap();
    let nested = define(
        &mut doc,
        "nest",
        vec![instance(part, inside, &[])],
        vec![],
        &[],
    );
    for step in 0..36 {
        let turn = (10.0 * f64::from(step)).to_radians();
        for (y, definition) in [(0.0, part), (500.0, nested)] {
            let at = Placement::new(p(200.0 * f64::from(step), y), turn, 1.0, false).unwrap();
            let entity = Entity::new(instance(definition, at, &[]), LayerId::ZERO);
            doc.apply(Box::new(AddEntities::one("INSERT", entity)))
                .unwrap();
        }
    }
    let report = write::write_to_string(&doc);
    for name in ["PART", "NEST"] {
        let blocks = records(&report.text, "BLOCK").into_iter();
        let count = blocks.filter(|b| b[&2].starts_with(name)).count();
        assert_eq!(count, 4, "{name}");
    }
    let loaded = read::read_from_bytes(&report.bytes()).unwrap().0.document;
    assert_eq!(labels(&doc), labels(&loaded));
}
