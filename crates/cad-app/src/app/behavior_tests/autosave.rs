//! 自動保存と、急に終わった図面を開き直す窓（Issue #124、ADR-0063）。
//!
//! 本物のプロセスは落とせないので、作り物の `/proc` で「動いている・終わった」を作る。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cad_core::command::{AddLayer, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::Point2;
use cad_core::{dxf, native, AciColor, Document, Geometry, LayerId};
use eframe::App as _;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::Harness;

use super::component_edit::SAVES;
use super::file_dialog::{ctrl, draw_a_line, lines_of, request_close, shows, write_drawing};
use super::redo_ids::{enter_edit, errors, run, select_at, with_bound_component};
use super::{app, click, frame, key_with, lines, press, settle, type_text, CadApp, P1, P2};
use crate::app::Storage;
use crate::autosave::FakeProc;
use crate::cmdline::LineKind;
use crate::drafting::Mode;
use crate::file_ops::FileOutcome;
use crate::storage::Places;
use crate::test_util::TempDir;

const TITLE: &str = "保存せずに終わった図面があります";
/// 開かずに窓を閉じた後の案内。
const KEPT: &str = "保存せずに終わった図面は、残してあります。次に起動したときにまた出ます";

/// 1 台のパソコン。ymcad を何度も始めて、強制終了できる。
pub(super) struct Pc {
    pub(super) dir: TempDir,
    proc: FakeProc,
}

impl Pc {
    pub(super) fn new() -> Self {
        Self {
            dir: TempDir::new("autosave_ui"),
            proc: FakeProc::new(),
        }
    }

    /// プロセス番号 `pid` の ymcad を、`file` を指定して始める（`main.rs` と同じ順）。
    pub(super) fn start(&self, pid: u32, file: Option<&Path>) -> Harness<'static, CadApp> {
        self.start_on(&self.proc, pid, file)
    }

    /// `proc` のパソコンで始める（ホームを共有している）。
    fn start_on(&self, proc: &FakeProc, pid: u32, file: Option<&Path>) -> Harness<'static, CadApp> {
        let places = Places {
            settings: None,
            recent: None,
            autosave: Some(self.dir.join("autosave")),
        };
        let storage = Storage::open_as(places, Ok(proc.start(pid, 7)));
        let mut h = app();
        h.state_mut().use_storage(storage);
        if let Some(file) = file {
            h.state_mut().open_path(file);
        }
        settle(&mut h);
        h
    }

    /// 強制終了する。`on_exit` は呼ばれない。
    pub(super) fn kill(&self, pid: u32, h: Harness<'static, CadApp>) {
        drop(h);
        self.proc.stop(pid);
    }

    /// `source` を開いて線を 1 本足し、自動保存された後に落ちた、という状態を作る。
    pub(super) fn crash(&self, pid: u32, source: Option<&Path>) {
        let mut h = self.start(pid, source);
        if shows(&h, TITLE) {
            press(&mut h, egui::Key::Escape);
        }
        draw_line(&mut h, 0.0);
        wait(&mut h);
        self.kill(pid, h);
    }

    /// `0.ymc`・`1.ymc`… を開いた `count` 個の ymcad が落ちた、という状態を作る。
    fn crash_many(&self, count: u32) {
        let source = self.dir.join("0.ymc");
        write_drawing(&source, 1);
        self.crash(100, Some(&source));
        let file = |pid: u32, extension: &str| {
            let name = format!("autosave/{pid}-7-1.{extension}");
            self.dir.join(&name)
        };
        let info = std::fs::read_to_string(file(100, "info")).expect("ある");
        for n in 1..count {
            std::fs::copy(file(100, "ymc"), file(100 + n, "ymc")).expect("写せる");
            let info = info.replace("/0.ymc", &format!("/{n}.ymc"));
            std::fs::write(file(100 + n, "info"), info).expect("書ける");
        }
    }

    /// 自動保存のファイルの名前（`.ymc` だけ）。
    fn drawings(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.join("autosave"))
            .into_iter()
            .flatten()
            .map(|e| e.expect("読める").file_name().into_string().expect("文字"))
            .filter_map(|name| Some(name.strip_suffix(".ymc")?.to_owned()))
            .collect();
        names.sort();
        names
    }

    fn drawing(&self, name: &str) -> Document {
        let path = self.dir.join(&format!("autosave/{name}.ymc"));
        native::read::read_from_file(&path).expect("開ける")
    }
}

/// 元のファイルの中身と更新時刻。
fn fingerprint(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    let modified = std::fs::metadata(path).and_then(|m| m.modified());
    (std::fs::read(path).expect("ある"), modified.expect("ある"))
}

/// 線を 1 本足す。`dy` は画面の上でずらす量。
pub(super) fn draw_line(h: &mut Harness<'_, CadApp>, dy: f32) {
    type_text(h, "L");
    press(h, egui::Key::Enter);
    click(h, P1 + egui::vec2(0.0, dy));
    click(h, P2 + egui::vec2(0.0, dy));
    press(h, egui::Key::Escape);
}

/// 最後の変更まで書かれるのを待つ（テストの 1 フレームは 0.25 秒なので、24 フレームで 6 秒）。
///
/// 2 回待つのは、前の書き込みがまだ終わっていないことがあるため。その間の変更は、書き終えてから
/// 5 秒を数え始める。
pub(super) fn wait(h: &mut Harness<'_, CadApp>) {
    for _ in 0..2 {
        h.run_steps(24);
        finish_writing(h);
    }
}

/// 頼んだ書き込み・削除が済むのを待つ。
fn finish_writing(h: &mut Harness<'_, CadApp>) {
    let now = h.ctx.input(|i| i.time);
    let note = h.state_mut().autosave.wait_for_jobs(now);
    assert_eq!(note, None);
}

/// `text` を含むラベルの全文。
fn shown(h: &Harness<'_, CadApp>, text: &str) -> Vec<String> {
    h.query_all_by_label_contains(text)
        .filter_map(|n| {
            n.accesskit_node()
                .label()
                .or_else(|| n.accesskit_node().value())
        })
        .collect()
}

/// `label` のボタンのうち `nth` 番目を押す。
pub(super) fn push(h: &mut Harness<'_, CadApp>, label: &str, nth: usize) {
    h.get_all_by_label(label).nth(nth).expect("ある").click();
    settle(h);
}

