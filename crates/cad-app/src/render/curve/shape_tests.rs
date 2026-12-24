//! 描いた線の形のテスト: 鋭い角・折り返し・ごく小さい図形・長い破線・画面の外の弧（Issue #120）。

use super::*;
use crate::test_util::{average_time, Lcg};
use cad_core::geom::{PolyVertex, Vec2};
use cad_core::Geometry;

/// 画面の中央がモデルの原点。拡大率 1（モデルの長さ 1 = 1 px）。
fn viewport(width: f32, height: f32) -> Viewport {
    let mut vp = Viewport::default();
    vp.set_rect(egui::Rect::from_center_size(
        egui::pos2(500.0, 500.0),
        egui::vec2(width, height),
    ));
    vp
}

thread_local! {
    /// 使い回す。描くたびに作ると、使わない文字の用意だけで何千回も描くテストが遅くなる。
    static CTX: egui::Context = egui::Context::default();
}

/// `geom` を描き、積まれた線と、egui がそれを三角形にした頂点を返す。
fn painted(
    vp: &Viewport,
    geom: &Geometry,
    width: f32,
    linetype: LineType,
) -> (Vec<egui::epaint::PathShape>, Vec<egui::Pos2>) {
    let ctx = CTX.with(egui::Context::clone);
    ctx.begin_pass(egui::RawInput::default());
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
    let painter = egui::Painter::new(ctx.clone(), layer, vp.rect());
    let stroke = egui::Stroke::new(width, egui::Color32::WHITE);
    let doc = cad_core::Document::new();
    super::super::draw_geometry(&painter, vp, doc.definitions(), geom, stroke, linetype);
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    let paths = output
        .shapes
        .iter()
        .map(|clipped| match &clipped.shape {
            egui::Shape::Path(path) => path.clone(),
            other => panic!("曲線が Path 以外で描かれた: {other:?}"),
        })
        .collect();
    let mut vertices = Vec::new();
    for clipped in ctx.tessellate(output.shapes, 1.0) {
        if let egui::epaint::Primitive::Mesh(mesh) = clipped.primitive {
            vertices.extend(mesh.vertices.iter().map(|v| v.pos));
        }
    }
    (paths, vertices)
}

/// `geom` を描いた線の点列。閉じた線は、始点へ戻るところまで。
fn lines(vp: &Viewport, geom: &Geometry, linetype: LineType) -> Vec<Vec<egui::Pos2>> {
    painted(vp, geom, 1.0, linetype)
        .0
        .into_iter()
        .map(|mut path| {
            if path.closed {
                path.points.push(path.points[0]);
            }
            path.points
        })
        .collect()
}

fn length(points: &[egui::Pos2]) -> f32 {
    points.windows(2).map(|p| (p[1] - p[0]).length()).sum()
}

/// 頂点（x, y, ふくらみ）から、閉じた形を作る。
fn closed_shape(vertices: &[(f64, f64, f64)]) -> Polyline {
    let vertex = |&(x, y, bulge): &(f64, f64, f64)| PolyVertex::new(Point2::new(x, y), bulge);
    Polyline::with_bulges(vertices.iter().map(vertex).collect(), true)
}

/// 原点を中心に回した形。
fn turned(shape: &Polyline, degrees: f64) -> Polyline {
    let to = Vec2::from_angle(degrees.to_radians());
    shape.map_points(|p| Point2::new(p.x * to.x - p.y * to.y, p.x * to.y + p.y * to.x))
}

/// 半円を波のように `count` 個つないだ線。1 つの幅は `width` で、`from` から右へ伸びる。
fn wave(from: Point2, width: f64, count: u32) -> Geometry {
    let vertices = (0..=count)
        .map(|i| {
            let bulge = if i % 2 == 0 { 1.0 } else { -1.0 };
            PolyVertex::new(from + Vec2::new(width * f64::from(i), 0.0), bulge)
        })
        .collect();
    Geometry::Polyline(Polyline::with_bulges(vertices, false))
}

// ---- 角 ----------------------------------------------------------------------

