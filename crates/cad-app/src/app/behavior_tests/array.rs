//! 直交（F8）が入っていても、並べる個数はカーソルの所で決まる（Issue #129、ADR-0088）。

use cad_core::geom::Point2;
use egui_kittest::Harness;

use super::redo_ids::{click_model, run};
use super::{app, hover, press, CadApp, P1};

/// 1 本の線を選んで `words` を打ち、直交を入れて `at` をクリックした後の、図形の数。
fn placed(words: &[&str], at: Point2) -> usize {
    let mut h: Harness<'_, CadApp> = app();
    hover(&mut h, P1);
    for word in ["L", "0,0", "5,0", "", "SELECTALL"] {
        run(&mut h, word);
    }
    for word in words {
        run(&mut h, word);
    }
    press(&mut h, egui::Key::F8);
    click_model(&mut h, at);
    h.state().doc.entities().len()
}

/// 斜めの並びの線に下ろした所で数える。水平・垂直に寄せた点では数えない。
#[test]
fn a_slanted_row_of_copies_ignores_ortho() {
    let at = Point2::new(160.0, 165.0);
    assert_eq!(placed(&["CO", "0,0", "A", "@40,40"], at), 5);
    // 160 までを等分して、次の 1 個が 40 の所。
    let near = Point2::new(38.0, 43.0);
    assert_eq!(placed(&["CO", "0,0", "A", "F", "@160,160"], near), 5);
}

#[test]
fn a_grid_ignores_ortho() {
    let at = Point2::new(160.0, 125.0);
    assert_eq!(placed(&["AR", "0,0", "@40,40"], at), 5 * 4);
}
