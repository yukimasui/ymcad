//! ポリラインの円弧の区間（ふくらみ。Issue #120）の見た目。
//!
//! 直線と弧のつなぎ目に段差や隙間が無いこと、弧が角ばらないこと、グリップが弧の上に出ることを見る。

use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::{Point2, PolyVertex, Polyline, Vec2};
use cad_core::layer::LineType;
use cad_core::{Entity, EntityId, Geometry, LayerId};
use egui_kittest::Harness;

use super::{click, harness, hover, press, shot, type_text, CadApp, CANVAS_CENTER, STEPS};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// `(x, y, ふくらみ)` の列から作るポリライン。
fn polyline(vertices: &[(f64, f64, f64)], closed: bool) -> Geometry {
    let vertices = vertices
        .iter()
        .map(|&(x, y, bulge)| PolyVertex::new(p(x, y), bulge))
        .collect();
    Geometry::Polyline(Polyline::with_bulges(vertices, closed))
}

/// 角丸の四角形（(40, 170)-(160, 250)、角の半径 20）。
fn rounded() -> Geometry {
    let q = (std::f64::consts::PI / 8.0).tan();
    polyline(
        &[
            (60.0, 170.0, 0.0),
            (140.0, 170.0, q),
            (160.0, 190.0, 0.0),
            (160.0, 230.0, q),
            (140.0, 250.0, 0.0),
            (60.0, 250.0, q),
            (40.0, 230.0, 0.0),
            (40.0, 190.0, q),
        ],
        true,
    )
}

fn add(h: &mut Harness<'_, CadApp>, geoms: Vec<Geometry>) -> Vec<EntityId> {
    let (doc, session) = h.state_mut().parts_mut();
    let entities = geoms
        .into_iter()
        .map(|g| Entity::new(g, LayerId::ZERO))
        .collect();
    session.apply_external(Box::new(AddEntities::many("TEST", entities)), doc);
    let ids = doc.entities().ids().collect();
    h.run_steps(STEPS);
    ids
}

/// モデル座標の点の画面座標。履歴で作図領域が縮むので、使う直前に取る。
fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport().model_to_screen(at)
}

/// 何も無い所へカーソルを退けて撮る。
fn shot_aside(h: &mut Harness<'_, CadApp>, name: &str) {
    let aside = screen(h, p(230.0, 270.0));
    hover(h, aside);
    shot(h, name);
}

/// 角丸の四角形・長円・半円 2 つの円・優弧や時計回りの混ざった開いた線・ほぼ直線の弧。
/// 実線で撮ってから、線種を破線に変えて撮る（模様は区間のつなぎ目をまたいで続く）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_shapes() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let slot = [
        (200.0, 180.0, 0.0),
        (290.0, 180.0, 1.0),
        (290.0, 220.0, 0.0),
        (200.0, 220.0, 1.0),
    ];
    let circle = [(330.0, 210.0, 1.0), (410.0, 210.0, 1.0)];
    // 下へ、優弧（時計回り）、浅い弧（反時計回り）、直線、時計回りの弧、直線。
    let mixed = [
        (30.0, 60.0, 0.0),
        (80.0, 60.0, -2.5),
        (100.0, 60.0, 0.5),
        (160.0, 110.0, 0.0),
        (200.0, 60.0, -0.4),
        (260.0, 60.0, 0.0),
        (260.0, 110.0, 0.0),
    ];
    let nearly_flat = [(300.0, 60.0, 0.02), (420.0, 60.0, 0.0), (420.0, 120.0, 0.0)];
    add(
        &mut h,
        vec![
            rounded(),
            polyline(&slot, true),
            polyline(&circle, true),
            polyline(&mixed, false),
            polyline(&nearly_flat, false),
        ],
    );
    shot_aside(&mut h, "polyline_arcs_a_shapes");
    let (doc, session) = h.state_mut().parts_mut();
    let command = SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed);
    session.apply_external(Box::new(command), doc);
    h.run_steps(STEPS);
    shot_aside(&mut h, "polyline_arcs_b_dashed");
}

