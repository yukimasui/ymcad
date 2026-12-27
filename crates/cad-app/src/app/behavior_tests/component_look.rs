//! コンポーネントの中身が、自分のレイヤのとおりに見えて、見えているとおりに選べること（Issue #147）。
//!
//! 決まりの表は `cad-core` の `component/shown.rs`。ここでは、レイヤパネルを操作して、描く・選ぶ・
//! スナップするの 3 つが食い違わないことを見る。

use cad_core::command::{AddEntities, AddLayer, DefineComponent};
use cad_core::component::Placement;
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Entity, EntityId, Geometry, Instance, LayerId};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::component_cycles::{button, explains};
use super::redo_ids::{click_model, run};
use super::{app, click, hover, press, settle, CadApp, P1};

/// 部品の、レイヤ 0 にある 2 本の線の左端（置いた後の位置）。
const OUTLINE: Point2 = Point2 { x: 100.0, y: 100.0 };
const OUTLINE_TOP: Point2 = Point2 { x: 100.0, y: 220.0 };
/// 部品の、レイヤ「壁」にある線の左端（置いた後の位置）。レイヤ 0 の 2 本の間にあるので、隠しても、
/// 部品の見えている範囲には入っている。
const WALL: Point2 = Point2 { x: 100.0, y: 160.0 };

const WHITE: egui::Color32 = egui::Color32::WHITE;
const RED: egui::Color32 = egui::Color32::from_rgb(255, 0, 0);
const GREEN: egui::Color32 = egui::Color32::from_rgb(0, 255, 0);
const BLUE: egui::Color32 = egui::Color32::from_rgb(0, 0, 255);

/// 「壁」（赤）と「家具」（緑）のレイヤと、「家具」に置いた部品 1 つ。レイヤパネルを開いてある。
fn drawing_with_a_part() -> (Harness<'static, CadApp>, EntityId) {
    let mut h = app();
    let doc = &mut h.state_mut().doc;
    for (name, color) in [("壁", 1), ("家具", 3)] {
        doc.apply(Box::new(AddLayer::new(name, AciColor(color))))
            .expect("レイヤ");
    }
    let layer = |name| doc.layers().by_name(name).expect("作ったレイヤ");
    let (walls, furniture) = (layer("壁"), layer("家具"));
    let line = |from: Point2, layer| {
        let line = Line::new(from, Point2::new(from.x + 100.0, from.y));
        Entity::new(Geometry::Line(line), layer)
    };
    let contents = vec![
        line(OUTLINE, LayerId::ZERO),
        line(OUTLINE_TOP, LayerId::ZERO),
        line(WALL, walls),
    ];
    let define = DefineComponent::new("COMPONENT", "部品", OUTLINE, contents);
    doc.apply(Box::new(define)).expect("定義");
    let part = doc.definitions().by_name("部品").expect("作った定義");
    let placed = Geometry::Instance(Instance::new(part, Placement::at(OUTLINE)));
    let add = AddEntities::one("INSERT", Entity::new(placed, furniture));
    doc.apply(Box::new(add)).expect("配置");
    let id = doc.entities().ids().next().expect("置いた部品");
    settle(&mut h);
    hover(&mut h, P1);
    run(&mut h, "LA");
    (h, id)
}

/// `from` から描いてある線の色。描いていなければ `None`。
fn drawn(h: &Harness<'_, CadApp>, from: Point2) -> Option<egui::Color32> {
    let from = h.state().viewport.model_to_screen(from);
    // 図面の線は、1 つの三角形のかたまりになっている。縁の頂点は透けている。
    let color = |clipped: &egui::epaint::ClippedShape| {
        let egui::Shape::Mesh(mesh) = &clipped.shape else {
            return None;
        };
        let mut corners = mesh.vertices.iter();
        let is_at_the_end =
            |v: &&egui::epaint::Vertex| v.pos.distance(from) < 1.0 && v.color.is_opaque();
        corners.find(is_at_the_end).map(|v| v.color)
    };
    h.output().shapes.iter().find_map(color)
}

