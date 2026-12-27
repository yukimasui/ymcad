//! 上書きすると、図面にも残らないものが消えるときは、先に聞くこと（Issue #140、ADR-0075）。
//!
//! どのテストも、自動保存を使わないアプリ（[`super::app`]）か、落ちた後のアプリ（[`Pc`]）で動く。
//! 聞くかどうかは、自動保存を切ってあっても変わらない。

use std::path::Path;

use cad_core::{dxf, native};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::autosave::{draw_line, push, Pc};
use super::file_dialog::{
    app_with_fake_dialogs, ctrl, ctrl_shift, draw_a_line, lines_of, request_close, shows,
    write_drawing,
};
use super::open_file::{draw_more, open};
use super::{click, frame, preedit, press, settle, type_text, CadApp};
use crate::cmdline::LineKind;
use crate::file_dialog::{DialogReply, DialogRequest, FakeDialogs};
use crate::test_util::TempDir;

/// 読み込まなかったもののある DXF のとき。
const LOSES: &str = "このまま DXF に上書きすると、消えるものがあります";
/// 読み込まなかったものは無く、表せない見た目だけがある DXF のとき。
const LOSES_LOOKS: &str = "このまま DXF に上書きすると、見た目の一部が消えます";
/// 何が消えるかを覚えていない版の自動保存から開いた DXF のとき。
const MAY_LOSE: &str = "DXF に上書きすると、消えるものがあるかもしれません";
/// [`write_dxf_with_unread`] を上書きすると消えるもの。
const LOST: &str = "消えるもの: ハッチング 2・寸法 1";
/// [`write_dxf_with_looks`] を上書きすると消えるもの。
const LOST_LOOKS: &str = "消えるもの: 厚み 1";
/// 何が消えるかを覚えていないとき。
const MAYBE_LOST: &str = "この DXF には、読めなかったものがあったかもしれません";
/// 見た目だけが消えるとき。
const SHAPES_STAY: &str = "図形はすべて残ります";
/// 別の所で変わったとき。
const CHANGED: &str = "このファイルは、別の所で変わっています";
/// 上書きすると消えるもののある DXF が、別の所でも変わったとき。
const CHANGED_TOO: &str = "別の所で変わった内容も消えます（変わった時刻: ";

/// DXF の線 1 本。
const DXF_LINE: &str = "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n9\n21\n9\n";

/// セクション（名前と中身）を並べた DXF を書き、ファイルの中身を返す。
fn write_dxf(path: &Path, sections: &[(&str, &str)]) -> Vec<u8> {
    let section = |(name, body)| format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n");
    let sections: String = sections.iter().copied().map(section).collect();
    let text = sections + "0\nEOF\n";
    std::fs::write(path, &text).expect("書ける");
    text.into_bytes()
}

/// 線 1 本のほかに、ymcad が読まない図形のある DXF を書き、中身を返す。
fn write_dxf_with_unread(path: &Path) -> Vec<u8> {
    let unread = "0\nHATCH\n8\n0\n0\nMPOLYGON\n8\n0\n0\nDIMENSION\n8\n0\n";
    write_dxf(path, &[("ENTITIES", &format!("{DXF_LINE}{unread}"))])
}

/// 厚みのある線 1 本の DXF を書き、中身を返す。線は読めるが、厚みは表せない。
fn write_dxf_with_looks(path: &Path) -> Vec<u8> {
    write_dxf(path, &[("ENTITIES", &format!("{DXF_LINE}39\n5\n"))])
}

fn bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("ある")
}

/// 図形の数。拡張子で読み方を決める。
fn shapes(path: &Path) -> usize {
    if path.extension().is_some_and(|e| e == "ymc") {
        let doc = native::read::read_from_file(path).expect("開ける");
        doc.entities().len()
    } else {
        let read = dxf::read::read_from_file(path).expect("開ける");
        read.document.entities().len()
    }
}

/// ほかのアプリが書き換えた。
fn change_elsewhere(path: &Path) -> Vec<u8> {
    write_drawing(path, 7);
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(path);
    file.and_then(|f| f.set_modified(earlier))
        .expect("変えられる");
    bytes(path)
}

