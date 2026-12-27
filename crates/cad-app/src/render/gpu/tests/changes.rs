//! 図面や見る所が変わったときに、古い絵が残らず、欠けもしないこと。GPU で描けないときに、今までの描き方へ移ること。

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::super::{points, Drawing, Gpu, Source};
use super::compare::{all_annotations, define, difference, render_state, Both, Scene, Shared, Way};
use crate::render::{wants_gpu, InkOptions, LayerKey, Sheet};
use crate::resolved::ResolvedInstances;
use crate::selection::Selection;
use crate::test_util::drawings::{drawing, side, Contents};
use cad_core::command::{AddEntities, DeleteEntities, SetLayerProperties};
use cad_core::component::Placement;
use cad_core::geom::{Aabb, Hatch, HatchFill, HatchLine, Line, Point2, Polyline, Vec2};
use cad_core::{Document, Entity, EntityId, Geometry, Instance, LayerId};
use eframe::egui_wgpu::wgpu::DeviceType;

/// 使い回した控えで描いた絵が、まっさらから描いたものと 1 画素も違わないことを確かめ、その絵を返す。
fn picture(both: &mut Both, way: Way, what: &str) -> Vec<[u8; 4]> {
    let kept = both.picture(way).pixels;
    let before = std::mem::take(&mut both.shared.borrow_mut().kept);
    {
        let new = &mut both.shared.borrow_mut().kept;
        new.use_gpu((way == Way::Real).then(|| both.gpu.clone()));
        new.hide(before.hidden());
        new.pose(before.posed().to_vec());
    }
    let fresh = both.picture(way).pixels;
    both.shared.borrow_mut().kept = before;
    assert!(kept == fresh, "{way:?}、{what}: 古い絵が残っている");
    kept
}

/// 図面・選択・レイヤ・背景・隠す図形・引いている間の形を変えた次のコマで、絵が正しい。今までの描き方でも。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_change_shows_on_the_gpu_in_the_next_frame() {
    for way in [Way::Real, Way::Before] {
        changes_show_in_the_next_frame(way);
    }
}

fn changes_show_in_the_next_frame(way: Way) {
    let mut both = Both::new(all_annotations(), 1.0);
    both.shared.borrow_mut().scene = Scene::new(Point2::new(560.3, 235.1), 0.7);
    let mut seen = vec![picture(&mut both, way, "はじめ")];
    let first = both
        .shared
        .borrow()
        .doc
        .entities()
        .ids()
        .nth(5)
        .expect("ある");
    let mut check = |what: &str, change: &dyn Fn(&mut Shared)| {
        change(&mut both.shared.borrow_mut());
        let now = picture(&mut both, way, what);
        assert!(*seen.last().expect("ある") != now, "{what}: 絵が変わらない");
        seen.push(now);
    };
    check("選ぶ", &|s| {
        s.scene.selection.insert(first);
    });
    check("選択を外す", &|s| s.scene.selection.clear());
    check("隠す", &|s| s.kept.hide(Some(first)));
    check("隠すのをやめる", &|s| s.kept.hide(None));
    for scale in [0.7, 0.9] {
        check("引く", &|s| s.kept.pose(posed(&s.doc, scale)));
    }
    check("引くのをやめる", &|s| s.kept.pose(Vec::new()));
    check("背景を変える", &|s| {
        s.scene.background = egui::Color32::WHITE
    });
    check("背景を戻す", &|s| {
        s.scene.background = egui::Color32::from_gray(10);
    });
    check("消す", &|s| {
        let ids = s.doc.entities().ids().step_by(2).collect();
        s.doc
            .apply(Box::new(DeleteEntities::new("TEST", ids)))
            .expect("消せる");
    });
    check("元に戻す", &|s| {
        s.doc.undo().map(|_| ()).expect("戻せる")
    });
    check("やり直す", &|s| {
        s.doc.redo().map(|_| ()).expect("やり直せる")
    });
    check("レイヤを隠す", &|s| {
        let hide = SetLayerProperties::new(LayerId::ZERO).visible(false);
        s.doc.apply(Box::new(hide)).expect("隠せる");
    });
    check("別の図面", &|s| {
        s.doc = drawing(Contents::Mixed, 500, 3);
        s.kept.document_replaced();
    });
    let same = |a: usize, b: usize| assert!(seen[a] == seen[b], "{a} と {b}");
    same(0, 2);
    same(0, 4);
    same(0, 7);
    same(0, 9);
    same(0, 11);
    same(10, 12);
    if way == Way::Before {
        return;
    }
    // 窓を、画素の細かい画面へ移す。
    let made = both.shared.borrow().kept.on_gpu().made;
    both.harness.set_pixels_per_point(1.5);
    let finer = picture(&mut both, way, "画素の細かさを変える");
    assert!(finer != *seen.last().expect("ある"));
    assert_eq!(
        both.shared.borrow().kept.on_gpu().made,
        made,
        "点は作り直さない"
    );
}

