//! コンポーネントのパネルで、値を引いて変える（Issue #155）。離すまで図面は変わらず、取り消しは 1 回。

use cad_core::command::{
    AddEntities, DefineComponent, DeleteEntities, InsertInstance, SetBinding, SetDefinitionParams,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::expr::{parse, Value};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Command, Entity, EntityId, Geometry, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::button;
use super::{app_with_dynamic, frame, hover, press, settle, CadApp, P1};
use crate::properties_panel::STALE_NOTE;
use crate::render::PREVIEW_COLOR;

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

fn apply(h: &mut Harness<'_, CadApp>, command: impl Command + 'static) {
    let app = h.state_mut();
    app.session.apply_external(Box::new(command), &mut app.doc);
}

/// 線 1 本の部品を 2 つ置いて選んだところ。`幅`（100）が線の右の端の X、`高`（50、0 から 200）が Y を決める。
fn placed(dynamic: bool) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app_with_dynamic(dynamic);
    hover(&mut h, P1);
    let line = Line::new(Point2::ORIGIN, Point2::new(100.0, 50.0));
    let leaf = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![leaf]);
    apply(&mut h, define);
    let def = h.state().doc.definitions().by_name("部品").expect("定義");
    let params = vec![
        ParamDecl::number("幅", 100.0),
        ParamDecl::number("高", 50.0).with_range(0.0, 200.0),
    ];
    apply(&mut h, SetDefinitionParams::new("PARAM", def, params));
    for (slot, name) in [(Slot::LineBx, "幅"), (Slot::LineBy, "高")] {
        let bind = Binding::new(0, slot, parse(name).expect("式"));
        apply(&mut h, SetBinding::new("BIND", def, bind));
    }
    for y in [0.0, 300.0] {
        let at = Placement::at(Point2::new(0.0, y));
        apply(
            &mut h,
            InsertInstance::new("INSERT", def, at, LayerId::ZERO),
        );
    }
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    app.component_panel.toggle();
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

/// `幅` の数値の欄か、`高` のつまみ。
fn field(h: &Harness<'_, CadApp>, slides: bool) -> egui::Pos2 {
    if slides {
        return h.get_by_role(Role::Slider).rect().center();
    }
    let mut fields = h.query_all_by_role(Role::SpinButton);
    let found = fields.find(|n| n.value().is_some_and(|v| v.starts_with("100")));
    found.expect("幅の欄").rect().center()
}

/// 押して、離さずに右へ `steps` 回動かす。
fn pull(h: &mut Harness<'_, CadApp>, from: egui::Pos2, steps: usize) -> egui::Pos2 {
    frame(
        h,
        [egui::Event::PointerMoved(from), button(from, PRIMARY, true)],
    );
    pull_on(h, from, steps)
}

fn pull_on(h: &mut Harness<'_, CadApp>, from: egui::Pos2, steps: usize) -> egui::Pos2 {
    let mut at = from;
    for _ in 0..steps {
        at.x += 4.0;
        frame(h, [egui::Event::PointerMoved(at)]);
    }
    at
}

fn release(h: &mut Harness<'_, CadApp>, at: egui::Pos2) {
    frame(h, [button(at, PRIMARY, false)]);
    settle(h);
}

fn values(h: &Harness<'_, CadApp>, name: &str) -> Vec<Option<Value>> {
    let entities = h.state().doc.entities().iter();
    let value = |(_, e): (_, &Entity)| match &e.geom {
        Geometry::Instance(placed) => placed.overrides.get(name).cloned(),
        _ => None,
    };
    entities.map(value).collect()
}

/// 画面に描いている線の、右の端の（幅, 高さ）。
fn drawn(h: &Harness<'_, CadApp>, ids: &[EntityId]) -> Vec<(f64, f64)> {
    let app = h.state();
    let size = |id: &EntityId| {
        let entity = app.doc.entities().get(*id).expect("ある");
        let mut parts = app.resolved.shown(*id, entity, app.doc.layers());
        match parts.next().expect("見える").0 {
            Geometry::Line(l) => (l.b.x - l.a.x, l.b.y - l.a.y),
            other => panic!("{other:?}"),
        }
    };
    ids.iter().map(size).collect()
}