/// `path` を開いて、線を 1 本足す。
fn edit(path: &Path) -> (Harness<'static, CadApp>, FakeDialogs) {
    let (mut h, fake) = app_with_fake_dialogs();
    open(&mut h, path);
    draw_more(&mut h);
    (h, fake)
}

/// 窓に、この 1 行があるか。コマンドラインの履歴にも同じことが出るが、そちらは前後に言葉が付く。
fn asks(h: &Harness<'_, CadApp>, line: &str) -> bool {
    h.query_all_by_label(line).next().is_some()
}

/// 聞かれずに保存できた。
fn assert_saved(h: &Harness<'_, CadApp>, path: &Path) {
    assert!(!h.state().files.is_modal());
    assert!(!h.state().doc.is_dirty());
    assert_eq!(h.state().doc.path(), Some(path));
    assert_eq!(shapes(path), h.state().doc.entities().len());
}

/// 保存せずに、図面に戻った。
fn assert_back(h: &Harness<'_, CadApp>) {
    assert!(!h.state().files.is_modal());
    assert!(h.state().doc.is_dirty());
}

/// 何が消えるかを見せてから聞く。Enter なら .ymc で保存し、元のファイルは 1 バイトも変わらない。
#[test]
fn what_the_dxf_would_lose_is_shown_and_enter_saves_as_ymc() {
    let dir = TempDir::new("overwrite_lost");
    let path = dir.join("平面図 2026.12.24.dxf");
    let original = write_dxf_with_unread(&path);
    let (mut h, fake) = edit(&path);

    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, LOSES));
    assert!(shows(&h, LOST));
    assert!(shows(&h, "元の DXF はそのまま残ります"));
    press(&mut h, egui::Key::Escape);
    assert_back(&h);
    assert_eq!(bytes(&path), original, "キャンセル");

    ctrl(&mut h, egui::Key::S);
    press(&mut h, egui::Key::Enter);
    let suggested = dir.join("平面図 2026.12.24.ymc");
    let ymc = dir.join("平面図.ymc");
    assert_eq!(fake.opened(), [DialogRequest::Save { suggested }]);
    assert!(fake.reply(DialogReply::Picked(ymc.clone())));
    settle(&mut h);
    assert_saved(&h, &ymc);
    assert_eq!(bytes(&path), original);

    draw_more(&mut h);
    ctrl(&mut h, egui::Key::S);
    assert_saved(&h, &ymc);
}

/// 線種・線の太さ・厚みなどの見た目だけが消えるときは、図形が消えるのではないことが分かる。
#[test]
fn losing_only_looks_does_not_sound_like_losing_shapes() {
    let dir = TempDir::new("overwrite_looks");
    let path = dir.join("a.dxf");
    let original = write_dxf_with_looks(&path);
    let (mut h, _) = edit(&path);
    ctrl(&mut h, egui::Key::S);
    assert!(asks(&h, LOSES_LOOKS));
    assert!(asks(&h, LOST_LOOKS));
    assert!(shows(&h, SHAPES_STAY));
    assert!(!shows(&h, LOSES));
    press(&mut h, egui::Key::Escape);
    assert_back(&h);
    assert_eq!(bytes(&path), original);

    ctrl(&mut h, egui::Key::S);
    push(&mut h, "DXF に上書き", 0);
    assert_saved(&h, &path);
}

/// 切り抜いて表示するブロック参照（`XCLIP`）の切り抜きは、図面に無い。上書きすると消えることを、先に見せる。
#[test]
fn a_clipped_reference_is_asked_about() {
    let dir = TempDir::new("overwrite_clip");
    let path = dir.join("a.dxf");
    let blocks = format!("0\nBLOCK\n8\n0\n2\nDOOR\n10\n0\n20\n0\n{DXF_LINE}0\nENDBLK\n");
    let reference = "0\nINSERT\n5\nB1\n8\n0\n2\nDOOR\n10\n0\n20\n0\n";
    // 参照 → 拡張辞書 → `ACAD_FILTER` の辞書 → 切り抜き。
    let objects = "0\nDICTIONARY\n5\nC1\n330\nB1\n0\nDICTIONARY\n5\nD1\n330\nC1\n\
                   0\nSPATIAL_FILTER\n5\nE1\n330\nD1\n71\n1\n";
    let sections = [
        ("BLOCKS", &blocks[..]),
        ("ENTITIES", reference),
        ("OBJECTS", objects),
    ];
    let original = write_dxf(&path, &sections);
    let (mut h, _) = edit(&path);
    ctrl(&mut h, egui::Key::S);
    assert!(asks(&h, LOSES));
    assert!(asks(&h, "消えるもの: ブロック参照の切り抜き 1"));
    press(&mut h, egui::Key::Escape);
    assert_back(&h);
    assert_eq!(bytes(&path), original);
}