/// `doc` の部品を全部、`scale` の大きさにした形。
fn posed(doc: &Document, scale: f64) -> Vec<(EntityId, Instance)> {
    let entities = doc.entities().iter();
    let posed = entities.filter_map(|(id, entity)| {
        let Geometry::Instance(inst) = &entity.geom else {
            return None;
        };
        let mut inst = inst.clone();
        inst.placement.scale = scale;
        Some((id, inst))
    });
    posed.collect()
}

/// どんなに速いマシンでも、次の点を少しずつ作る。[`MANY`] 個の図面が、10 コマほどで終わる重さずつ。
fn slowly(gpu: &mut Gpu) {
    gpu.slice = Duration::ZERO;
    gpu.at_once = 1_800;
}

/// [`slowly`] で作ると、何コマも掛かる図形の数。
const MANY: u32 = 3_000;

/// 拡大・縮小・移動を続ける間、次の点を何コマかに分けて作っても、絵が欠けない。止まれば、描き直しも止まる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn nothing_goes_missing_on_the_gpu_while_the_next_points_are_made() {
    let sheet = side(MANY);
    let doc = || drawing(Contents::Mixed, MANY, 161);
    let mut right = Both::new(doc(), 1.0);
    let mut both = Both::tuned(doc(), 1.0, slowly);
    let mut scene = Scene::new(Point2::new(sheet / 2.0, sheet / 2.0), 540.0 / sheet);
    let mut building = 0;
    for step in 0..60_u8 {
        let (factor, pan) = match step / 15 {
            0 => (1.07, 0.0),
            1 => (1.0, 30.0),
            2 => (0.94, 0.0),
            _ => (1.06, -25.0),
        };
        scene.vp.zoom_about(egui::pos2(300.0, 200.0), factor);
        scene.vp.pan_px(egui::vec2(pan, pan / 3.0));
        both.shared.borrow_mut().scene = scene.clone();
        right.shared.borrow_mut().scene = scene.clone();
        let shown = both.picture(Way::Real);
        let right = right.picture(Way::Fine);
        // 曲線が少し粗いのはよい。
        let found = difference(&right, &shown, scene.background);
        assert!(found.share < 0.02, "{step} コマ目: {found:?}");
        building += u32::from(both.shared.borrow().kept.on_gpu().is_building());
    }
    assert!(building > 20, "分けて作ったコマが {building} 回だけ");
    let made = both.shared.borrow().kept.on_gpu().made;
    assert!(made.1 >= 3, "{made:?}");
    // はじめの 1 回のほかは、その場で全部は作らない。
    assert_eq!(made.0, 1, "{made:?}");

    let mut frames = 0;
    both.draw(Way::Real);
    while both.harness.ctx.has_requested_repaint() {
        both.draw(Way::Real);
        frames += 1;
        assert!(frames < 30, "描き直しが止まらない");
    }
    assert!(!both.shared.borrow().kept.on_gpu().is_building());
}

/// 前の点の範囲から一度に飛び出しても、そのコマから欠けない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_sudden_jump_on_the_gpu_shows_everything() {
    let sheet = side(MANY);
    let doc = || drawing(Contents::Mixed, MANY, 161);
    let mut right = Both::new(doc(), 1.0);
    let mut both = Both::tuned(doc(), 1.0, slowly);
    let mut scene = Scene::new(Point2::new(sheet / 2.0, sheet / 2.0), 2700.0 / sheet);
    for (step, (factor, pan)) in [
        (1.0, 0.0),
        (1.0, 1500.0),
        (0.2, 0.0),
        (9.0, 0.0),
        (1.0, -2600.0),
        (0.1, 200.0),
    ]
    .into_iter()
    .enumerate()
    {
        scene.vp.zoom_about(egui::pos2(300.0, 200.0), factor);
        scene.vp.pan_px(egui::vec2(pan, 0.0));
        both.shared.borrow_mut().scene = scene.clone();
        right.shared.borrow_mut().scene = scene.clone();
        let shown = both.picture(Way::Real);
        let found = difference(&right.picture(Way::Fine), &shown, scene.background);
        assert!(found.share < 0.02, "{step} 回目: {found:?}");
    }
}