/// 鋭い角の先から線が伸び出さない。どの太さでも、形から線幅程度しか離れない。
///
/// 閉じた線のまま渡すと、下の形の角から通常の線で 13〜177 px、ホバーの縁取りで 46〜642 px 伸びた。
#[test]
fn sharp_corners_do_not_shoot_out() {
    // 頂角 10 度の扇形の半分の角。
    let half = 5.0_f64.to_radians();
    let (x, y) = (160.0 * half.cos() - 80.0, 160.0 * half.sin());
    let shapes = [
        (
            "上の辺の弧を内側へ引いた四角",
            closed_shape(&[
                (-80.0, -40.0, 0.0),
                (80.0, -40.0, 0.0),
                (80.0, 40.0, -0.9),
                (-80.0, 40.0, 0.0),
            ]),
        ),
        (
            "扇形",
            closed_shape(&[(-80.0, 0.0, 0.0), (x, -y, (half / 2.0).tan()), (x, y, 0.0)]),
        ),
        (
            "同じ側へふくらんだ半円 3 つ",
            closed_shape(&[(-100.0, 0.0, -1.0), (100.0, 0.0, 1.0), (20.0, 0.0, 1.0)]),
        ),
        (
            "三日月",
            closed_shape(&[(-60.0, 0.0, 1.0), (60.0, 0.0, -0.9)]),
        ),
        (
            "薄いレンズ",
            closed_shape(&[(-90.0, 0.0, 0.05), (90.0, 0.0, 0.05)]),
        ),
    ];
    let vp = viewport(800.0, 600.0);
    for (name, shape) in shapes {
        for degrees in [0.0, 17.0, 45.0, 90.0] {
            let shape = turned(&shape, degrees);
            let geom = Geometry::Polyline(shape.clone());
            // 通常・選択中・ホバーの線幅。
            for width in [1.2, 2.2, 7.0] {
                let what = format!("{name}（{degrees} 度回す）、太さ {width}");
                let (paths, vertices) = painted(&vp, &geom, width, LineType::Continuous);
                let far = vertices
                    .iter()
                    .map(|v| shape.dist_to(vp.screen_to_model(*v)))
                    .fold(0.0, f64::max);
                // 線の太さの半分に、縁のぼかし 1 px の半分を足したもの。
                let edge = f64::from(width + 1.0) / 2.0;
                assert!(far > 0.0, "{what}: 描かれていない");
                assert!(far <= 1.5 * edge, "{what}: 形から {far} px 離れた");
                // 端は、途中の滑らかな所ではなく鋭い角に来る。
                let [path] = paths.as_slice() else {
                    panic!("{what}: 1 本の線で描く（{} 本）", paths.len())
                };
                let points = &path.points;
                let last = points.len() - 1;
                assert_eq!(points[0], points[last], "{what}: 始点へ戻る");
                assert!(
                    is_sharp(points[last] - points[last - 1], points[1] - points[0]),
                    "{what}: 端が角でない所にある"
                );
            }
        }
    }
}

