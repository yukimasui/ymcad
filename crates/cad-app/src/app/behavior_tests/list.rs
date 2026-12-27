//! 図形の値を履歴に出す（LIST。Issue #126）。

use cad_core::command::{
    AddEntities, AddLayer, DefineComponent, InsertInstance, SetDefinitionParams,
    SetInstanceOverride,
};
use cad_core::component::{ParamDecl, Placement};
use cad_core::expr::{parse, Value};
use cad_core::geom::{Circle, Line, Point2, Polyline};
use cad_core::layer::ColorSpec;
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::redo_ids::run;
use super::{app, click, hover, press, settle, CadApp, LineKind, P1};

fn line(y: f64) -> Entity {
    let (a, b) = (Point2::new(100.0, y), Point2::new(130.0, y + 40.0));
    Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO)
}

fn add(h: &mut Harness<'_, CadApp>, entities: Vec<Entity>) {
    let add = Box::new(AddEntities::many("TEST", entities));
    h.state_mut().doc.apply(add).expect("追加できる");
}

fn answers(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    let lines = lines.filter(|l| l.kind == LineKind::Answer);
    lines.map(|l| l.text.clone()).collect()
}

/// 後から選んでも、先に選んでも同じ答え。図面と Undo は変わらず、先に選んだものは選ばれたまま。
#[test]
fn it_answers_the_same_before_or_after_selecting() {
    let mut h = app();
    hover(&mut h, P1);
    let doc = &mut h.state_mut().doc;
    let walls = AddLayer::new("壁".to_owned(), AciColor(3));
    doc.apply(Box::new(walls)).expect("足せる");
    let mut wall = line(100.0);
    wall.layer = doc.layers().by_name("壁").expect("足した");
    add(&mut h, vec![wall]);
    let revision = h.state().doc.revision();

    run(&mut h, "LI");
    let at = h
        .state()
        .viewport
        .model_to_screen(Point2::new(115.0, 120.0));
    click(&mut h, at);
    press(&mut h, egui::Key::Enter);
    settle(&mut h);
    let expected = "線分: レイヤ「壁」・色 3 番（レイヤの色）・線種 実線\n  \
        始点 100,100  終点 130,140  長さ 50  角度 53.1301°  中点 115,120";
    assert_eq!(answers(&h), [expected]);
    assert_eq!(h.state().session.active_command(), None);

    run(&mut h, "SELECTALL");
    assert_eq!(h.state().session.selection.len(), 1, "前提");
    run(&mut h, "LIST");
    assert_eq!(answers(&h), [expected, expected]);
    assert_eq!(h.state().session.selection.len(), 1);
    assert_eq!(h.state().doc.revision(), revision);
}

/// 5 個までは 1 つずつ、6 個からは種類ごとの数と合計にまとめる。
#[test]
fn many_shapes_are_summed_up_by_kind() {
    let mut h = app();
    hover(&mut h, P1);
    let mut red = line(100.0);
    red.color = ColorSpec::Aci(AciColor(1));
    let mut entities = vec![red];
    entities.extend((0..4).map(|i| line(110.0 + f64::from(i))));
    add(&mut h, entities);
    run(&mut h, "SELECTALL");
    run(&mut h, "LIST");
    let each = answers(&h).pop().expect("答え");
    assert_eq!(each.lines().count(), 10, "{each}");
    assert!(each.starts_with("線分: レイヤ「0」・色 1 番・線種 実線\n"));

    let rect = Polyline::rectangle(Point2::ORIGIN, Point2::new(2000.0, 1000.0));
    let shapes = [
        Geometry::Polyline(rect),
        Geometry::Circle(Circle::new(Point2::ORIGIN, 10.0)),
    ];
    add(
        &mut h,
        shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec(),
    );
    run(&mut h, "SELECTALL");
    run(&mut h, "LIST");
    assert_eq!(
        answers(&h).pop().expect("答え"),
        "図形 7 個  長さの合計 6312.8319  面積の合計 2000314（2.00 ㎡）\n  \
         線分 5 個  長さの合計 250\n  \
         円 1 個  長さの合計 62.8319  面積の合計 314.1593\n  \
         ポリライン 1 個  長さの合計 6000  面積の合計 2000000（2.00 ㎡）\n\
         （5 個までなら、1 つずつの値が出ます）"
    );
}

/// コンポーネントの配置では、パラメータの今の値も出す。配置ごとに決めた値があればそれを、決められなければ
/// そのことを言う。
#[test]
fn a_component_tells_its_parameters() {
    let mut h = app();
    hover(&mut h, P1);
    let doc = &mut h.state_mut().doc;
    let parts = vec![line(0.0)];
    doc.apply(Box::new(DefineComponent::new(
        "TEST",
        "窓",
        Point2::ORIGIN,
        parts,
    )))
    .expect("定義できる");
    let def = doc.definitions().by_name("窓").expect("定義した");
    let mut height = ParamDecl::number("高さ", 0.0);
    // 幅を 1200.5 にすると、0 で割ることになる。
    height.default = parse("1 / (幅 - 1200.5)").expect("読める");
    let params = vec![
        ParamDecl::number("幅", 900.0),
        ParamDecl::boolean("両開き", false),
        height,
    ];
    doc.apply(Box::new(SetDefinitionParams::new("TEST", def, params)))
        .expect("宣言できる");
    let place = Placement::at(Point2::new(100.0, 100.0));
    doc.apply(Box::new(InsertInstance::new(
        "TEST",
        def,
        place,
        LayerId::ZERO,
    )))
    .expect("置ける");
    let id = doc.entities().ids().next().expect("置いた");
    let wider = SetInstanceOverride::set("TEST", id, "幅", Value::Number(1200.5));
    doc.apply(Box::new(wider)).expect("決められる");

    run(&mut h, "SELECTALL");
    run(&mut h, "LIST");
    let answer = answers(&h).pop().expect("答え");
    assert_eq!(
        answer.lines().last(),
        Some("  パラメータ: 幅 1200.5  両開き 偽  高さ （値を決められません）"),
        "{answer}"
    );
}

/// 寸法の尺度は、読む形で出す。回して 0 からわずかにずれた座標は 0 と出す。
#[test]
fn numbers_have_no_trailing_zeros() {
    use cad_core::{DimShape, DimStyle, Dimension};

    let mut h = app();
    hover(&mut h, P1);
    let shape = DimShape::Linear {
        a: Point2::new(0.0, 0.0),
        b: Point2::new(4000.0, 0.0),
        angle: None,
        line_at: Point2::new(0.0, 500.0),
    };
    let style = DimStyle {
        scale: 100.0,
        ..DimStyle::default()
    };
    let dimension = Geometry::Dimension(Box::new(Dimension::new(shape, style)));
    let end = Point2::new(1.0 / 3.0e12, 4000.0);
    let almost = Geometry::Line(Line::new(Point2::ORIGIN, end));
    let shapes = [dimension, almost].map(|g| Entity::new(g, LayerId::ZERO));
    add(&mut h, shapes.to_vec());
    run(&mut h, "SELECTALL");
    run(&mut h, "LIST");
    let answer = answers(&h).pop().expect("答え");
    assert!(answer.contains("  尺度 1:100  "), "{answer}");
    assert!(answer.contains("  終点 0,4000  長さ 4000  "), "{answer}");
    assert!(!answer.contains(".0"), "{answer}");
}