/// 線が何百万本にもなる模様だけは、順番の途中で今までの描き方をはさみ、上に乗る線も隠さない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_huge_pattern_is_painted_between_the_points_on_the_gpu() {
    let square =
        |from: f64, to: f64| Polyline::rectangle(Point2::new(from, from), Point2::new(to, to));
    let fine = HatchFill::Lines(
        [0.0, 0.7]
            .map(|angle| HatchLine {
                dashes: vec![1.0, -1.0],
                ..HatchLine::parallel(Point2::ORIGIN, angle, 1.0)
            })
            .to_vec(),
    );
    let hatches = [
        Hatch::new(vec![square(-50.0, 0.0)], HatchFill::Solid),
        Hatch::new(vec![square(-9000.0, 9000.0)], fine),
        Hatch::new(vec![square(0.0, 40.0)], HatchFill::Solid),
    ];
    let mut geoms: Vec<_> = hatches
        .map(|h| Geometry::Hatch(h.expect("塗れる")))
        .to_vec();
    let line = Line::new(Point2::new(-60.0, -40.0), Point2::new(60.0, 50.0));
    geoms.push(Geometry::Line(line));
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let mut doc = Document::new();
    let add = AddEntities::many("TEST", entities.collect());
    doc.apply(Box::new(add)).expect("足せる");
    let mut both = Both::new(doc, 1.0);
    for zoom in [4.0, 5.0] {
        let scene = Scene::new(Point2::new(0.3, 0.2), zoom);
        both.compare(scene, &format!("huge_pattern_{zoom}"));
        both.draw(Way::Real);
        assert_eq!(both.shared.borrow().kept.on_gpu().painted(), 1);
    }
}

/// 中身の多い部品の中の塗りを、何番目にあっても、ほかの塗りと取り違えない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn hatches_far_into_a_part_on_the_gpu_keep_their_shapes() {
    // 256 個ずつに分けて作る。どの区切りにも、頭から数えて同じ所に、違う形の塗りを置く。
    let hatch = |i: u16| {
        let (piece, nth) = (i / 256, i % 256);
        let column = [0, 100, 255].iter().position(|n| *n == nth)?;
        let column = f64::from(u8::try_from(column).expect("小さい"));
        let at = Point2::new(column * 100.0, f64::from(piece) * 100.0);
        let corner = |x: f64, y: f64| at + Vec2::new(x, y);
        let corners = match piece {
            0 => vec![corner(0.0, 0.0), corner(80.0, 0.0), corner(0.0, 80.0)],
            1 => vec![corner(10.0, 40.0), corner(80.0, 0.0), corner(80.0, 80.0)],
            _ => vec![
                corner(0.0, 30.0),
                corner(90.0, 30.0),
                corner(90.0, 60.0),
                corner(0.0, 60.0),
            ],
        };
        // 真ん中の列は、細かくて面で塗る模様。
        let fill = if nth == 100 {
            HatchFill::Lines(vec![HatchLine::parallel(Point2::ORIGIN, 0.7, 1.0)])
        } else {
            HatchFill::Solid
        };
        let hatch = Hatch::new(vec![Polyline::new(corners, true)], fill);
        Some(Geometry::Hatch(hatch.expect("塗れる")))
    };
    let parts = (0..3 * 256_u16).map(|i| {
        let geom = hatch(i).unwrap_or_else(|| {
            let from = Point2::new(f64::from(i) / 3.0, 290.0);
            Geometry::Line(Line::new(from, from + Vec2::new(0.0, 5.0)))
        });
        Entity::new(geom, LayerId::ZERO)
    });
    let mut doc = Document::new();
    define(&mut doc, "部品", parts.collect());
    let part = doc.definitions().by_name("部品").expect("作った");
    let part = Geometry::Instance(Instance::new(part, Placement::at(Point2::ORIGIN)));
    let add = AddEntities::one("TEST", Entity::new(part, LayerId::ZERO));
    doc.apply(Box::new(add)).expect("足せる");
    let mut both = Both::new(doc, 1.0);
    both.compare(
        Scene::new(Point2::new(140.3, 145.2), 1.7),
        "far_into_a_part",
    );
    both.draw(Way::Real);
    let made = |both: &Both| {
        let shared = both.shared.borrow();
        shared.kept.faces().made.load(Ordering::Relaxed)
    };
    assert!(made(&both) >= 9, "塗りごとに割る");
}

