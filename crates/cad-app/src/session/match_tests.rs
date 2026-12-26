//! MATCHPROP（見た目を写す）の `Session` での振る舞い（Issue #129、ADR-0088）。

use super::*;
use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteEntities, InsertInstance,
    SetBinding, SetDefinitionParams, SetLayerProperties,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::geom::{Hatch, HatchFill, HatchLine, Line, Polyline};
use cad_core::text::Text;
use cad_core::{AciColor, ColorSpec, LayerId};

const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(y: f64) -> Geometry {
    Geometry::Line(Line::new(p(0.0, y), p(10.0, y)))
}

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), false, PICK, doc, &mut selection::ScanAll);
}

fn apply(doc: &mut Document, cmd: impl cad_core::Command + 'static) {
    doc.apply(Box::new(cmd)).expect("下ごしらえ");
}

/// レイヤ「壁」（赤の図形色）の 1 つ目と、レイヤ 0 の残り。
fn drawing(geoms: Vec<Geometry>) -> (Session, Document, Vec<EntityId>, LayerId) {
    let mut doc = Document::new();
    apply(&mut doc, AddLayer::new("壁", AciColor::RED));
    let wall = doc.layers().by_name("壁").expect("ある");
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let mut entities: Vec<Entity> = entities.collect();
    entities[0].layer = wall;
    entities[0].color = ColorSpec::Aci(AciColor(3));
    apply(&mut doc, AddEntities::many("TEST", entities));
    let ids = doc.entities().ids().collect();
    (Session::new(), doc, ids, wall)
}

fn looks(doc: &Document) -> Vec<(LayerId, ColorSpec)> {
    let all = doc.entities().iter();
    all.map(|(_, e)| (e.layer, e.color)).collect()
}

fn last(s: &Session, kind: LineKind) -> Option<&str> {
    let lines = s.cmdline.history();
    let last = lines.filter(|l| l.kind == kind).last();
    last.map(|l| l.text.as_str())
}

/// 続けて写せて、`Ctrl+Z` で 1 つずつ戻る。もう同じ見た目のものと元は、乗せたときも、クリックしても断る。
#[test]
fn the_look_is_copied_one_after_another() {
    let (mut s, mut doc, _, wall) = drawing(vec![line(0.0), line(5.0), line(10.0)]);
    let green = ColorSpec::Aci(AciColor(3));
    let plain = (LayerId::ZERO, ColorSpec::ByLayer);
    feed(&mut s, &mut doc, "MA");
    click(&mut s, &mut doc, 5.0, 0.0);
    assert_eq!(s.held_parts(&doc).len(), 1, "元に印");

    let target = |s: &Session, doc: &Document, y| {
        s.click_target(p(5.0, y), PICK, false, doc, &mut selection::ScanAll)
    };
    let to = target(&s, &doc, 5.0);
    let note = s.entity_note(&to, &doc);
    assert_eq!(note.as_deref(), Some("レイヤ「壁」に移る"));
    click(&mut s, &mut doc, 5.0, 5.0);
    click(&mut s, &mut doc, 5.0, 10.0);
    assert_eq!(looks(&doc), [(wall, green); 3]);

    let revision = doc.revision();
    for (y, why) in [
        (5.0, "もう同じ見た目です"),
        (0.0, "写す元の図形です。写す相手をクリックしてください"),
    ] {
        let to = target(&s, &doc, y);
        let shown = s.entity_preview(&to, &doc, &mut Boundaries::default());
        assert_eq!(shown, Err(why.to_owned()));
        click(&mut s, &mut doc, 5.0, y);
        assert_eq!(last(&s, LineKind::Error), Some(why));
    }
    assert_eq!(doc.revision(), revision, "変更にしない");

    feed(&mut s, &mut doc, "UNDO");
    assert_eq!(looks(&doc), [(wall, green), (wall, green), plain]);
    assert_eq!(s.active_command(), Some("MATCHPROP"), "続けられる");
}