/// 来た道をちょうど折り返す所では、先端で線が終わる。太くも長くもならず、壊れた頂点（NaN）も
/// 作らない。破線の模様は、折り返しをまたいで続く。
///
/// 1 本のまま渡すと、弧の上を戻る形は必ず、直線は半分ほどが、先端へ向かって 2 倍の太さになった。
/// 直線の 1 割弱はもっと長く伸び（画面を突き抜けることもある）、45 度の線の 1 割は壊れた頂点になった。
#[test]
fn a_line_that_turns_back_ends_at_the_tip() {
    let mut rng = Lcg::new(12061);
    for i in 0..600 {
        let mut vp = viewport(800.0, 600.0);
        let about = Point2::new(rng.next_f64(-50.0, 50.0), rng.next_f64(-50.0, 50.0));
        vp.zoom_about(vp.model_to_screen(about), rng.next_f64(0.5, 2.5));
        let along = match i % 4 {
            0 => Vec2::new(1.0, 1.0),
            1 => Vec2::new(-1.0, 1.0),
            2 => Vec2::new(3.0, 4.0),
            _ => Vec2::from_angle(rng.next_f64(-3.0, 3.0)),
        };
        // 弧で始まり、原点から先端まで行って、同じ所を戻る。
        let unit = (25.0 / along.len()).round();
        let out = (unit * rng.next_f64(1.0, 2.0)).round();
        let there_and_back = if i % 5 == 0 {
            // 弧の上を、原点まで戻る。
            vec![(0.0, 0.3), (out, -0.3), (0.0, 0.0)]
        } else {
            // まっすぐな線（途中に頂点が 1 つ）の上を戻る。戻りが数 px のこともある。
            let back = if i % 3 == 0 {
                out - 1.0
            } else {
                (unit * rng.next_f64(0.0, 0.8)).round()
            };
            [0.0, (out / 2.0).round(), out, back]
                .map(|u| (u, 0.0))
                .to_vec()
        };
        let at = |u: f64, v: f64| Point2::ORIGIN + along * u + along.perp() * v;
        let mut vertices = vec![PolyVertex::new(at(-2.0 * unit, 2.0 * unit), 0.4)];
        for (u, bulge) in there_and_back {
            vertices.push(PolyVertex::new(at(u, 0.0), bulge));
        }
        let shape = Polyline::with_bulges(vertices, i % 8 < 4);
        let geom = Geometry::Polyline(shape.clone());
        let tip = vp.model_to_screen(at(out, 0.0));
        for width in [1.2, 2.2, 7.0] {
            for linetype in [LineType::Continuous, LineType::Dashed] {
                let what = format!("{i} 回目 {shape:?}、{vp:?}、太さ {width}、{linetype:?}");
                let (paths, vertices) = painted(&vp, &geom, width, linetype);
                let far = vertices
                    .iter()
                    .map(|v| shape.dist_to(vp.screen_to_model(*v)) * vp.scale())
                    .fold(0.0, f64::max);
                assert!(
                    vertices.iter().all(|v| v.is_finite()),
                    "{what}: 壊れた頂点がある"
                );
                let edge = f64::from(width + 1.0) / 2.0;
                assert!(far <= 1.5 * edge, "{what}: 形から {far} px 離れた");
                if linetype == LineType::Continuous {
                    // まっすぐ続く頂点では分けない。
                    assert_eq!(paths.len(), 2, "{what}: 線の本数");
                }
                for p in paths.iter().flat_map(|path| path.points.windows(3)) {
                    // 破線が先端のすぐ手前（丸めの大きさ）から始まると、向きが定まらず折り返しに
                    // 見えないことがある。短すぎて見た目には出ない。
                    let shorter = (p[1] - p[0]).length().min((p[2] - p[1]).length());
                    let through = p[1] == tip && shorter > 0.1;
                    assert!(!through, "{what}: 先端で分かれていない");
                }
                let drawn: f64 = paths.iter().map(|p| f64::from(length(&p.points))).sum();
                let whole = shape.length() * vp.scale();
                let expected = match linetype.dash_pattern_px() {
                    [dash, gap] => {
                        let period = dash + gap;
                        (whole / period).floor() * dash + (whole % period).min(*dash)
                    }
                    _ => whole,
                };
                // 弦の長さの和は、弧 1 つにつき 0.13 px まで弧より短い。弧は多くて 3 つ。
                assert!(
                    (drawn - expected).abs() < 0.4,
                    "{what}: 描いた長さ {drawn} px、模様どおりなら {expected} px"
                );
            }
        }
    }
}

/// 直角までの角しか無い形は、閉じた線のまま。どこにも端ができない。
///
/// 直角は、どの向きに回しても直角のまま扱う（丸めで鋭い側に見えると、動かすたびに端が出入りする）。
#[test]
fn loops_without_sharp_corners_have_no_ends() {
    let vp = viewport(800.0, 600.0);
    let door = closed_shape(&[
        (-80.3, -40.7, 0.0),
        (79.1, -40.7, 0.0),
        (79.1, 39.9, 0.5),
        (-80.3, 39.9, 0.0),
    ]);
    for step in 0..360 {
        let degrees = f64::from(step);
        let geom = Geometry::Polyline(turned(&door, degrees));
        let (paths, _) = painted(&vp, &geom, 1.2, LineType::Continuous);
        let closed: Vec<bool> = paths.iter().map(|p| p.closed).collect();
        assert_eq!(closed, [true], "{degrees} 度回したとき");
    }
}

