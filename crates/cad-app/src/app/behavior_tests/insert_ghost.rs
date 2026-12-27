//! コンポーネントは、置く前に、置かれる形が見えること（Issue #142）。

use cad_core::command::{AddEntities, AddLayer, DefineComponent, SetLayerProperties};
use cad_core::component::{shown_parts, Instance, Placement};
use cad_core::expr::Value;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Line, Point2, Vec2};
use cad_core::{AciColor, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::component_cycles::button;
use super::file_dialog::{ctrl, lines_of};
use super::redo_ids::{errors, run};
use super::{
    app_with_dynamic, click, frame, hover, model, preedit, press, settle, type_text, CadApp, P1,
};
use crate::cmdline::LineKind;
use crate::render::PREVIEW_COLOR;

/// `y` の高さの、x が 0 から 100 の線。
fn line(y: f64, layer: LayerId) -> Entity {
    let line = Line::new(Point2::new(0.0, y), Point2::new(100.0, y));
    Entity::new(Geometry::Line(line), layer)
}

/// 部品「MARU」（レイヤ 0 の線と、その 20 上に、レイヤ「壁」の線）のある図面。現在のレイヤは「家具」。
fn drawing(dynamic: bool) -> Harness<'static, CadApp> {
    let mut h = app_with_dynamic(dynamic);
    let doc = &mut h.state_mut().doc;
    for name in ["壁", "家具"] {
        doc.apply(Box::new(AddLayer::new(name, AciColor::RED)))
            .expect("レイヤ");
    }
    let layer = |doc: &cad_core::Document, name| doc.layers().by_name(name).expect("ある");
    let contents = vec![line(0.0, LayerId::ZERO), line(20.0, layer(doc, "壁"))];
    let define = DefineComponent::new("COMPONENT", "MARU", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let furniture = layer(doc, "家具");
    doc.set_current_layer(furniture).expect("現在レイヤ");
    settle(&mut h);
    hover(&mut h, P1);
    h
}

fn hide(h: &mut Harness<'_, CadApp>, name: &str) {
    let doc = &mut h.state_mut().doc;
    let layer = doc.layers().by_name(name).expect("ある");
    let set = SetLayerProperties::new(layer).visible(false);
    doc.apply(Box::new(set)).expect("レイヤ");
    settle(h);
}

/// 仮の形の線（モデル座標）。
fn ghost(h: &Harness<'_, CadApp>) -> Vec<Line> {
    let shapes = h.output().shapes.iter();
    let line = |shape: &egui::epaint::ClippedShape| match shape.shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == PREVIEW_COLOR => {
            Some(Line::new(model(h, points[0]), model(h, points[1])))
        }
        _ => None,
    };
    shapes.filter_map(line).collect()
}

/// 画面に出している文字と、その色。
pub(super) fn texts(h: &Harness<'_, CadApp>) -> Vec<(String, egui::Color32)> {
    let text = |shape: &egui::epaint::ClippedShape| match &shape.shape {
        egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.fallback_color)),
        _ => None,
    };
    h.output().shapes.iter().filter_map(text).collect()
}

/// カーソルのそばに出している、`word` で始まる値（ステータスバーの表示倍率と、色で見分ける）。
fn shown_text(h: &Harness<'_, CadApp>, word: &str) -> Option<String> {
    let mut shown = texts(h).into_iter();
    let found = shown.find(|(text, color)| text.starts_with(word) && *color == PREVIEW_COLOR);
    found.map(|(text, _)| text)
}

/// `lines` が、`origin` に `degrees` 度・`scale` 倍で置いた MARU の 2 本であること。画面の点は
/// f32 なので、ずれは 1px まで許す。
fn assert_placed(
    h: &Harness<'_, CadApp>,
    lines: &[Line],
    (origin, degrees, scale): (Point2, f64, f64),
    what: &str,
) {
    let px = h.state().viewport.px_to_model_len(1.0);
    let at = |x: f64, y: f64| {
        let (sin, cos) = f64::to_radians(degrees).sin_cos();
        origin + Vec2::new(x * cos - y * sin, x * sin + y * cos) * scale
    };
    assert_eq!(lines.len(), 2, "{what}: {lines:?}");
    for (line, y) in lines.iter().zip([0.0, 20.0]) {
        let (a, b) = (at(0.0, y), at(100.0, y));
        assert!(
            line.a.dist(a) < px && line.b.dist(b) < px,
            "{what}: {line:?} != {a:?} - {b:?}"
        );
    }
}

