//! 控えて手分けして描いたものが、1 つずつ描いたものと同じ絵になること。

use super::super::{draw_entities, draw_entities_directly, draw_preview};
use super::{apart, joined, MOST};
use crate::editing::EditSession;
use crate::parallel::CHUNK;
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::drawings::{drawing, side, Contents};
use crate::test_util::Lcg;
use crate::viewport::Viewport;
use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::{Line, Point2};
use cad_core::layer::LineType;
use cad_core::{Document, Entity, EntityId, Geometry, LayerId};

const SCREEN: egui::Rect = egui::Rect {
    min: egui::pos2(13.0, 57.0),
    max: egui::pos2(813.0, 557.0),
};

/// 頂点の位置と色。
type Triangle = [(egui::Pos2, egui::Color32); 3];

/// 描くときの条件。
#[derive(Clone)]
struct Scene {
    vp: Viewport,
    selection: Selection,
    editing: Option<EditSession>,
    hidden: Option<EntityId>,
    background: egui::Color32,
    pixels_per_point: f32,
    clip: egui::Rect,
}

impl Scene {
    fn new(center: Point2, scale: f64) -> Self {
        let mut vp = Viewport::default();
        vp.set_rect(SCREEN);
        vp.look_at(center, scale);
        Self {
            vp,
            selection: Selection::new(),
            editing: None,
            hidden: None,
            background: egui::Color32::BLACK,
            pixels_per_point: 1.0,
            clip: SCREEN,
        }
    }

    /// 図面を描いた三角形。
    fn triangles(
        &self,
        doc: &Document,
        resolved: &mut ResolvedInstances,
        is_direct: bool,
    ) -> Vec<Triangle> {
        let draw = if is_direct {
            draw_entities_directly
        } else {
            draw_entities
        };
        resolved.hide(self.hidden);
        self.triangles_of(|painter| {
            draw(
                painter,
                doc,
                &self.vp,
                &self.selection,
                resolved,
                self.editing.as_ref(),
                self.background,
            );
        })
    }

    /// `draw` で描いた、面のある三角形。描く順。
    fn triangles_of(&self, draw: impl FnOnce(&egui::Painter)) -> Vec<Triangle> {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.native_pixels_per_point = Some(self.pixels_per_point);
        ctx.begin_pass(input);
        let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
        let painter = egui::Painter::new(ctx.clone(), layer, self.clip);
        assert!((painter.pixels_per_point() - self.pixels_per_point).abs() < 0.001);
        draw(&painter);
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        let meshes = ctx.tessellate(output.shapes, self.pixels_per_point);
        let mut triangles = Vec::new();
        for primitive in meshes {
            let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
                panic!("三角形のはず");
            };
            for corners in mesh.triangles() {
                let corner = corners.map(|i| {
                    let vertex = mesh.vertices[usize::try_from(i).expect("小さい")];
                    (vertex.pos, vertex.color)
                });
                // 点に潰れた三角形は、どの画素にも掛からない。
                if corner.iter().any(|(pos, _)| *pos != corner[0].0) {
                    triangles.push(corner);
                }
            }
        }
        triangles
    }

    /// `resolved` の控えで描いたものと、まっさらから 1 つずつ描いたものが同じか確かめる。三角形の数を返す。
    fn check(&self, doc: &Document, resolved: &mut ResolvedInstances, what: &str) -> usize {
        let kept = self.triangles(doc, resolved, false);
        let direct = self.triangles(doc, &mut ResolvedInstances::new(), true);
        assert_eq!(kept.len(), direct.len(), "{what}");
        let differs = kept.iter().zip(&direct).position(|(a, b)| a != b);
        assert_eq!(differs, None, "{what}");
        kept.len()
    }
}