/// 画面ではごく小さい図形も点に見える大きさで描き、壊れた頂点（NaN）を作らない。
#[test]
fn tiny_curves_are_dots_without_broken_vertices() {
    let mut vp = viewport(800.0, 600.0);
    vp.zoom_about(vp.rect().center() + egui::vec2(123.4, 56.7), 0.01);
    let center = vp.screen_to_model(vp.rect().center() + egui::vec2(201.3, -98.7));
    let px = 1.0 / vp.scale();
    for size in [1.0, 0.3, 0.1, 0.03, 0.01, 0.001, 0.000_01, 0.000_000_1] {
        let radius = size * px;
        let at = |x: f64, y: f64| center + Vec2::new(x, y) * radius;
        let polyline = |bulge: f64, closed: bool| {
            let vertices = [at(-1.0, 0.0), at(1.0, 0.0), at(0.0, 0.5)]
                .map(|p| PolyVertex::new(p, bulge))
                .to_vec();
            Geometry::Polyline(Polyline::with_bulges(vertices, closed))
        };
        for (name, geom) in [
            ("円", Geometry::Circle(Circle::new(center, radius))),
            ("円弧", Geometry::Arc(Arc::new(center, radius, 1.0, 4.0))),
            ("閉じたポリライン", polyline(0.7, true)),
            ("開いたポリライン", polyline(-0.7, false)),
        ] {
            for linetype in [LineType::Continuous, LineType::Dashed] {
                let what = format!("{name}、大きさ {size} px、{linetype:?}");
                let (_, vertices) = painted(&vp, &geom, 1.2, linetype);
                assert!(
                    vertices.iter().all(|v| v.is_finite()),
                    "{what}: 壊れた頂点がある"
                );
                // 画素座標で 1 点に重なるほど小さければ、描かなくてよい。
                if size > 0.000_1 {
                    let seen = egui::Rect::from_points(&vertices).size();
                    let (short, long) = (seen.min_elem(), seen.max_elem());
                    assert!(short > 2.0, "{what}: 見えない（{seen:?}）");
                    assert!(long < 1.5 * short, "{what}: 点に見えない（{seen:?}）");
                }
            }
        }
    }
}

// ---- 破線 --------------------------------------------------------------------

/// 画面を何度も往復する長い破線も、終点まで描く。一度画面の外へ出て、戻ってきた所も。
#[test]
fn a_long_dashed_line_reaches_its_end() {
    let vp = viewport(1300.0, 700.0);
    // 幅 1,200 px の往復 40 段を、半円でつなぐ。全体で 5 万 px 近くになる。
    let mut vertices = Vec::new();
    for row in 0..40 {
        let y = -320.0 + 16.0 * f64::from(row);
        let (from, turn) = if row % 2 == 0 {
            (-600.0, 1.0)
        } else {
            (600.0, -1.0)
        };
        vertices.push(PolyVertex::from(Point2::new(from, y)));
        vertices.push(PolyVertex::new(Point2::new(-from, y), turn));
    }
    // 左の端から外へ出て、すぐ下へ戻る。戻ってきた所は、線分 1 本だけになる。
    for (x, y) in [(-600.0, 320.0), (-700.0, 320.0), (-700.0, 336.0)] {
        vertices.push(PolyVertex::from(Point2::new(x, y)));
    }
    vertices.push(PolyVertex::from(Point2::new(-600.0, 336.0)));
    let line = Polyline::with_bulges(vertices, false);
    let end = line.points().last().map(|p| vp.model_to_screen(p));
    let end = end.expect("頂点がある");
    let geom = Geometry::Polyline(line);
    for linetype in [LineType::Dashed, LineType::Center, LineType::Hidden] {
        let period: f64 = linetype.dash_pattern_px().iter().sum();
        let dashes = lines(&vp, &geom, linetype);
        let last = dashes.last().and_then(|d| d.last()).expect("描いている");
        let short = f64::from((end - *last).length());
        assert!(
            short <= period,
            "{linetype:?}: 終点の {short} px 手前で途切れた（{} 本）",
            dashes.len()
        );
    }
}

/// 手前の弧が画面の外へ出ても、残った部分の破線は動かない。
#[test]
fn dashes_stay_put_when_arcs_leave_the_view() {
    // 狭い画面では、左の 4 つが外へ出る。その長さは模様の周期の倍数から 3.5 px ずれている。
    let geom = wave(Point2::new(-308.0, 0.0), 44.0, 14);
    let whole = lines(&viewport(800.0, 300.0), &geom, LineType::Dashed);
    let cut = lines(&viewport(200.0, 300.0), &geom, LineType::Dashed);
    let mut same = 0;
    // 左右の端で切れた線は短い。切れていない線は、全体を描いたときのどれかと重なる。
    for dash in cut.iter().filter(|d| length(d) > 5.99) {
        let gap = whole
            .iter()
            .map(|w| (w[0] - dash[0]).length())
            .fold(f32::INFINITY, f32::min);
        assert!(gap < 1.0, "{:?} からの破線が {gap} px ずれている", dash[0]);
        same += 1;
    }
    assert!(same > 20, "切れていない線が {same} 本しか無い");
}

// ---- 画面の外の弧 ------------------------------------------------------------

