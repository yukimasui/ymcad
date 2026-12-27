//! 文字を打つ・直す画面（Issue #10、ADR-0058）。

use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, STEPS};
use crate::app::CadApp;

fn run(h: &mut Harness<'_, CadApp>, typed: &str) {
    type_text(h, typed);
    press(h, egui::Key::Enter);
}

fn new_line(h: &mut Harness<'_, CadApp>) {
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Enter);
    h.run_steps(STEPS);
}

/// 位置の見本・打っている途中（変換中）・複数行・回転・揃え・折り返しの枠・直しているところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_entry() {
    for width in [1280.0, 800.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 800.0));
        h.run_steps(STEPS);
        let at = egui::pos2(width * 0.3, 330.0);
        hover(&mut h, at);
        run(&mut h, "T");
        shot(&mut h, &format!("text_{width}_a_sample"));
        click(&mut h, at);
        shot(&mut h, &format!("text_{width}_b_empty"));
        type_text(&mut h, "居間・食堂");
        h.event(egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "いち".to_owned(),
            active_range_chars: None,
        }));
        h.run_steps(STEPS);
        shot(&mut h, &format!("text_{width}_c_composing"));
        h.event(egui::Event::Ime(egui::ImeEvent::Commit("①".to_owned())));
        h.run_steps(STEPS);
        new_line(&mut h);
        type_text(&mut h, "天井高 2,400±5  φ13");
        new_line(&mut h);
        type_text(&mut h, "12.5㎡");
        shot(&mut h, &format!("text_{width}_d_lines"));
        press(&mut h, egui::Key::Enter);

        for option in ["R", "30", "H", "15", "J", "MC"] {
            run(&mut h, option);
        }
        let at = egui::pos2(width * 0.6, 420.0);
        hover(&mut h, at);
        shot(&mut h, &format!("text_{width}_e_rotated_sample"));
        click(&mut h, at);
        type_text(&mut h, "斜めの通路");
        new_line(&mut h);
        type_text(&mut h, "UP");
        shot(&mut h, &format!("text_{width}_f_rotated"));
        press(&mut h, egui::Key::Enter);

        for option in ["R", "0", "H", "8", "W"] {
            run(&mut h, option);
        }
        let from = egui::pos2(width * 0.55, 470.0);
        click(&mut h, from);
        hover(&mut h, from + egui::vec2(170.0, 60.0));
        shot(&mut h, &format!("text_{width}_g_box"));
        click(&mut h, from + egui::vec2(170.0, 60.0));
        type_text(&mut h, "この部屋の仕上げは、仕上表のとおりとする。");
        shot(&mut h, &format!("text_{width}_h_wrapped"));
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Enter);
        shot(&mut h, &format!("text_{width}_i_done"));
    }
}

/// 続けて置いているときに、コマンドの名前と同じ字を打ったところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_like_a_command() {
    let mut h = harness();
    let at = egui::pos2(400.0, 330.0);
    hover(&mut h, at);
    run(&mut h, "T");
    click(&mut h, at);
    run(&mut h, "居間");
    let next = egui::pos2(500.0, 400.0);
    hover(&mut h, next);
    type_text(&mut h, "REC");
    shot(&mut h, "text_command_a_before_the_place");
    press(&mut h, egui::Key::Enter);
    click(&mut h, next);
    shot(&mut h, "text_command_b_in_the_field");
}

/// プロパティパネルの文字の項目。1 つ・中身を打っている途中・そろっていない 2 つ・コマンドの実行中。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_properties() {
    for width in [1280.0, 800.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 800.0));
        h.run_steps(STEPS);
        for (y, height, content) in [(330.0, "8", "居間・食堂"), (420.0, "12", "UP")] {
            let at = egui::pos2(width * 0.2, y);
            hover(&mut h, at);
            for typed in ["T", "H", height] {
                run(&mut h, typed);
            }
            click(&mut h, at);
            type_text(&mut h, content);
            press(&mut h, egui::Key::Enter);
            press(&mut h, egui::Key::Enter);
        }
        run(&mut h, "PR");
        run(&mut h, "SELECTALL");
        shot(&mut h, &format!("text_{width}_p_mixed"));
        press(&mut h, egui::Key::Escape);
        let (doc, session) = h.state_mut().parts_mut();
        let last = doc.entities().ids().last().expect("文字");
        session.selection.insert(last);
        h.run_steps(STEPS);
        let field = h.get_by_role(egui::accesskit::Role::MultilineTextInput);
        let at = field.rect().center();
        click(&mut h, at);
        type_text(&mut h, "と");
        new_line(&mut h);
        type_text(&mut h, "吹抜け");
        shot(&mut h, &format!("text_{width}_q_editing"));
        press(&mut h, egui::Key::Escape);
        run(&mut h, "L");
        shot(&mut h, &format!("text_{width}_r_busy"));
    }
}

/// 欄の下の注意（読めない高さ・空にした中身）と、上下に入らない文字の横に出す欄・先に打った文字の見本。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_text_notices() {
    for width in [1280.0, 800.0] {
        let mut h = harness();
        h.set_size(egui::vec2(width, 800.0));
        h.run_steps(STEPS);
        let at = egui::pos2(width * 0.3, 200.0);
        hover(&mut h, at);
        for typed in ["T", "H", "0.2"] {
            run(&mut h, typed);
        }
        click(&mut h, at);
        type_text(&mut h, "居間");
        shot(&mut h, &format!("text_{width}_s_too_small"));
        press(&mut h, egui::Key::Escape);
        for typed in ["H", "12", "台所"] {
            run(&mut h, typed);
        }
        shot(&mut h, &format!("text_{width}_t_typed_ahead"));
        click(&mut h, at);
        for _ in 0..10 {
            new_line(&mut h);
            type_text(&mut h, "階段");
        }
        shot(&mut h, &format!("text_{width}_u_beside"));
        press(&mut h, egui::Key::Enter);
        press(&mut h, egui::Key::Enter);
        run(&mut h, "SELECTALL");
        run(&mut h, "ED");
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(STEPS);
        press(&mut h, egui::Key::Backspace);
        shot(&mut h, &format!("text_{width}_v_blank_edit"));
    }
}
