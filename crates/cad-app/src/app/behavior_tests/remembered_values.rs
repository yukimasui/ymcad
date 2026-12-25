//! コマンドをまたいで残る値（角丸の半径・FILLET の半径・CHAMFER の距離）に気づけること（Issue #140）。

use cad_core::command::AddEntities;
use cad_core::geom::{Line, Point2};
use cad_core::{Entity, Geometry, LayerId};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::file_dialog::lines_of;
use super::redo_ids::{click_model, drawing, errors, run};
use super::{app, click, hover, settle, CadApp, LineKind, P1, P2};

/// 角丸で描いた後に出る行（灰色）。
fn notes(h: &Harness<'_, CadApp>) -> Vec<String> {
    let mut lines = lines_of(h, LineKind::Info);
    lines.retain(|l| l.starts_with("角丸の半径"));
    lines
}

/// 作図領域の入力欄に、いまのプロンプトとして出ているか。
fn shows(h: &Harness<'_, CadApp>, prompt: &str) -> bool {
    h.query_all_by_label(prompt).next().is_some()
}

/// 半径が残っている間は、描くたびに半径を言う。0 と、断られたときは言わない。
#[test]
fn a_rounded_rectangle_says_the_radius_it_used() {
    let mut h = app();
    hover(&mut h, P1);
    run(&mut h, "REC");
    click(&mut h, P1);
    click(&mut h, P2);
    assert_eq!(drawing(&h).len(), 1);
    assert!(notes(&h).is_empty(), "丸めていない");

    run(&mut h, "REC");
    run(&mut h, "F");
    run(&mut h, "2.50");
    click(&mut h, P1);
    click(&mut h, P2);
    let note = "角丸の半径 2.5 で描きました（RECTANGLE の F で変更、0 で角丸なし）";
    assert_eq!(notes(&h), vec![note]);

    // 次の矩形は F を打たなくても丸くなる。始めたときにも、描いた後にも分かる。
    run(&mut h, "REC");
    assert!(shows(&h, "矩形の 1 つ目の角を指定 [角丸の半径(F)=2.5]:"));
    click(&mut h, P1);
    click(&mut h, P1 + egui::vec2(100.0, 0.0));
    assert_eq!(errors(&h).len(), 1, "前提: 面積 0 で断られた");
    assert_eq!(notes(&h).len(), 1, "断られたら言わない");
    click(&mut h, P2);
    assert_eq!(notes(&h), vec![note, note]);

    // 書いてあるとおり、RECTANGLE の F で 0 にすれば元に戻る。
    run(&mut h, "REC");
    run(&mut h, "F");
    run(&mut h, "0");
    click(&mut h, P1);
    click(&mut h, P2);
    assert_eq!(drawing(&h).len(), 4);
    assert_eq!(notes(&h).len(), 2);
}

/// FILLET の半径と CHAMFER の距離は、始めたときから 2 本目を指すまで見えている。
#[test]
fn corner_commands_show_their_values_from_the_start() {
    let mut h = app();
    hover(&mut h, P1);
    let app = h.state_mut();
    let across = Line::new(Point2::new(100.0, 100.0), Point2::new(200.0, 100.0));
    let up = Line::new(Point2::new(100.0, 100.0), Point2::new(100.0, 200.0));
    let lines = [across, up].map(|l| Entity::new(Geometry::Line(l), LayerId::ZERO));
    app.session.apply_external(
        Box::new(AddEntities::many("TEST", lines.to_vec())),
        &mut app.doc,
    );
    settle(&mut h);
    let on_across = across.midpoint();
    let on_up = up.midpoint();

    run(&mut h, "FILLET");
    assert!(shows(
        &h,
        "1 本目の線をクリック [半径(R)=10/ポリライン全体(P)] <Enter で終了>:"
    ));
    run(&mut h, "R");
    assert!(shows(
        &h,
        "半径を指定（0 で角をつなぐ） <Enter で 10 のまま>:"
    ));
    run(&mut h, "5");
    assert!(shows(
        &h,
        "1 本目の線をクリック [半径(R)=5/ポリライン全体(P)] <Enter で終了>:"
    ));
    click_model(&mut h, on_across);
    assert!(shows(
        &h,
        "2 本目の線をクリック [半径(R)=5] <Shift を押している間は角をつなぐ>:"
    ));
    click_model(&mut h, on_up);
    run(&mut h, "");
    run(&mut h, "FILLET");
    assert!(
        shows(
            &h,
            "1 本目の線をクリック [半径(R)=5/ポリライン全体(P)] <Enter で終了>:"
        ),
        "次の回も"
    );
    run(&mut h, "");

    // CHAMFER は、2 つの距離が同じなら 1 つ、違えば両方。
    run(&mut h, "CHAMFER");
    assert!(shows(
        &h,
        "1 本目の線をクリック [距離(D)=10/ポリライン全体(P)] <Enter で終了>:"
    ));
    run(&mut h, "D");
    assert!(shows(
        &h,
        "1 本目の距離を指定（0 で角をつなぐ） <Enter で 10 のまま>:"
    ));
    run(&mut h, "3");
    assert!(shows(&h, "2 本目の距離を指定 <Enter で 10 のまま>:"));
    run(&mut h, "1.25");
    assert!(shows(
        &h,
        "1 本目の線をクリック [距離(D)=3, 1.25/ポリライン全体(P)] <Enter で終了>:"
    ));
    click_model(&mut h, on_across);
    assert!(shows(
        &h,
        "2 本目の線をクリック [距離(D)=3, 1.25] <Shift を押している間は角をつなぐ>:"
    ));
    run(&mut h, "D");
    assert!(shows(
        &h,
        "1 本目の距離を指定（0 で角をつなぐ） <Enter で 3, 1.25 のまま>:"
    ));
    run(&mut h, "");
    assert!(
        shows(
            &h,
            "2 本目の線をクリック [距離(D)=3, 1.25] <Shift を押している間は角をつなぐ>:"
        ),
        "書いてあるとおり、両方そのまま"
    );
    assert_eq!(errors(&h), Vec::<String>::new());
}
