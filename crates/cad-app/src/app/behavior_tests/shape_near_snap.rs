//! スナップが効いている所で図形を指したとき、指した図形が選ばれるか（Issue #129、ADR-0087）。
//!
//! 角や T 字では、吸い付いた点に集まる線がどれも同じ近さになる。吸い付いた点で選ぶと、描いた順で決まる。

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Line, Point2};
use cad_core::snap::{SnapKind, SnapModes};
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::{app, click, hover, press, settle, type_text, CadApp, P1};

fn line(a: (f64, f64), b: (f64, f64)) -> Geometry {
    Geometry::Line(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1)))
}

/// 壁の真ん中に、仕切りが下から当たる。
fn wall() -> Geometry {
    line((100.0, 180.0), (200.0, 180.0))
}

fn partition() -> Geometry {
    line((150.0, 180.0), (150.0, 100.0))
}

fn drawing(geoms: &[Geometry]) -> (Harness<'static, CadApp>, Vec<EntityId>) {
    let mut h = app();
    hover(&mut h, P1);
    let entities = geoms.iter().map(|g| Entity::new(g.clone(), LayerId::ZERO));
    let app = h.state_mut();
    let add = AddEntities::many("LINE", entities.collect());
    app.session.apply_external(Box::new(add), &mut app.doc);
    settle(&mut h);
    let ids = h.state().doc.entities().ids().collect();
    (h, ids)
}

fn run(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// 図面の点から、画面で `(dx, dy)` ずれた所。
fn near(h: &Harness<'_, CadApp>, x: f64, y: f64, (dx, dy): (f32, f32)) -> egui::Pos2 {
    h.state().viewport.model_to_screen(Point2::new(x, y)) + egui::vec2(dx, dy)
}

/// 指す所。T 字からの画面でのずれと、選ばれるはずなのは壁か。
const NEAR_THE_JOINT: [((f32, f32), bool); 6] = [
    ((4.0, 0.0), true),
    ((8.0, 0.0), true),
    ((-8.0, 1.0), true),
    ((0.0, 4.0), false),
    ((0.0, 8.0), false),
    ((1.0, 9.0), false),
];

/// 指した線が光り、切れる。切り始めは、吸い付いた T 字の点。描いた順では変わらない。
#[test]
fn break_cuts_the_line_that_was_pointed_at() {
    for wall_first in [true, false] {
        for (offset, is_wall) in NEAR_THE_JOINT {
            let mut geoms = [wall(), partition()];
            if !wall_first {
                geoms.reverse();
            }
            let (mut h, ids) = drawing(&geoms);
            let wanted = ids[usize::from(is_wall != wall_first)];
            let what = format!("壁が先: {wall_first}、ずれ: {offset:?}");
            run(&mut h, "BR");
            let at = near(&h, 150.0, 180.0, offset);
            hover(&mut h, at);
            assert!(h.state().snapped.is_some(), "前提: 吸い付いている。{what}");
            assert_eq!(h.state().hover.highlighted(), [wanted], "{what}");
            click(&mut h, at);
            let held = h.state().session.held_parts(&h.state().doc);
            assert_eq!(held, [[partition(), wall()][usize::from(is_wall)].clone()]);

            // 2 点目は、線から離れた所でもよい。
            let to = near(&h, 185.0, 130.0, (0.0, 0.0));
            hover(&mut h, to);
            run(&mut h, "30");
            let doc = &h.state().doc;
            let left: Vec<&Geometry> = doc.entities().iter().map(|(_, e)| &e.geom).collect();
            if is_wall {
                assert!(left.contains(&&partition()), "{what}: {left:?}");
                assert!(
                    left.contains(&&line((100.0, 180.0), (150.0, 180.0))),
                    "{what}: {left:?}"
                );
                assert!(
                    left.contains(&&line((180.0, 180.0), (200.0, 180.0))),
                    "{what}: {left:?}"
                );
            } else {
                assert!(left.contains(&&wall()), "{what}: {left:?}");
                assert!(
                    left.contains(&&line((150.0, 150.0), (150.0, 100.0))),
                    "{what}: {left:?}"
                );
            }
        }
    }
}

/// `DIM` も同じ。壁の中点に吸い付いていても、仕切りを指せば仕切りを測る。
#[test]
fn dim_measures_the_line_that_was_pointed_at() {
    for wall_first in [true, false] {
        for (offset, is_wall) in NEAR_THE_JOINT {
            let mut geoms = [wall(), partition()];
            if !wall_first {
                geoms.reverse();
            }
            let (mut h, ids) = drawing(&geoms);
            // 仕切りの端に吸い付くと、線ではなく点を測り始める。
            let only_midpoint = SnapModes::only(SnapKind::Midpoint);
            h.state_mut().snap.set_modes(only_midpoint);
            run(&mut h, "DIM");
            let at = near(&h, 150.0, 180.0, offset);
            hover(&mut h, at);
            assert!(h.state().snapped.is_some(), "前提: 吸い付いている");
            let wanted = ids[usize::from(is_wall != wall_first)];
            let shown = h.state().hover.highlighted();
            assert_eq!(shown, [wanted], "壁が先: {wall_first}、ずれ: {offset:?}");
        }
    }
}

/// 掴む距離より遠くても、吸い付いているあいだは、その点を通る図形を指せる。
#[test]
fn a_snapped_shape_is_reached_from_afar() {
    let (mut h, ids) = drawing(&[wall()]);
    run(&mut h, "BR");
    let at = near(&h, 200.0, 180.0, (9.0, 0.0));
    hover(&mut h, at);
    assert!(h.state().snapped.is_some(), "前提: 吸い付いている");
    assert_eq!(h.state().hover.highlighted(), ids);
}

/// 決めても切れないあいだは、理由がカーソルのそばに出る。指した直後は言わない。
#[test]
fn the_reason_it_cannot_be_cut_is_shown() {
    let (mut h, _) = drawing(&[wall()]);
    run(&mut h, "BR");
    let at = near(&h, 150.0, 180.0, (0.0, 0.0));
    hover(&mut h, at);
    click(&mut h, at);
    let readout = |h: &Harness<'_, CadApp>| {
        let app = h.state();
        app.session.readout(app.cursor_model, &app.doc)
    };
    assert_eq!(readout(&h), None);
    let right = near(&h, 190.0, 160.0, (0.0, 0.0));
    hover(&mut h, right);
    assert_eq!(readout(&h), None, "切れる");
    type_text(&mut h, "70");
    let why = readout(&h).expect("端までの 50 を超える");
    assert!(why.contains("端までの長さ"), "{why}");
}