fn count(h: &Harness<'_, CadApp>, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

/// 描いて数秒で落ちても、起動し直して続きから描け、Ctrl+S で元のファイルに保存できる。
/// 元のファイルは、保存するまで 1 バイトも変わらない。
#[test]
fn a_crashed_drawing_is_offered_and_can_be_saved_to_its_file() {
    let pc = Pc::new();
    let source = pc.dir.join("図面/間取り.ymc");
    std::fs::create_dir_all(source.parent().expect("ある")).expect("作れる");
    write_drawing(&source, 2);
    let before = fingerprint(&source);
    pc.crash(100, Some(&source));
    assert_eq!(
        fingerprint(&source),
        before,
        "自動保存は元のファイルに触らない"
    );

    let mut h = pc.start(200, None);
    assert!(shows(&h, TITLE));
    assert!(shows(&h, "間取り.ymc"));
    assert!(shows(
        &h,
        &source.parent().expect("ある").display().to_string()
    ));
    // 日付が変わる瞬間に走ると「昨日」になる。
    assert!(shows(&h, "自動保存: 今日 ") || shows(&h, "自動保存: 昨日 "));
    assert!(shows(&h, "図形 3 個"));
    assert_eq!(
        shown(&h, "元のファイル"),
        ["元のファイルは、保存するまで変わりません。"]
    );
    assert!(lines(&h).is_empty(), "選ぶまで開かない");

    push(&mut h, "開く", 0);
    assert!(!shows(&h, TITLE));
    assert_eq!(lines(&h).len(), 3);
    assert_eq!(h.state().doc.path(), Some(source.as_path()));
    assert!(h.state().doc.is_dirty());
    assert_eq!(h.state().window_title(), "*間取り.ymc — ymcad");
    let info = lines_of(&h, LineKind::Info).join("\n");
    assert!(info.contains("自動保存から開きました"), "{info}");
    assert!(info.contains("（保存: Ctrl+S）"), "{info}");
    assert_eq!(lines_of(&h, LineKind::Warning), [""; 0]);
    wait(&mut h);
    assert_eq!(fingerprint(&source), before, "開いただけでは変わらない");
    assert_eq!(pc.drawings(), ["200-7-1"], "この起動の自動保存になった");

    ctrl(&mut h, egui::Key::S);
    finish_writing(&mut h);
    let saved = native::read::read_from_file(&source).expect("開ける");
    assert_eq!(saved.entities().len(), 3, "元のファイルに保存できる");
    assert!(pc.drawings().is_empty(), "保存したので要らない");
}

/// 残っているものが無ければ、何も出さない。描いている間も邪魔をしない。
#[test]
fn nothing_is_shown_without_leftovers() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    assert!(!h.state().files.is_modal());
    draw_a_line(&mut h);
    wait(&mut h);
    assert_eq!(pc.drawings(), ["100-7-1"]);
    let mut told = lines_of(&h, LineKind::Info);
    told.extend(lines_of(&h, LineKind::Error));
    assert!(
        !told.join("\n").contains("自動保存"),
        "うまくいっている間は言わない: {told:?}"
    );
}

/// 同時に動いている ymcad のものは出さない。それぞれが自分のものだけを消す。
#[test]
fn two_running_at_once_do_not_see_each_other() {
    let pc = Pc::new();
    let mut a = pc.start(100, None);
    draw_a_line(&mut a);
    wait(&mut a);
    let mut b = pc.start(200, None);
    assert!(!shows(&b, TITLE), "a は動いている");
    draw_a_line(&mut b);
    wait(&mut b);
    assert_eq!(pc.drawings(), ["100-7-1", "200-7-1"]);

    request_close(&mut b);
    push(&mut b, "保存しない", 0);
    b.state_mut().on_exit();
    assert_eq!(pc.drawings(), ["100-7-1"], "a のものは残る");
}

/// 「保存しない」を選んで終わる・新規にする・別の図面を開くときに消える。やめたら残る。
#[test]
fn choosing_not_to_save_removes_it_and_cancelling_keeps_it() {
    let pc = Pc::new();
    let other = pc.dir.join("other.ymc");
    write_drawing(&other, 5);
    let asks: [fn(&mut Harness<'_, CadApp>, &Path); 3] = [
        |h, _| request_close(h),
        |h, _| ctrl(h, egui::Key::N),
        |h, other| {
            h.state_mut().open_path(other);
            settle(h);
        },
    ];
    for (pid, ask) in (100..).zip(asks) {
        let mut h = pc.start(pid, None);
        draw_a_line(&mut h);
        wait(&mut h);
        let name = format!("{pid}-7-1");

        ask(&mut h, &other);
        press(&mut h, egui::Key::Escape);
        wait(&mut h);
        assert_eq!(pc.drawings(), [name], "キャンセルしたら残る");

        ask(&mut h, &other);
        push(&mut h, "保存しない", 0);
        finish_writing(&mut h);
        if pid == 100 {
            assert!(h.state().quitting, "前提: 終わる");
            h.state_mut().on_exit();
        }
        assert!(pc.drawings().is_empty(), "{pid}");
    }
}

/// 図面を入れ替えたのと同じフレームで描いても、前の図面の続きとは扱わない。
///
/// 版の番号は図面ごとに数えるので、取り違えると「もう書いた版」に見えて、新しい図面を書かない。
#[test]
fn drawing_right_after_a_replacement_is_a_new_one() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    wait(&mut h);
    let app = h.state_mut();
    let written = app.doc.revision();
    app.doc = Document::new();
    app.report_file_outcome(FileOutcome::Replaced(String::new()));
    for name in ["壁", "柱", "窓"] {
        if app.doc.revision() < written {
            app.doc
                .apply(Box::new(AddLayer::new(name, AciColor::RED)))
                .expect("足せる");
        }
    }
    assert_eq!(app.doc.revision(), written, "前提: 同じ番号の版");
    wait(&mut h);
    assert_eq!(pc.drawings(), ["100-7-2"]);
    assert!(pc.drawing("100-7-2").entities().is_empty(), "新しい図面");
}

