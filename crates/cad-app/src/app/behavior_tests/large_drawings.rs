//! 大きな図面を開いて一通り操作したときの、時間の表（Issue #158、ADR-0089）。
//!
//! ```sh
//! cargo test --release -p cad-app -- --ignored --nocapture large_drawings
//! ```
//!
//! 図形の数は `YMCAD_COUNTS`（例: `10000,100000`）、中身は `YMCAD_CONTENTS`（例: `Lines,Mixed`）で絞れる。
//! 何回か測ったうちの小さいほうで、「1 コマ」は、画面の部品と図形を並べるまでと、egui が三角形にするまでの
//! 合計。GPU へ送って描く時間は入らない。
//!
//! 前後を比べるのは、画面のスレッドが CPU を使った時間（ほかのプログラムが動いていてもぶれにくい）。
//! 手分けしたほかのスレッドの時間は入らないので、待たされる長さは「経過」で見る。こちらは空いたマシンで測る。

use std::time::{Duration, Instant};

use cad_core::command::CreateGroup;
use cad_core::geom::Point2;
use cad_core::{dxf, native, Document};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;

use super::{app, frame, key, key_with, press, settle, type_text, CadApp};
use crate::editing::ToSave;
use crate::file_ops::FileOutcome;
use crate::test_util::drawings::{drawing, side, Contents};
use crate::test_util::{average_time, TempDir};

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
    /// 両方の、経過した時間。
    elapsed: f64,
}

/// `f` を `times` 回呼び、1 回あたりの、CPU を使った時間と経過した時間 [ms]。
fn timed(times: u32, f: impl FnMut()) -> (f64, f64) {
    let from = Instant::now();
    let cpu = average_time(times, f);
    (ms(cpu), ms(from.elapsed() / times))
}

struct Table(Vec<Row>);

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

impl Table {
    /// `runs` は、部品を並べるまでと、三角形にするまで。いちばん小さいものを採る。
    fn add(&mut self, what: &str, runs: &[[(f64, f64); 2]]) {
        let least = |of: fn(&[(f64, f64); 2]) -> f64| {
            let by_time = |a: &&_, b: &&_| of(a).total_cmp(&of(b));
            runs.iter().min_by(by_time).expect("1 回は測った")
        };
        let [ui, triangles] = least(|[ui, triangles]| ui.0 + triangles.0);
        let elapsed = |[ui, triangles]: &[(f64, f64); 2]| ui.1 + triangles.1;
        self.0.push(Row {
            what: what.to_owned(),
            ui: ui.0,
            triangles: triangles.0,
            elapsed: elapsed(least(elapsed)),
        });
    }

    /// コマでない処理。
    fn once<R>(&mut self, what: &str, mut f: impl FnMut() -> R) {
        let runs = (0..REPEATS).map(|_| {
            let mut made = Vec::new();
            // 捨てる時間は入れない。
            [timed(3, || made.push(f())), (0.0, 0.0)]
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
            let ui = timed(BATCH, || {
                i += 1;
                act(h, i);
            });
            [ui, tessellate(h)]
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
        self.add(what, &[[ui, tessellate(h)]]);
    }
}

fn tessellate(h: &Harness<'_, CadApp>) -> (f64, f64) {
    let mut copies: Vec<_> = (0..3).map(|_| h.output().shapes.clone()).collect();
    timed(3, || {
        let shapes = copies.pop().expect("3 回ぶん");
        assert!(!h.ctx.tessellate(shapes, 1.0).is_empty());
    })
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
    let step = f32::from(u16::try_from(i).expect("少ない"));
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
    assert!(h.state().session.selection.len() > 1000);
}

fn picking(t: &mut Table, h: &mut Harness<'_, CadApp>) {
    t.moment("Ctrl+A の瞬間", h, select_all);
    settle(h);
    t.each("全選択のままマウス", h, |h, i| {
        frame(h, moved(wander(i)))
    });
    t.moment("Esc で外した瞬間", h, |h| frame(h, key(Key::Escape)));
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
    assert!(h.state().session.selection.len() > 100);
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

fn measure(contents: Contents, count: u32) -> Vec<Row> {
    let doc = drawing(contents, count, 158);
    let mut t = Table(Vec::new());
    files(&mut t, &doc);
    let mut h = app();
    t.moment("開いた直後の 1 コマ", &mut h, |h| {
        replace(h, doc);
        frame(h, []);
    });
    // 全体表示が落ち着くまで。
    h.run_steps(10);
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
    let first = t.0.len();
    looking(&mut t, &mut h);
    pointing(&mut t, &mut h);
    for row in &mut t.0[first..] {
        row.what.insert_str(0, "拡大: ");
    }
    t.0
}

fn chosen(name: &str) -> Option<Vec<String>> {
    let text = std::env::var(name).ok()?;
    Some(text.split(',').map(|s| s.trim().to_owned()).collect())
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
            for row in measure(contents, count) {
                let Row {
                    what,
                    ui,
                    triangles,
                    elapsed,
                } = row;
                let total = ui + triangles;
                println!(
                    "{total:>9.1} ms （{ui:>8.1} + {triangles:>6.1}） {what}、経過 {elapsed:.1}"
                );
            }
        }
    }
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
        let mut h = app();
        replace(&mut h, drawing(Contents::Lines, count, 158));
        h.run_steps(10);
        let app = h.state_mut();
        let ids = app.doc.entities().ids().collect();
        let group = CreateGroup::new("GROUP", "表", ids);
        app.session.apply_external(Box::new(group), &mut app.doc);
        select_all(&mut h);
        settle(&mut h);
        let mut t = Table(Vec::new());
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
        for row in t.0 {
            let total = row.ui + row.triangles;
            println!("{total:>9.1} ms {}、経過 {:.1}", row.what, row.elapsed);
        }
    }
}