/// 吸い付いた点が掴む線から外れていても、切るのはそこから下ろした足。カーソルの真下にはしない。
#[test]
fn a_snapped_point_off_the_line_is_dropped_onto_it() {
    let stub = line((150.0, 177.0), (150.0, 100.0));
    let (mut h, _) = drawing(&[wall(), stub]);
    let only_ends = SnapModes::only(SnapKind::Endpoint);
    h.state_mut().snap.set_modes(only_ends);
    run(&mut h, "BR");
    let at = near(&h, 150.0, 180.0, (6.0, 0.0));
    hover(&mut h, at);
    let snapped = h.state().snapped.expect("前提: 隣の線の端に吸い付いている");
    assert!(snapped.point.eq_tol(Point2::new(150.0, 177.0)));
    click(&mut h, at);
    run(&mut h, "S");
    let doc = &h.state().doc;
    let left: Vec<&Geometry> = doc.entities().iter().map(|(_, e)| &e.geom).collect();
    assert!(
        left.contains(&&line((100.0, 180.0), (150.0, 180.0))),
        "{left:?}"
    );
}

/// 円の中心に吸い付いた点は、その円を切るのには使わない。印も出さない。ほかの線には使う。
#[test]
fn the_center_of_a_circle_does_not_cut_it() {
    let circle = Geometry::Circle(Circle::new(Point2::new(150.0, 150.0), 3.0));
    for (geom, is_used) in [
        (circle.clone(), false),
        (line((100.0, 150.0), (200.0, 150.0)), true),
    ] {
        // 線のほうも、円は先に描いて、中心に吸い付かせる。
        let shapes = if is_used {
            vec![circle.clone(), geom]
        } else {
            vec![geom]
        };
        let (mut h, ids) = drawing(&shapes);
        h.state_mut()
            .snap
            .set_modes(SnapModes::only(SnapKind::Center));
        run(&mut h, "BR");
        let offset = if is_used { (9.0, 0.0) } else { (4.0, 0.0) };
        let at = near(&h, 150.0, 150.0, offset);
        hover(&mut h, at);
        let kind = h.state().snapped.map(|s| s.kind);
        assert_eq!(kind, Some(SnapKind::Center), "前提");
        assert_eq!(
            h.state().hover.highlighted(),
            [*ids.last().expect("ある")],
            "前提"
        );
        let app = h.state();
        assert_eq!(app.session.uses_snapped(&app.doc), is_used);
    }
}