/// 元が無くなった後は、乗せたときも、そのことを言う。
#[test]
fn a_lost_source_is_named_as_the_reason() {
    let (mut s, mut doc, ids, _) = drawing(vec![line(0.0), line(5.0)]);
    feed(&mut s, &mut doc, "MA");
    click(&mut s, &mut doc, 5.0, 0.0);
    apply(&mut doc, DeleteEntities::new("ERASE", vec![ids[0]]));
    let why = "写す元の図形が無くなりました";
    let to = s.click_target(p(5.0, 5.0), PICK, false, &doc, &mut selection::ScanAll);
    let shown = s.entity_preview(&to, &doc, &mut Boundaries::default());
    assert_eq!(shown, Err(why.to_owned()));
    click(&mut s, &mut doc, 5.0, 5.0);
    assert_eq!(s.active_command(), None);
    assert!(last(&s, LineKind::Error).is_some_and(|l| l.contains(why)));
}

/// 囲むとまとめて写り、1 回で戻る。グループの仲間でも、囲まなかったものは変えない。
#[test]
fn a_window_copies_to_everything_inside_at_once() {
    let ys = [0.0, 5.0, 10.0, 30.0];
    let (mut s, mut doc, ids, wall) = drawing(ys.map(line).to_vec());
    let pair = vec![ids[2], ids[3]];
    apply(&mut doc, CreateGroup::new("GROUP", "組", pair));
    let before = looks(&doc);
    // 先に選んであれば、それが元。
    s.selection.insert(ids[0]);
    feed(&mut s, &mut doc, "MA");
    assert!(s.wants_window(), "{}", s.prompt());

    let around = Aabb::new(p(-1.0, -1.0), p(11.0, 11.0));
    s.handle_rect_select(around, WindowMode::Window, false, &mut doc);
    let layers: Vec<LayerId> = looks(&doc).iter().map(|(layer, _)| *layer).collect();
    assert_eq!(layers, [wall, wall, wall, LayerId::ZERO]);
    assert_eq!(last(&s, LineKind::Info), Some("2 個に見た目を写しました"));

    let revision = doc.revision();
    s.handle_rect_select(around, WindowMode::Window, false, &mut doc);
    let why = "囲んだ所に、見た目の変わる図形はありません";
    assert_eq!(last(&s, LineKind::Error), Some(why));
    assert_eq!(doc.revision(), revision);
    feed(&mut s, &mut doc, "UNDO");
    assert_eq!(looks(&doc), before);
}

/// 同じ種類なら、文字の大きさ・寸法の見た目・塗りの模様も写る。中身・位置・向きと、寸法に出る数は変わらない。
#[test]
fn the_same_kinds_also_share_their_sizes() {
    let text = |y: f64, height: f64, content: &str| {
        let mut text = Text::new(p(0.0, y), height, content);
        text.rotation = y;
        text
    };
    let dimension = |y: f64, style: DimStyle| {
        let shape = DimShape::Linear {
            a: p(100.0, y),
            b: p(130.0, y),
            angle: None,
            line_at: p(100.0, y + 10.0),
        };
        Box::new(Dimension::new(shape, style))
    };
    let hatch = |x: f64, fill: HatchFill| Hatch {
        loops: vec![Polyline::rectangle(p(x, 0.0), p(x + 10.0, 10.0))],
        fill,
    };
    let big = DimStyle {
        text_height: 7.0,
        measure_factor: 2.0,
        ..DimStyle::default()
    };
    let lines = HatchFill::Lines(vec![HatchLine::parallel(p(0.0, 0.0), 1.0, 2.0)]);
    let (mut s, mut doc, ids, _) = drawing(vec![
        Geometry::Text(text(0.0, 5.0, "元")),
        Geometry::Text(text(1.0, 2.0, "相手")),
        Geometry::Dimension(dimension(0.0, big)),
        Geometry::Dimension(dimension(50.0, DimStyle::default())),
        Geometry::Hatch(hatch(200.0, lines.clone())),
        Geometry::Hatch(hatch(300.0, HatchFill::Solid)),
    ]);
    for pair in ids.chunks(2) {
        s.selection.clear();
        s.selection.insert(pair[0]);
        feed(&mut s, &mut doc, "MA");
        let everything = Aabb::new(p(-900.0, -900.0), p(900.0, 900.0));
        s.handle_rect_select(everything, WindowMode::Crossing, false, &mut doc);
        s.cancel();
    }
    let geom = |i: usize| doc.entities().get(ids[i]).expect("ある").geom.clone();
    assert_eq!(geom(1), Geometry::Text(text(1.0, 5.0, "相手")));
    let same_number = DimStyle {
        measure_factor: 1.0,
        ..big
    };
    assert_eq!(geom(3), Geometry::Dimension(dimension(50.0, same_number)));
    assert_eq!(geom(5), Geometry::Hatch(hatch(300.0, lines)));
}