/// 保存しないと決めても、次の図面を開けなかったら、今の図面はそのまま。自動保存も残る。
#[test]
fn failing_to_open_the_next_drawing_keeps_it() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    wait(&mut h);
    h.state_mut().open_path(&pc.dir.join("nai.ymc"));
    settle(&mut h);
    push(&mut h, "保存しない", 0);
    wait(&mut h);
    assert_eq!(lines(&h).len(), 1, "前提: 図面は残っている");
    assert_eq!(pc.drawings(), ["100-7-1"]);
}

/// 利用者が決めていない終わり方（閉じる確認を出せないまま終わったなど）では、最後の変更まで残す。
/// コンポーネントの編集中なら、編集を終えた形で残す（ふだんの自動保存と同じ）。
#[test]
fn an_exit_nobody_confirmed_keeps_the_latest_changes() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    h.state_mut().on_exit();
    assert_eq!(pc.drawing("100-7-1").entities().len(), 1);

    let pc = Pc::new();
    let mut h = pc.start(100, None);
    let (_, on_window) = with_bound_component(&mut h);
    enter_edit(&mut h, on_window);
    draw_line(&mut h, 60.0);
    h.state_mut().on_exit();
    let kept = pc.drawing("100-7-1");
    let left = (kept.entities().len(), window_parts(&kept));
    assert_eq!(left, (1, 2), "配置 1 つと、描き足した中身");
}

/// 描きかけのポリラインも、指した点までの線が残る。本物の図面には入れない。
#[test]
fn a_polyline_being_drawn_is_kept_up_to_the_last_point() {
    let vertices = |doc: &Document| match doc.entities().iter().next().map(|(_, e)| &e.geom) {
        Some(Geometry::Polyline(p)) => p.vertex_count(),
        other => panic!("ポリライン: {other:?}"),
    };
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    run(&mut h, "PL");
    click(&mut h, P1);
    wait(&mut h);
    assert!(pc.drawings().is_empty(), "1 点だけでは、線が無い");
    click(&mut h, P2);
    wait(&mut h);
    assert_eq!(vertices(&pc.drawing("100-7-1")), 2);
    click(&mut h, P1 + egui::vec2(0.0, 120.0));
    wait(&mut h);
    assert_eq!(
        vertices(&pc.drawing("100-7-1")),
        3,
        "図面が変わらなくても書く"
    );
    let doc = &h.state().doc;
    assert!(doc.entities().is_empty() && !doc.is_dirty() && doc.history().is_empty());

    pc.kill(100, h);
    let mut h = pc.start(200, None);
    push(&mut h, "開く", 0);
    assert_eq!(vertices(&h.state().doc), 3);
    pc.kill(200, h);

    // 1 点ずつ戻して線が無くなったら、控えも消える。
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    run(&mut h, "PL");
    click(&mut h, P1);
    click(&mut h, P2);
    wait(&mut h);
    run(&mut h, "U");
    wait(&mut h);
    assert!(pc.drawings().is_empty());
}

/// コンポーネントの編集中に描きかけなら、編集を終えた形の中身に入る。
#[test]
fn a_polyline_drawn_inside_a_component_is_kept_in_it() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    let (_, on_window) = with_bound_component(&mut h);
    enter_edit(&mut h, on_window);
    run(&mut h, "PL");
    click(&mut h, P1);
    click(&mut h, P2);
    wait(&mut h);
    let kept = pc.drawing("100-7-1");
    assert_eq!((kept.entities().len(), window_parts(&kept)), (1, 2));
}

/// ウィンドウから離れた・隠れたときは、5 秒待たずに書く（戻るまで描き直されないことがある）。
#[test]
fn leaving_or_hiding_the_window_writes_at_once() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    assert!(pc.drawings().is_empty(), "前提: まだ書いていない");
    frame(&mut h, [egui::Event::WindowFocused(false)]);
    finish_writing(&mut h);
    assert_eq!(pc.drawing("100-7-1").entities().len(), 1);

    draw_line(&mut h, 60.0);
    let viewports = &mut h.input_mut().viewports;
    let root = viewports.entry(egui::ViewportId::ROOT).or_default();
    root.minimized = Some(true);
    h.step();
    finish_writing(&mut h);
    assert_eq!(pc.drawing("100-7-1").entities().len(), 2);
}

/// 隠れている間に書けなくても、表に戻るのを待たずに試し直す。
#[test]
fn a_failed_write_is_retried_while_hidden() {
    // eframe が隠れたウィンドウにすること。`ui` は呼ばれず、egui の時刻も進まない。
    let hidden = |h: &mut Harness<'_, CadApp>| {
        let mut input = egui::RawInput::default();
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.minimized = Some(true);
        let mut window = eframe::Frame::_new_kittest();
        let ctx = h.ctx.clone();
        let _ = ctx.run_logic(&input, |ctx| h.state_mut().logic(ctx, &mut window));
        let again = ctx.has_requested_repaint();
        finish_writing(h);
        again
    };
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    // 置き場所を作れない。
    let place = pc.dir.join("autosave");
    std::fs::write(&place, "").expect("書ける");
    assert!(hidden(&mut h), "結果を見にもう一度起きる");
    std::fs::remove_file(&place).expect("消せる");
    assert!(hidden(&mut h), "試し直すためにもう一度起きる");
    assert!(pc.drawings().is_empty(), "すぐには試し直さない");

    let earlier = Instant::now().checked_sub(Duration::from_secs(6));
    h.state_mut().hidden_since = earlier;
    hidden(&mut h);
    assert_eq!(pc.drawings(), ["100-7-1"]);
}

/// 最小化したウィンドウを（タスクバーから）閉じても、未保存なら表に戻して聞く。
#[test]
fn closing_a_minimized_window_asks_before_leaving() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    draw_a_line(&mut h);
    let root = h.input_mut().viewports.entry(egui::ViewportId::ROOT);
    let root = root.or_default();
    root.minimized = Some(true);
    root.events.push(egui::ViewportEvent::Close);
    h.step();
    let commands = &h.output().viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    // 隠れている間は `ui` が呼ばれない。表へ戻すのは `logic` だけができる。
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(h.state().files.is_confirming());
    assert!(!h.state().quitting);
}