/// 選択を変えても、遠くまで動かしても、塗りの台形は割り直さない。拡大の段階か図面が変われば割り直す。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn the_faces_of_a_hatch_on_the_gpu_are_kept() {
    let mut both = Both::new(all_annotations(), 1.0);
    let center = Point2::new(560.3, 235.1);
    let made = |both: &mut Both| {
        both.draw(Way::Real);
        let shared = both.shared.borrow();
        shared.kept.faces().made.load(Ordering::Relaxed)
    };
    both.shared.borrow_mut().scene = Scene::new(center, 0.7);
    let first = made(&mut both);
    assert!(first > 0);
    {
        let Shared { doc, scene, .. } = &mut *both.shared.borrow_mut();
        doc.entities().ids().step_by(2).for_each(|id| {
            scene.selection.insert(id);
        });
    }
    assert_eq!(made(&mut both), first, "選んだ");
    for step in 1..6 {
        let to = center + Vec2::new(f64::from(step) * 700.0, 0.0);
        both.shared.borrow_mut().scene.vp.look_at(to, 0.7);
        assert_eq!(made(&mut both), first, "動かした");
    }
    both.shared.borrow_mut().scene.vp.look_at(center, 2.8);
    let finer = made(&mut both);
    assert!(finer > first, "拡大した");
    both.shared.borrow_mut().doc.undo().expect("戻せる");
    made(&mut both);
    both.shared.borrow_mut().doc.redo().expect("やり直せる");
    let again = made(&mut both);
    assert!(
        (1..finer).contains(&again),
        "図面が変われば、数え直しになる: {again}"
    );
}

/// 中身がとても多い部品 1 つも、いくつかのバッファと何コマかに分けて置く。1 つのバッファに載らないからと、今までの
/// 描き方に落ちない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_part_with_very_many_shapes_on_the_gpu_is_split() {
    let mut doc = Document::new();
    let grid = |count: u16, columns: u16, step: Vec2| {
        (0..count).map(move |i| {
            let (x, y) = (f64::from(i % columns), f64::from(i / columns));
            Point2::new(x * step.x, y * step.y)
        })
    };
    let layered = |geom| Entity::new(geom, LayerId::ZERO);
    let lines = grid(500, 25, Vec2::new(4.0, 4.0));
    let lines = lines.map(|at| Geometry::Line(Line::new(at, at + Vec2::new(2.7, 1.9))));
    define(&mut doc, "列", lines.map(layered).collect());
    let row = doc.definitions().by_name("列").expect("作った");
    let put = |id, at| layered(Geometry::Instance(Instance::new(id, Placement::at(at))));
    let rows = grid(400, 20, Vec2::new(100.0, 80.0)).map(|at| put(row, at));
    define(&mut doc, "重い", rows.collect());
    let heavy = doc.definitions().by_name("重い").expect("作った");
    let add = AddEntities::one("TEST", put(heavy, Point2::ORIGIN));
    doc.apply(Box::new(add)).expect("足せる");

    let mut both = Both::tuned(doc, 1.0, |gpu| {
        // 線 1 本に 40 バイトなので、全部で 8MB。
        gpu.most_bytes = 6_000_000;
        gpu.slice = Duration::ZERO;
        gpu.at_once = 30_000;
    });
    let mut scene = Scene::new(Point2::new(1000.0, 800.0), 0.35);
    let check = |scene: &Scene, both: &mut Both| {
        both.shared.borrow_mut().scene = scene.clone();
        both.draw(Way::Real);
        let mut frames = 0;
        while both.shared.borrow().kept.on_gpu().is_building() {
            both.draw(Way::Real);
            frames += 1;
        }
        let shown = both.picture(Way::Real);
        let made = both.shared.borrow().kept.on_gpu().made;
        let found = difference(&both.picture(Way::Before), &shown, scene.background);
        assert!(found.share < 0.01, "{found:?}");
        // 今までの描き方へ移ると、GPU に置いたものを捨てる。
        both.draw(Way::Real);
        (frames, made)
    };
    assert_eq!(check(&scene, &mut both), (0, (1, 0)));
    scene.vp.zoom_about(egui::pos2(300.0, 200.0), 1.7);
    let (frames, made) = check(&scene, &mut both);
    assert_eq!(made, (1, 1));
    assert!(frames >= 5, "{frames} コマに分けただけ");
}