/// 選ぶとグリップが頂点・直線の辺の中点・弧の中点に出る。弧の中点に乗せると「ふくらみを変える」、
/// 掴んで動かすと、両端はそのままで行き先を通る弧が琥珀色で出る。パネルには円弧の区間の数と面積。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_grips() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    // 上の辺だけが外へふくらむ形。
    let door = polyline(
        &[
            (120.0, 60.0, 0.0),
            (280.0, 60.0, 0.0),
            (280.0, 150.0, 0.5),
            (120.0, 150.0, 0.0),
        ],
        true,
    );
    let ids = add(&mut h, vec![door]);
    h.state_mut().parts_mut().1.selection.insert(ids[0]);
    h.run_steps(STEPS);
    let top = p(200.0, 190.0);
    let at = screen(&h, top) + egui::vec2(2.0, 1.0);
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_c_hover_bulge_grip");
    let at = screen(&h, top);
    click(&mut h, at);
    let to = screen(&h, p(225.0, 215.0));
    hover(&mut h, to);
    shot(&mut h, "polyline_arcs_d_moving_bulge_grip");
}

/// 上の辺の弧のつまみを内側へ引いて、左右の辺とほぼ平行に折り返す鋭い角を作る。選択中も
/// ホバーでも、角の先から線が伸び出さない。続けて、10 度の扇形・同じ側へふくらんだ半円 3 つ・
/// 三日月・薄いレンズ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_sharp_corners() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let door = polyline(
        &[
            (120.0, 60.0, 0.0),
            (280.0, 60.0, 0.0),
            (280.0, 150.0, 0.5),
            (120.0, 150.0, 0.0),
        ],
        true,
    );
    let ids = add(&mut h, vec![door]);
    h.state_mut().parts_mut().1.selection.insert(ids[0]);
    h.run_steps(STEPS);
    for to in [p(200.0, 190.0), p(200.0, 72.0)] {
        let at = screen(&h, to);
        click(&mut h, at);
    }
    shot_aside(&mut h, "polyline_arcs_u_dented_selected");
    press(&mut h, egui::Key::Escape);
    let edge = screen(&h, p(160.0, 60.0));
    hover(&mut h, edge);
    shot(&mut h, "polyline_arcs_v_dented_hover");

    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let half = 5.0_f64.to_radians();
    let (x, y) = (160.0 * half.cos(), 160.0 * half.sin());
    let sector = [
        (20.0, 230.0, 0.0),
        (20.0 + x, 230.0 - y, (half / 2.0).tan()),
        (20.0 + x, 230.0 + y, 0.0),
    ];
    let three_halves = [(30.0, 60.0, -1.0), (190.0, 60.0, 1.0), (120.0, 60.0, 1.0)];
    let crescent = [(240.0, 260.0, 1.0), (360.0, 260.0, -0.9)];
    let lens = [(230.0, 100.0, 0.08), (400.0, 100.0, 0.08)];
    add(
        &mut h,
        [&sector[..], &three_halves, &crescent, &lens]
            .map(|v| polyline(v, true))
            .into(),
    );
    shot_aside(&mut h, "polyline_arcs_w_sharp_shapes");
    let top = screen(&h, p(110.0, 140.0));
    hover(&mut h, top);
    shot(&mut h, "polyline_arcs_x_sharp_hover");
}