/// 切った後の形は、カーソルが動くたびに 1 回だけ求める。止まっていれば求めない。
#[test]
fn the_cut_is_worked_out_once_per_move() {
    let (mut h, _) = drawing(&[wall()]);
    run(&mut h, "BR");
    let at = near(&h, 120.0, 180.0, (0.0, 0.0));
    hover(&mut h, at);
    click(&mut h, at);
    for x in [160.0, 170.0, 185.0] {
        let before = h.state().session.break_runs();
        let to = near(&h, x, 150.0, (0.0, 0.0));
        hover(&mut h, to);
        settle(&mut h);
        assert_eq!(h.state().session.break_runs(), before + 1);
    }
}

/// グリッドに合わせた点が線に載っていても、線が光っていない所のクリックでは始めない。座標を打てば始まる。
#[test]
fn an_unlit_line_is_not_cut_through_the_grid() {
    let (mut h, _) = drawing(&[wall()]);
    let app = h.state_mut();
    app.grid.snaps = true;
    app.snap.set_modes(SnapModes::none());
    run(&mut h, "BR");
    let at = near(&h, 160.0, 180.0, (0.0, 7.5));
    hover(&mut h, at);
    assert!(
        h.state().hover.highlighted().is_empty(),
        "前提: 光っていない"
    );
    let on_grid = h.state().cursor_model.expect("作図領域の中");
    assert!(
        on_grid.eq_tol(Point2::new(160.0, 180.0)),
        "前提: {on_grid:?}"
    );
    click(&mut h, at);
    let held = |h: &Harness<'_, CadApp>| h.state().session.held_parts(&h.state().doc).len();
    assert_eq!(held(&h), 0);
    assert_eq!(super::redo_ids::errors(&h).len(), 1);
    run(&mut h, "160,180");
    assert_ne!(held(&h), 0);
}

/// 接する相手を指す段階も、指した線を選ぶ。
#[test]
fn a_tangent_circle_touches_the_line_that_was_pointed_at() {
    for wall_first in [true, false] {
        for (offset, is_wall) in NEAR_THE_JOINT {
            let mut geoms = [wall(), partition()];
            if !wall_first {
                geoms.reverse();
            }
            let (mut h, ids) = drawing(&geoms);
            run(&mut h, "C");
            run(&mut h, "TTR");
            let at = near(&h, 150.0, 180.0, offset);
            hover(&mut h, at);
            let wanted = ids[usize::from(is_wall != wall_first)];
            assert_eq!(
                h.state().hover.highlighted(),
                [wanted],
                "{wall_first} {offset:?}"
            );
        }
    }
}

/// `INT` で交点に絞っても、切るのは指した線。絞り込みは 1 点目で終わる。
#[test]
fn a_crossing_asked_for_by_name_cuts_the_pointed_line() {
    let across = line((150.0, 210.0), (150.0, 100.0));
    for (offset, is_wall) in NEAR_THE_JOINT {
        let (mut h, ids) = drawing(&[wall(), across.clone()]);
        run(&mut h, "BR");
        run(&mut h, "INT");
        let at = near(&h, 150.0, 180.0, offset);
        hover(&mut h, at);
        let kind = h.state().snapped.map(|s| s.kind);
        assert_eq!(kind, Some(SnapKind::Intersection), "前提");
        let wanted = ids[usize::from(!is_wall)];
        assert_eq!(h.state().hover.highlighted(), [wanted], "{offset:?}");
        click(&mut h, at);
        assert!(h.state().session.snap_once().is_none(), "1 点で終わる");
        run(&mut h, "S");
        let doc = &h.state().doc;
        let left: Vec<&Geometry> = doc.entities().iter().map(|(_, e)| &e.geom).collect();
        let half = if is_wall {
            line((100.0, 180.0), (150.0, 180.0))
        } else {
            line((150.0, 210.0), (150.0, 180.0))
        };
        assert!(left.contains(&&half), "{offset:?}: {left:?}");
    }
}