/// 何行もある文字は、行ごとに分かれて、1 つの文字には戻せない。書いた後に知らせるのでなく、先に聞く。
/// 1 行に収まる文字だけなら聞かない。
#[test]
fn a_text_that_would_be_split_is_asked_about() {
    let dir = TempDir::new("overwrite_split");
    let path = dir.join("a.dxf");
    let note = |text: &str| format!("0\nMTEXT\n8\n0\n10\n0\n20\n9\n40\n2\n71\n1\n1\n{text}\n");
    let split = "行ごとの文字になるもの: 何行もある文字 1（形は残りますが、1 つの文字としては直せなくなります）";
    for (rest, title, line) in [
        ("", "このまま DXF に上書きすると、元に戻せません", split),
        ("0\nHATCH\n8\n0\n", LOSES, split),
        (
            "0\nELLIPSE\n8\n0\n10\n0\n20\n0\n11\n9\n21\n0\n40\n0.5\n",
            "このまま DXF に上書きすると、元に戻せません",
            "ただの線や文字になるもの: 楕円 1・何行もある文字 1\
             （形は残りますが、曲線や何行もある文字としては直せなくなります）",
        ),
    ] {
        let original = write_dxf(&path, &[("ENTITIES", &(note(r"上\P下") + rest))]);
        let (mut h, _) = edit(&path);
        ctrl(&mut h, egui::Key::S);
        assert!(asks(&h, title), "{line}");
        assert!(asks(&h, line), "{line}");
        press(&mut h, egui::Key::Escape);
        assert_back(&h);
        assert_eq!(bytes(&path), original);

        ctrl(&mut h, egui::Key::S);
        push(&mut h, "DXF に上書き", 0);
        assert!(!h.state().files.is_modal() && !h.state().doc.is_dirty());
        assert_ne!(bytes(&path), original);
        draw_more(&mut h);
        ctrl(&mut h, egui::Key::S);
        assert!(!h.state().files.is_modal(), "1 度だけ聞く");
    }

    write_dxf(&path, &[("ENTITIES", &note("上"))]);
    let (mut h, _) = edit(&path);
    ctrl(&mut h, egui::Key::S);
    assert_saved(&h, &path);
}

/// 図形のセクションの名前が壊れた DXF と、用紙（レイアウト）に図枠のある DXF も、黙って上書きしない。
/// 用紙そのものの枠だけなら聞かない。
#[test]
fn damage_and_shapes_on_layouts_are_asked_about_too() {
    let dir = TempDir::new("overwrite_unseen");
    let lines = DXF_LINE.repeat(5);
    let sheet = "0\nVIEWPORT\n67\n1\n69\n1\n";
    let paper = |body: &str| format!("0\nBLOCK\n2\n*Paper_Space0\n{sheet}{body}0\nENDBLK\n");
    let (frame, empty) = (paper(&lines), paper(""));
    for (sections, said, asked) in [
        (
            [("BLOCKS", ""), ("ENTITIEZ", lines.as_str())],
            "図形が足りないかもしれません",
            "壊れている所 1",
        ),
        (
            [("BLOCKS", &frame), ("ENTITIES", DXF_LINE)],
            "用紙（レイアウト）の図形 5 件は読み込みませんでした",
            "用紙（レイアウト）の図形 5",
        ),
        ([("BLOCKS", &empty), ("ENTITIES", DXF_LINE)], "", ""),
    ] {
        let path = dir.join("a.dxf");
        let original = write_dxf(&path, &sections);
        let (mut h, _) = edit(&path);
        let warnings = lines_of(&h, LineKind::Warning).join("\n");
        ctrl(&mut h, egui::Key::S);
        if asked.is_empty() {
            assert_eq!(warnings, "");
            assert_saved(&h, &path);
            continue;
        }
        assert!(warnings.contains(said), "{warnings}");
        assert!(shows(&h, LOSES), "{asked}");
        assert!(shows(&h, &format!("消えるもの: {asked}")));
        press(&mut h, egui::Key::Escape);
        assert_back(&h);
        assert_eq!(bytes(&path), original, "{asked}");
    }
}