fn depth(h: &Harness<'_, CadApp>) -> usize {
    h.state().doc.history().len()
}

/// 長く引いても、取り消しは 1 回。引いている間は、描いている形だけが追いかけ、図面は変わらない。欄でもつまみでも、
/// 選んだ全部が動く。
#[test]
fn a_long_pull_is_one_step() {
    for slides in [false, true] {
        let (mut h, ids) = placed(true);
        let (before, revision) = (depth(&h), h.state().doc.revision());
        let size = |h: &Harness<'_, CadApp>| {
            drawn(h, &ids)
                .into_iter()
                .map(|(w, up)| if slides { up } else { w })
        };
        let from = field(&h, slides);
        let start: Vec<_> = size(&h).collect();
        let middle = pull(&mut h, from, 5);
        let on_the_way: Vec<_> = size(&h).collect();
        let at = pull_on(&mut h, middle, 5);
        let last: Vec<_> = size(&h).collect();
        assert!(
            start[0] < on_the_way[0] && on_the_way[0] < last[0],
            "{slides}: 形が追う"
        );
        assert!(eq_len(last[0], last[1]), "{slides}: 選んだ全部");
        assert_eq!(h.state().doc.revision(), revision, "{slides}: 図面はまだ");
        release(&mut h, at);
        assert_eq!(depth(&h), before + 1, "{slides}");
        let name = if slides { "高" } else { "幅" };
        assert_eq!(values(&h, name), vec![Some(Value::Number(last[0])); 2]);
        assert_eq!(
            size(&h).collect::<Vec<_>>(),
            last,
            "{slides}: 離しても同じ形"
        );
        h.state_mut().doc.undo().expect("戻せる");
        settle(&mut h);
        assert_eq!(values(&h, name), [None, None]);
        assert_eq!(size(&h).collect::<Vec<_>>(), start);
    }
}

/// 測っている寸法も、引いている間から動いた後の値が見え、離すと同じ 1 手で付いてくる。
#[test]
fn a_dimension_on_the_part_follows_the_pull() {
    let (mut h, ids) = placed(true);
    let shape = DimShape::Linear {
        a: Point2::ORIGIN,
        b: Point2::new(100.0, 50.0),
        angle: Some(0.0),
        line_at: Point2::new(0.0, 120.0),
    };
    let dim = Dimension::new(shape, DimStyle::default());
    let dim = Entity::new(Geometry::Dimension(Box::new(dim)), LayerId::ZERO);
    apply(&mut h, AddEntities::one("TEST", dim));
    settle(&mut h);
    let label = |h: &Harness<'_, CadApp>| {
        let last = h.state().doc.entities().iter().last();
        match last.map(|(_, e)| &e.geom) {
            Some(Geometry::Dimension(d)) => d.label(),
            other => panic!("{other:?}"),
        }
    };
    let before = depth(&h);
    let from = field(&h, false);
    let at = pull(&mut h, from, 10);
    let wide = drawn(&h, &ids)[0].0;
    // 仮の寸法の、いちばん長い横の線（寸法線は、測る点の間より短くならない）。
    let scale = h.state().viewport.scale();
    let lines = h.output().shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == PREVIEW_COLOR => {
            Some(f64::from((points[1].x - points[0].x).abs()) / scale)
        }
        _ => None,
    });
    let longest = lines.fold(0.0, f64::max);
    assert!(
        longest > 110.0 && (longest - wide).abs() < 20.0,
        "{longest} {wide}"
    );
    let shown = format!("{wide:.0}");
    assert_eq!(label(&h), "100", "図面はまだ");
    release(&mut h, at);
    assert_eq!((label(&h), depth(&h)), (shown, before + 1));
}

