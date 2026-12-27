//! 大きな図面を開いて一通り操作したときの、時間の表（Issue #158、ADR-0089）。
//!
//! ```sh
//! cargo test --release -p cad-app -- --ignored --nocapture large_drawings
//! ```
//!
//! 図形の数は `YMCAD_COUNTS`（例: `10000,100000`）、中身は `YMCAD_CONTENTS`（例: `Lines,Mixed`）で絞れる。
//! 何回か測ったうちの小さいほうで、「1 コマ」は、画面の部品と図形を並べるまで・egui が三角形にするまで・
//! GPU へ渡すまで（頂点を写すところ）の合計。GPU が描く時間は入らない。
//!
//! 小さい図面では、続けて測るコマの数を `YMCAD_BATCH`（例: `51`）で増やす。字や寸法で画面が埋まる図面は
//! `a_screenful`。
//!
//! GPU へ渡すところを測るので、wgpu のアダプタ（lavapipe でよい）が要る。図面の線を GPU に置く描き方
//! （ADR-0092）で測る。`YMCAD_GPU=0` なら今までの描き方。
//!
//! 前後を比べるのは、画面のスレッドが CPU を使った時間（ほかのプログラムが動いていてもぶれにくい）。
//! 手分けしたほかのスレッドの時間は入らないので、待たされる長さは「経過」で見る。こちらは空いたマシンで測る。

use std::time::{Duration, Instant};

use cad_core::command::{AddEntities, CreateGroup};
use cad_core::geom::Point2;
use cad_core::{dxf, native, Document, Entity, Geometry, LayerId, Text};
use eframe::egui_wgpu::{wgpu, RenderState, RendererOptions, ScreenDescriptor, WgpuSetup};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use egui_kittest::Harness;

use super::{app, frame, key, key_with, press, settle, type_text, CadApp};
use crate::editing::ToSave;
use crate::file_ops::FileOutcome;
use crate::render::TriangleLimit;
use crate::test_util::drawings::{drawing, side, ten_thousand_dimensions, Contents};
use crate::test_util::{average_time, TempDir};
use crate::viewport::px_to_f32;

/// 続けて測るコマの数。CPU の時間は 4ms ずつしか進まないことがあるので、まとめて測って割る。
const BATCH: u32 = 5;
/// まとめて測るのを繰り返す回数。いちばん小さいものを採る。
const REPEATS: u32 = 3;

struct Row {
    what: String,
    /// 画面の部品と図形を並べるまで（コマでない処理は、その全部）。
    ui: f64,
    /// egui が三角形にするまで。
    triangles: f64,
    /// GPU へ渡すまで。
    upload: f64,
    /// 全部の、経過した時間。
    elapsed: f64,
}

/// `f` を `times` 回呼び、1 回あたりの、CPU を使った時間と経過した時間 [ms]。
fn timed(times: u32, f: impl FnMut()) -> (f64, f64) {
    let from = Instant::now();
    let cpu = average_time(times, f);
    (ms(cpu), ms(from.elapsed() / times))
}

struct Table {
    rows: Vec<Row>,
    /// 続けて測るコマの数。
    batch: u32,
    state: RenderState,
}

/// 1 コマの、部品を並べるまで・三角形にするまで・GPU へ渡すまでの、CPU の時間と経過した時間。
type Frame = [(f64, f64); 3];

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

impl Table {
    /// `runs` のうち、いちばん小さいものを採る。
    fn add(&mut self, what: &str, runs: &[Frame]) {
        let least = |of: fn(&Frame) -> f64| {
            let by_time = |a: &&_, b: &&_| of(a).total_cmp(&of(b));
            runs.iter().min_by(by_time).expect("1 回は測った")
        };
        let [ui, triangles, upload] = least(|parts| parts.iter().map(|p| p.0).sum());
        let elapsed = |parts: &Frame| parts.iter().map(|p| p.1).sum();
        self.rows.push(Row {
            what: what.to_owned(),
            ui: ui.0,
            triangles: triangles.0,
            upload: upload.0,
            elapsed: elapsed(least(elapsed)),
        });
    }