/// でたらめな図面を、いろいろな倍率と画素の細かさで見る。
#[test]
fn a_kept_drawing_looks_the_same() {
    let count = u32::try_from(2 * CHUNK + 100).expect("小さい");
    for contents in Contents::ALL {
        let count = if contents == Contents::Instances {
            count / 4
        } else {
            count
        };
        let doc = drawing(contents, count, 7);
        let mut resolved = ResolvedInstances::new();
        let mut rng = Lcg::new(11);
        let sheet = side(count);
        for (zoom, pixels_per_point) in [(1.0, 1.0), (7.3, 1.25), (40.0, 2.0), (0.02, 1.0)] {
            let mut within = || (0.3 + 0.4 * f64::from(rng.next_u32() % 1000) / 1000.0) * sheet;
            let center = Point2::new(within(), within());
            let mut scene = Scene::new(center, zoom * 500.0 / sheet);
            scene.pixels_per_point = pixels_per_point;
            for id in doc.entities().ids().step_by(7) {
                scene.selection.insert(id);
            }
            let what = format!("{contents:?} 倍率 {zoom}");
            let drawn = scene.check(&doc, &mut resolved, &what);
            // 大きく拡大すると、図形の間の何も無い所に当たることがある。
            assert!(
                drawn > 100 || zoom > 10.0,
                "{what}: 三角形が {drawn} 個だけ"
            );
        }
    }
}

fn line(from: (f64, f64), to: (f64, f64)) -> Entity {
    let (a, b) = (Point2::new(from.0, from.1), Point2::new(to.0, to.1));
    Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO)
}

/// 縦と横の線は、画素に寄せる。短くて 1 点になるものも、1 つずつ描いたときと同じ。
#[test]
fn upright_and_tiny_lines_look_the_same() {
    let mut rng = Lcg::new(5);
    let mut next = |most: f64| f64::from(rng.next_u32() % 10_000) / 10_000.0 * most;
    let lines = (0..600).map(|i| {
        let from = (next(800.0) - 400.0, next(500.0) - 250.0);
        let length = if i % 3 == 0 { next(3.0) } else { next(90.0) };
        let length = if i % 2 == 0 { length } else { -length };
        let to = match i % 4 {
            0 => (from.0 + length, from.1),
            1 => (from.0, from.1 + length),
            2 => (from.0 + length, from.1 + length * 0.37),
            _ => (from.0 + 0.001, from.1 + length),
        };
        line(from, to)
    });
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", lines.collect())))
        .expect("追加できる");
    for pixels_per_point in [1.0, 1.25, 1.5, 2.0] {
        let mut scene = Scene::new(Point2::new(0.13, 0.21), 1.0);
        scene.pixels_per_point = pixels_per_point;
        scene
            .selection
            .insert(doc.entities().ids().next().expect("ある"));
        let what = format!("画素の細かさ {pixels_per_point}");
        scene.check(&doc, &mut ResolvedInstances::new(), &what);
    }
}

/// 縮小して 1 画素より短くなった線が、向きによらず、その場所の画素に残ること。
#[test]
fn a_line_shorter_than_a_pixel_leaves_a_dot() {
    for scale in [0.1, 0.001] {
        for pixels_per_point in [1.0, 1.25, 1.5, 2.0] {
            for (dx, dy) in [(4.0, 0.0), (0.0, 4.0), (-4.0, 0.0), (0.0, -4.0), (3.0, 3.0)] {
                for linetype in [LineType::Continuous, LineType::Dashed] {
                    let entity = line((7.0, 9.0), (7.0 + dx, 9.0 + dy));
                    let mut doc = Document::new();
                    doc.apply(Box::new(AddEntities::one("TEST", entity)))
                        .expect("追加できる");
                    doc.apply(Box::new(
                        SetLayerProperties::new(LayerId::ZERO).linetype(linetype),
                    ))
                    .expect("変えられる");
                    let mut scene = Scene::new(Point2::ORIGIN, scale);
                    scene.pixels_per_point = pixels_per_point;
                    let what = format!("{dx},{dy} 倍率 {scale} 細かさ {pixels_per_point}");
                    let mut resolved = ResolvedInstances::new();
                    assert!(scene.check(&doc, &mut resolved, &what) > 0, "{what}");
                    let at = scene
                        .vp
                        .model_to_screen(Point2::new(7.0 + dx / 2.0, 9.0 + dy / 2.0));
                    for corner in scene.triangles(&doc, &mut resolved, false).concat() {
                        let far = corner.0.distance(at) * pixels_per_point;
                        assert!(far < 3.0, "{what}: {far} 画素はなれた");
                    }
                }
            }
        }
    }
}