/// 画面に掛からない弧を飛ばしても、全部の弧を割って切り落としたときと同じ所を描く。
/// 破線は、始点から曲線に沿って測った長さが模様の区切りに来る所から始まる。
#[test]
fn skipping_hidden_arcs_changes_nothing_in_view() {
    let mut rng = Lcg::new(12051);
    let (mut hidden, mut dashes) = (0, 0);
    for i in 0..200 {
        let mut vp = viewport(400.0, 300.0);
        let about = Point2::new(rng.next_f64(-150.0, 150.0), rng.next_f64(-100.0, 100.0));
        vp.zoom_about(vp.model_to_screen(about), rng.next_f64(0.4, 5.0));
        let vertices = (0..8)
            .map(|_| {
                let at = Point2::new(rng.next_f64(-300.0, 300.0), rng.next_f64(-250.0, 250.0));
                PolyVertex::new(at, rng.next_f64(-1.5, 1.5))
            })
            .collect();
        let shape = Polyline::with_bulges(vertices, i % 2 == 0);
        let geom = Geometry::Polyline(shape.clone());
        let what = format!("{i} 回目 {shape:?}、{vp:?}");

        let view = vp.visible_model_rect().expanded(vp.px_to_model_len(1.0));
        hidden += shape
            .segments()
            .filter(|s| !view.intersects(&s.bbox()))
            .count();
        let mut points = shape.tessellate(max_sagitta(&vp));
        if shape.closed {
            points.push(points[0]);
        }
        let expected: f64 = points
            .windows(2)
            .filter_map(|p| Line::new(p[0], p[1]).clip_to(view))
            .map(|l| l.length() * vp.scale())
            .sum();
        let solid = lines(&vp, &geom, LineType::Continuous);
        let drawn: f64 = solid.iter().map(|l| f64::from(length(l))).sum();
        assert!(
            (drawn - expected).abs() < 0.5,
            "{what}: 描いた長さ {drawn} px、見えている長さ {expected} px"
        );
        for pair in solid.iter().flat_map(|l| l.windows(2)) {
            let middle = vp.screen_to_model(pair[0] + (pair[1] - pair[0]) * 0.5);
            let off = shape.dist_to(middle) * vp.scale();
            assert!(off < 0.12, "{what}: 形から {off} px 外れた所に線がある");
        }

        // 端で切れた破線は短い。切れていない破線の始まりを見る。
        for dash in lines(&vp, &geom, LineType::Dashed)
            .iter()
            .filter(|d| length(d) > 5.99)
        {
            let start = vp.screen_to_model(dash[0]);
            let mut before = 0.0;
            // 自分自身と交わる所では、近くを通る区間のどれかと合えばよい。
            let mut off = f64::INFINITY;
            for segment in shape.segments() {
                if segment.dist_to(start) * vp.scale() < 0.2 {
                    let along = match segment {
                        Segment::Line(l) => l.closest_param(start),
                        Segment::Arc(a) => a.closest_param(start),
                    };
                    let from_start = (before + along * segment.length()) * vp.scale();
                    let into = from_start.rem_euclid(10.0);
                    off = off.min(into.min(10.0 - into));
                }
                before += segment.length();
            }
            // 弦の長さの和は、弧 1 つにつき 0.13 px まで弧より短い。
            assert!(
                off < 1.2,
                "{what}: {start:?} からの破線が {off} px ずれている"
            );
            dashes += 1;
        }
    }
    assert!(hidden > 300, "画面の外の区間が {hidden} しか無い");
    assert!(dashes > 3000, "破線が {dashes} 本しか無い");
}

/// 弧の多い線を拡大しても、画面の外の弧は細かく割らない。
///
/// 弧 2,000 個を半径 2,000 px まで拡大する。全部割ると 30 万点を超え、1 回の描画で操作が止まる。
#[test]
fn arcs_outside_the_view_cost_little() {
    let geom = wave(Point2::new(-4000.0, 0.0), 4.0, 2000);
    let mut vp = viewport(1200.0, 800.0);
    vp.zoom_about(vp.rect().center(), 1000.0);
    for linetype in [LineType::Continuous, LineType::Dashed] {
        let mut drawn = 0;
        let average = average_time(5, || {
            drawn = painted(&vp, &geom, 1.2, linetype).0.len();
        });
        println!("2,000 arcs zoomed in, {linetype:?}: {average:?} ({drawn} lines)");
        assert!(drawn > 0, "{linetype:?}: 画面の中の弧を描いている");
        assert!(average.as_millis() < 50, "{linetype:?}: 1 回 {average:?}");
    }
}