    /// コマでない処理。
    fn once<R>(&mut self, what: &str, mut f: impl FnMut() -> R) {
        let runs = (0..REPEATS).map(|_| {
            let mut made = Vec::new();
            // 捨てる時間は入れない。
            [timed(3, || made.push(f())), (0.0, 0.0), (0.0, 0.0)]
        });
        self.add(what, &runs.collect::<Vec<_>>());
    }

    /// 続けて何度も起こせる 1 コマ。`act` には何回目かを渡す。
    fn each(
        &mut self,
        what: &str,
        h: &mut Harness<'_, CadApp>,
        mut act: impl FnMut(&mut Harness<'_, CadApp>, u32),
    ) {
        let mut i = 0;
        let runs = (0..REPEATS).map(|_| {
            let ui = timed(self.batch, || {
                i += 1;
                act(h, i);
            });
            let [triangles, upload] = self.hand_over(h);
            [ui, triangles, upload]
        });
        self.add(what, &runs.collect::<Vec<_>>());
    }

    /// 1 回だけ起こせる 1 コマ。
    fn moment(
        &mut self,
        what: &str,
        h: &mut Harness<'_, CadApp>,
        act: impl FnOnce(&mut Harness<'_, CadApp>),
    ) {
        let mut act = Some(act);
        let ui = timed(1, || (act.take().expect("1 回だけ"))(h));
        let [triangles, upload] = self.hand_over(h);
        self.add(what, &[[ui, triangles, upload]]);
    }

    /// いま描いたコマを、三角形にして GPU へ渡す。
    fn hand_over(&self, h: &Harness<'_, CadApp>) -> [(f64, f64); 2] {
        let times = self.batch.max(3);
        let mut copies: Vec<_> = (0..times).map(|_| h.output().shapes.clone()).collect();
        let mut made = Vec::new();
        let triangles = timed(times, || {
            let shapes = copies.pop().expect("その数だけ写した");
            made = h.ctx.tessellate(shapes, 1.0);
        });
        assert!(!made.is_empty());
        let screen = ScreenDescriptor {
            size_in_pixels: [1280, 800],
            pixels_per_point: 1.0,
        };
        let RenderState { device, queue, .. } = &self.state;
        let mut renderer = self.state.renderer.write();
        let mut encoder = device.create_command_encoder(&Default::default());
        let upload = timed(times, || {
            renderer.update_buffers(device, queue, &mut encoder, &made, &screen);
        });
        queue.submit([encoder.finish()]);
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("終わる");
        [triangles, upload]
    }
}

fn replace(h: &mut Harness<'_, CadApp>, next: Document) {
    let app = h.state_mut();
    app.doc = next;
    app.report_file_outcome(FileOutcome::Replaced("開きました".to_owned()));
    let whole = crate::input::ViewAction::ZoomExtents;
    app.apply_view_action(whole);
}

fn moved(to: Pos2) -> [Event; 1] {
    [Event::PointerMoved(to)]
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn wheel(by: f32) -> [Event; 1] {
    [Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, by),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    }]
}

fn ctrl(k: Key) -> [Event; 2] {
    key_with(k, Modifiers::CTRL)
}

fn command(h: &mut Harness<'_, CadApp>, name: &str) {
    type_text(h, name);
    press(h, Key::Enter);
}

fn escape(h: &mut Harness<'_, CadApp>) {
    for _ in 0..3 {
        press(h, Key::Escape);
    }
}

/// 作図領域の中を少しずつ動く位置。
fn wander(i: u32) -> Pos2 {
    let step = f32::from(u16::try_from(i % 40).expect("少ない"));
    egui::pos2(500.0 + step * 7.0, 350.0 + step * 5.0)
}

/// 用紙の真ん中の `share` 倍の範囲を見る。
fn look_at_middle(h: &mut Harness<'_, CadApp>, sheet: f64, share: f64) {
    let half = sheet * share / 2.0;
    let area = cad_core::geom::Aabb::new(
        Point2::new(sheet / 2.0 - half, sheet / 2.0 - half),
        Point2::new(sheet / 2.0 + half, sheet / 2.0 + half),
    );
    h.state_mut()
        .apply_view_action(crate::input::ViewAction::ZoomWindow(area));
    settle(h);
}

fn files(t: &mut Table, doc: &Document) {
    let dir = TempDir::new("large");
    let (ymc, dxf_path) = (dir.join("a.ymc"), dir.join("a.dxf"));
    t.once("保存 .ymc", || {
        let drawing = ToSave::new(doc, None).finish();
        native::write::write_to_file(&drawing.doc, &ymc).expect("書ける");
    });
    t.once("自動保存（画面の側）", || ToSave::new(doc, None));
    t.once("書き出し .dxf", || {
        dxf::write::write_to_file(doc, &dxf_path).expect("書ける")
    });
    t.once("開く .ymc", || {
        native::read::read_from_file(&ymc).expect("読める")
    });
    t.once("開く .dxf", || {
        dxf::read::read_from_file(&dxf_path).expect("読める")
    });
}

fn looking(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    let shown = h.state().viewport;
    t.each("何もしない 1 コマ", h, |h, _| frame(h, []));
    t.each("待機でマウスを動かす", h, |h, i| {
        frame(h, moved(wander(i)))
    });
    t.each("ズーム（ホイール）", h, |h, i| {
        frame(h, wheel(if i % 2 == 0 { 30.0 } else { -30.0 }));
    });
    // 滑らかに動き終わるまで。
    h.run_steps(10);
    // GPU に置いた点を使い回せる幅を、毎回越える。
    let middle = h.state().viewport.rect().center();
    let before = h.state().resolved.on_gpu().made.0;
    t.each("3 倍を超えるズームの 1 コマ", h, |h, i| {
        let factor = if i % 2 == 0 { 0.25 } else { 4.0 };
        h.state_mut().viewport.zoom_about(middle, factor);
        frame(h, []);
    });
    let placed = h.state().resolved.on_gpu().made.0 - before;
    assert!(placed == 0 || placed >= usize::try_from(t.batch * REPEATS).expect("少ない"));
    h.state_mut().viewport = shown;
    settle(h);
    // 拡大し続ける間、次の点を少しずつ作って差し替える。
    let before = h.state().resolved.on_gpu().made;
    t.each("少しずつ拡大し続ける 1 コマ", h, |h, i| {
        let factor = if (i / 20) % 2 == 0 { 1.08 } else { 1.0 / 1.08 };
        h.state_mut().viewport.zoom_about(middle, factor);
        frame(h, []);
    });
    // 平均では、たまの引っかかりが見えない。
    let mut frames: Vec<f64> = (0..90)
        .map(|i| {
            let factor = if (i / 30) % 2 == 0 { 1.08 } else { 1.0 / 1.08 };
            h.state_mut().viewport.zoom_about(middle, factor);
            let from = Instant::now();
            frame(h, []);
            ms(from.elapsed())
        })
        .collect();
    frames.sort_by(f64::total_cmp);
    let after = h.state().resolved.on_gpu().made;
    println!(
        "拡大と縮小を続ける 90 コマの経過: 真ん中 {:.1}、9 割め {:.1}、最大 {:.1} ms。その場で {} 回、分けて {} 回作った",
        frames[45],
        frames[81],
        frames[89],
        after.0 - before.0,
        after.1 - before.1
    );
    h.state_mut().viewport = shown;
    settle(h);
    let from = wander(0);
    frame(h, [button(from, PointerButton::Middle, true)]);
    frame(h, moved(from + egui::vec2(20.0, 0.0)));
    let before = h.state().viewport.center();
    t.each("パン", h, |h, i| frame(h, moved(wander(i + 3))));
    assert_ne!(h.state().viewport.center(), before);
    frame(h, [button(from, PointerButton::Middle, false)]);
    h.state_mut().viewport = shown;
    settle(h);
}

fn pointing(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    command(h, "LINE");
    super::click(h, wander(0));
    t.each("LINE の 2 点目", h, |h, i| {
        frame(h, moved(wander(i + 5)))
    });
    escape(h);
    for name in ["TRIM", "EXTEND", "HATCH", "AREA"] {
        frame(h, moved(wander(0)));
        type_text(h, name);
        t.moment(&format!("{name} を始めた瞬間"), h, |h| {
            frame(h, key(Key::Enter));
            frame(h, []);
        });
        settle(h);
        t.each(&format!("{name} でマウスを動かす"), h, |h, i| {
            frame(h, moved(wander(i)));
        });
        assert!(h.state().session.has_active_tool());
        escape(h);
    }
}

fn select_all(h: &mut Harness<'_, CadApp>) {
    frame(h, ctrl(Key::A));
    let app = h.state();
    assert!(app.session.selection.len() * 2 > app.doc.entities().iter().count());
}

fn picking(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    t.moment("Ctrl+A の瞬間", h, select_all);
    settle(h);
    t.each("全選択のままマウス", h, |h, i| {
        frame(h, moved(wander(i)))
    });
    t.moment("Esc で外した瞬間", h, |h| frame(h, key(Key::Escape)));
    escape(h);
    // 小さな図面では、1 回だけの時間は読み取れない。
    t.each("Ctrl+A と Esc を繰り返す 1 コマ", h, |h, i| {
        if i % 2 == 1 {
            select_all(h);
        } else {
            frame(h, key(Key::Escape));
        }
    });
    escape(h);
    let corner = h.state().viewport.rect().min + egui::vec2(20.0, 20.0);
    frame(h, moved(corner));
    frame(h, [button(corner, PointerButton::Primary, true)]);
    t.each("窓選択のドラッグ", h, |h, i| {
        frame(h, moved(wander(i)))
    });
    let to = wander(20);
    frame(h, moved(to));
    t.moment("窓選択を離した瞬間", h, |h| {
        frame(h, [button(to, PointerButton::Primary, false)]);
    });
    let app = h.state();
    assert!(app.session.selection.len() * 1000 > app.doc.entities().iter().count());
    escape(h);
}

/// `at` で押すところまで。離した瞬間に決まる。
fn press_at(h: &mut Harness<'_, CadApp>, at: Pos2) {
    frame(h, moved(at));
    frame(h, [button(at, PointerButton::Primary, true)]);
}

/// 図面が変わる 1 コマと、その次のコマ（新しい図面で、索引などを作り直す）。
fn change(
    t: &mut Table,
    what: &str,
    h: &mut Harness<'_, CadApp>,
    events: impl IntoIterator<Item = Event>,
) {
    let before = h.state().doc.revision();
    t.moment(&format!("{what} の瞬間"), h, |h| frame(h, events));
    assert_ne!(h.state().doc.revision(), before, "{what}");
    t.moment(&format!("{what} の次の 1 コマ"), h, |h| {
        frame(h, moved(wander(30)));
    });
    settle(h);
}

fn changing(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    let release = |i| [button(wander(i), PointerButton::Primary, false)];
    command(h, "LINE");
    super::click(h, wander(0));
    press_at(h, wander(9));
    change(t, "線を 1 本引く", h, release(9));
    escape(h);
    change(t, "Undo（線 1 本）", h, ctrl(Key::Z));
    change(t, "Redo（線 1 本）", h, ctrl(Key::Y));

    select_all(h);
    command(h, "MOVE");
    super::click(h, wander(0));
    t.each("全部を MOVE の途中", h, |h, i| {
        frame(h, moved(wander(i + 1)));
    });
    press_at(h, wander(9));
    change(t, "全部を MOVE", h, release(9));
    change(t, "Undo（MOVE）", h, ctrl(Key::Z));
    change(t, "Redo（MOVE）", h, ctrl(Key::Y));
    select_all(h);
    change(t, "全部を Delete", h, key(Key::Delete));
    change(t, "Undo（Delete）", h, ctrl(Key::Z));
    escape(h);
}

fn panels(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    let open = |h: &mut Harness<'_, CadApp>, on: bool| {
        let app = h.state_mut();
        if app.layer_panel.is_open() != on {
            app.layer_panel.toggle();
        }
        if app.component_panel.is_open() != on {
            app.component_panel.toggle();
        }
        if app.properties_panel.is_open() != on {
            app.properties_panel.toggle();
        }
        settle(h);
    };
    open(h, true);
    t.each("パネル 3 つでマウス", h, |h, i| {
        frame(h, moved(wander(i)));
    });
    select_all(h);
    settle(h);
    t.each("パネル 3 つ・全選択でマウス", h, |h, i| {
        frame(h, moved(wander(i)));
    });
    escape(h);
    open(h, false);
}