/// 描いた結果を決めるものが 1 つでも変わったら描き直し、変わらなければ描き直さない。
#[test]
fn it_is_drawn_again_only_when_something_changed() {
    let mut doc = drawing(Contents::Mixed, 300, 3);
    let mut resolved = ResolvedInstances::new();
    let sheet = side(300);
    let mut scene = Scene::new(Point2::new(sheet / 2.0, sheet / 2.0), 500.0 / sheet);
    let mut drawn = 0;
    let mut check = |scene: &Scene, doc: &Document, what: &str| {
        for _ in 0..2 {
            scene.check(doc, &mut resolved, what);
        }
        drawn += 1;
        assert_eq!(resolved.drawn, drawn, "{what}: 描き直した回数");
    };
    check(&scene, &doc, "はじめ");

    scene.vp.pan_px(egui::vec2(3.0, 0.0));
    check(&scene, &doc, "ずらす");
    scene.vp.zoom_about(SCREEN.center(), 1.1);
    check(&scene, &doc, "拡大する");
    scene.vp.set_rect(SCREEN.translate(egui::vec2(0.0, 5.0)));
    check(&scene, &doc, "作図領域が動く");
    scene.clip = SCREEN.shrink(100.0);
    check(&scene, &doc, "切り取る範囲を変える");
    scene.pixels_per_point = 1.5;
    check(&scene, &doc, "画素の細かさを変える");
    scene.background = egui::Color32::WHITE;
    check(&scene, &doc, "背景の色を変える");

    let first = doc.entities().ids().next().expect("ある");
    scene.selection.insert(first);
    check(&scene, &doc, "選ぶ");
    scene.selection.clear();
    check(&scene, &doc, "選択を外す");
    scene.hidden = Some(first);
    check(&scene, &doc, "1 つ隠す");

    let added = line((0.0, 0.0), (sheet, sheet));
    doc.apply(Box::new(AddEntities::one("TEST", added)))
        .expect("追加できる");
    check(&scene, &doc, "線を足す");
    doc.undo().expect("戻せる");
    check(&scene, &doc, "元に戻す");
    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO).visible(false),
    ))
    .expect("隠せる");
    check(&scene, &doc, "レイヤを隠す");
}

/// 編集に入ると、ほかの図形が薄くなる。
#[test]
fn editing_a_component_fades_the_rest() {
    let mut doc = drawing(Contents::Instances, 50, 3);
    let sheet = side(50);
    let mut scene = Scene::new(Point2::new(sheet / 2.0, sheet / 2.0), 500.0 / sheet);
    let mut resolved = ResolvedInstances::new();
    scene.check(&doc, &mut resolved, "はじめ");
    let instance = doc
        .entities()
        .iter()
        .find(|(_, e)| matches!(e.geom, Geometry::Instance(_)));
    let instance = instance.expect("ある").0;
    scene.editing = Some(EditSession::enter(&mut doc, instance).expect("入れる"));
    let before = scene.triangles(&doc, &mut resolved, false);
    scene.check(&doc, &mut resolved, "編集中");
    scene.editing = None;
    scene.check(&doc, &mut resolved, "編集の表示をやめる");
    assert_ne!(before, scene.triangles(&doc, &mut resolved, false));
}

/// 図面の後ろに描いた線が、図面と同じかたまりにならず、切り取る画素も変わらないこと。
#[test]
fn a_line_drawn_after_the_drawing_is_kept_apart() {
    let doc = drawing(Contents::Lines, 300, 7);
    let scene = Scene::new(Point2::new(0.0, 0.0), 1.0);
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
    let painter = egui::Painter::new(ctx.clone(), layer, scene.clip);
    let stroke = egui::Stroke::new(1.0, egui::Color32::RED);
    let ends = [egui::pos2(100.0, 100.0), egui::pos2(200.0, 300.0)];
    painter.line_segment(ends, stroke);
    draw_entities(
        &painter,
        &doc,
        &scene.vp,
        &scene.selection,
        &mut ResolvedInstances::new(),
        None,
        scene.background,
    );
    painter.line_segment(ends, stroke);
    for pixels_per_point in [1.0, 1.25, 1.5, 2.0] {
        // 図面が 1 と 2、仮の形が 3 と 4 を使う。
        let clips = [1.0, 2.0, 3.0, 4.0].map(|step| apart(&painter, step).clip_rect());
        for clip in clips {
            assert_ne!(clip, scene.clip);
            let pixels = |r: egui::Rect| {
                let corners = [r.min.x, r.min.y, r.max.x, r.max.y];
                corners.map(|v| (v * pixels_per_point).round())
            };
            assert_eq!(pixels(clip), pixels(scene.clip), "{pixels_per_point}");
        }
    }
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    assert_eq!(ctx.tessellate(output.shapes, 1.0).len(), 3);
}