/// 図面に置いた部品の、見えている線。
fn placed_lines(h: &Harness<'_, CadApp>) -> Vec<Line> {
    let doc = &h.state().doc;
    let (_, entity) = doc.entities().iter().last().expect("置いた");
    let parts = shown_parts(entity, doc.definitions(), doc.layers(), &doc.frame_limit());
    let line = |g: &Geometry| match g {
        Geometry::Line(l) => *l,
        other => unreachable!("{other:?}"),
    };
    parts.map(|part| line(&part.geom)).collect()
}

/// 位置・回転角・倍率のどの段階でも、いま確定したら置かれる形が見える。名前を打っても、パネルの「配置」
/// からでも。打ちかけの角度と倍率も、確定する前に映る。
#[test]
fn the_part_is_shown_at_every_stage() {
    type Start = fn(&mut Harness<'static, CadApp>);
    const STARTS: [(&str, Start); 2] = [
        ("名前を打つ", |h| {
            run(h, "I");
            run(h, "MARU");
        }),
        ("パネルの「配置」", |h| {
            h.state_mut().component_panel.toggle();
            settle(h);
            let (_, at) = button(h, "配置", 0);
            click(h, at);
        }),
    ];
    for on in [false, true] {
        for (start_name, start) in STARTS {
            let what = |stage: &str| format!("{start_name}・動的入力 {on}・{stage}");
            let mut h = drawing(on);
            start(&mut h);
            for pos in [P1, P1 + egui::vec2(40.0, 60.0)] {
                hover(&mut h, pos);
                let at = model(&h, pos);
                assert_placed(&h, &ghost(&h), (at, 0.0, 1.0), &what("位置"));
            }
            click(&mut h, P1);
            let origin = h.state().session.last_point().expect("位置を決めた");

            // 画面の上がモデルの +Y。
            for (to, degrees) in [
                (egui::vec2(120.0, 0.0), 0.0),
                (egui::vec2(100.0, -100.0), 45.0),
                (egui::vec2(0.0, 80.0), 270.0),
            ] {
                hover(&mut h, P1 + to);
                assert_placed(&h, &ghost(&h), (origin, degrees, 1.0), &what("回転角"));
                let text = shown_text(&h, "回転角");
                assert_eq!(
                    text,
                    Some(format!("回転角 {degrees}°")),
                    "{}",
                    what("回転角")
                );
            }
            type_text(&mut h, "30");
            assert_placed(&h, &ghost(&h), (origin, 30.0, 1.0), &what("角度を打つ"));
            assert_eq!(shown_text(&h, "回転角").as_deref(), Some("回転角 30°"));
            press(&mut h, egui::Key::Enter);

            hover(&mut h, P1 + egui::vec2(200.0, 90.0));
            assert_placed(&h, &ghost(&h), (origin, 30.0, 1.0), &what("倍率"));
            assert_eq!(shown_text(&h, "倍率").as_deref(), Some("倍率 1"));
            type_text(&mut h, "0.5");
            assert_placed(&h, &ghost(&h), (origin, 30.0, 0.5), &what("倍率を打つ"));
            assert_eq!(shown_text(&h, "倍率").as_deref(), Some("倍率 0.5"));
            press(&mut h, egui::Key::Enter);

            assert_eq!(errors(&h), Vec::<String>::new());
            assert!(ghost(&h).is_empty(), "{}", what("終わったら消える"));
            assert_placed(&h, &placed_lines(&h), (origin, 30.0, 0.5), &what("置いた"));
        }
    }
}

/// 回転角をクリックで決めても、見えていた向きのとおりに置かれる。
#[test]
fn the_clicked_angle_is_the_shown_one() {
    let mut h = drawing(true);
    run(&mut h, "I");
    run(&mut h, "MARU");
    click(&mut h, P1);
    let to = P1 + egui::vec2(70.0, -31.0);
    hover(&mut h, to);
    let shown = ghost(&h);
    click(&mut h, to);
    press(&mut h, egui::Key::Enter);
    let placed = placed_lines(&h);
    let px = h.state().viewport.px_to_model_len(1.0);
    assert_eq!((shown.len(), placed.len()), (2, 2));
    for (a, b) in shown.iter().zip(&placed) {
        assert!(a.b.dist(b.b) < px, "{shown:?} / {placed:?}");
    }
    assert!(!eq_len(placed[0].a.y, placed[0].b.y), "前提: 傾いている");
}

/// 角度や倍率を打ってから `Enter` の代わりにクリックしても、見えていた形で置かれる。打った数値が次の
/// 段階の入力に回らない。
#[test]
fn a_click_confirms_the_typed_value() {
    for on in [false, true] {
        let mut h = drawing(on);
        run(&mut h, "I");
        run(&mut h, "MARU");
        // 90° に回した形が、作図領域の上で切れない所。
        let at = P1 + egui::vec2(0.0, 80.0);
        click(&mut h, at);
        let origin = h.state().session.last_point().expect("位置を決めた");
        type_text(&mut h, "90");
        click(&mut h, at + egui::vec2(150.0, 0.0));
        assert_eq!(h.state().session.prompt(), "倍率を指定 <Enter で 1>:");
        assert!(!h.state().session.cmdline.has_input(), "動的入力 {on}");
        assert_placed(&h, &ghost(&h), (origin, 90.0, 1.0), "角度");

        type_text(&mut h, "0.5");
        click(&mut h, at + egui::vec2(150.0, 0.0));
        assert_eq!(errors(&h), Vec::<String>::new(), "動的入力 {on}");
        assert_placed(&h, &placed_lines(&h), (origin, 90.0, 0.5), "置いた");
        assert!(!h.state().session.cmdline.has_input(), "動的入力 {on}");
    }
}

/// 変換中のクリックは、断るだけにする。変換中の文字にも、段階にも触れない（ADR-0002）。
#[test]
fn a_click_while_composing_touches_nothing() {
    let mut h = drawing(true);
    run(&mut h, "I");
    run(&mut h, "MARU");
    click(&mut h, P1);
    frame(&mut h, [preedit("に")]);
    settle(&mut h);
    let before = h.state().session.cmdline.input().to_owned();
    click(&mut h, P1 + egui::vec2(150.0, 0.0));
    assert_eq!(
        errors(&h),
        ["変換中です。確定するか Esc で取り消してからクリックしてください"]
    );
    let session = &h.state().session;
    assert!(session.cmdline.is_composing(), "変換中のまま");
    assert_eq!(session.cmdline.input(), before);
    assert_eq!(session.prompt(), "回転角を指定 <Enter で 0>:");
}

/// 数値として読めない文字のままクリックしたら、`Enter` と同じように断る。倍率の段階で、何も打たずに
/// クリックしたら、どうすればよいかを言う。
#[test]
fn a_click_without_a_usable_value_says_what_to_type() {
    for on in [false, true] {
        for by_click in [false, true] {
            let mut h = drawing(on);
            run(&mut h, "I");
            run(&mut h, "MARU");
            click(&mut h, P1);
            type_text(&mut h, "9x");
            if by_click {
                click(&mut h, P1 + egui::vec2(150.0, 0.0));
            } else {
                press(&mut h, egui::Key::Enter);
            }
            assert_eq!(errors(&h), ["数値を指定してください"], "{on} {by_click}");
            assert_eq!(h.state().session.prompt(), "回転角を指定 <Enter で 0>:");
            assert!(!h.state().session.cmdline.has_input());

            press(&mut h, egui::Key::Enter);
            click(&mut h, P1 + egui::vec2(150.0, 0.0));
            assert_eq!(
                errors(&h).last().map(String::as_str),
                Some("倍率は数字で打ってください。1 倍のままなら Enter か右クリック")
            );
            assert!(h.state().doc.entities().is_empty());
        }
    }
}

/// 値とスナップの名前が重ならない。点を受け取らない倍率の段階では、スナップの印を出さない。
#[test]
fn the_value_does_not_cover_the_snap_name() {
    let mut h = drawing(true);
    let target = line(0.0, LayerId::ZERO);
    let add = AddEntities::one("LINE", target);
    h.state_mut().doc.apply(Box::new(add)).expect("線");
    run(&mut h, "I");
    run(&mut h, "MARU");
    click(&mut h, P1);
    let end = h.state().viewport.model_to_screen(Point2::new(100.0, 0.0));
    let rect_of = |h: &Harness<'_, CadApp>, word: &str| {
        let rect = |shape: &egui::epaint::ClippedShape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with(word) => {
                Some(t.visual_bounding_rect())
            }
            _ => None,
        };
        h.output().shapes.iter().find_map(rect)
    };
    for off in [
        egui::vec2(0.0, 0.0),
        egui::vec2(3.0, 5.0),
        egui::vec2(-3.0, -5.0),
    ] {
        hover(&mut h, end + off);
        let name = rect_of(&h, "端点").expect("スナップの名前");
        let value = rect_of(&h, "回転角 ").expect("値");
        assert!(!name.intersects(value), "{off:?}: {name:?} {value:?}");
    }
    press(&mut h, egui::Key::Enter);
    hover(&mut h, end + egui::vec2(1.0, 0.0));
    assert!(h.state().snapped.is_none());
    assert_eq!(rect_of(&h, "端点"), None);
}