fn print(rows: Vec<Row>) {
    for row in rows {
        let Row {
            what,
            ui,
            triangles,
            upload,
            elapsed,
        } = row;
        let total = ui + triangles + upload;
        println!(
            "{total:>9.1} ms （{ui:>8.1} + {triangles:>6.1} + {upload:>6.1}） {what}、経過 {elapsed:.1}"
        );
    }
}

fn measure(contents: Contents, count: u32) -> Vec<Row> {
    let doc = drawing(contents, count, 158);
    let (mut t, mut h) = start();
    files(&mut t, &doc);
    t.moment("開いた直後の 1 コマ", &mut h, |h| {
        replace(h, doc);
        frame(h, []);
    });
    // 全体表示が落ち着くまで。
    h.run_steps(10);
    println!("{}", kept(h.state()));
    looking(&mut t, &mut h);
    pointing(&mut t, &mut h);
    picking(&mut t, &mut h);
    panels(&mut t, &mut h);
    changing(&mut t, &mut h);
    // 拡大して、ほとんどが画面の外。
    let sheet = side(if contents == Contents::Instances {
        count * 10
    } else {
        count
    });
    look_at_middle(&mut h, sheet, 0.05);
    let first = t.rows.len();
    looking(&mut t, &mut h);
    pointing(&mut t, &mut h);
    for row in &mut t.rows[first..] {
        row.what.insert_str(0, "拡大: ");
    }
    t.rows
}