/// 「DXF に上書き」を選んだら、その図面ではもう聞かない。別の図面を開いたら、また聞く。
#[test]
fn overwriting_a_dxf_is_asked_once_per_drawing() {
    let dir = TempDir::new("overwrite_once");
    let (mut h, fake) = app_with_fake_dialogs();
    for path in ["a.dxf", "b.DXF"].map(|name| dir.join(name)) {
        write_dxf_with_unread(&path);
        open(&mut h, &path);
        draw_more(&mut h);
        ctrl(&mut h, egui::Key::S);
        assert!(shows(&h, LOSES), "{path:?}");
        push(&mut h, "DXF に上書き", 0);
        assert_saved(&h, &path);
        let read = dxf::read::read_from_file(&path).expect("開ける");
        assert_eq!(read.lost, [], "前提: 消えた");

        draw_more(&mut h);
        ctrl(&mut h, egui::Key::S);
        assert_saved(&h, &path);
    }
    assert_eq!(fake.opened(), []);
}

/// 図面を離れる前の「保存する」でも聞く。選んだ後は頼んだ操作へ続け、やめたら図面に戻る。
#[test]
fn saving_before_leaving_the_drawing_asks_too() {
    type Leave = (
        fn(&mut Harness<'static, CadApp>, &Path),
        &'static str,
        fn(&CadApp, &Path) -> bool,
    );
    const LEAVES: [Leave; 3] = [
        (
            |h, _| request_close(h),
            "このあと、終了します。",
            |app, _| app.quitting,
        ),
        (
            |h, _| ctrl(h, egui::Key::N),
            "このあと、新しい図面を作ります。",
            |app, _| app.doc.path().is_none(),
        ),
        (
            |h, other| open(h, other),
            "このあと、「次の図面.ymc」を開きます。",
            |app, other| app.doc.path() == Some(other),
        ),
    ];
    let dir = TempDir::new("overwrite_leave");
    let path = dir.join("a.dxf");
    let ymc = dir.join("a.ymc");
    let other = dir.join("次の図面.ymc");
    write_drawing(&other, 5);
    for (leave, outlook, left) in LEAVES {
        let original = write_dxf_with_unread(&path);
        let ask = |h: &mut Harness<'static, CadApp>| {
            leave(h, &other);
            assert!(shows(h, "保存されていない変更があります"), "{outlook}");
            assert!(shows(h, outlook), "{outlook}");
            press(h, egui::Key::Enter);
            assert!(shows(h, LOSES), "{outlook}");
            assert!(shows(h, outlook), "{outlook}");
        };
        let (mut h, fake) = edit(&path);
        ask(&mut h);
        press(&mut h, egui::Key::Escape);
        assert_back(&h);
        assert!(!left(h.state(), &other), "{outlook}");
        assert_eq!(h.state().doc.entities().len(), 2, "{outlook}");

        ask(&mut h);
        press(&mut h, egui::Key::Enter);
        assert!(fake.reply(DialogReply::Picked(ymc.clone())));
        settle(&mut h);
        assert!(left(h.state(), &other), "{outlook}");
        assert_eq!(shapes(&ymc), 2, "{outlook}");
        assert_eq!(bytes(&path), original, "{outlook}");

        let (mut h, _) = edit(&path);
        ask(&mut h);
        push(&mut h, "DXF に上書き", 0);
        assert!(left(h.state(), &other), "{outlook}");
        assert_eq!(shapes(&path), 2, "{outlook}");
        assert_ne!(bytes(&path), original, "{outlook}");
    }
}