/// 桁の多い値を打っても、画面を横切る長い文字にしない。
#[test]
fn a_huge_value_is_shown_short() {
    let mut h = drawing(true);
    run(&mut h, "I");
    run(&mut h, "MARU");
    click(&mut h, P1);
    for (typed, angle, scale) in [
        ("1e300", "回転角 1e300°", "倍率 1e300"),
        ("1234567.5", "回転角 1234567.5°", "倍率 1234567.5"),
    ] {
        type_text(&mut h, typed);
        assert_eq!(shown_text(&h, "回転角").as_deref(), Some(angle));
        press(&mut h, egui::Key::Enter);
        type_text(&mut h, typed);
        assert_eq!(shown_text(&h, "倍率").as_deref(), Some(scale));
        h.state_mut().session.cmdline.clear_input();
        ctrl(&mut h, egui::Key::Z);
    }
    // 0 に近い値も同じ。
    type_text(&mut h, "0.0000000000000000001");
    let text = shown_text(&h, "回転角").expect("値");
    assert!(text.chars().count() < 16, "{text}");
}

/// 極トラッキングが効いていても、カーソルのそばの角度は 1 つだけ。角度を打つと、打ったほうになる。
#[test]
fn only_one_angle_is_shown_while_tracking() {
    let mut h = drawing(true);
    press(&mut h, egui::Key::F10);
    run(&mut h, "I");
    run(&mut h, "MARU");
    click(&mut h, P1);
    // 0 度から少しだけ外す。
    hover(&mut h, P1 + egui::vec2(150.0, -2.0));
    let angles = |h: &Harness<'_, CadApp>| -> Vec<String> {
        let shown = texts(h).into_iter().map(|(text, _)| text);
        shown.filter(|text| text.ends_with('°')).collect()
    };
    assert_eq!(angles(&h), ["回転角 0°"], "吸い付いた角度");
    type_text(&mut h, "30");
    assert_eq!(angles(&h), ["回転角 30°"]);
}