/// 何万個も動かしている間の仮の形が、1 つずつ描いたものと同じ絵になること。塗りとの前後も同じ。
#[test]
fn a_large_preview_looks_the_same() {
    let count = u32::try_from(2 * CHUNK + 100).expect("小さい");
    for contents in [Contents::Mixed, Contents::Instances] {
        let doc = drawing(contents, count / 2, 9);
        let geoms = doc.entities().iter().map(|(_, e)| e.geom.clone());
        let geoms: Vec<Geometry> = geoms.collect();
        let half = side(count / 2) * 0.5;
        let scene = Scene::new(Point2::new(half, half), 300.0 / half);
        let together = scene.triangles_of(|painter| {
            draw_preview(
                painter,
                &scene.vp,
                &doc,
                &geoms,
                &mut ResolvedInstances::new(),
            );
        });
        let single = scene.triangles_of(|painter| {
            let resolved = &mut ResolvedInstances::new();
            for geom in geoms.chunks(1) {
                draw_preview(painter, &scene.vp, &doc, geom, resolved);
            }
        });
        assert!(single.len() > 1000);
        assert!(together == single, "{contents:?}");
    }
}

/// 控えは、上限までずつまとめる。中身と並びは変わらない。
#[test]
fn kept_pieces_are_joined_up_to_the_limit() {
    let piece = |at: f32| {
        let mut mesh = egui::Mesh::default();
        let corner = egui::pos2(at, 0.0);
        let rect = egui::Rect::from_min_size(corner, egui::Vec2::splat(1.0));
        for _ in 0..MOST / 10 {
            mesh.add_colored_rect(rect, egui::Color32::RED);
        }
        egui::Shape::mesh(mesh)
    };
    let given = [0.0, 1.0, 2.0, 3.0, 4.0].map(piece).to_vec();
    let joined = joined(given.clone());
    let of = |shapes: Vec<egui::Shape>| -> Vec<Vec<egui::Pos2>> {
        let mesh = |shape| match shape {
            egui::Shape::Mesh(mesh) => mesh.vertices.iter().map(|v| v.pos).collect(),
            other => panic!("三角形のはず: {other:?}"),
        };
        shapes.into_iter().map(mesh).collect()
    };
    let (given, joined) = (of(given), of(joined));
    assert_eq!(joined.len(), 3, "1 つが上限の 4 割");
    assert!(joined.iter().all(|piece| piece.len() <= MOST));
    assert!(given.concat() == joined.concat());
}

/// 仮の形が、図面とも、その後に描いたものとも、別のかたまりになること。手分けして描いたものどうしも、
/// まとめられない（まとめると、毎コマ全部の頂点を写す）。
#[test]
fn a_large_preview_is_not_copied() {
    let count = u32::try_from(3 * CHUNK).expect("小さい");
    let doc = drawing(Contents::Lines, count, 7);
    let geoms: Vec<Geometry> = doc.entities().iter().map(|(_, e)| e.geom.clone()).collect();
    let half = side(count) * 0.5;
    let scene = Scene::new(Point2::new(half, half), 300.0 / half);
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
    let painter = egui::Painter::new(ctx.clone(), layer, scene.clip);
    let mut resolved = ResolvedInstances::new();
    draw_entities(
        &painter,
        &doc,
        &scene.vp,
        &scene.selection,
        &mut resolved,
        None,
        scene.background,
    );
    draw_preview(&painter, &scene.vp, &doc, &geoms, &mut resolved);
    let ends = [egui::pos2(100.0, 100.0), egui::pos2(200.0, 300.0)];
    painter.line_segment(ends, egui::Stroke::new(1.0, egui::Color32::RED));
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    let given = output.shapes.len();
    assert!(given > 3, "図面・仮の形がいくつか・線: {given}");
    assert_eq!(ctx.tessellate(output.shapes, 1.0).len(), given);
}