/// 消えるものが無ければ、今までどおり聞かずに保存する。
#[test]
fn it_does_not_ask_when_nothing_would_be_lost() {
    let dir = TempDir::new("overwrite_nothing");
    for name in ["a.ymc", "a.dxf"] {
        let path = dir.join(name);
        write_drawing(&dir.join("a.ymc"), 2);
        let doc = native::read::read_from_file(&dir.join("a.ymc")).expect("開ける");
        if name == "a.dxf" {
            dxf::write::write_to_file(&doc, &path).expect("書ける");
        }
        let (mut h, _) = edit(&path);
        for _ in 0..2 {
            ctrl(&mut h, egui::Key::S);
            assert_saved(&h, &path);
            draw_more(&mut h);
        }
        // 無くなったファイルは、作り直すだけ。
        std::fs::remove_file(&path).expect("消せる");
        ctrl(&mut h, egui::Key::S);
        assert_saved(&h, &path);
    }
}

/// 名前を付けて保存で同じ DXF を選んだら、もう聞かない（置き換えてよいかは OS のダイアログが聞く）。
#[test]
fn picking_the_same_dxf_in_the_dialog_is_not_asked_again() {
    let dir = TempDir::new("overwrite_picked");
    let path = dir.join("a.dxf");
    write_dxf_with_unread(&path);
    let (mut h, fake) = edit(&path);
    ctrl_shift(&mut h, egui::Key::S);
    let suggested = dir.join("a.ymc");
    assert_eq!(fake.opened(), [DialogRequest::Save { suggested }]);
    assert!(fake.reply(DialogReply::Picked(path.clone())));
    settle(&mut h);
    assert_saved(&h, &path);
    draw_more(&mut h);
    ctrl(&mut h, egui::Key::S);
    assert_saved(&h, &path);
}

/// 同じ図面を 2 つのウィンドウで開いて両方で保存しても、先の保存を黙って消さない。
#[test]
fn a_drawing_saved_in_another_window_is_not_silently_replaced() {
    let dir = TempDir::new("overwrite_two");
    let path = dir.join("間取り.ymc");
    write_drawing(&path, 2);
    let (mut a, _) = edit(&path);
    let (mut b, fake) = edit(&path);
    draw_more(&mut a);
    ctrl(&mut a, egui::Key::S);
    assert_saved(&a, &path);
    let by_a = bytes(&path);

    ctrl(&mut b, egui::Key::S);
    assert!(shows(&b, CHANGED));
    assert!(shows(&b, "変わった時刻: "));
    assert!(shows(&b, "上書きすると、そちらの内容は消えます"));
    assert!(shows(&b, "別の名前で保存すれば、どちらも残ります"));
    press(&mut b, egui::Key::Escape);
    assert_back(&b);
    assert_eq!(bytes(&path), by_a);

    // Enter は別の名前。もうある名前は勧めない。
    write_drawing(&dir.join("間取り-2.ymc"), 1);
    ctrl(&mut b, egui::Key::S);
    press(&mut b, egui::Key::Enter);
    let suggested = dir.join("間取り-3.ymc");
    assert_eq!(fake.opened(), [DialogRequest::Save { suggested }]);
    assert!(fake.reply(DialogReply::Cancelled));
    settle(&mut b);
    assert_back(&b);
    assert_eq!(bytes(&path), by_a);

    ctrl(&mut b, egui::Key::S);
    push(&mut b, "上書きする", 0);
    assert_saved(&b, &path);
    // 自分の保存は、別の所での変更ではない。
    draw_more(&mut b);
    ctrl(&mut b, egui::Key::S);
    assert_saved(&b, &path);

    draw_more(&mut a);
    request_close(&mut a);
    press(&mut a, egui::Key::Enter);
    assert!(shows(&a, CHANGED), "未保存の確認の「保存する」からも聞く");
    assert!(!a.state().quitting);
    push(&mut a, "上書きする", 0);
    assert!(a.state().quitting);
    assert_eq!(shapes(&path), a.state().doc.entities().len());
}