/// 引数のファイルより先に窓が出る。「あとで」なら、何も消さずに指定のファイルを開く。
#[test]
fn later_keeps_everything_and_opens_the_given_file() {
    let pc = Pc::new();
    pc.crash(100, None);
    let given = pc.dir.join("given.ymc");
    write_drawing(&given, 4);

    let mut h = pc.start(200, Some(&given));
    assert!(shows(&h, TITLE));
    assert!(shows(&h, "閉じると、「given.ymc」を開きます"));
    assert!(lines(&h).is_empty(), "まだ開かない");
    press(&mut h, egui::Key::Escape);
    assert!(!h.state().files.is_modal());
    assert_eq!(lines(&h).len(), 4);
    assert!(!h.state().doc.is_dirty());
    assert_eq!(pc.drawings(), ["100-7-1"]);
    let opened = format!("開きました: {}", given.display());
    assert!(lines_of(&h, LineKind::Info).ends_with(&[KEPT.to_owned(), opened]));
    pc.kill(200, h);

    let mut h = pc.start(300, None);
    assert!(shows(&h, TITLE), "次の起動でまた出る");
    assert!(!shows(&h, "閉じると、"));
    push(&mut h, "あとで (Esc)", 0);
    assert!(!h.state().files.is_modal());
    assert_eq!(pc.drawings(), ["100-7-1"]);
    assert_eq!(lines_of(&h, LineKind::Info).last(), Some(&KEPT.to_owned()));
}

/// 引数のファイルを開かずに自動保存を開いたら、そのことを伝える。同じ図面なら言わない。
#[test]
fn opening_a_leftover_instead_of_the_given_file_says_so() {
    let pc = Pc::new();
    let source = pc.dir.join("a.ymc");
    let other = pc.dir.join("b.ymc");
    write_drawing(&source, 2);
    write_drawing(&other, 5);
    for (pid, given, told) in [(100, &source, false), (200, &other, true)] {
        pc.crash(pid, Some(&source));
        let mut h = pc.start(pid + 1, Some(given));
        push(&mut h, "開く", 0);
        assert_eq!(lines(&h).len(), 3);
        assert_eq!(h.state().doc.path(), Some(source.as_path()));
        let info = lines_of(&h, LineKind::Info).join("\n");
        let note = format!("指定されたファイルは開いていません: {}", other.display());
        assert_eq!(info.contains(&note), told, "{info}");
        assert!(!info.contains("指定されたファイル") || told, "{info}");
        ctrl(&mut h, egui::Key::S);
        write_drawing(&source, 2);
        pc.kill(pid + 1, h);
    }
}

/// 開いた直後に落ちても失わない。
#[test]
fn a_crash_right_after_reopening_loses_nothing() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut h = pc.start(200, None);
    h.get_by_label("開く").click();
    h.run_steps(2);
    assert_eq!(lines(&h).len(), 1, "前提: 開いた");
    pc.kill(200, h);

    let h = pc.start(300, None);
    assert!(shows(&h, TITLE));
    assert_eq!(count(&h, "開く"), 1, "同じ図面が 2 つにならない");
}

/// 「捨てる」は確かめてから。同じ場所を続けて押しても、Enter を続けて押しても捨てない。
#[test]
fn discarding_asks_again_and_cannot_happen_by_accident() {
    // 確かめる文が 1 行のとき（名前の無い図面）と、折り返すとき（元のファイルが無くなった）。
    for (source, said) in [
        (None, "ほかには保存されていません"),
        (Some("a.ymc"), "ほかには残りません"),
    ] {
        let pc = Pc::new();
        let source = source.map(|name| pc.dir.join(name));
        if let Some(source) = &source {
            write_drawing(source, 2);
        }
        pc.crash(100, source.as_deref());
        if let Some(source) = &source {
            std::fs::remove_file(source).expect("消せる");
        }
        let mut h = pc.start(200, None);
        let rect = h.get_by_label("捨てる").rect();
        for (x, y) in [(0.05, 0.5), (0.5, 0.1), (0.5, 0.5), (0.5, 0.9), (0.95, 0.5)] {
            let pos = rect.min + rect.size() * egui::vec2(x, y);
            for _ in 0..5 {
                click(&mut h, pos);
            }
            assert_eq!(pc.drawings(), ["100-7-1"], "続けて押しても捨てない");
            assert!(shows(&h, said), "確かめている");
            let right = h.get_by_label("捨てる").rect().right();
            let left = h.get_by_label(TITLE).rect().left();
            assert!(right - left <= 560.0, "文が長くても、窓は広がらない");
            // Esc は、確かめている間は取り消すだけ。
            press(&mut h, egui::Key::Escape);
            assert!(shows(&h, TITLE), "窓は閉じない");
            assert_eq!(count(&h, "捨てない"), 0);
        }

        // キーで選ぶ。取り消したので「捨てる」にフォーカスがある。確かめるときの既定は「捨てない」。
        for asking in [true, false, true, false] {
            press(&mut h, egui::Key::Enter);
            assert_eq!(count(&h, "捨てない") == 1, asking);
        }
        assert_eq!(pc.drawings(), ["100-7-1"], "Enter を続けて押しても捨てない");

        push(&mut h, "捨てる", 0);
        push(&mut h, "捨てる", 0);
        assert!(pc.drawings().is_empty());
        assert!(!h.state().files.is_modal(), "1 つも無くなったら閉じる");
        let told = lines_of(&h, LineKind::Info);
        assert!(!told.contains(&KEPT.to_owned()), "残っていない: {told:?}");
    }
}

/// 窓が出たら Enter で最初の図面が開く。その Enter はコマンドラインには渡らない。
#[test]
fn enter_opens_the_first_one() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut h = pc.start(200, None);
    press(&mut h, egui::Key::Enter);
    assert_eq!(lines(&h).len(), 1);
    assert!(!h.state().session.has_active_tool());
}

/// 2 つ残っていたら、選んだものだけを開く。もう 1 つは次の起動でまた出る。
#[test]
fn only_the_chosen_one_is_opened() {
    let pc = Pc::new();
    let source = pc.dir.join("a.ymc");
    write_drawing(&source, 2);
    pc.crash(100, Some(&source));
    pc.crash(200, None);
    let mut h = pc.start(300, None);
    assert_eq!(count(&h, "開く"), 2);
    assert!(shows(&h, "開けるのは 1 つずつです"));
    let nth = usize::from(
        h.get_by_label("a.ymc").rect().top() > h.get_by_label("名称未設定").rect().top(),
    );
    push(&mut h, "開く", nth);
    assert_eq!(lines(&h).len(), 3);
    wait(&mut h);
    assert_eq!(pc.drawings(), ["200-7-1", "300-7-1"]);

    let h = pc.start(400, None);
    assert_eq!(count(&h, "開く"), 1);
    assert!(shows(&h, "名称未設定"));
    assert!(!shows(&h, "a.ymc"), "300 が開いている");
}

