//! 数字を打って `Enter` を押さずにクリックしたとき、全部のコマンドの全部の段階で、打った値で決まること
//! （Issue #129・#149 の 1）。画面を通した確かめは `app/behavior_tests/typed_then_click.rs`。

use super::hint_tests::{replay, stages};
use super::step_back_tests::state;
use super::*;

/// 何も無い所・図形の上・囲まれた所の中。
const PLACES: [(f64, f64); 3] = [(17.0, 23.0), (2.0, 0.0), (203.0, -104.0)];

/// `Enter` と同じに決まって欄が空になるか、断って何も変えずに文字を残す。クリックした所で決まって、文字が次の
/// 段階に残ることは無い。
///
/// 断ってよいのは、`Enter` でも決まらないときと、図形を指す段階（OFFSET の図形選び）だけ。
#[test]
fn a_click_decides_the_same_as_enter_wherever_a_number_is_typed() {
    let mut wrong = Vec::new();
    let mut decided = std::collections::BTreeSet::new();
    for ((name, prompt), scripts) in stages() {
        for (x, y) in PLACES {
            for number in ["7", "2.5"] {
                let begun = || {
                    let (mut s, doc) = replay(&scripts[0]);
                    let at = Point2::new(x, y);
                    s.set_cursor(Some(at));
                    s.set_toward(Some(at));
                    s.cmdline.clear_input();
                    (s, doc)
                };
                let (mut s, mut doc) = begun();
                // 図形を選ぶ段階・名前や文字を打つ段階では、数字は値にならない。
                if !s.settles_typed() {
                    continue;
                }
                let points_at_shape = s.wants_entity();
                let start = state(&s, &doc);
                s.handle_submission(Submission::Text(number.to_owned()), &mut doc);
                let entered = state(&s, &doc);

                let (mut s, mut doc) = begun();
                s.cmdline.set_input_for_test(number);
                if let Ok(at) = s.constrain(Point2::new(x, y)) {
                    s.handle_click(at, false, 0.5, &mut doc, &mut selection::ScanAll);
                }
                let clicked = state(&s, &doc);
                let left = s.cmdline.input();
                let is_decided = clicked == entered && left.is_empty();
                let is_refused =
                    clicked == start && left == number && (points_at_shape || entered == start);
                if is_decided && entered != start {
                    decided.insert(name);
                }
                if !(is_decided || is_refused) {
                    wrong.push(format!(
                        "{name} {prompt:?} ({x},{y}) {number}: 残り {left:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} 件 {wrong:#?}", wrong.len());
    // 確かめる相手が、段階の数え方のせいで抜けていないこと。
    for name in [
        "LINE", "CIRCLE", "MOVE", "ROTATE", "SCALE", "INSERT", "TEXT", "ZOOM",
    ] {
        assert!(decided.contains(name), "{name}: {decided:?}");
    }
}