/// 落ちた後に描き直して保存した図面を、次に開いた古い自動保存で黙って上書きしない。
#[test]
fn an_old_autosave_does_not_silently_replace_newer_work() {
    let pc = Pc::new();
    let path = pc.dir.join("現場図.ymc");
    write_drawing(&path, 10);
    pc.crash(100, Some(&path));

    // 「あとで」にして描き直し、保存して終わる。
    let mut h = pc.start(200, Some(&path));
    press(&mut h, egui::Key::Escape);
    for dy in [-60.0, 60.0, 120.0] {
        draw_line(&mut h, dy);
    }
    ctrl(&mut h, egui::Key::S);
    assert_saved(&h, &path);
    assert_eq!(shapes(&path), 13);
    let newer = bytes(&path);
    request_close(&mut h);
    pc.kill(200, h);

    // 次の起動でまた出る、古い自動保存を開いて、保存する。
    let mut h = pc.start(300, None);
    press(&mut h, egui::Key::Enter);
    assert_eq!(h.state().doc.entities().len(), 11, "前提: 古いほうを開いた");
    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, CHANGED));
    assert_eq!(bytes(&path), newer);
    push(&mut h, "上書きする", 0);
    assert_saved(&h, &path);
}

/// 上書きすると消えるもののある DXF の書き方と、窓の題と、消えるものの言い方。
///
/// 最後の 1 つは、何が消えるかを覚えていない版の自動保存から開いたとき（[`reopen`]）。
type Losing = (fn(&Path) -> Vec<u8>, &'static str, &'static str);
const LOSING: [Losing; 3] = [
    (write_dxf_with_unread, LOSES, LOST),
    (write_dxf_with_looks, LOSES_LOOKS, LOST_LOOKS),
    (write_dxf_with_unread, MAY_LOSE, MAYBE_LOST),
];

/// `path` を開いて線を 1 本足した後に落ちて、自動保存から開き直す。`lost` は [`LOSING`] のもの。
fn reopen(pc: &Pc, path: &Path, lost: &str) -> Harness<'static, CadApp> {
    pc.crash(100, Some(path));
    if lost == MAYBE_LOST {
        let info = pc.dir.join("autosave/100-7-1.info");
        let text = std::fs::read_to_string(&info).expect("ある");
        let before = text.lines().count();
        let old: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("source_only"))
            .collect();
        assert_eq!(old.len() + 1, before, "前提: {text}");
        std::fs::write(&info, old.join("\n") + "\n").expect("書ける");
    }
    let mut h = pc.start(200, None);
    press(&mut h, egui::Key::Enter);
    h
}

/// 落ちた後でも、上書きすると消えるものを忘れない。覚えていない版の自動保存なら、あるかもしれないと言う。
#[test]
fn what_the_dxf_would_lose_is_remembered_after_a_crash() {
    for (write, title, asked) in LOSING {
        // 毎回、別のパソコンで試す。前の回のものが残っていると、同じ秒に書かれたときに
        // どちらが最初に並ぶか決まらない。
        let pc = Pc::new();
        let path = pc.dir.join("a.dxf");
        let original = write(&path);
        let mut h = reopen(&pc, &path, asked);
        // 開いたときは、落ちたせいで消えたように読めないように言う。
        let said = asked.replace("消えるもの", "元のファイルにだけあるもの");
        let warnings = lines_of(&h, LineKind::Warning).join("\n");
        assert!(warnings.contains(&said), "開いたとき: {warnings}");
        assert!(warnings.contains("元のファイルから消えます"), "{warnings}");
        // 落ちる前に描いた分が全部戻った、とも読める。
        assert!(!warnings.contains(SHAPES_STAY), "{warnings}");
        let info = lines_of(&h, LineKind::Info).join("\n");
        let how = "まだ保存していません（別の名前で保存: Ctrl+Shift+S）";
        assert!(info.contains(how), "上書きを勧めない: {info}");

        ctrl(&mut h, egui::Key::S);
        assert!(asks(&h, title), "保存するとき: {asked}");
        assert!(asks(&h, asked), "保存するとき: {asked}");
        press(&mut h, egui::Key::Escape);
        assert_back(&h);
        assert_eq!(bytes(&path), original);
    }
}