/// 窓に入りきらないほど残っていても、キーで移った先の図面が名前から見える
/// （見えない行に Enter を効かせない）。
#[test]
fn moving_by_keys_brings_the_row_into_view() {
    let pc = Pc::new();
    pc.crash_many(6);
    let mut h = pc.start(200, None);
    assert_eq!(count(&h, "開く"), 6);

    let plain = egui::Modifiers::NONE;
    let down = (egui::Key::ArrowDown, plain);
    let up = (egui::Key::ArrowUp, plain);
    for keys in [
        [(egui::Key::Tab, plain); 11].as_slice(),
        &[(egui::Key::Tab, egui::Modifiers::SHIFT); 11],
        // 隠れている行の手前で「あとで」を通る（egui は、画面の上で近いほうへ移る）。
        &[down, down, down, down, down, down, down, up, up, up, up, up],
    ] {
        let mut reached = BTreeSet::new();
        for (k, modifiers) in keys {
            frame(&mut h, key_with(*k, *modifiers));
            settle(&mut h);
            let mut buttons = h
                .get_all_by_label("開く")
                .chain(h.get_all_by_label("捨てる"));
            let Some(button) = buttons.find(|b| b.is_focused()) else {
                assert!(h.get_by_label("あとで (Esc)").is_focused());
                continue;
            };
            let name = h
                .get_all_by_label_contains(".ymc")
                .filter(|n| n.rect().top() < button.rect().top())
                .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
                .expect("ボタンの上にある");
            // 一覧の見えている範囲。
            let above = h.get_by_label_contains("開けるのは 1 つずつです").rect();
            let below = h.get_by_label("あとで (Esc)").rect();
            assert!(
                above.bottom() < name.rect().top() && button.rect().bottom() < below.top(),
                "{k:?} {modifiers:?}: {:?}",
                button.rect()
            );
            reached.extend(name.accesskit_node().value());
        }
        assert!(reached.len() > 4, "前提: 隠れていた行へも移る: {reached:?}");
    }
}

/// 「あとで」へ移っても、一覧は動かない（その下に隠れている行を、選んだ行と取り違えない）。
#[test]
fn moving_to_later_does_not_scroll_the_list() {
    let pc = Pc::new();
    pc.crash_many(9);
    let mut h = pc.start(200, None);
    settle(&mut h); // 長い一覧は、窓の大きさが決まるまで少しかかる
    let first = |h: &Harness<'_, CadApp>| h.get_all_by_label("開く").next().expect("ある").rect();
    let before = first(&h);
    frame(&mut h, key_with(egui::Key::Tab, egui::Modifiers::SHIFT));
    settle(&mut h);
    let later = h.get_by_label("あとで (Esc)");
    assert!(later.is_focused(), "前提: 最初の「開く」の前は「あとで」");
    let mut hidden = h.get_all_by_label("開く").map(|b| b.rect());
    assert!(
        hidden.any(|r| r.top() > later.rect().top()),
        "前提: 下に隠れている行がある"
    );
    assert_eq!(first(&h), before);
}

/// 元のファイルが変わっていたら、開く前にも開いた後にも伝える。開いてまた落ちても、まだ伝える。
#[test]
fn a_changed_or_missing_source_is_pointed_out() {
    let pc = Pc::new();
    let source = pc.dir.join("a.ymc");
    write_drawing(&source, 2);
    let mut h = pc.start(100, Some(&source));
    // 開いているうちに、ほかで変わった（自動保存より前のこともある）。
    write_drawing(&source, 9);
    let changed = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&source)
        .and_then(|f| f.set_modified(changed))
        .expect("変えられる");
    draw_line(&mut h, 0.0);
    wait(&mut h);
    pc.kill(100, h);

    /// 自動保存から開いた後、残し方として言うこと。
    fn how_to_keep(h: &Harness<'_, CadApp>) -> [bool; 2] {
        let info = lines_of(h, LineKind::Info).join("\n");
        ["（保存: Ctrl+S）", "（別の名前で保存: Ctrl+Shift+S）"]
            .map(|how| info.contains(&format!("まだ保存していません{how}")))
    }
    for pid in [200, 300] {
        let mut h = pc.start(pid, None);
        let row = shown(&h, "この自動保存には入っていません").concat();
        assert!(
            row.starts_with("元のファイルは ") && row.contains(" に変わっています（"),
            "どちらが新しいか、時刻で選べる: {row}"
        );
        assert!(shows(&h, "自動保存: "), "比べる相手の時刻も、同じ行にある");
        push(&mut h, "開く", 0);
        let fix = "上書きせずに残すには、別の名前で保存してください（Ctrl+Shift+S）";
        let warning = format!("注意: {row}\n  {fix}");
        assert_eq!(lines_of(&h, LineKind::Warning), [warning], "{pid}");
        assert_eq!(how_to_keep(&h), [false, true], "{pid}");
        pc.kill(pid, h);
    }

    std::fs::remove_file(&source).expect("消せる");
    let mut h = pc.start(400, None);
    let missing = "元のファイルが見つかりません";
    assert!(shows(&h, missing));
    // 捨てると、どこにも残らない。
    push(&mut h, "捨てる", 0);
    assert!(!shows(&h, "元のファイルは残ります"));
    assert!(shows(&h, "ほかには残りません"));
    push(&mut h, "捨てない", 0);
    push(&mut h, "開く", 0);
    let warning = format!("注意: {missing}");
    assert_eq!(lines_of(&h, LineKind::Warning), [warning]);
    assert_eq!(how_to_keep(&h), [false, true]);
    assert_eq!(h.state().doc.path(), Some(source.as_path()));
    ctrl(&mut h, egui::Key::S);
    assert!(source.exists(), "同じ場所に保存し直せる");
    // 保存したので、もう変わっていない。
    draw_line(&mut h, 60.0);
    wait(&mut h);
    pc.kill(400, h);
    let h = pc.start(500, None);
    assert_eq!(
        shown(&h, "元のファイル"),
        ["元のファイルは、保存するまで変わりません。"]
    );
}

