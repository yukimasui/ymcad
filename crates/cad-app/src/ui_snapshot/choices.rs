//! 画面下の、押せる選択肢（Issue #159、ADR-0091）の見た目。ボタンに見えるか、乗せたときに変わるか、
//! 狭い画面でも全部が読めるか。

use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::{click, harness, hover, press, shot, type_text, CadApp, STEPS};

fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

fn resize(h: &mut Harness<'_, CadApp>, width: f32) {
    h.set_size(egui::vec2(width, 600.0));
    h.run_steps(STEPS);
}

/// 3 本目を引いている所。`閉じる(C)` に乗せると明るくなり、同じことができるキーが出る。
fn drawing_lines(h: &mut Harness<'_, CadApp>) {
    enter(h, "LINE");
    for at in [(200.0, 200.0), (420.0, 200.0), (420.0, 320.0)] {
        click(h, at.into());
    }
    hover(h, egui::pos2(300.0, 330.0));
}

#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_choices_in_the_prompt() {
    for width in [800.0, 1280.0, 1920.0] {
        let mut h = harness();
        resize(&mut h, width);
        drawing_lines(&mut h);
        shot(&mut h, &format!("choices_line_{width}"));
        let close = h.get_by_role_and_label(egui::accesskit::Role::Button, "閉じる(C)");
        let at = close.rect().center();
        hover(&mut h, at);
        h.run_steps(40);
        shot(&mut h, &format!("choices_line_hovered_{width}"));
    }
}

/// 選択肢の多い段階。狭いと、指示の文が先に縮む。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_choices_when_there_are_many() {
    let stages: [(&str, &[&str]); 5] = [
        ("dim", &["D", "0,0", "90,0"]),
        ("circle", &["C"]),
        ("text", &["T"]),
        ("justify", &["T", "J"]),
        ("offset", &["O"]),
    ];
    for (dynamic, width) in [(true, 800.0), (false, 800.0), (true, 1280.0)] {
        for (name, commands) in stages {
            let mut h = harness();
            resize(&mut h, width);
            hover(&mut h, egui::pos2(300.0, 300.0));
            for text in commands {
                enter(&mut h, text);
            }
            if !dynamic {
                press(&mut h, egui::Key::F12);
                type_text(&mut h, "5");
            }
            let input = if dynamic { "" } else { "_static" };
            shot(&mut h, &format!("choices_{name}_{width}{input}"));
        }
    }
}

/// `Shift`+右クリック。カーソルのすぐ上に選択肢、右下に次の 1 点の決め方。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_choices_beside_the_cursor() {
    let mut h = harness();
    drawing_lines(&mut h);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    right_click(&mut h, egui::pos2(300.0, 330.0));
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    hover(&mut h, egui::pos2(330.0, 290.0));
    shot(&mut h, "choices_menu");
}
