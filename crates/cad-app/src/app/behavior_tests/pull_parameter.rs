//! コンポーネントのパネルで、値を引いて変える（Issue #155）。離すまで図面は変わらず、取り消しは 1 回。

use cad_core::command::{
    AddEntities, DefineComponent, DeleteEntities, InsertInstance, SetBinding, SetDefinitionParams,
    SetInstanceOverride,
};
use cad_core::component::{Binding, Instance, ParamDecl, Placement, Slot};
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::expr::{parse, Value};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2};
use cad_core::{Command, Entity, EntityId, Geometry, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::basic_keys::{ctrl_z, hold, CTRL};
use super::context_menu::button;
use super::redo_ids::run;
use super::{
    app_with_dynamic, click, frame, hover, key_with, press, settle, type_text, CadApp, P1,
};
use crate::properties_panel::STALE_NOTE;
use crate::render::PREVIEW_COLOR;

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

fn apply(h: &mut Harness<'_, CadApp>, command: impl Command + 'static) {
    let app = h.state_mut();
    app.session.apply_external(Box::new(command), &mut app.doc);
}

fn placed(dynamic: bool) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app_with_dynamic(dynamic);
    let ids = place(&mut h);
    (h, ids)
}

/// 線 1 本の部品を 2 つ置いて選んだところ。`幅`（100）が線の右の端の X、`高`（50、0 から 200）が Y を決める。
pub(super) fn place(h: &mut Harness<'_, CadApp>) -> Vec<EntityId> {
    hover(h, P1);
    let line = Line::new(Point2::ORIGIN, Point2::new(100.0, 50.0));
    let leaf = Entity::new(Geometry::Line(line), LayerId::ZERO);
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![leaf]);
    apply(h, define);
    let def = h.state().doc.definitions().by_name("部品").expect("定義");
    let params = vec![
        ParamDecl::number("幅", 100.0),
        ParamDecl::number("高", 50.0).with_range(0.0, 200.0),
    ];
    apply(h, SetDefinitionParams::new("PARAM", def, params));
    for (slot, name) in [(Slot::LineBx, "幅"), (Slot::LineBy, "高")] {
        let bind = Binding::new(0, slot, parse(name).expect("式"));
        apply(h, SetBinding::new("BIND", def, bind));
    }
    for y in [0.0, 300.0] {
        let at = Placement::at(Point2::new(0.0, y));
        apply(h, InsertInstance::new("INSERT", def, at, LayerId::ZERO));
    }
    let app = h.state_mut();
    app.session.select_all(&app.doc);
    app.component_panel.toggle();
    settle(h);
    h.state().doc.entities().ids().collect()
}

/// `幅` の数値の欄か、`高` のつまみ。
pub(super) fn field(h: &Harness<'_, CadApp>, slides: bool) -> egui::Pos2 {
    if slides {
        return h.get_by_role(Role::Slider).rect().center();
    }
    let mut fields = h.query_all_by_role(Role::SpinButton);
    let found = fields.find(|n| n.value().is_some_and(|v| v.starts_with("100")));
    found.expect("幅の欄").rect().center()
}

/// 押して、離さずに右へ `steps` 回動かす。
pub(super) fn pull(h: &mut Harness<'_, CadApp>, from: egui::Pos2, steps: usize) -> egui::Pos2 {
    frame(
        h,
        [egui::Event::PointerMoved(from), button(from, PRIMARY, true)],
    );
    pull_on(h, from, steps)
}

pub(super) fn pull_on(h: &mut Harness<'_, CadApp>, from: egui::Pos2, steps: usize) -> egui::Pos2 {
    let mut at = from;
    for _ in 0..steps {
        at.x += 4.0;
        frame(h, [egui::Event::PointerMoved(at)]);
    }
    at
}