/// 来た道をちょうど折り返す線を、向きを 10 度ずつ変えて並べたもの（45 度も入る）。左から、開いた形、
/// 閉じた形、弧の上を戻る形。先端がどれも同じ太さのまま、同じ半径にそろう。45 度の 1 本に
/// 乗せたところ、全部選んだところ（100 個を超えるので、グリップは出ない）、破線にしたところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_folds() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    // 中心から `u` だけ外、`v` だけ横の頂点の列を、向き `degrees` に置く。
    let spoke = |center: Point2, degrees: f64, vertices: &[(f64, f64, f64)], closed: bool| {
        let along = Vec2::from_angle(degrees.to_radians());
        let place = |&(u, v, bulge): &(f64, f64, f64)| {
            let at = center + along * u + along.perp() * v;
            (at.x, at.y, bulge)
        };
        let vertices: Vec<_> = vertices.iter().map(place).collect();
        polyline(&vertices, closed)
    };
    let hook = [
        (30.0, 0.0, 0.0),
        (70.0, 0.0, 0.0),
        (50.0, 0.0, 1.0),
        (50.0, 4.0, 0.0),
    ];
    let arc = [(30.0, 0.0, 0.25), (70.0, 0.0, -0.25), (30.0, 0.0, 0.0)];
    let mut shapes = Vec::new();
    for i in 0..36 {
        let degrees = 5.0 + 10.0 * f64::from(i);
        shapes.push(spoke(p(50.0, 160.0), degrees, &hook, false));
        shapes.push(spoke(p(210.0, 160.0), degrees, &hook, true));
        shapes.push(spoke(p(370.0, 160.0), degrees, &arc, false));
    }
    let ids = add(&mut h, shapes);
    let on_45 = p(50.0, 160.0) + Vec2::from_angle(45.0_f64.to_radians()) * 40.0;
    let at = screen(&h, on_45);
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_z1_folds_and_hover");
    for id in ids {
        h.state_mut().parts_mut().1.selection.insert(id);
    }
    h.run_steps(STEPS);
    shot_aside(&mut h, "polyline_arcs_z2_folds_selected");
    press(&mut h, egui::Key::Escape);
    let (doc, session) = h.state_mut().parts_mut();
    let command = SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed);
    session.apply_external(Box::new(command), doc);
    h.run_steps(STEPS);
    shot_aside(&mut h, "polyline_arcs_z3_folds_dashed");
}

/// 画面を 15 段往復する隠れ線。端の無い上の段まで、隠れ線の模様が続く。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_long_dashes() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    let mut vertices = Vec::new();
    for row in 0..15 {
        let y = 10.0 + 20.0 * f64::from(row);
        let (from, to, turn) = if row % 2 == 0 {
            (-80.0, 500.0, 1.0)
        } else {
            (500.0, -80.0, -1.0)
        };
        vertices.extend([(from, y, 0.0), (to, y, turn)]);
    }
    add(&mut h, vec![polyline(&vertices, false)]);
    let (doc, session) = h.state_mut().parts_mut();
    let command = SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Hidden);
    session.apply_external(Box::new(command), doc);
    h.run_steps(STEPS);
    shot_aside(&mut h, "polyline_arcs_y_long_hidden_line");
}