/// つまみの棒を 1 回押すのも、1 手。
#[test]
fn a_press_on_the_rail_is_one_step() {
    let (mut h, _) = placed(true);
    let before = depth(&h);
    let at = field(&h, true) + egui::vec2(20.0, 0.0);
    super::click(&mut h, at);
    settle(&mut h);
    assert_eq!(depth(&h), before + 1);
    assert_ne!(values(&h, "高"), [None, None]);
}

/// 引いている途中の `Esc` は取り消し。元の値へ戻して離しても、手は増えない。
#[test]
fn a_pull_given_up_adds_nothing() {
    for (dynamic, slides) in [(true, false), (true, true), (false, false), (false, true)] {
        let (mut h, ids) = placed(dynamic);
        let revision = h.state().doc.revision();
        let start = drawn(&h, &ids);
        let from = field(&h, slides);
        let at = pull(&mut h, from, 5);
        assert_ne!(drawn(&h, &ids), start, "前提");
        press(&mut h, egui::Key::Escape);
        release(&mut h, at);
        assert_eq!(h.state().doc.revision(), revision, "{dynamic} {slides}");
        assert_eq!(drawn(&h, &ids), start, "{dynamic} {slides}");
    }
    let (mut h, ids) = placed(true);
    let revision = h.state().doc.revision();
    let from = field(&h, false);
    pull(&mut h, from, 5);
    // 引き始めと分かるまでの 1 回分は、値に入っていない。
    let back = from + egui::vec2(4.0, 0.0);
    frame(&mut h, [egui::Event::PointerMoved(back)]);
    assert!(eq_len(drawn(&h, &ids)[0].0, 100.0), "前提");
    release(&mut h, back);
    assert_eq!(h.state().doc.revision(), revision);
}

/// 引いている間に図面が変わったら、値を入れずに理由を出す。引いていた図形が消えたら、残りにも入れない。図面が
/// 入れ替わっても入れない。
#[test]
fn a_pull_does_not_go_into_a_changed_drawing() {
    type Change = fn(&mut Harness<'static, CadApp>, EntityId);
    let changes: [(&str, Change, bool); 3] = [
        (
            "ほかの図形",
            |h, _| {
                let line = Line::new(Point2::ORIGIN, Point2::new(0.0, -50.0));
                let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
                apply(h, AddEntities::one("TEST", line));
            },
            true,
        ),
        (
            "引いている図形を消す",
            |h, id| apply(h, DeleteEntities::new("ERASE", vec![id])),
            false,
        ),
        ("入れ替え", |h, _| h.state_mut().drop_derived_state(), false),
    ];
    for (name, change, tells) in changes {
        let (mut h, ids) = placed(true);
        let start = drawn(&h, &ids);
        let from = field(&h, false);
        let at = pull(&mut h, from, 5);
        change(&mut h, ids[0]);
        let app = h.state();
        assert!(app.component_panel.pulled(&app.doc).is_empty(), "{name}");
        let revision = h.state().doc.revision();
        frame(&mut h, [egui::Event::PointerMoved(at)]);
        assert_eq!(drawn(&h, &ids[1..]), start[1..], "{name}: 元の形を描く");
        release(&mut h, at);
        assert_eq!(h.state().doc.revision(), revision, "{name}");
        assert!(values(&h, "幅").iter().all(Option::is_none), "{name}");
        assert_eq!(h.query_by_label(STALE_NOTE).is_some(), tells, "{name}");
    }
}

/// 引いている間にパネルを閉じても、たたんでも、仮の形が残らない。
#[test]
fn putting_the_panel_away_drops_the_pull() {
    use crate::side_column::Part;
    let away: [fn(&mut CadApp); 2] = [
        |app| app.toggle_panel(Part::Components),
        |app| app.set_folded(Part::Components, true),
    ];
    for put in away {
        let (mut h, ids) = placed(true);
        let start = drawn(&h, &ids);
        let from = field(&h, false);
        let at = pull(&mut h, from, 5);
        put(h.state_mut());
        frame(&mut h, [egui::Event::PointerMoved(at)]);
        release(&mut h, at);
        assert_eq!(drawn(&h, &ids), start);
        assert_eq!(values(&h, "幅"), [None, None]);
    }
}