/// ホームを共有する別のパソコンのものは、動いているか分からない。そう添えて出し、開いても消さない。
#[test]
fn one_from_another_machine_is_copied_not_taken() {
    let pc = Pc::new();
    let other = FakeProc::new();
    let mut there = pc.start_on(&other, 100, None);
    draw_a_line(&mut there);
    wait(&mut there);

    let mut h = pc.start(200, None);
    assert!(shows(&h, "再起動する前の環境で自動保存されたもの"));
    assert!(shows(&h, "そちらで開いたままかもしれません"));
    push(&mut h, "開く", 0);
    assert_eq!(lines(&h).len(), 1);
    let info = lines_of(&h, LineKind::Info).join("\n");
    assert!(info.contains("消さずに残しています"), "{info}");
    wait(&mut h);
    assert_eq!(pc.drawings(), ["100-7-1", "200-7-1"]);
    request_close(&mut h);
    push(&mut h, "保存しない", 0);
    h.state_mut().on_exit();
    assert_eq!(pc.drawings(), ["100-7-1"], "自分の写しだけを消す");
}

/// 自動保存のファイルを直接開いても、そこへは保存させない（後で ymcad が消すファイル）。
#[test]
fn an_autosaved_file_is_not_a_place_to_save() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut h = pc.start(200, None);
    press(&mut h, egui::Key::Escape);
    let file = pc.dir.join("autosave/100-7-1.ymc");
    h.state_mut().open_path(&file);
    settle(&mut h);
    assert_eq!(lines(&h).len(), 1, "開ける");
    draw_line(&mut h, 60.0);
    ctrl(&mut h, egui::Key::S);
    let error = lines_of(&h, LineKind::Error).join("\n");
    assert!(error.contains("別の名前で保存してください"), "{error}");
    assert!(h.state().doc.is_dirty(), "保存したことにしない");
    wait(&mut h);
    assert_eq!(pc.drawings(), ["100-7-1", "200-7-1"]);
    assert_eq!(pc.drawing("100-7-1").entities().len(), 1, "書き換えない");
    assert_eq!(pc.drawing("200-7-1").entities().len(), 2, "描いた分も残る");
}

/// 壊れていても勝手に消さない。理由を見て、捨てるかを選べる。
#[test]
fn a_broken_one_is_shown_with_the_reason() {
    let pc = Pc::new();
    pc.crash(100, None);
    std::fs::write(pc.dir.join("autosave/100-7-1.ymc"), "壊れた").expect("書ける");
    let mut h = pc.start(200, None);
    assert!(shows(&h, "読めませんでした: "));
    assert_eq!(count(&h, "開く"), 0);
    press(&mut h, egui::Key::Escape);
    assert_eq!(pc.drawings(), ["100-7-1"]);
    pc.kill(200, h);

    let mut h = pc.start(300, None);
    push(&mut h, "捨てる", 0);
    push(&mut h, "捨てる", 0);
    assert!(pc.drawings().is_empty());
}

/// 図面のことを書いたほうだけが壊れていれば、名前の無い図面として開ける。
#[test]
fn a_drawing_without_its_info_opens_as_untitled() {
    let pc = Pc::new();
    let source = pc.dir.join("a.ymc");
    write_drawing(&source, 2);
    pc.crash(100, Some(&source));
    std::fs::write(pc.dir.join("autosave/100-7-1.info"), "source = /").expect("書ける");
    let mut h = pc.start(200, None);
    assert!(shows(&h, "元のファイルがどれだったか分かりません"));
    push(&mut h, "開く", 0);
    assert_eq!(lines(&h).len(), 3);
    assert_eq!(h.state().doc.path(), None, "違う場所に保存しない");
    assert!(h.state().doc.is_dirty());
}

/// 窓を出している間に、ほかの ymcad が開いた。
#[test]
fn one_taken_by_another_ymcad_is_reported() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut a = pc.start(200, None);
    let mut b = pc.start(300, None);
    push(&mut a, "開く", 0);
    wait(&mut a);
    push(&mut b, "開く", 0);
    assert!(shows(&b, "もうありません"));
    assert!(lines(&b).is_empty());
    assert_eq!(count(&b, "開く") + count(&b, "捨てる"), 0, "もう選べない");
    push(&mut b, "あとで (Esc)", 0);
    assert_eq!(pc.drawings(), ["200-7-1"]);
}

/// 窓を出したまま ✕ で終わっても、何も消えない。
#[test]
fn closing_the_app_from_the_window_keeps_them() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut h = pc.start(200, None);
    request_close(&mut h);
    assert!(h.state().quitting);
    h.state_mut().on_exit();
    assert_eq!(pc.drawings(), ["100-7-1"]);
}

/// 窓が出ている間は、作図もファイル操作も受け付けない。
#[test]
fn the_window_is_modal() {
    let pc = Pc::new();
    pc.crash(100, None);
    let mut h = pc.start(200, None);
    ctrl(&mut h, egui::Key::O);
    ctrl(&mut h, egui::Key::N);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::F8);
    click(&mut h, P1 - egui::vec2(400.0, 200.0));
    assert!(shows(&h, TITLE), "背景のクリックでは閉じない");
    assert!(!h.state().files.is_choosing_file());
    assert_eq!(h.state().session.cmdline.input(), "", "裏の欄に入らない");
    assert!(!h.state().drafting.is_on(Mode::Ortho), "F8 は効かない");
}

/// 保存先を `path` にして Ctrl+S を押し、書けたものを読む。
fn save_as(h: &mut Harness<'_, CadApp>, path: &Path) -> Document {
    h.state_mut().doc.mark_saved(Some(path.to_path_buf()));
    ctrl(h, egui::Key::S);
    finish_writing(h);
    native::read::read_from_file(path).expect("開ける")
}

/// 「窓」の中身の数。
fn window_parts(doc: &Document) -> usize {
    let defs = doc.definitions();
    let window = defs.by_name("窓").and_then(|id| defs.get(id));
    window.expect("ある").entities.len()
}

