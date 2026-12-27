//! コマンド候補とエラーの行（入力欄とは別の枠。Issue #93、ADR-0053）の見た目。
//!
//! 画面中央・下端寄り・下端・右端・右下の隅と、候補が出た最初のフレーム、狭い画面を
//! `target/ui-snapshots/sug_*.png` に撮る。見るところ: 文字が枠からはみ出していない、
//! 入力欄の枠・候補（エラー）・ヒント・カーソルの十字が互いに重なっていない。

use egui_kittest::Harness;

use super::{harness, hover, press, shot, type_text, CadApp, CANVAS_CENTER, STEPS};

/// 右下の隅の近く（ステータスバーのすぐ上）。右にも下にも入らない。
const CORNER: egui::Pos2 = egui::pos2(1265.0, 725.0);

/// 不明なコマンドを確定して、カーソル横にエラーを出す。
fn make_error(h: &mut Harness<'_, CadApp>) {
    type_text(h, "QQQ");
    press(h, egui::Key::Enter);
}

/// 中央で `S`（候補 5 行）→ 枠の下。`↓` で選んだ行は濃くなる。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_center() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    type_text(&mut h, "S");
    press(&mut h, egui::Key::ArrowDown);
    press(&mut h, egui::Key::ArrowDown);
    shot(&mut h, "sug_a_center");
}

/// 何も実行していないときの `END`。ENDCOMP は候補に出るが、`⏎` の目印は付かない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_nothing_runs() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    type_text(&mut h, "END");
    shot(&mut h, "sug_nothing_runs");
    press(&mut h, egui::Key::Enter);
    shot(&mut h, "sug_nothing_ran");
}

/// 起動して最初の `S` で、候補が出た最初のフレーム（下端の近く）。落ち着いた後と同じに見える。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_first_frame() {
    let mut h = harness();
    hover(&mut h, egui::pos2(640.0, 715.0));
    h.event(egui::Event::Text("S".to_owned()));
    h.run_steps(2);
    shot(&mut h, "sug_b_bottom_first_frame");
    h.run_steps(STEPS);
    shot(&mut h, "sug_b_bottom_settled");
}

/// 枠はカーソルの下に入るが候補までは入らない高さ。横に余地があれば枠の横、無ければカーソルの上。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_low_band() {
    let mut h = harness();
    hover(&mut h, egui::pos2(200.0, 600.0));
    type_text(&mut h, "S");
    shot(&mut h, "sug_c_band_beside_the_box");
    hover(&mut h, egui::pos2(640.0, 600.0));
    shot(&mut h, "sug_d_band_across_the_cursor");
}

/// 右端と右下の隅。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_edges() {
    let mut h = harness();
    hover(&mut h, egui::pos2(1265.0, 350.0));
    type_text(&mut h, "S");
    shot(&mut h, "sug_e_right_edge");
    hover(&mut h, CORNER);
    shot(&mut h, "sug_f_bottom_right_corner");
}

/// エラーだけ（中央・右下の隅）と、候補とエラーが両方出たとき。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_error() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    make_error(&mut h);
    shot(&mut h, "sug_g_error_center");
    // 打ち始めると前のエラーは消えるので、打ちかけの間に断られたことにする。
    type_text(&mut h, "L");
    let session = h.state_mut().parts_mut().1;
    session.cmdline.error("不明なコマンド: QQQ");
    h.run_steps(2);
    shot(&mut h, "sug_h_error_with_candidates");

    let mut h = harness();
    hover(&mut h, CORNER);
    make_error(&mut h);
    shot(&mut h, "sug_i_error_bottom_right_corner");
}

/// 800×600 で履歴を 10 行に広げた、狭い作図領域。候補は中央からでも下に入らない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_small_window() {
    let mut h = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .wgpu()
        .build_eframe(|cc| {
            let font = crate::jp_font::install(&cc.egui_ctx)
                .map(|f| format!("{} (face {})", f.path.display(), f.index));
            CadApp::new(font)
        });
    h.state_mut().parts_mut().1.cmdline.set_history_rows(10);
    // 1 回で 2 行（打った文字とエラー）。履歴を埋め、カーソル横のエラーが消えるまで待つ。
    for _ in 0..6 {
        make_error(&mut h);
    }
    h.run_steps(20);
    for (cursor, name) in [
        (egui::pos2(400.0, 250.0), "sug_j_small_center"),
        (egui::pos2(785.0, 350.0), "sug_k_small_corner"),
    ] {
        hover(&mut h, cursor);
        type_text(&mut h, "E");
        shot(&mut h, name);
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);
    }
}

/// パネルを開いた 800×600（作図領域の幅は 430px）。長い赤い文・候補・長いプロンプトの右端が、
/// パネルの下に隠れない（Issue #140）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_suggestions_beside_a_panel() {
    let mut h = harness();
    h.set_size(egui::vec2(800.0, 600.0));
    h.run_steps(STEPS);
    let enter = |h: &mut Harness<'_, CadApp>, text: &str| {
        type_text(h, text);
        press(h, egui::Key::Enter);
    };
    enter(&mut h, "COMPONENTS");
    hover(&mut h, egui::pos2(215.0, 280.0));
    let (_, session) = h.state_mut().parts_mut();
    session.cmdline.error(
        "編集を終えられません: コンポーネント「扉」の中に「扉」自身は入れられません\n  \
         編集中に置いた（複写した）「扉」を消すか、U で戻してから ENDCOMP してください",
    );
    h.run_steps(STEPS);
    shot(&mut h, "sug_l_panel_error");
    type_text(&mut h, "S");
    shot(&mut h, "sug_m_panel_error_with_candidates");
    press(&mut h, egui::Key::Escape);
    press(&mut h, egui::Key::Escape);
    for text in ["PL", "0,0", "50,0", "50,50", "A"] {
        enter(&mut h, text);
    }
    hover(&mut h, egui::pos2(230.0, 200.0));
    shot(&mut h, "sug_n_panel_long_prompt");
}
