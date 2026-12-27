//! 図面の版が変わらないのに絵が変わる操作で、GPU の描き方（ADR-0092）でも今までの描き方でも、古い絵が残らず、
//! 同じ絵になること。
//!
//! アプリを 2 つの描き方で同じように動かし、作図領域を画素で比べる。

use std::collections::HashMap;

use cad_core::command::{AddEntities, DeleteEntities};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Point2};
use cad_core::{Entity, Geometry, Instance, LayerId};
use eframe::egui_wgpu::{RenderState, RendererOptions};
use egui::{Key, Vec2};
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup, WgpuTestRenderer};
use egui_kittest::Harness;

use super::dim_command::hover_model;
use super::file_dialog::ctrl;
use super::hatch_command::{walls, ROOM};
use super::huge_parts::{define, long_line, put};
use super::pull_parameter::{field, place, pull, pull_on, release};
use super::redo_ids::{click_model, run};
use super::text_entry::{add_text, double_click_text};
use super::{hover, press, settle, type_text, CadApp, P1, P2, SCREEN, SETTLE};
use crate::resolved::ResolvedInstances;

type App = Harness<'static, CadApp>;
/// 作図領域の画素。
type Picture = Vec<[u8; 4]>;

/// 2 つの描き方のどちらかで動かし、操作ごとに絵を残す。
struct Run {
    h: App,
    state: RenderState,
    is_gpu: bool,
    taken: Vec<(&'static str, Picture)>,
}

impl Run {
    fn new(is_gpu: bool) -> Self {
        let state = create_render_state(default_wgpu_setup(), RendererOptions::PREDICTABLE);
        let mut h = Harness::builder()
            .with_size(SCREEN)
            .renderer(WgpuTestRenderer::from_render_state(state.clone()))
            .build_eframe(|cc| {
                cc.egui_ctx
                    .all_styles_mut(|style| style.visuals.text_cursor.blink = false);
                CadApp::new(None)
            });
        h.run_steps(SETTLE);
        let mut run = Self {
            h,
            state,
            is_gpu,
            taken: Vec::new(),
        };
        run.forget();
        run
    }

    /// 描いた結果の控えを全部捨てる。
    fn forget(&mut self) {
        let app = self.h.state_mut();
        app.resolved = ResolvedInstances::new();
        assert!(!self.is_gpu || app.use_gpu(&self.state));
    }

    fn picture(&mut self) -> Picture {
        let shown = self.h.state().resolved.on_gpu().is_shown();
        assert_eq!(shown, self.is_gpu, "頼んだ描き方で描いていない");
        let image = self.h.render().expect("描ける");
        let canvas = self.h.state().viewport.rect();
        // 1 画素ずつ選ぶと、最適化しないテストでは、描くより時間が掛かる。
        let width = usize::try_from(image.width()).expect("小さい");
        let (pixels, _) = image.as_raw().as_chunks::<4>();
        let columns = inside(width, canvas.x_range());
        let rows = inside(pixels.len() / width, canvas.y_range());
        let rows = rows.map(|y| &pixels[y * width..][columns.clone()]);
        rows.collect::<Vec<_>>().concat()
    }

    /// いまの絵を `name` として残す。控えを捨てて描き直しても同じことと、前の絵と違うことを確かめる。
    fn take(&mut self, name: &'static str) {
        let kept = self.picture();
        self.forget();
        self.h.step();
        let fresh = self.picture();
        let way = if self.is_gpu { "GPU" } else { "今まで" };
        let count = apart(&kept, &fresh);
        assert_eq!(count, 0, "{way}・{name}: 古い絵が残っている");
        if let Some((before, last)) = self.taken.last() {
            assert!(
                apart(last, &kept) > 0,
                "{way}・{name}: {before} から変わらない"
            );
        }
        self.taken.push((name, kept));
    }

    fn taken(&self, name: &str) -> &Picture {
        let found = self.taken.iter().find(|(taken, _)| *taken == name);
        &found.expect("残した").1
    }

