//! 名前を打つ段階の日本語入力（Issue #105）。

use super::file_dialog::lines_of;
use super::redo_ids::run;
use super::*;
use crate::cmdline::Submission;

/// IME で確定した「コンポーネント1」が長音のまま届き、INSERT が配置へ進む。
#[test]
fn insert_accepts_a_default_component_name_typed_through_the_ime() {
    for on in [false, true] {
        let mut h = app_with_dynamic(on);
        hover(&mut h, P1);
        {
            let app = h.state_mut();
            let mut feed = |text: &str| {
                let submission = if text.is_empty() {
                    Submission::Empty
                } else {
                    Submission::Text(text.to_owned())
                };
                app.session.handle_submission(submission, &mut app.doc);
            };
            for text in ["L", "0,0", "10,0", ""] {
                feed(text);
            }
            // 選択して、既定名（コンポーネント1）でコンポーネントにする。
            for text in ["SELECTALL", "B", "0,0", "", "I"] {
                feed(text);
            }
        }
        settle(&mut h);
        assert_eq!(h.state().doc.definitions().len(), 1, "前提");

        frame(&mut h, [preedit("こんぽーねんと1")]);
        frame(
            &mut h,
            [egui::Event::Ime(egui::ImeEvent::Commit(
                "コンポーネント1".to_owned(),
            ))],
        );
        settle(&mut h);
        press(&mut h, egui::Key::Enter);

        assert_eq!(
            h.state().session.prompt(),
            "挿入位置を指定:",
            "動的入力 {on}"
        );
    }
}

/// COMPONENT は、できても見た目が変わらない。作ったものの名前と図形の数を履歴に残す。
#[test]
fn component_says_what_it_made() {
    let mut h = app();
    hover(&mut h, P1);
    for text in ["L", "0,0", "10,0", "10,5", ""] {
        run(&mut h, text);
    }
    for (name, done) in [
        ("扉", "「扉」を作りました（図形 2 個）"),
        ("", "「コンポーネント1」を作りました（図形 1 個）"),
    ] {
        for text in ["SELECTALL", "COMPONENT", "0,0", name] {
            run(&mut h, text);
        }
        let told = lines_of(&h, LineKind::Info);
        assert_eq!(told.last().map(String::as_str), Some(done));
    }

    // 断られたときは言わない。
    let before = lines_of(&h, LineKind::Info).len();
    for text in ["COMPONENT", "0,0", "扉"] {
        run(&mut h, text);
    }
    assert_eq!(lines_of(&h, LineKind::Info).len(), before);
}