/// 非表示のレイヤの中身は、仮の形にも出ない。
#[test]
fn hidden_contents_are_not_in_the_ghost() {
    let mut h = drawing(true);
    hide(&mut h, "壁");
    run(&mut h, "I");
    run(&mut h, "MARU");
    hover(&mut h, P1);
    let shown = ghost(&h);
    assert_eq!(shown.len(), 1, "レイヤ 0 の線だけ");
    assert!(eq_len(shown[0].a.y, shown[0].b.y));
    assert!(
        lines_of(&h, LineKind::Warning).is_empty(),
        "見えるので言わない"
    );
}

/// 置いても見えないものは、位置を聞く前に、理由と出し方を言う。置いた後の案内は、それを引き継いで
/// 1 行だけになる。
#[test]
fn a_part_that_would_be_unseen_is_announced_before_placing() {
    const HOW: &str = "出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください";
    for (hidden, before, after) in [
        (
            &["家具"][..],
            "「MARU」は、置いても、現在のレイヤ「家具」が非表示なので見えません",
            "「MARU」を置きましたが、置いたレイヤ「家具」が非表示なので見えません",
        ),
        (
            &["家具", "壁"],
            "「MARU」は、置いても、現在のレイヤ「家具」と、中身のレイヤ「壁」が非表示なので見えません",
            "「MARU」を置きましたが、置いたレイヤ「家具」と、中身のレイヤ「壁」が非表示なので見えません",
        ),
    ] {
        let mut h = drawing(true);
        for name in hidden {
            hide(&mut h, name);
        }
        for _ in 0..2 {
            run(&mut h, "I");
            run(&mut h, "MARU");
            hover(&mut h, P1);
            assert_eq!(h.state().session.prompt(), "挿入位置を指定:");
            let told = lines_of(&h, LineKind::Warning);
            assert_eq!(told.last(), Some(&format!("{before}。{HOW}")));
            assert!(ghost(&h).is_empty(), "{hidden:?}");

            click(&mut h, P1);
            press(&mut h, egui::Key::Enter);
            press(&mut h, egui::Key::Enter);
            let after = format!("{after}。{HOW}（Ctrl+Z で取り消し）");
            assert_eq!(lines_of(&h, LineKind::Warning), [after], "1 行だけ");
        }
    }
}