    /// 戻したら、絵も元どおり。
    fn same(&self, a: &str, b: &str) {
        let count = apart(self.taken(a), self.taken(b));
        assert_eq!(count, 0, "{a} と {b} が違う");
    }
}

/// 並んだ `count` 個の画素のうち、真ん中が `range` に入るもの。
fn inside(count: usize, range: egui::Rangef) -> std::ops::Range<usize> {
    let is_inside = |i: &usize| {
        let i = u16::try_from(*i).expect("小さい");
        range.contains(f32::from(i) + 0.5)
    };
    let from = (0..count).find(is_inside).expect("画面の中にある");
    from..from + (from..count).take_while(is_inside).count()
}

/// 違う画素の数。
fn apart(a: &Picture, b: &Picture) -> usize {
    assert_eq!(a.len(), b.len());
    if a.as_flattened() == b.as_flattened() {
        return 0;
    }
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// `scene` を 2 つの描き方で動かして、残した絵を比べる。
fn compare(scene: impl Fn(&mut Run)) {
    let [before, after] = [false, true].map(|is_gpu| {
        let mut run = Run::new(is_gpu);
        scene(&mut run);
        run.taken
    });
    assert_eq!(before.len(), after.len());
    for ((name, a), (_, b)) in before.iter().zip(&after) {
        assert_eq!(a.len(), b.len(), "{name}");
        let mut colors = HashMap::new();
        for run in a.chunk_by(|a, b| a == b) {
            *colors.entry(run[0]).or_insert(0) += run.len();
        }
        let ground = colors.into_iter().max_by_key(|(_, n)| *n);
        let ground = ground.expect("画素がある").0;
        let (mut inked, mut far) = (0_u32, 0_u32);
        for (a, b) in a.iter().zip(b) {
            inked += u32::from(*a != ground || *b != ground);
            if a != b {
                let apart = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                far += u32::from(apart > Some(32));
            }
        }
        println!("{name}: 32 を超えて違う画素 {far}（線 {inked}）");
        assert!(inked > 200, "{name}: 何も描いていない");
        assert!(far <= 20, "{name}: {far} / {inked}");
    }
}

/// 値を引いている間・やめた後・離した後・取り消した後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_pulled_part_on_the_gpu_is_always_up_to_date() {
    compare(|r| {
        place(&mut r.h);
        // 絵には、マウスの矢印も入る。
        let rest = |r: &mut Run| hover(&mut r.h, P2);
        rest(r);
        r.take("はじめ");
        let revision = r.h.state().doc.revision();
        for slides in [false, true] {
            let from = field(&r.h, slides);
            let at = pull(&mut r.h, from, 5);
            r.take(if slides { "つまみ" } else { "欄" });
            let at = pull_on(&mut r.h, at, 5);
            r.take(if slides {
                "つまみをもっと"
            } else {
                "欄をもっと"
            });
            press(&mut r.h, Key::Escape);
            release(&mut r.h, at);
            assert_eq!(r.h.state().doc.revision(), revision, "図面は変わらない");
            // `Esc` は選択も外す。
            let app = r.h.state_mut();
            app.session.select_all(&app.doc);
            rest(r);
            r.take(if slides {
                "つまみをやめた"
            } else {
                "欄をやめた"
            });
        }
        r.same("はじめ", "欄をやめた");
        r.same("はじめ", "つまみをやめた");
        let from = field(&r.h, false);
        let at = pull(&mut r.h, from, 10);
        release(&mut r.h, at);
        r.take("離した");
        assert_ne!(r.h.state().doc.revision(), revision);
        r.same("欄をもっと", "離した");
        r.h.state_mut().doc.undo().expect("戻せる");
        rest(r);
        r.take("取り消した");
        r.same("はじめ", "取り消した");
    });
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn add(h: &mut App, geoms: Vec<Geometry>) {
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let command = AddEntities::many("TEST", entities.collect());
    h.state_mut().doc.apply(Box::new(command)).expect("足せる");
    settle(h);
}

/// 塗りの見本・開いた所の赤い丸・測る所の色と、引く所の色。どれも図面の下か上に、毎回描く。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn marks_around_the_drawing_on_the_gpu_come_and_go() {
    compare(|r| {
        hover(&mut r.h, P1);
        let mut geoms = walls(&ROOM, true);
        geoms.push(Geometry::Circle(Circle::new(p(200.0, 150.0), 40.0)));
        let open = ROOM.map(|(x, y)| (x + 300.0, y));
        let ends = [&open[..], &[(400.0, 53.0)]].concat();
        geoms.extend(walls(&ends, false));
        add(&mut r.h, geoms);
        hover_model(&mut r.h, p(350.0, 200.0));
        r.take("はじめ");
        run(&mut r.h, "HATCH");
        r.take("塗りを始めた");
        hover_model(&mut r.h, p(130.0, 80.0));
        settle(&mut r.h);
        r.take("塗りの見本");
        hover_model(&mut r.h, p(200.0, 150.0));
        settle(&mut r.h);
        r.take("中の円の見本");
        click_model(&mut r.h, p(500.0, 150.0));
        assert!(r.h.state().session.region_gap().is_some(), "前提");
        r.take("赤い丸");
        press(&mut r.h, Key::Escape);
        press(&mut r.h, Key::Escape);
        hover_model(&mut r.h, p(350.0, 200.0));
        r.take("終えても残る丸");
        run(&mut r.h, "AREA");
        click_model(&mut r.h, p(130.0, 80.0));
        hover_model(&mut r.h, p(350.0, 200.0));
        r.take("測った部屋");
        run(&mut r.h, "S");
        hover_model(&mut r.h, p(120.0, 100.0));
        settle(&mut r.h);
        r.take("引く色");
        press(&mut r.h, Key::Escape);
        press(&mut r.h, Key::Escape);
        // 直したら、丸も消える。
        add(&mut r.h, walls(&[(400.0, 53.0), (400.0, 50.0)], false));
        assert!(r.h.state().session.region_gap().is_none(), "前提");
        hover_model(&mut r.h, p(350.0, 200.0));
        r.take("直した");
    });
}

/// 中の線の端が離れている所の赤い丸。指す前から・塗った後・測った後に出て、線が増えて調べられなくなれば消える。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ends_that_just_miss_are_marked_on_the_gpu() {
    compare(|r| {
        let marks = |r: &Run| r.h.state().session.gaps().len();
        hover(&mut r.h, P1);
        let mut geoms = walls(&ROOM, true);
        geoms.extend(walls(&[(200.0, 50.0), (200.0, 249.0)], false));
        add(&mut r.h, geoms);
        // いまの 5 本までは調べられる。
        r.h.state_mut().session.limit_region_lines(5);
        let (inside, outside) = (p(150.0, 100.0), p(400.0, 200.0));
        hover_model(&mut r.h, outside);
        r.take("はじめ");
        run(&mut r.h, "HATCH");
        hover_model(&mut r.h, inside);
        settle(&mut r.h);
        assert_eq!(marks(r), 1, "前提");
        r.take("塗る前");
        click_model(&mut r.h, inside);
        hover_model(&mut r.h, outside);
        assert_eq!(marks(r), 1, "前提");
        r.take("塗った後");
        press(&mut r.h, Key::Escape);
        r.take("終えた後");
        run(&mut r.h, "AREA");
        click_model(&mut r.h, inside);
        hover_model(&mut r.h, outside);
        assert_eq!(marks(r), 1, "前提");
        r.take("測った後");
        add(&mut r.h, walls(&[(120.0, 270.0), (280.0, 270.0)], false));
        assert_eq!(marks(r), 0, "前提");
        r.take("線が増えた");
    });
}