/// TRIM: 角の弧をまたぐ線分に乗せると、弧の上の交点から先が赤い破線になる（弧に合わせて切れる）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_trim() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    // 右上の角（弧の中心 (140, 230)）を斜めに抜ける線分。
    add(
        &mut h,
        vec![
            rounded(),
            Geometry::Line(cad_core::geom::Line::new(p(100.0, 190.0), p(190.0, 280.0))),
        ],
    );
    type_text(&mut h, "TR");
    press(&mut h, egui::Key::Enter);
    let at = screen(&h, p(175.0, 265.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_e_trim_at_the_arc");
}

/// 打って Enter。
fn enter(h: &mut Harness<'_, CadApp>, text: &str) {
    type_text(h, text);
    press(h, egui::Key::Enter);
}

/// POLYLINE で長穴を引いている途中。プロンプトとヒントに、いまの引き方のオプションが並ぶ。
/// 円弧のラバーバンドは直前の線になめらかにつながり、真後ろ（円弧にならない所）では直線の補助線。
/// 続けて `S` の途中の点・終点、線分に戻したところ。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_drawing() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    enter(&mut h, "PL");
    for at in ["80,80", "240,80"] {
        enter(&mut h, at);
    }
    let at = screen(&h, p(300.0, 100.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_f_line_stage");
    enter(&mut h, "A");
    let at = screen(&h, p(262.0, 158.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_g_tangent_arc");
    let at = screen(&h, p(150.0, 80.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_h_straight_back_guide");
    enter(&mut h, "150,80");
    shot(&mut h, "polyline_arcs_i_straight_back_refused");
    for text in ["240,160", "S"] {
        enter(&mut h, text);
    }
    let at = screen(&h, p(200.0, 200.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_j_point_on_the_way");
    enter(&mut h, "200,200");
    let at = screen(&h, p(150.0, 175.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_k_end_of_the_arc");
    enter(&mut h, "80,160");
    let at = screen(&h, p(50.0, 100.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_l_next_arc");
    enter(&mut h, "C");
    shot_aside(&mut h, "polyline_arcs_m_closed");
}

/// RECTANGLE の角丸。半径を聞く段階、丸めきれない大きさ（角のまま）、丸めたラバーバンド、
/// 大きすぎると断った案内、描けたもの（選ぶとグリップが弧の中点にも出る）、次に始めたところ
/// （使われる半径が、始めたときからプロンプトとヒントに出る）。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_rounded_rectangle() {
    let mut h = harness();
    hover(&mut h, CANVAS_CENTER);
    enter(&mut h, "REC");
    enter(&mut h, "F");
    shot(&mut h, "polyline_arcs_n_radius");
    enter(&mut h, "20");
    enter(&mut h, "80,80");
    let at = screen(&h, p(110.0, 105.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_o_too_small_to_round");
    click(&mut h, at);
    shot(&mut h, "polyline_arcs_p_radius_too_large");
    let at = screen(&h, p(240.0, 170.0));
    hover(&mut h, at);
    shot(&mut h, "polyline_arcs_q_rounded_band");
    let at = screen(&h, p(240.0, 170.0));
    click(&mut h, at);
    let ids: Vec<EntityId> = h.state_mut().parts_mut().0.entities().ids().collect();
    h.state_mut().parts_mut().1.selection.insert(ids[0]);
    h.run_steps(STEPS);
    shot_aside(&mut h, "polyline_arcs_r_rounded_rectangle");
    press(&mut h, egui::Key::Escape);
    enter(&mut h, "REC");
    shot_aside(&mut h, "polyline_arcs_r2_radius_from_the_start");
}

/// 候補で選んだときの説明。オプションまで入れた行が、枠の中で折り返さない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_help() {
    let mut h = harness();
    for (text, name) in [
        ("PL", "polyline_arcs_s_help_polyline"),
        ("REC", "polyline_arcs_t_help_rectangle"),
    ] {
        hover(&mut h, CANVAS_CENTER);
        type_text(&mut h, text);
        shot(&mut h, name);
        press(&mut h, egui::Key::Escape);
        press(&mut h, egui::Key::Escape);
    }
}

/// プロパティの「円弧の区間」に出る半径（Issue #140）。角が全部同じ角丸の矩形・半径の違う 3 つ・
/// ほとんどまっすぐな円弧の混ざったもの。値が長くても、パネルが広がったり横にはみ出したりしない。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_polyline_arcs_radius() {
    let mixed = [
        (40.0, 60.0, 1.0),
        (50.0, 60.0, 0.0),
        (70.0, 60.0, 0.7),
        (95.0, 60.0, 0.0),
        (120.0, 60.0, 1.0),
        (180.0, 60.0, 0.0),
    ];
    let nearly_flat = [
        (40.0, 120.0, 1.0),
        (50.0, 120.0, 0.0),
        (60.0, 120.0, 0.000_000_001),
        (180.0, 120.0, 0.0),
    ];
    for (size, width) in [((1280.0, 800.0), "1280"), ((800.0, 600.0), "800")] {
        let mut h = harness();
        h.set_size(size.into());
        h.run_steps(STEPS);
        let shapes = vec![
            rounded(),
            polyline(&mixed, false),
            polyline(&nearly_flat, false),
        ];
        let ids = add(&mut h, shapes);
        type_text(&mut h, "PROPERTIES");
        press(&mut h, egui::Key::Enter);
        for (id, name) in ids.into_iter().zip(["same", "range", "flat"]) {
            let (_, session) = h.state_mut().parts_mut();
            session.selection.clear();
            session.selection.insert(id);
            hover(&mut h, egui::pos2(250.0, 200.0));
            shot(&mut h, &format!("polyline_arcs_w_radius_{width}_{name}"));
        }
    }
}