/// 測る表と画面。`YMCAD_GPU=0` でなければ GPU で描く。
fn start() -> (Table, Harness<'static, CadApp>) {
    let t = Table {
        rows: Vec::new(),
        batch: chosen("YMCAD_BATCH").map_or(BATCH, |n| n[0].parse().expect("数")),
        state: create_render_state(default_wgpu_setup(), RendererOptions::default()),
    };
    let mut h = app();
    if std::env::var("YMCAD_GPU").as_deref() != Ok("0") {
        assert!(h.state_mut().use_gpu(&t.state));
    }
    (t, h)
}

/// どちらの描き方で描いていて、描いた結果をどれだけ持っているか。
fn kept(app: &CadApp) -> String {
    // 1MB は 100 万バイト。
    let mb = |bytes: u64| Duration::from_micros(bytes).as_secs_f64();
    let on_gpu = app.resolved.on_gpu();
    if on_gpu.is_shown() {
        return format!("GPU に置いて描いている: {:.1} MB", mb(on_gpu.bytes()));
    }
    let shapes = app.resolved.layer().map_or(&[][..], |l| l.shapes());
    let bytes = shapes.iter().map(|shape| match shape {
        egui::Shape::Mesh(mesh) => size_of_val(&mesh.vertices[..]) + size_of_val(&mesh.indices[..]),
        _ => 0,
    });
    let bytes = u64::try_from(bytes.sum::<usize>()).expect("収まる");
    format!("今までの描き方で描いている: 三角形 {:.1} MB", mb(bytes))
}