/// GPU の用意ができなければ、今までの描き方のまま。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_broken_shader_on_the_gpu_is_noticed() {
    let state = render_state();
    assert!(Gpu::with_shader(&state, "これはシェーダではない").is_none());
    let mut wrong = include_str!("../lines.wgsl").to_owned();
    wrong = wrong.replace("fn fs_gamma", "fn fs_other");
    assert!(Gpu::with_shader(&state, &wrong).is_none());
    assert!(Gpu::new(&state).is_some());
}

/// `gpu` で 1 コマ描いてみて、GPU で描いたかを返す。
fn draws(gpu: &std::sync::Arc<Gpu>, doc: &Document, drawing: &mut Drawing) -> bool {
    let scene = Scene::new(Point2::new(100.0, 100.0), 1.0);
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let painter = egui::Painter::new(ctx.clone(), egui::LayerId::background(), scene.vp.rect());
    let selection = Selection::new();
    let mut resolved = ResolvedInstances::new();
    resolved.refresh(doc);
    let key = LayerKey {
        viewport: scene.vp,
        selection: selection.revision(),
        is_editing: false,
        hidden: None,
        background: scene.background,
        ink: InkOptions::of(&painter),
    };
    let sheet = Sheet::new(doc, &scene.vp, &selection, None, scene.background);
    let source = Source {
        gpu,
        sheet: &sheet,
        doc,
    };
    let is_drawn = drawing.draw(source, &mut resolved, &painter, &key);
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    is_drawn
}

/// 載りきらないときと、GPU の状態が無くなったときは、止まらずに今までの描き方へ移る。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_full_or_lost_device_on_the_gpu_is_noticed() {
    let state = render_state();
    let doc = drawing(Contents::Mixed, 300, 7);
    let small = Gpu::tuned(&state, |gpu| gpu.most_bytes = 2_000);
    let mut full = Drawing::default();
    for _ in 0..2 {
        assert!(!draws(&small, &doc, &mut full));
        assert!(!full.is_shown());
    }
    // 1 つに載らなくても、いくつかに分ければ載る。
    let split = Gpu::tuned(&state, |gpu| gpu.most_bytes = 1_000_000);
    assert!(draws(&split, &doc, &mut Drawing::default()));

    let gpu = Gpu::new(&state).expect("用意できる");
    // GPU の上限より大きなバッファは、確保できないと分かる。
    let most = state.device.limits().max_buffer_size;
    let most = usize::try_from(most).expect("収まる");
    assert!(gpu.filled(most + 4, std::iter::empty()).is_none());
    assert!(draws(&gpu, &doc, &mut Drawing::default()));
    state.device.destroy();
    assert!(!draws(&gpu, &doc, &mut Drawing::default()));
}

/// 環境変数が先で、無ければ本物の GPU のときだけ使う。
#[test]
fn a_software_adapter_is_not_used_unless_asked() {
    for device in [
        DeviceType::DiscreteGpu,
        DeviceType::IntegratedGpu,
        DeviceType::Other,
    ] {
        assert!(wants_gpu(None, device));
        assert!(wants_gpu(Some("1"), device));
        assert!(!wants_gpu(Some("0"), device));
    }
    assert!(!wants_gpu(None, DeviceType::Cpu));
    assert!(wants_gpu(Some("1"), DeviceType::Cpu));
    assert!(!wants_gpu(Some("0"), DeviceType::Cpu));
}

/// 画面から遠いかたまりは描かず、続いたものは 1 つにまとめる。並びは変わらない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn far_blocks_are_skipped_on_the_gpu() {
    let state = render_state();
    let gpu = Gpu::new(&state).expect("用意できる");
    let area = |x: f64| Aabb::new(Point2::new(x, 0.0), Point2::new(x + 1.0, 1.0));
    let block = |points: std::ops::Range<usize>, x: f64| points::Block {
        points,
        area: area(x),
    };
    let piece = points::Piece {
        bytes: vec![0; 60 * points::BYTES],
        blocks: vec![
            block(0..10, 0.0),
            block(10..20, 1.0),
            block(20..30, 50.0),
            block(30..45, 0.5),
            block(45..60, 80.0),
        ],
    };
    let stored = gpu.upload(&[piece]).expect("載る");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].seen_in(&area(0.5)), [0..20, 30..45]);
    let all = stored[0].seen_in(&area(0.0).expanded(1000.0));
    assert_eq!(all, std::iter::once(0..60).collect::<Vec<_>>());
    assert!(stored[0].seen_in(&area(-20.0)).is_empty());
}