/// コンポーネントの編集中に落ちたら、そこで ENDCOMP して保存したのと同じ図面が開き、続きから
/// 編集できる。
#[test]
fn an_unfinished_component_edit_reopens_as_if_finished() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    let (_, on_window) = with_bound_component(&mut h);
    draw_line(&mut h, 0.0);
    enter_edit(&mut h, on_window);
    draw_line(&mut h, 60.0);
    wait(&mut h);
    let pair = ["ymc", "info"].map(|e| pc.dir.join(&format!("autosave/100-7-1.{e}")));
    let autosaved = pair.each_ref().map(|p| std::fs::read(p).expect("ある"));

    run(&mut h, "ENDCOMP");
    let ended = pc.dir.join("終えた後.ymc");
    assert_eq!(window_parts(&save_as(&mut h, &ended)), 2, "前提");
    assert!(autosaved[0] == std::fs::read(&ended).expect("ある"));

    // 終える前に落ちたことにする。
    for (path, bytes) in pair.iter().zip(autosaved) {
        std::fs::write(path, bytes).expect("書ける");
    }
    pc.kill(100, h);
    let mut h = pc.start(200, None);
    push(&mut h, "開く", 0);
    let info = lines_of(&h, LineKind::Info).join("\n");
    assert!(
        info.contains("編集中だった「窓」は、編集を終えた形で開きました"),
        "{info}"
    );
    assert!(h.state().session.editing().is_none());
    assert_eq!(h.state().doc.entities().len(), 2, "配置と、外の線");

    enter_edit(&mut h, on_window);
    draw_line(&mut h, 120.0);
    run(&mut h, "ENDCOMP");
    let doc = save_as(&mut h, &pc.dir.join("続き.ymc"));
    assert_eq!((doc.entities().len(), window_parts(&doc)), (2, 3));
    assert!(errors(&h).is_empty(), "{:?}", errors(&h));
}

/// 終えられない編集（自分自身の複写がある・中身が無い）の間も自動保存し、開いたら続きから使える。
/// 図面がどうなっているかは、保存したときに言うのと同じことを伝える。
#[test]
fn an_edit_that_cannot_be_finished_is_still_kept() {
    type Spoil = fn(&mut Harness<'static, CadApp>);
    /// もう 1 つの「窓」の、線の上の点。
    const ON_OTHER: Point2 = Point2 { x: 115.0, y: 140.0 };
    const SPOILS: [(&str, usize, Spoil); 2] = [
        (
            "配置が外れて、中身はばらの図形になっています",
            3,
            |h| {
                select_at(h, ON_OTHER);
                run(h, "COPY");
                click(h, P1);
                click(h, P2);
                press(h, egui::Key::Enter);
            },
        ),
        (
            "配置が無くなっています（中身がすべて消されていました）",
            1,
            |h| {
                select_at(h, Point2::new(115.0, 100.0));
                run(h, "ERASE");
            },
        ),
    ];
    for (what, shapes, spoil) in SPOILS {
        let pc = Pc::new();
        let mut h = pc.start(100, None);
        let (window, on_window) = with_bound_component(&mut h);
        let at = Placement::at(Point2::new(100.0, 140.0));
        let insert = InsertInstance::new("INSERT", window, at, LayerId::ZERO);
        h.state_mut().doc.apply(Box::new(insert)).expect("置ける");
        enter_edit(&mut h, on_window);
        spoil(&mut h);
        assert_eq!(h.state().doc.entities().len(), shapes, "前提: {what}");
        wait(&mut h);
        assert!(errors(&h).is_empty(), "{what}: {:?}", errors(&h));
        pc.kill(100, h);

        let mut h = pc.start(200, None);
        push(&mut h, "開く", 0);
        assert_eq!(h.state().doc.entities().len(), shapes, "{what}");
        let note = format!("注意: 「窓」の編集を終えられないまま自動保存したので、{what}");
        assert_eq!(lines_of(&h, LineKind::Warning), [note]);

        assert!(h.state().session.editing().is_none(), "{what}");
        enter_edit(&mut h, ON_OTHER);
        draw_line(&mut h, 60.0);
        run(&mut h, "ENDCOMP");
        let doc = save_as(&mut h, &pc.dir.join("続き.ymc"));
        let left = (doc.entities().len(), window_parts(&doc));
        assert_eq!(left, (shapes, 2), "{what}");
        assert!(errors(&h).is_empty(), "{what}: {:?}", errors(&h));
    }
}

/// 編集中に保存したら、そこまでの自動保存は要らない。そのまま続けた編集は、また自動保存する。
#[test]
fn editing_on_after_a_save_is_autosaved_again() {
    let pc = Pc::new();
    let mut h = pc.start(100, None);
    let (_, on_window) = with_bound_component(&mut h);
    enter_edit(&mut h, on_window);
    draw_line(&mut h, 0.0);
    wait(&mut h);
    assert_eq!(pc.drawings(), ["100-7-1"]);

    let source = pc.dir.join("間取り.ymc");
    assert_eq!(window_parts(&save_as(&mut h, &source)), 2);
    assert!(pc.drawings().is_empty(), "保存したので要らない");
    let saved = fingerprint(&source);
    assert!(h.state().session.editing().is_some(), "編集は続く");
    draw_line(&mut h, 60.0);
    wait(&mut h);
    pc.kill(100, h);

    let mut h = pc.start(200, None);
    push(&mut h, "開く", 0);
    assert_eq!(window_parts(&h.state().doc), 3, "保存した後の線もある");
    assert_eq!(h.state().doc.path(), Some(source.as_path()));
    let warnings = lines_of(&h, LineKind::Warning);
    assert_eq!(warnings, [""; 0], "元のファイルは変わっていない");
    assert_eq!(fingerprint(&source), saved);
}

/// 終えられない編集は、保存しても未保存のまま（ADR-0067 の決定 10）。それまでの自動保存は消えるが、
/// 何も触らなくてもまた書かれ、元のファイルとして、いま保存した場所を指す。
#[test]
fn an_edit_that_cannot_be_finished_is_autosaved_again_after_a_save() {
    // 決まっている保存先へ書いたときと、別の名前にしたとき。
    for ((what, save_from), name) in SAVES.iter().zip(["間取り.ymc", "別の名前.ymc"]) {
        let pc = Pc::new();
        let mut h = pc.start(100, None);
        let (_, on_window) = with_bound_component(&mut h);
        save_as(&mut h, &pc.dir.join("間取り.ymc"));
        enter_edit(&mut h, on_window);
        select_at(&mut h, on_window);
        run(&mut h, "ERASE");
        wait(&mut h);
        assert_eq!(pc.drawings().len(), 1, "前提: {what}");

        let source = pc.dir.join(name);
        save_from(&mut h, &source);
        finish_writing(&mut h);
        assert!(h.state().doc.is_dirty(), "前提: {what}");
        assert!(pc.drawings().is_empty(), "{what}");
        let saved = fingerprint(&source);

        let next = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(
            next < Duration::from_secs(6),
            "{what}: 自分で起きる: {next:?}"
        );
        wait(&mut h);
        assert_eq!(pc.drawings().len(), 1, "{what}");
        pc.kill(100, h);

        let mut h = pc.start(200, None);
        push(&mut h, "開く", 0);
        assert_eq!(h.state().doc.path(), Some(source.as_path()), "{what}");
        assert!(h.state().doc.is_dirty(), "{what}");
        let warnings = lines_of(&h, LineKind::Warning).join("\n");
        assert!(
            !warnings.contains("元のファイル"),
            "変わっていない（{what}）: {warnings}"
        );
        assert_eq!(fingerprint(&source), saved, "{what}");
    }
}

/// 直して開いた自動保存は、ファイルを開いたときと同じように、何を直したかを警告する。
#[test]
fn a_repaired_leftover_says_what_was_repaired() {
    // 前の版が書いた、「枠」が自分を含むファイル。
    const BROKEN: &[u8] =
        include_bytes!("../../../../cad-core/tests/fixtures/component_inside_itself_v3.ymc");
    let pc = Pc::new();
    pc.crash(100, None);
    std::fs::write(pc.dir.join("autosave/100-7-1.ymc"), BROKEN).expect("書ける");

    let mut h = pc.start(200, None);
    push(&mut h, "開く", 0);
    let warnings = lines_of(&h, LineKind::Warning);
    assert!(
        matches!(&warnings[..], [w] if w.starts_with("注意: コンポーネント「枠」")),
        "{warnings:?}"
    );
    wait(&mut h);
    let bytes = std::fs::read(pc.dir.join("autosave/200-7-1.ymc")).expect("引き継いだ");
    let (_, warnings) = native::read::read_with_warnings(&bytes).expect("開ける");
    assert!(warnings.is_empty(), "もう直っている: {warnings:?}");
}

/// 元が .dxf なら、Ctrl+S で .dxf に書き戻すことを、開いたときと同じように伝える。
#[test]
fn a_leftover_of_a_dxf_carries_the_same_notice_as_opening_one() {
    let pc = Pc::new();
    let source = pc.dir.join("a.dxf");
    dxf::write::write_to_file(&Document::new(), &source).expect("書ける");
    pc.crash(100, Some(&source));
    let mut h = pc.start(200, None);
    push(&mut h, "開く", 0);
    let info = lines_of(&h, LineKind::Info).join("\n");
    assert!(info.contains("DXF は交換用の形式です"), "{info}");
    assert_eq!(lines_of(&h, LineKind::Warning), [""; 0]);
}

/// 窓のどのボタンにもフォーカスが無くなったら、戻す。無いと Enter も矢印も効かない。
#[test]
fn the_focus_never_leaves_the_window() {
    let pc = Pc::new();
    pc.crash_many(2);
    let mut h = pc.start(200, None);
    let focused = |h: &Harness<'_, CadApp>| {
        ["開く", "捨てる", "あとで (Esc)"]
            .into_iter()
            .find(|label| h.get_all_by_label(label).any(|b| b.is_focused()))
    };
    // `↓` は「あとで」が最後。
    for _ in 0..6 {
        press(&mut h, egui::Key::ArrowDown);
        assert!(focused(&h).is_some());
    }
    assert_eq!(focused(&h), Some("あとで (Esc)"));
    // 窓の外と、窓の中の文。
    let heading = h.get_by_label(TITLE).rect().center();
    for pos in [egui::pos2(5.0, 5.0), heading] {
        click(&mut h, pos);
        assert_eq!(focused(&h), Some("あとで (Esc)"));
    }
    press(&mut h, egui::Key::ArrowUp);
    assert_ne!(focused(&h), Some("あとで (Esc)"), "矢印が効く");
}