fn chosen(name: &str) -> Option<Vec<String>> {
    let text = std::env::var(name).ok()?;
    Some(text.split(',').map(|s| s.trim().to_owned()).collect())
}

/// 図面を開き直しても、GPU で描き続ける。1 つ混ざっただけで、今までの描き方に落ちない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn an_opened_drawing_is_drawn_on_the_gpu() {
    let state = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut h = app();
    assert!(h.state_mut().use_gpu(&state));
    for contents in Contents::ALL {
        replace(&mut h, drawing(contents, 400, 5));
        settle(&mut h);
        let resolved = &h.state().resolved;
        assert!(resolved.on_gpu().is_shown(), "{contents:?}");
        assert_eq!(resolved.on_gpu().painted(), 0, "{contents:?}");
        assert!(
            resolved.layer().is_none(),
            "{contents:?}: 三角形も持っている"
        );
    }
}

/// MOVE と COPY の仮の形を GPU に置いて動かすのは、写しを作るのと同じ量だけ動かすとき。終われば捨てる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn a_large_selection_is_moved_on_the_gpu() {
    let state = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut h = app();
    assert!(h.state_mut().use_gpu(&state));
    replace(&mut h, drawing(Contents::Mixed, 2_500, 5));
    settle(&mut h);
    let is_moving = |h: &mut Harness<'_, CadApp>| {
        let resolved = &mut h.state_mut().resolved;
        let moving = resolved.take_moving();
        let is_shown = moving.is_shown();
        resolved.put_moving(moving);
        is_shown
    };
    for name in ["MOVE", "COPY"] {
        select_all(&mut h);
        command(&mut h, name);
        frame(&mut h, moved(wander(1)));
        assert!(!is_moving(&mut h), "{name}: 基点がまだ無い");
        super::click(&mut h, wander(0));
        frame(&mut h, moved(wander(9)));
        assert!(is_moving(&mut h), "{name}");
        let app = h.state();
        let at = app.cursor_model;
        let by = app.session.moves_selection_by(at).expect("動かしている");
        let ids = app.session.selection.iter();
        let shapes = ids.filter_map(|id| app.doc.entities().get(id));
        let shapes: Vec<_> = shapes.map(|e| e.geom.translated(by)).collect();
        assert!(app.session.preview(at, &app.doc) == shapes, "{name}");
        // 途中で寄る間も、描きかけの形は同じ。
        command(&mut h, "'Z");
        frame(&mut h, moved(wander(20)));
        let app = h.state();
        let at = app.cursor_model;
        assert_eq!(app.session.moves_selection_by(at), Some(by), "{name}");
        assert!(app.session.preview(at, &app.doc) == shapes, "{name}");
        assert!(is_moving(&mut h), "{name}: 途中で寄る");
        press(&mut h, Key::Escape);
        frame(&mut h, moved(wander(9)));
        assert!(is_moving(&mut h), "{name}: 続きに戻った");
        if name == "COPY" {
            // 等間隔に並べる途中は、いくつもの写しを見せる。
            type_text(&mut h, "A");
            frame(&mut h, key(Key::Enter));
            frame(&mut h, moved(wander(12)));
            assert!(!is_moving(&mut h));
        }
        escape(&mut h);
        assert!(!is_moving(&mut h), "{name}: やめた後も持っている");
    }
}