/// 消えるものが 2 つあっても、窓は 1 枚。別の所で足された図形も消えるので、見た目だけが消えるとも、
/// 消えるかもしれないとも言わない。
#[test]
fn both_reasons_are_asked_about_in_one_window() {
    for (write, _, asked) in LOSING {
        let pc = Pc::new();
        let path = pc.dir.join("a.dxf");
        write(&path);
        let mut h = if asked == MAYBE_LOST {
            reopen(&pc, &path, asked)
        } else {
            edit(&path).0
        };
        change_elsewhere(&path);
        ctrl(&mut h, egui::Key::S);
        assert!(asks(&h, LOSES), "{asked}");
        assert!(asks(&h, asked), "{asked}");
        assert!(shows(&h, CHANGED_TOO), "{asked}");
        assert!(!shows(&h, SHAPES_STAY), "{asked}");
        push(&mut h, "DXF に上書き", 0);
        assert_saved(&h, &path);
    }
}

/// 聞いている間にまた変わったら、もう一度聞く。答えたのは、前に見せたものについてだけ。
#[test]
fn a_change_while_asking_is_asked_about_again() {
    let dir = TempDir::new("overwrite_while");
    let path = dir.join("a.dxf");
    write_dxf_with_unread(&path);
    let (mut h, _) = edit(&path);
    let again = "聞いている間に、ファイルが変わりました";
    ctrl(&mut h, egui::Key::S);
    assert!(!shows(&h, again));
    let changed = change_elsewhere(&path);
    push(&mut h, "DXF に上書き", 0);
    assert!(shows(&h, CHANGED_TOO));
    assert!(shows(&h, again), "押せなかったのではない");
    assert_eq!(bytes(&path), changed);
    push(&mut h, "DXF に上書き", 0);
    assert_saved(&h, &path);
}

/// ほかのファイルを開けなくても、いまの図面の元のファイルに何があるかは忘れない。
#[test]
fn failing_to_open_another_file_does_not_forget_what_would_be_lost() {
    let dir = TempDir::new("overwrite_open_failed");
    let (path, broken) = (dir.join("a.dxf"), dir.join("broken.ymc"));
    let original = write_dxf_with_unread(&path);
    std::fs::write(&broken, "これは図面ではない").expect("書ける");
    let (mut h, _) = edit(&path);
    open(&mut h, &broken);
    push(&mut h, "保存しない", 0);
    let errors = lines_of(&h, LineKind::Error).join("\n");
    assert!(errors.contains("読み込みに失敗しました"), "{errors}");
    assert_back(&h);

    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, LOSES));
    assert!(shows(&h, LOST));
    assert_eq!(bytes(&path), original);
}

/// 上書きに失敗しても、元のファイルに何があるかは忘れない。共有フォルダにつながり直したら、また聞く。
#[test]
fn a_failed_save_does_not_forget_what_would_be_lost() {
    let dir = TempDir::new("overwrite_save_failed");
    let [folder, away] = ["案件", "つながらない"].map(|name| dir.join(name));
    std::fs::create_dir(&folder).expect("作れる");
    let path = folder.join("a.dxf");
    let original = write_dxf_with_unread(&path);
    let (mut h, _) = edit(&path);
    ctrl(&mut h, egui::Key::S);
    std::fs::rename(&folder, &away).expect("動かせる");
    push(&mut h, "DXF に上書き", 0);
    let errors = lines_of(&h, LineKind::Error).join("\n");
    assert!(errors.contains("保存に失敗しました"), "{errors}");
    assert_back(&h);

    std::fs::rename(&away, &folder).expect("戻せる");
    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, LOSES));
    assert!(shows(&h, LOST));
    assert_eq!(bytes(&path), original);
}

/// 名前を付けて保存で選んだ名前。
fn save_as(h: &mut Harness<'_, CadApp>, fake: &FakeDialogs, name: &Path) {
    ctrl_shift(h, egui::Key::S);
    assert!(fake.reply(DialogReply::Picked(name.to_path_buf())));
    settle(h);
}