/// ほかのウィンドウから戻っても、一覧は動かない（読んでいた所を見失わない）。
#[test]
fn coming_back_from_another_window_does_not_scroll_the_list() {
    let pc = Pc::new();
    pc.crash_many(9);
    let mut h = pc.start(200, None);
    settle(&mut h); // 長い一覧は、窓の大きさが決まるまで少しかかる
    let first = |h: &Harness<'_, CadApp>| h.get_all_by_label("開く").next().expect("ある").rect();
    let before = first(&h);
    super::hover(&mut h, before.center());
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut h, [wheel]);
    h.run_steps(20);
    let scrolled = first(&h);
    assert!(scrolled.top() < before.top() - 100.0, "前提: 送った");
    for focused in [false, true] {
        h.input_mut().focused = focused;
        frame(&mut h, [egui::Event::WindowFocused(focused)]);
        settle(&mut h);
        assert_eq!(first(&h), scrolled, "フォーカス {focused}");
    }
}

/// 自動保存を切ってあっても、残っているものは出し、開いたら引き継ぐ。
#[test]
fn turned_off_it_still_offers_what_was_left() {
    let pc = Pc::new();
    pc.crash(100, None);
    let settings: PathBuf = pc.dir.join("settings.conf");
    std::fs::write(&settings, "autosave = off\n").expect("書ける");
    let places = Places {
        settings: Some(settings.clone()),
        recent: None,
        autosave: Some(pc.dir.join("autosave")),
    };
    let mut h = app();
    let storage = Storage::open_as(places, Ok(pc.proc.start(200, 7)));
    h.state_mut().use_storage(storage);
    settle(&mut h);
    push(&mut h, "開く", 0);
    wait(&mut h);
    assert_eq!(pc.drawings(), ["200-7-1"], "引き継いだ");
    draw_line(&mut h, 60.0);
    wait(&mut h);
    assert_eq!(
        pc.drawing("200-7-1").entities().len(),
        1,
        "この先は書かない"
    );
    h.state_mut().on_exit();
    let text = std::fs::read_to_string(&settings).expect("ある");
    assert!(text.contains("autosave = off"), "設定は変えない: {text}");
}