pub(super) fn release(h: &mut Harness<'_, CadApp>, at: egui::Pos2) {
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

/// 離しても引いている間と同じ形のまま、`name` の値が 1 手で入り、1 回の取り消しで元に戻ること。入った値を返す。
fn settles_in_one_step(
    h: &mut Harness<'_, CadApp>,
    ids: &[EntityId],
    name: &str,
    pull: impl FnOnce(&mut Harness<'_, CadApp>) -> egui::Pos2,
) -> f64 {
    let (before, start) = (values(h, name), drawn(h, ids));
    let steps = depth(h);
    let at = pull(h);
    let shown = drawn(h, ids);
    assert_ne!(shown, start, "{name}: 前提: 形が追う");
    assert_eq!(values(h, name), before, "{name}: 図面はまだ");
    release(h, at);
    assert_eq!(drawn(h, ids), shown, "{name}: 離しても同じ形");
    assert_eq!(depth(h), steps + 1, "{name}");
    let entered = values(h, name).into_iter().zip(&before);
    let mut entered = entered.filter(|(new, old)| new != *old);
    let Some((Some(Value::Number(entered)), _)) = entered.next() else {
        panic!("{name}: 値が入っていない");
    };
    h.state_mut().doc.undo().expect("戻せる");
    settle(h);
    assert_eq!(values(h, name), before, "{name}: 取り消し");
    assert_eq!(drawn(h, ids), start, "{name}: 取り消し");
    h.state_mut().doc.redo().expect("やり直せる");
    settle(h);
    assert_eq!(drawn(h, ids), shown, "{name}: やり直し");
    entered
}

/// 引いた先で式が計算できない（0 で割る・桁があふれる）か、とても大きくなっても、引いている間と離した後の形は
/// 同じで、1 手で戻る。計算できない式の所は、定義の中の元の形で描く。
#[test]
fn a_pull_through_a_broken_or_huge_expression_is_one_step() {
    let huge = |zeros: usize| format!("1{}", "0".repeat(zeros));
    // （式、幅 110 での線の幅。計算できなければ `None`）
    let cases = [
        ("1/(幅-110)".to_owned(), None),
        (format!("(幅-100)*{0}*{0}", huge(200)), None),
        (format!("(幅-100)*{}", huge(14)), Some(1.0e15)),
        (format!("(幅-100)*{}", huge(40)), Some(1.0e41)),
    ];
    for (expr, expected) in cases {
        let (mut h, ids) = placed(true);
        let def = h.state().doc.definitions().by_name("部品").expect("定義");
        let bind = Binding::new(0, Slot::LineBx, parse(&expr).expect("式"));
        apply(&mut h, SetBinding::new("BIND", def, bind));
        settle(&mut h);
        let from = field(&h, false);
        let width = settles_in_one_step(&mut h, &ids, "幅", |h| pull(h, from, 6));
        assert!(eq_len(width, 110.0), "{expr}: 前提: {width}");
        assert_eq!(values(&h, "幅"), vec![Some(Value::Number(width)); 2]);
        for (wide, up) in drawn(&h, &ids) {
            let expected = expected.unwrap_or(100.0);
            let ratio = wide / expected;
            assert!(eq_len(ratio, 1.0) && eq_len(up, 50.0), "{expr}: {wide}");
        }
    }
}

/// 部品を中に持つ部品でも、選んだ全部の中身が動く。選んでいない配置は動かない。
#[test]
fn a_nested_part_follows_the_pull() {
    let (mut h, inner) = placed(true);
    let definitions = h.state().doc.definitions();
    let part = definitions.by_name("部品").expect("定義");
    let part = Instance::new(part, Placement::at(Point2::new(10.0, 0.0)));
    let part = Entity::new(Geometry::Instance(part), LayerId::ZERO);
    let define = DefineComponent::new("COMPONENT", "外", Point2::ORIGIN, vec![part]);
    apply(&mut h, define);
    let outer = h.state().doc.definitions().by_name("外").expect("定義");
    let params = vec![ParamDecl::number("倍", 100.0).with_range(1.0, 500.0)];
    apply(&mut h, SetDefinitionParams::new("PARAM", outer, params));
    let scale = Binding::new(0, Slot::InstanceScale, parse("倍/100").expect("式"));
    apply(&mut h, SetBinding::new("BIND", outer, scale));
    for y in [0.0, 90.0] {
        let at = Placement::at(Point2::new(50.0, y));
        let insert = InsertInstance::new("INSERT", outer, at, LayerId::ZERO);
        apply(&mut h, insert);
    }
    let ids: Vec<EntityId> = h.state().doc.entities().ids().collect();
    let outer = &ids[inner.len()..];
    let app = h.state_mut();
    app.session.selection.clear();
    for id in outer {
        app.session.selection.insert(*id);
    }
    settle(&mut h);
    let still = drawn(&h, &inner);
    let from = field(&h, true);
    let percent = settles_in_one_step(&mut h, outer, "倍", |h| {
        let at = pull(h, from, 5);
        assert_eq!(drawn(h, &inner), still, "選んでいない配置");
        at
    });
    for (wide, up) in drawn(&h, outer) {
        assert!(eq_len(wide, percent) && eq_len(up, percent / 2.0), "{wide}");
    }
    assert_eq!(drawn(&h, &inner), still);
}

/// 値の違う配置を選んで引くと、全部が同じ値になる。取り消すと、それぞれの値に戻る。
#[test]
fn pulling_different_values_makes_them_the_same() {
    let (mut h, ids) = placed(true);
    let other = SetInstanceOverride::set("PSET", ids[1], "幅", Value::Number(200.0));
    apply(&mut h, other);
    settle(&mut h);
    assert_eq!(values(&h, "幅"), [None, Some(Value::Number(200.0))], "前提");
    let from = field(&h, false);
    let width = settles_in_one_step(&mut h, &ids, "幅", |h| {
        let at = pull(h, from, 5);
        let shown = drawn(h, &ids);
        assert!(eq_len(shown[0].0, shown[1].0), "引いている間も同じ");
        at
    });
    assert_eq!(values(&h, "幅"), vec![Some(Value::Number(width)); 2]);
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
        let selection = &h.state().session.selection;
        assert_eq!(selection.len(), ids.len(), "{dynamic} {slides}: 選択は残る");
        // 押しただけで、まだ動かしていないときも同じ。
        if !slides {
            let from = field(&h, slides);
            let at = pull(&mut h, from, 0);
            press(&mut h, egui::Key::Escape);
            release(&mut h, at);
            assert_eq!(h.state().session.selection.len(), ids.len(), "選択は残る");
        }
        let from = field(&h, slides);
        let at = pull(&mut h, from, 5);
        release(&mut h, at);
        assert_ne!(drawn(&h, &ids), start, "{dynamic} {slides}: 引き直せる");
        press(&mut h, egui::Key::Escape);
        let selection = &h.state().session.selection;
        assert!(selection.is_empty(), "引いていなければ外す");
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

/// 引いている途中の「元に戻す」は、引いた分だけを捨てる。前の作業（配置）は残り、離しても値は入らない。押したままでも
/// 離した後でも、次の 1 回からは、いつもどおり。
#[test]
fn undo_while_pulling_only_drops_the_pull() {
    type Undo = fn(&mut Harness<'_, CadApp>);
    let ways: [(&str, Undo); 3] = [
        ("Ctrl+Z", ctrl_z),
        ("U", |h| run(h, "U")),
        ("押し続け", |h| {
            hold(h, egui::Key::Z, CTRL, 4);
            super::basic_keys::release(h, egui::Key::Z);
        }),
    ];
    for (name, undo) in ways {
        for (dynamic, slides) in [(true, false), (true, true), (false, false), (false, true)] {
            let what = format!("{name} {dynamic} {slides}");
            let (mut h, ids) = placed(dynamic);
            let revision = h.state().doc.revision();
            let start = drawn(&h, &ids);
            let from = field(&h, slides);
            let at = pull(&mut h, from, 5);
            assert_ne!(drawn(&h, &ids), start, "前提: {what}");
            undo(&mut h);
            settle(&mut h);
            assert_eq!(drawn(&h, &ids), start, "{what}: すぐ元の形");
            let at = pull_on(&mut h, at, 3);
            assert_eq!(drawn(&h, &ids), start, "{what}: もう付いてこない");
            // 離す前でも後でも、同じ。
            if slides {
                release(&mut h, at);
            }
            assert_eq!(h.state().doc.revision(), revision, "{what}");
            assert_eq!(h.state().session.selection.len(), ids.len(), "{what}");
            ctrl_z(&mut h);
            assert_eq!(h.state().doc.entities().len(), 1, "{what}: 1 手戻る");
        }
    }
    // 押しただけで、まだ値が変わっていなければ、見えているものが無いので、いつもどおり戻す。
    for slides in [false, true] {
        let (mut h, ids) = placed(true);
        let from = field(&h, slides);
        if slides {
            // つまみを、押す所まで持ってくる。
            click(&mut h, from);
            settle(&mut h);
        }
        let (start, before) = (drawn(&h, &ids), depth(&h));
        pull(&mut h, from, 0);
        settle(&mut h);
        assert_eq!(drawn(&h, &ids), start, "前提: {slides}");
        ctrl_z(&mut h);
        assert_eq!(depth(&h), before - 1, "{slides}");
    }
}

/// `Ctrl+Z` とボタンを離すのが同じフレームに届いても、どちらが先でも、前の作業は残る。
#[test]
fn undo_in_the_frame_of_the_release_only_drops_the_pull() {
    for slides in [false, true] {
        for undo_first in [false, true] {
            let what = format!("{slides} {undo_first}");
            let (mut h, ids) = placed(true);
            let start = drawn(&h, &ids);
            let revision = h.state().doc.revision();
            let from = field(&h, slides);
            let at = pull(&mut h, from, 5);
            assert_ne!(drawn(&h, &ids), start, "前提: {what}");
            let mut events = Vec::from(key_with(egui::Key::Z, CTRL));
            let up = button(at, PRIMARY, false);
            events.insert(if undo_first { 2 } else { 0 }, up);
            frame(&mut h, events);
            settle(&mut h);
            assert_eq!(h.state().doc.revision(), revision, "{what}");
            assert_eq!(drawn(&h, &ids), start, "{what}");
            assert!(h.query_by_label(STALE_NOTE).is_none(), "{what}");
        }
    }
}

/// 値を引いたままでも、名前を打つ段階の `U` は名前。
#[test]
fn a_part_can_be_named_u_while_pulling() {
    for dynamic in [true, false] {
        let (mut h, ids) = placed(dynamic);
        let start = drawn(&h, &ids);
        run(&mut h, "B");
        run(&mut h, "0,0");
        assert!(h.state().session.wants_raw_text(), "前提: 名前待ち");
        let from = field(&h, false);
        pull(&mut h, from, 5);
        assert_ne!(drawn(&h, &ids), start, "前提");
        run(&mut h, "U");
        let made = h.state().doc.definitions().by_name("U");
        assert!(made.is_some(), "動的入力 {dynamic}");
    }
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
        // その後の `Esc` は効く。
        press(&mut h, egui::Key::Escape);
        assert!(h.state().session.selection.is_empty(), "選択を外す");
        super::redo_ids::run(&mut h, "LINE");
        press(&mut h, egui::Key::Escape);
        assert!(!h.state().session.has_active_tool(), "コマンドをやめる");
    }
}

/// 「宣言」の既定値の欄も、ほかの欄と同じ。`Esc` なら打つ前の値に戻り、打ってそのままボタンを押せば、その値で宣言する。
#[test]
fn a_default_being_typed_is_dropped_by_escape() {
    let (mut h, _) = placed(true);
    let default = |h: &Harness<'_, CadApp>| {
        let mut fields = h.query_all_by_role(Role::SpinButton);
        let field = fields.rfind(|_| true).expect("いちばん下の欄");
        (field.value().expect("値"), field.rect().center())
    };
    // 名前の欄は、「追加」のすぐ右にある。
    let label = h.get_by_label("追加").rect();
    click(&mut h, label.right_center() + egui::vec2(40.0, 0.0));
    type_text(&mut h, "奥行");
    let (before, at) = default(&h);
    click(&mut h, at);
    type_text(&mut h, "33");
    press(&mut h, egui::Key::Escape);
    assert_eq!(default(&h).0, before, "打つ前の値");

    click(&mut h, at);
    type_text(&mut h, "44");
    let declare = h.get_by_label("宣言").rect().center();
    click(&mut h, declare);
    let def = h.state().doc.definitions().by_name("部品").expect("定義");
    let params = &h.state().doc.definitions().get(def).expect("ある").params;
    let made = params.last().expect("宣言した");
    assert_eq!(made.name, "奥行");
    assert_eq!(made.default.to_string(), "44");
}

/// 打ちかけの値がある欄の中でボタンを押したままでも、`Esc` は打ちかけの値の取り消し。
#[test]
fn escape_drops_the_typed_value_while_the_button_is_held() {
    let (mut h, _) = placed(true);
    let at = field(&h, false);
    super::click(&mut h, at);
    super::type_text(&mut h, "777");
    settle(&mut h);
    let at = pull(&mut h, at, 0);
    press(&mut h, egui::Key::Escape);
    release(&mut h, at);
    settle(&mut h);
    assert_eq!(values(&h, "幅"), [None, None]);
}

/// 宣言する既定値の欄でも、引いている途中の `Esc` は、引く前の値に戻すだけ。
#[test]
fn escape_while_pulling_the_new_default_keeps_the_selection() {
    let (mut h, ids) = placed(true);
    let last = |h: &Harness<'_, CadApp>| {
        let field = h.query_all_by_role(Role::SpinButton).last().expect("欄");
        (field.rect().center(), field.value())
    };
    let (from, value) = last(&h);
    let at = pull(&mut h, from, 5);
    assert_ne!(last(&h).1, value, "前提");
    press(&mut h, egui::Key::Escape);
    release(&mut h, at);
    assert_eq!(last(&h).1, value);
    assert_eq!(h.state().session.selection.len(), ids.len());
}

/// 宣言する既定値の欄でも、引いている途中の「元に戻す」は、引く前の値に戻すだけ。途中で閉じても、引く前の値。
#[test]
fn undo_while_pulling_the_new_default_keeps_the_drawing() {
    type Undo = fn(&mut Harness<'_, CadApp>);
    let last = |h: &Harness<'_, CadApp>| {
        let field = h.query_all_by_role(Role::SpinButton).last().expect("欄");
        (field.rect().center(), field.value())
    };
    let ways: [Undo; 2] = [ctrl_z, |h| run(h, "U")];
    for undo in ways {
        for dynamic in [true, false] {
            let (mut h, _) = placed(dynamic);
            let (from, value) = last(&h);
            let revision = h.state().doc.revision();
            let at = pull(&mut h, from, 5);
            assert_ne!(last(&h).1, value, "前提");
            undo(&mut h);
            let at = pull_on(&mut h, at, 3);
            assert_eq!(last(&h).1, value);
            release(&mut h, at);
            assert_eq!(last(&h).1, value);
            assert_eq!(h.state().doc.revision(), revision);
            ctrl_z(&mut h);
            assert_eq!(h.state().doc.entities().len(), 1, "次は 1 手戻る");
        }
    }
    let (mut h, _) = placed(true);
    let (from, value) = last(&h);
    let at = pull(&mut h, from, 5);
    h.state_mut().component_panel.toggle();
    release(&mut h, at);
    h.state_mut().component_panel.toggle();
    settle(&mut h);
    assert_eq!(last(&h).1, value);
}