/// 三角形が GPU の上限を超える図面でも、止まらない。間引いて描き、そのことを知らせる（履歴に 1 行だけ）。
///
/// 上限を小さくした GPU に、今までの描き方で渡す。間引かなければ、wgpu が「バッファが大きすぎる」と止める。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn too_many_triangles_on_the_gpu_are_thinned_instead_of_crashing() {
    let mut setup = default_wgpu_setup();
    let WgpuSetup::CreateNew(create) = &mut setup else {
        panic!("作り方が変わった");
    };
    let usual = create.device_descriptor.clone();
    create.device_descriptor = std::sync::Arc::new(move |adapter| {
        let mut device = usual(adapter);
        device.required_limits.max_buffer_size = 32 * 1024 * 1024;
        device
    });
    let t = Table {
        rows: Vec::new(),
        batch: BATCH,
        state: create_render_state(setup, RendererOptions::default()),
    };
    let mut h = app();
    h.ctx.add_plugin(TriangleLimit::new(&t.state.device));
    let is_thinning = |h: &Harness<'_, CadApp>| {
        let limit = |limit: &mut TriangleLimit| limit.is_thinning();
        h.ctx.with_plugin(limit).expect("ある")
    };
    let told = |h: &Harness<'_, CadApp>| {
        let lines = h.state().session.cmdline.history();
        lines.filter(|l| l.text.contains("間引いて")).count()
    };
    replace(&mut h, drawing(Contents::Curves, 2_000, 5));
    settle(&mut h);
    t.hand_over(&h);
    assert!(!is_thinning(&h));
    for count in [120_000, 60_000] {
        replace(&mut h, drawing(Contents::Curves, count, 5));
        settle(&mut h);
        t.hand_over(&h);
        assert!(is_thinning(&h), "{count}");
        assert_eq!(told(&h), 1, "{count}");
        select_all(&mut h);
        settle(&mut h);
        t.hand_over(&h);
        assert_eq!(told(&h), 1, "{count}: 何度も知らせている");
        replace(&mut h, drawing(Contents::Curves, 2_000, 5));
        settle(&mut h);
        t.hand_over(&h);
        assert!(!is_thinning(&h));
    }
}