/// 中に図形の無い部品は、置いても見えず、クリックでも選べないので、置かせない。図面にもうあるもの（DXF から来る）は、
/// 全選択のときに数を言う。選べば原点のグリップで場所が分かり、消せる。
#[test]
fn an_empty_part_is_refused_and_told_when_selecting_all() {
    let mut h = drawing(true);
    let define = DefineComponent::new("COMPONENT", "空", Point2::ORIGIN, Vec::new());
    let made = h.state_mut().doc.apply(Box::new(define));
    made.expect("空の定義も作れる（DXF のブロック）");
    run(&mut h, "I");
    run(&mut h, "空");
    let told = lines_of(&h, LineKind::Error);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].ends_with("「空」は、中に図形が無いので、置いても見えません"));
    // 続けて別の名前を打てる。
    run(&mut h, "MARU");
    assert_eq!(h.state().session.prompt(), "挿入位置を指定:");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);

    let doc = &mut h.state_mut().doc;
    let def = doc.definitions().by_name("空").expect("ある");
    let placed = Instance::new(def, Placement::at(Point2::ORIGIN));
    let placed = Entity::new(Geometry::Instance(placed), LayerId::ZERO);
    doc.apply(Box::new(AddEntities::one("INSERT", placed)))
        .expect("DXF から来る");
    settle(&mut h);
    run(&mut h, "SELECTALL");
    let told = lines_of(&h, LineKind::Info);
    assert_eq!(
        told.last().map(String::as_str),
        Some("全選択: 1 個のオブジェクトを選択（1 個は、中に図形の無い部品なので見えません）")
    );
    press(&mut h, egui::Key::Delete);
    assert_eq!(h.state().doc.entities().len(), 0);
}

/// まとめて 1 つの三角形のかたまりにした、仮の形の線の数。
fn lines_in_bulk(h: &Harness<'_, CadApp>) -> usize {
    // 縁をぼかした線 1 本は、三角形 10 個。
    const CORNERS_OF_LINE: usize = 30;
    let shapes = h.output().shapes.iter();
    let corners = shapes.map(|clipped| match &clipped.shape {
        egui::Shape::Mesh(mesh) => {
            let colors = mesh.indices.iter().map(|i| {
                let i = usize::try_from(*i).expect("小さい");
                mesh.vertices[i].color
            });
            let is_ghost = colors.clone().any(|color| color == PREVIEW_COLOR);
            if is_ghost {
                colors.count()
            } else {
                0
            }
        }
        _ => 0,
    });
    corners.sum::<usize>() / CORNERS_OF_LINE
}

/// 1 万の図形の部品でも、中身を展開するのは部品を選んだときの 1 回だけ。カーソルを動かしても、位置や
/// 回転角を決めても、展開し直さない。
#[test]
fn a_heavy_part_is_expanded_only_once() {
    let mut h = drawing(true);
    let contents = (0..10_000).map(|i| line(f64::from(i) * 0.001, LayerId::ZERO));
    let define = DefineComponent::new("COMPONENT", "大物", Point2::ORIGIN, contents.collect());
    h.state_mut().doc.apply(Box::new(define)).expect("定義");
    run(&mut h, "I");
    run(&mut h, "大物");
    for i in 0..5_u8 {
        hover(&mut h, P1 + egui::vec2(f32::from(i) * 10.0, 0.0));
    }
    assert_eq!(lines_in_bulk(&h), 10_000);
    click(&mut h, P1);
    hover(&mut h, P1 + egui::vec2(50.0, -50.0));
    type_text(&mut h, "15");
    press(&mut h, egui::Key::Enter);
    type_text(&mut h, "3");
    assert_eq!(lines_in_bulk(&h), 10_000);
    assert_eq!(h.state().resolved.expanded, 1);
}

/// 値の違う同じ部品をまとめて動かしても、中身を展開するのは値ごとに 1 回だけ（Issue #149）。
#[test]
fn parts_with_different_values_are_expanded_once_each() {
    let mut h = drawing(true);
    let doc = &mut h.state_mut().doc;
    let define = DefineComponent::new(
        "COMPONENT",
        "棚",
        Point2::ORIGIN,
        vec![line(1.0, LayerId::ZERO)],
    );
    doc.apply(Box::new(define)).expect("定義");
    let id = doc.definitions().by_name("棚").expect("ある");
    let shelves = [300.0, 450.0, 300.0].map(|width| {
        let mut shelf = Instance::new(id, Placement::at(Point2::new(width, 0.0)));
        shelf
            .overrides
            .insert("幅".to_owned(), Value::Number(width));
        shelf
    });
    let app = h.state_mut();
    for i in 0..5_u8 {
        for shelf in &shelves {
            let mut moved = shelf.clone();
            moved.placement.origin.x += f64::from(i);
            assert_eq!(app.resolved.placed(&moved, &app.doc).count(), 1);
        }
    }
    assert_eq!(app.resolved.expanded, 2);
}