/// 拡張子を打たなければ .ymc を足す。足した名前のファイルがもうあれば、OS のダイアログはまだ聞いて
/// いないので、ここで聞く。
#[test]
fn a_completed_name_does_not_silently_replace_a_file() {
    let dir = TempDir::new("overwrite_named");
    let (typed, taken) = (dir.join("図面 2"), dir.join("図面 2.ymc"));
    write_drawing(&taken, 5);
    let original = bytes(&taken);
    let (mut h, fake) = app_with_fake_dialogs();
    draw_a_line(&mut h);

    save_as(&mut h, &fake, &typed);
    assert!(shows(&h, "「図面 2.ymc」は、もうあります"));
    assert!(shows(&h, "そのファイルの中身は消えます（最後の変更: "));
    press(&mut h, egui::Key::Escape);
    assert_back(&h);
    assert_eq!(h.state().doc.path(), None);

    save_as(&mut h, &fake, &typed);
    press(&mut h, egui::Key::Enter);
    let suggested = dir.join("図面 2-2.ymc");
    let last = fake.opened().pop();
    assert_eq!(last, Some(DialogRequest::Save { suggested }));
    assert!(fake.reply(DialogReply::Cancelled));
    settle(&mut h);
    assert_back(&h);
    assert_eq!(bytes(&taken), original);

    save_as(&mut h, &fake, &typed);
    push(&mut h, "上書きする", 0);
    assert_saved(&h, &taken);

    // いま開いているファイルになった。選んだ名前のままなら、OS のダイアログが聞いている。
    draw_more(&mut h);
    save_as(&mut h, &fake, &typed);
    assert_saved(&h, &taken);
    let other = dir.join("壁.ymc");
    write_drawing(&other, 3);
    save_as(&mut h, &fake, &other);
    assert_saved(&h, &other);
}

/// 名前に点があっても .ymc を足す。無いと、開くダイアログにも出ず、落としても開けない。
#[test]
fn a_name_with_dots_gets_the_extension_too() {
    let dir = TempDir::new("overwrite_dots");
    let (mut h, fake) = app_with_fake_dialogs();
    for (typed, saved) in [
        ("平面図 2026.12.24", "平面図 2026.12.24.ymc"),
        ("ver1.2", "ver1.2.ymc"),
        ("大文字.YMC", "大文字.YMC"),
    ] {
        draw_more(&mut h);
        save_as(&mut h, &fake, &dir.join(typed));
        let saved = dir.join(saved);
        assert!(!h.state().doc.is_dirty(), "{saved:?}");
        assert_eq!(h.state().doc.path(), Some(saved.as_path()));
        assert!(saved.exists());
    }
}

/// 読まずに何を打っても、上書きにはならない（未保存の確認と同じ約束）。
#[test]
fn no_key_chooses_to_overwrite() {
    let dir = TempDir::new("overwrite_keys");
    let path = dir.join("a.dxf");
    let original = write_dxf_with_unread(&path);
    for tabs in 0..=3 {
        let (mut h, fake) = edit(&path);
        ctrl(&mut h, egui::Key::S);
        for _ in 0..tabs {
            press(&mut h, egui::Key::Tab);
        }
        press(&mut h, egui::Key::Space);
        click(&mut h, egui::pos2(5.0, 5.0));
        type_text(&mut h, "L");
        assert!(shows(&h, LOSES), "Tab {tabs} 回: まだ選んでいない");
        assert_eq!(fake.opened(), []);
        press(&mut h, egui::Key::Enter);
        assert_eq!(fake.opened().len(), 1, "Tab {tabs} 回: .ymc で保存");
        assert_eq!(bytes(&path), original);
        assert_eq!(h.state().session.cmdline.input(), "");
        assert!(!h.state().session.has_active_tool());
    }
}

/// 変換中に保存して聞かれても、閉じた後に続けて打てる。
#[test]
fn typing_goes_on_after_being_asked_while_composing() {
    let dir = TempDir::new("overwrite_ime");
    let path = dir.join("a.dxf");
    write_dxf_with_unread(&path);
    let (mut h, _) = edit(&path);
    super::hover(&mut h, super::P1);
    frame(&mut h, [preedit("にほ")]);
    settle(&mut h);
    assert!(h.state().session.cmdline.is_composing(), "前提: 変換中");
    ctrl(&mut h, egui::Key::S);
    assert!(shows(&h, LOSES));
    press(&mut h, egui::Key::Escape);
    assert_back(&h);
    assert!(!h.state().session.cmdline.is_composing());
    press(&mut h, egui::Key::Escape);
    type_text(&mut h, "L");
    press(&mut h, egui::Key::Enter);
    assert!(h.state().session.has_active_tool(), "LINE が始まる");
}