/// 表を出すだけで、何も確かめない。
#[test]
#[ignore = "測る道具。release で流す"]
fn table() {
    let counts = chosen("YMCAD_COUNTS").map_or(vec![100_000], |list| {
        list.iter().map(|n| n.parse().expect("数")).collect()
    });
    let names = chosen("YMCAD_CONTENTS");
    let contents = Contents::ALL.into_iter().filter(|c| {
        let name = format!("{c:?}");
        names.as_ref().is_none_or(|names| names.contains(&name))
    });
    for contents in contents {
        for &count in &counts {
            // 中身が 10 個ずつあるので、描く図形の数をそろえる。
            let count = if contents == Contents::Instances {
                count / 10
            } else {
                count
            };
            println!("\n## {contents:?} {count}");
            print(measure(contents, count));
        }
    }
}

/// 倍率 `scale` で `size` の画面が 2,000 個で埋まる文字を、縦横に `screens` 画面ずつ並べた図面。高さは 10、8 字ずつ。
fn notes(screens: u32, size: egui::Vec2, scale: f64) -> Document {
    let (columns, rows) = (20 * screens, 100 * screens);
    let pitch = size / px_to_f32(scale) / egui::vec2(20.0, 100.0);
    let notes = (0..columns * rows).map(|i| {
        let at = Point2::new(
            f64::from(i % columns) * f64::from(pitch.x),
            f64::from(i / columns) * f64::from(pitch.y),
        );
        let text = Text::new(at, 10.0, format!("部品番号{:04}", i % 10_000));
        Entity::new(Geometry::Text(text), LayerId::ZERO)
    });
    let mut doc = Document::new();
    let add = AddEntities::many("TEST", notes.collect());
    doc.apply(Box::new(add)).expect("足せる");
    doc
}

/// 拡大と縮小を続ける間の 1 コマずつの長さ。次の点を作りながら描く間に、長いコマが混ざらないか。
///
/// ```sh
/// cargo test --release -p cad-app -- --ignored --nocapture while_zooming
/// ```
#[test]
#[ignore = "測る道具。release で流す"]
fn while_zooming() {
    let measure = |what: &str, make: &dyn Fn(egui::Vec2) -> (Document, Option<f64>)| {
        println!("\n## {what}");
        // 1 秒 60 コマなら、1 秒で 6 倍・17 倍・100 倍。
        for factor in [1.03, 1.05, 1.08] {
            let (_t, mut h) = start();
            let (doc, scale) = make(h.state().viewport.rect().size());
            replace(&mut h, doc);
            settle(&mut h);
            if let Some(scale) = scale {
                let app = h.state_mut();
                let middle = app.doc.shown_bbox().center();
                app.viewport.look_at(middle, scale);
            }
            h.run_steps(10);
            let middle = h.state().viewport.rect().center();
            let one = |h: &mut Harness<'_, CadApp>, factor: f64| {
                h.state_mut().viewport.zoom_about(middle, factor);
                let from = Instant::now();
                frame(h, []);
                ms(from.elapsed())
            };
            let before = h.state().resolved.on_gpu().made;
            let (mut all, mut making) = (Vec::new(), Vec::new());
            for i in 0..240 {
                let factor = if (i / 40) % 2 == 0 {
                    factor
                } else {
                    1.0 / factor
                };
                let time = one(&mut h, factor);
                all.push(time);
                if h.state().resolved.on_gpu().is_building() {
                    making.push(time);
                }
            }
            let mut left = 0;
            while h.state().resolved.on_gpu().is_building() {
                one(&mut h, 1.0);
                left += 1;
            }
            let after = h.state().resolved.on_gpu().made;
            all.sort_by(f64::total_cmp);
            making.sort_by(f64::total_cmp);
            let at = |times: &[f64], percent: usize| {
                let i = (times.len() * percent / 100).min(times.len().saturating_sub(1));
                times.get(i).copied().unwrap_or(0.0)
            };
            println!(
                "{factor} 倍ずつ: 作っている {:>3} コマの真ん中 {:>5.1}、9 割め {:>5.1}、最大 {:>5.1}。全 240 コマの最大 {:>5.1}、16ms を超えたのは {:>2}。その場で {} 回、分けて {} 回、止めてから {left} コマ",
                making.len(),
                at(&making, 50),
                at(&making, 90),
                at(&making, 100),
                at(&all, 100),
                all.iter().filter(|t| **t > 16.0).count(),
                after.0 - before.0,
                after.1 - before.1,
            );
        }
    };
    for contents in [Contents::Lines, Contents::Curves, Contents::Mixed] {
        measure(&format!("{contents:?} 10 万"), &|_| {
            (drawing(contents, 100_000, 158), None)
        });
    }
    // 1 画面に 2,000 個。18,000 個のほうは、そのまわりの 8 画面にも並べる。
    for screens in [1, 3] {
        measure(
            &format!("文字 {} 個", 2_000 * screens * screens),
            &|size| (notes(screens, size, 0.5), Some(0.5)),
        );
    }
}