/// レイヤパネルで「壁」を隠すと、部品のうち壁の線だけが消え、選べず、吸い付かない。表示に戻せば、
/// 元どおりになる。
#[test]
fn a_layer_hidden_in_the_panel_takes_only_its_contents_away() {
    let (mut h, part) = drawing_with_a_part();
    for shown in [true, false, true] {
        assert_eq!(drawn(&h, WALL), shown.then_some(RED));
        assert_eq!(drawn(&h, OUTLINE), Some(GREEN), "ほかの中身は残る");

        for (from, picked) in [(WALL, shown), (OUTLINE, true)] {
            click_model(&mut h, Point2::new(from.x + 30.0, from.y));
            let selected = h.state().session.selection.to_vec();
            assert_eq!(selected == [part], picked, "{from:?}: {selected:?}");
            press(&mut h, egui::Key::Escape);
        }

        run(&mut h, "L");
        for (end, snaps) in [(WALL, shown), (OUTLINE, true)] {
            let near = h.state().viewport.model_to_screen(end) + egui::vec2(3.0, 3.0);
            hover(&mut h, near);
            let snapped = h.state().snapped.map(|s| s.point);
            assert_eq!(snapped, snaps.then_some(end));
        }
        press(&mut h, egui::Key::Escape);

        // 1 行目はレイヤ 0、2 行目が「壁」。
        let of_wall = h.query_all_by_role(Role::CheckBox).nth(1);
        let of_wall = of_wall.expect("表示の切り替え").rect().center();
        click(&mut h, of_wall);
        hover(&mut h, P1);
    }
}

/// 置いた側のレイヤの色を変えると、レイヤ 0 の中身だけが変わる。色見本を指すと番号が出る。
#[test]
fn the_color_of_the_placed_layer_reaches_only_the_contents_on_layer_0() {
    let (mut h, _) = drawing_with_a_part();
    let colors = |h: &Harness<'_, CadApp>| (drawn(h, OUTLINE), drawn(h, WALL));
    assert_eq!(colors(&h), (Some(GREEN), Some(RED)));

    // 色見本は行の順（0・壁・家具）。押すと、選べる色が 1 番から並ぶ。
    let (_, of_furniture) = button(&h, "", 2);
    assert!(explains(&mut h, of_furniture, "色 3 番（クリックで変更）"));
    click(&mut h, of_furniture);
    let (_, blue) = button(&h, "", 3 + 4);
    assert!(explains(&mut h, blue, "色 5 番にする"));
    click(&mut h, blue);
    hover(&mut h, P1);
    assert_eq!(colors(&h), (Some(BLUE), Some(RED)));
}

/// レイヤの違う図形を部品にしても、分解しても、見た目は変わらない。現在レイヤがほかのレイヤでも。
#[test]
fn making_a_component_does_not_change_how_its_shapes_look() {
    let (mut h, _) = drawing_with_a_part();
    let doc = &mut h.state_mut().doc;
    let furniture = doc.layers().by_name("家具").expect("作ったレイヤ");
    doc.set_current_layer(furniture).expect("現在レイヤ");
    let explode = |h: &mut Harness<'_, CadApp>| {
        for typed in ["X", "ALL", ""] {
            run(h, typed);
        }
        assert_eq!(h.state().doc.entities().len(), 3);
        [OUTLINE, OUTLINE_TOP, WALL].map(|at| drawn(h, at))
    };
    let shapes = explode(&mut h);
    assert_eq!(shapes, [WHITE, WHITE, RED].map(Some));

    for typed in ["B", "ALL", "", "100,100", "扉"] {
        run(&mut h, typed);
    }
    assert_eq!(h.state().doc.entities().len(), 1);
    let component = [OUTLINE, OUTLINE_TOP, WALL].map(|at| drawn(&h, at));
    assert_eq!(component, shapes);
    assert_eq!(explode(&mut h), shapes);
}