/// 打ち直している文字は、元の字を隠す。やめれば出てくる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_text_being_edited_on_the_gpu_is_hidden_and_comes_back() {
    compare(|r| {
        hover(&mut r.h, P1);
        let id = add_text(&mut r.h, P1, "居間");
        add_text(&mut r.h, P1 + egui::vec2(0.0, 80.0), "B5");
        hover(&mut r.h, P2);
        r.take("はじめ");
        let revision = r.h.state().doc.revision();
        double_click_text(&mut r.h, id);
        assert_eq!(r.h.state().resolved.hidden(), Some(id), "前提");
        hover(&mut r.h, P2);
        r.take("打ち直している");
        type_text(&mut r.h, "X");
        r.take("1 字打った");
        press(&mut r.h, Key::Escape);
        press(&mut r.h, Key::Escape);
        assert_eq!(r.h.state().doc.revision(), revision, "前提");
        hover(&mut r.h, P2);
        r.take("やめた");
        r.same("はじめ", "やめた");
    });
}

/// 中身が多すぎる部品は、どちらの描き方でも同じ枠になる（ADR-0093）。乗せる・選ぶ・動かす・合計が減って中身が
/// 出る・戻してまた枠になるまで。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_framed_part_on_the_gpu_looks_the_same() {
    compare(|r| {
        hover(&mut r.h, P1);
        let doc = &mut r.h.state_mut().doc;
        // 1000 万の線。1 つだけでも枠になる。
        let mut huge = define(doc, "点", vec![long_line()]);
        for level in 1..=7 {
            huge = define(doc, &format!("点群{level}"), vec![put(huge); 10]);
        }
        // 図形の無い入れ子も数えるので、線は 1000 本でも、重さは 100 万ほど。5 つ並べると枠になる。
        let empty = define(doc, "空", Vec::new());
        let mut contents = vec![put(empty); 998];
        contents.push(long_line());
        let row = define(doc, "列", contents);
        let line = |x: f64, y: f64| {
            let placement = Placement::new(p(x, y), 0.4, 0.6, false).expect("置ける");
            let part = Instance::new(row, placement);
            Entity::new(Geometry::Instance(part), LayerId::ZERO)
        };
        let mut lines = vec![line(0.0, 0.0), line(0.0, 60.0), line(30.0, 90.0)];
        lines.extend(vec![put(row); 997]);
        let heavy = define(doc, "重い", lines);
        let at = |id, x: f64, y: f64, angle: f64| {
            let placement = Placement::new(p(x, y), angle, 1.0, x > 300.0).expect("置ける");
            Entity::new(
                Geometry::Instance(Instance::new(id, placement)),
                LayerId::ZERO,
            )
        };
        let mut parts = vec![at(huge, 50.0, 20.0, 0.5)];
        parts.extend((0..5_u8).map(|i| {
            let i = f64::from(i);
            at(heavy, 100.0 + i * 110.0, 100.0 + i * 30.0, i * 0.3)
        }));
        let add = AddEntities::many("ADD", parts);
        doc.apply(Box::new(add)).expect("置ける");
        let whole = crate::input::ViewAction::ZoomExtents;
        r.h.state_mut().apply_view_action(whole);
        settle(&mut r.h);
        hover(&mut r.h, P2 + egui::vec2(200.0, 0.0));
        r.take("枠");
        let count = |r: &Run| {
            let app = r.h.state();
            let entities = app.doc.entities().iter();
            let layers = app.doc.layers();
            let shown = entities.map(|(id, e)| app.resolved.shown(id, e, layers).count());
            shown.sum::<usize>()
        };
        assert!(count(r) <= 6 * 3, "前提: 枠だけ {}", count(r));
        let frame = r.h.state().doc.shown_bbox();
        hover_model(&mut r.h, frame.center());
        ctrl(&mut r.h, Key::A);
        r.take("選んだ");
        run(&mut r.h, "MOVE");
        run(&mut r.h, "0,0");
        r.take("動かす");
        let at = r.h.state().viewport.model_to_screen(frame.center());
        hover(&mut r.h, at + Vec2::new(40.0, 25.0));
        r.take("もっと動かす");
        press(&mut r.h, Key::Escape);
        press(&mut r.h, Key::Escape);
        hover(&mut r.h, P2 + egui::vec2(200.0, 0.0));
        let doc = &mut r.h.state_mut().doc;
        let last = doc.entities().ids().last().expect("ある");
        let delete = DeleteEntities::new("ERASE", vec![last]);
        doc.apply(Box::new(delete)).expect("消せる");
        settle(&mut r.h);
        assert!(count(r) >= 4 * 1000, "前提: 中身が出る");
        r.take("1 つ減らした");
        r.h.state_mut().doc.undo().expect("戻せる");
        settle(&mut r.h);
        r.take("戻した");
        r.same("枠", "戻した");
    });
}