/// 小さい文字 2,000 個・寸法 1 万個が 1 画面に見えている図面（Issue #151・#153）。
///
/// ```sh
/// cargo test --release -p cad-app -- --ignored --nocapture a_screenful
/// ```
#[test]
#[ignore = "測る道具。release で流す"]
fn a_screenful() {
    let measure = |what: &str, make: &dyn Fn(egui::Vec2) -> (Document, f64)| {
        let (mut t, mut h) = start();
        let size = h.state().viewport.rect().size();
        let (doc, scale) = make(size);
        replace(&mut h, doc);
        settle(&mut h);
        let app = h.state_mut();
        let middle = app.doc.shown_bbox().center();
        app.viewport.look_at(middle, scale);
        settle(&mut h);
        let app = h.state();
        let view = app.viewport.visible_model_rect();
        let entities = app.doc.entities().iter();
        let seen = entities.filter(|(_, e)| {
            let bounds = e.geom.bbox(app.doc.definitions());
            view.contains_aabb(&bounds)
        });
        println!("\n## {what}、丸ごと見えているもの {} 個", seen.count());
        println!("{}", kept(app));
        looking(&mut t, &mut h);
        picking(&mut t, &mut h);
        print(t.rows);
    };
    for height in [4.0, 5.0, 6.0] {
        measure(&format!("高さ {height} px の文字"), &|size| {
            let scale = height / 10.0;
            (notes(1, size, scale), scale)
        });
    }
    // 幅 3,000 の図面が、ちょうど入る。
    measure("寸法 1 万個", &|size| {
        (ten_thousand_dimensions(), f64::from(size.x) / 3_010.0)
    });
}

/// 丸ごと選んだグループを、グリップで掴んで動かす 1 コマ。`MOVE` の途中と比べる。
///
/// ```sh
/// cargo test --release -p cad-app -- --ignored --nocapture holding_a_group
/// ```
#[test]
#[ignore = "測る道具。release で流す"]
fn holding_a_group() {
    for count in [2_000, 5_000, 10_000, 50_000] {
        let (mut t, mut h) = start();
        replace(&mut h, drawing(Contents::Lines, count, 158));
        h.run_steps(10);
        let app = h.state_mut();
        let ids = app.doc.entities().ids().collect();
        let group = CreateGroup::new("GROUP", "表", ids);
        app.session.apply_external(Box::new(group), &mut app.doc);
        select_all(&mut h);
        settle(&mut h);
        t.each("選んだだけ", &mut h, |h, i| frame(h, moved(wander(i))));
        let app = h.state();
        let grips = app
            .session
            .grips(&app.doc, app.viewport.px_to_model_len(1.0));
        let at = app.viewport.model_to_screen(grips[0].at);
        t.each("乗せている", &mut h, |h, _| frame(h, moved(at)));
        press_at(&mut h, at);
        t.moment("掴んだ瞬間", &mut h, |h| {
            frame(h, [button(at, PointerButton::Primary, false)]);
        });
        assert!(h.state().session.is_gripping());
        t.each("掴んで動かす", &mut h, |h, i| {
            frame(h, moved(wander(i + 1)));
        });
        press_at(&mut h, wander(9));
        change(
            &mut t,
            "離した",
            &mut h,
            [button(wander(9), PointerButton::Primary, false)],
        );
        command(&mut h, "MOVE");
        super::click(&mut h, wander(0));
        t.each("MOVE の途中", &mut h, |h, i| {
            frame(h, moved(wander(i + 1)));
        });
        println!("\n## グループ {count}");
        print(t.rows);
    }
}