/// 元はロックしたレイヤの図形でもよい。相手にはならず、写してロックしたレイヤに入ったら、そう言う。
#[test]
fn locked_layers_can_only_be_copied_from() {
    let (mut s, mut doc, _, wall) = drawing(vec![line(0.0), line(5.0)]);
    apply(&mut doc, SetLayerProperties::new(wall).locked(true));
    feed(&mut s, &mut doc, "MA");
    click(&mut s, &mut doc, 5.0, 0.0);
    click(&mut s, &mut doc, 5.0, 5.0);
    assert_eq!(looks(&doc)[1].0, wall);
    let note = "ロックしたレイヤ「壁」に入ったので、選べなくなりました";
    assert_eq!(last(&s, LineKind::Warning), Some(note));

    // 今度はレイヤ 0 の線が元。ロックしたほうは、囲んでも変わらない。
    feed(&mut s, &mut doc, "UNDO");
    s.cancel();
    feed(&mut s, &mut doc, "MA");
    click(&mut s, &mut doc, 5.0, 5.0);
    let before = doc.revision();
    let everything = Aabb::new(p(-9.0, -9.0), p(90.0, 90.0));
    s.handle_rect_select(everything, WindowMode::Crossing, false, &mut doc);
    assert_eq!(doc.revision(), before);
}

/// コンポーネントの編集中は、式で決まる文字の高さを変えない。ほかの見た目は写す。
#[test]
fn a_height_driven_by_an_expression_is_kept() {
    let text = |y: f64, height: f64| {
        let text = Text::new(p(0.0, y), height, "字");
        Entity::new(Geometry::Text(text), LayerId::ZERO)
    };
    let mut doc = Document::new();
    let mut source = text(0.0, 5.0);
    source.color = ColorSpec::Aci(AciColor(3));
    let contents = vec![source, text(20.0, 10.0)];
    apply(
        &mut doc,
        DefineComponent::new("B", "札", Point2::ORIGIN, contents),
    );
    let def = doc.definitions().by_name("札").expect("札");
    let params = vec![ParamDecl::number("高さ", 10.0)];
    apply(&mut doc, SetDefinitionParams::new("P", def, params));
    let height = cad_core::expr::parse("高さ").expect("式");
    let bound = Binding::new(1, Slot::TextHeight, height);
    apply(&mut doc, SetBinding::new("B", def, bound));
    let at = Placement::at(Point2::ORIGIN);
    apply(&mut doc, InsertInstance::new("I", def, at, LayerId::ZERO));

    let mut s = Session::new();
    feed(&mut s, &mut doc, "EDITCOMP");
    click(&mut s, &mut doc, 2.0, 2.0);
    assert!(s.editing().is_some(), "前提: 編集に入った");
    feed(&mut s, &mut doc, "MA");
    click(&mut s, &mut doc, 2.0, 2.0);
    let around = Aabb::new(p(-9.0, 15.0), p(90.0, 90.0));
    s.handle_rect_select(around, WindowMode::Crossing, false, &mut doc);
    let changed = doc.entities().iter().map(|(_, e)| e);
    let changed = changed.filter(|e| e.color == ColorSpec::Aci(AciColor(3)));
    let heights: Vec<f64> = changed
        .filter_map(|e| match &e.geom {
            Geometry::Text(t) => Some(t.height),
            _ => None,
        })
        .collect();
    assert_eq!(heights, [5.0, 10.0]);
    let note = "文字 1 つの高さは、式で決まっているのでそのままです";
    assert_eq!(last(&s, LineKind::Warning), Some(note));
}
