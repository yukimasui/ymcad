//! ほかの CAD が書いたポリラインの読み込み（ふくらみ = 円弧の区間、太さ、曲線あてはめ）。
//!
//! 期待する点は、DXF の決まり（ふくらみ = tan(中心角 / 4)、正は反時計回り）から手で計算した
//! 値を書く。自分の式で作った値と比べると、読み違いが往復で打ち消し合って見えない。

use cad_core::component::resolve;
use cad_core::dxf::read;
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Point2, Polyline, Segment};
use cad_core::{Document, Geometry};

// ---- 手書きの DXF を組み立てるヘルパー ---------------------------------------

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// `LWPOLYLINE`。頂点は (x, y, ふくらみ)。`extra` は 210… や 43 など。
fn lwpolyline(vertices: &[(f64, f64, f64)], closed: bool, extra: &str) -> String {
    let mut out = g(0, "LWPOLYLINE") + &g(8, "0") + &g(90, vertices.len());
    out += &g(70, i32::from(closed));
    out += extra;
    for (x, y, bulge) in vertices {
        out += &(g(10, x) + &g(20, y) + &g(42, bulge));
    }
    out
}

/// `POLYLINE` + `VERTEX`。頂点は (x, y, ふくらみ, フラグ)。
fn polyline(flags: i32, vertices: &[(f64, f64, f64, i32)], extra: &str) -> String {
    let mut out = g(0, "POLYLINE") + &g(8, "0") + &g(66, 1) + &g(70, flags) + extra;
    for (x, y, bulge, vertex_flags) in vertices {
        out += &(g(0, "VERTEX") + &g(8, "0") + &g(10, x) + &g(20, y));
        out += &(g(42, bulge) + &g(70, vertex_flags));
    }
    out + &g(0, "SEQEND") + &g(8, "0")
}

fn dxf(blocks: &str, entities: &str) -> String {
    g(0, "SECTION")
        + &g(2, "BLOCKS")
        + blocks
        + &g(0, "ENDSEC")
        + &g(0, "SECTION")
        + &g(2, "ENTITIES")
        + entities
        + &g(0, "ENDSEC")
        + &g(0, "EOF")
}

/// 基点が原点のブロック 1 つ。
fn block(name: &str, body: &str) -> String {
    g(0, "BLOCK")
        + &(g(8, "0") + &g(2, name) + &g(70, 0) + &g(10, 0.0) + &g(20, 0.0))
        + body
        + &(g(0, "ENDBLK") + &g(8, "0"))
}

fn insert(name: &str, at: (f64, f64), extra: &str) -> String {
    g(0, "INSERT") + &(g(8, "0") + &g(2, name) + &g(10, at.0) + &g(20, at.1)) + extra
}

/// 押し出し方向 Z=-1（裏から見た図形）。
fn from_behind() -> String {
    g(210, 0.0) + &g(220, 0.0) + &g(230, -1.0)
}

fn read_ok(text: &str) -> read::ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

// ---- 検査のヘルパー ---------------------------------------------------------

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

/// 図面のポリラインをワールド座標で並べる（インスタンスは解決する）。
fn polylines(doc: &Document) -> Vec<Polyline> {
    let mut out = Vec::new();
    for (_, e) in doc.entities().iter() {
        let geoms = match &e.geom {
            Geometry::Instance(i) => resolve(i, doc.definitions()),
            g => vec![g.clone()],
        };
        out.extend(geoms.into_iter().filter_map(|g| match g {
            Geometry::Polyline(p) => Some(p),
            _ => None,
        }));
    }
    out
}

fn only(text: &str) -> Polyline {
    let mut found = polylines(&read_ok(text).document);
    assert_eq!(found.len(), 1, "1 本のはず: {found:?}");
    found.remove(0)
}

/// `i` 番目の区間が、`start` から `through` を通って `end` へ行く円弧であること。
fn assert_arc(poly: &Polyline, i: usize, start: Point2, through: Point2, end: Point2) {
    let segment = poly.segments().nth(i).expect("区間があるはず");
    let Segment::Arc(a) = segment else {
        panic!("{i} 番目は円弧の区間のはず: {segment:?}")
    };
    assert!(a.start().eq_tol(start), "始点 {:?} != {start:?}", a.start());
    assert!(a.end().eq_tol(end), "終点 {:?} != {end:?}", a.end());
    assert!(
        a.midpoint().eq_tol(through),
        "弧の中点 {:?} != {through:?}",
        a.midpoint()
    );
}

fn assert_straight(poly: &Polyline, i: usize, start: Point2, end: Point2) {
    let segment = poly.segments().nth(i).expect("区間があるはず");
    let Segment::Line(l) = segment else {
        panic!("{i} 番目は直線の区間のはず: {segment:?}")
    };
    assert!(l.a.eq_tol(start) && l.b.eq_tol(end), "{l:?}");
}

fn warning_with<'a>(report: &'a read::ReadReport, needle: &str) -> &'a str {
    report
        .warnings
        .iter()
        .find(|w| w.contains(needle))
        .unwrap_or_else(|| panic!("「{needle}」を含む警告が無い: {:?}", report.warnings))
}

// ---- ふくらみ ---------------------------------------------------------------

/// 長穴（両端が半円）。ふくらみ 1 は、進む向きの右へふくらむ反時計回りの半円。
const SLOT: [(f64, f64, f64); 4] = [
    (0.0, 0.0, 0.0),
    (10.0, 0.0, 1.0),
    (10.0, 4.0, 0.0),
    (0.0, 4.0, 1.0),
];

fn assert_slot(poly: &Polyline) {
    assert!(poly.closed);
    assert_eq!(poly.vertex_count(), 4);
    assert_straight(poly, 0, p(0.0, 0.0), p(10.0, 0.0));
    assert_arc(poly, 1, p(10.0, 0.0), p(12.0, 2.0), p(10.0, 4.0));
    assert_straight(poly, 2, p(10.0, 4.0), p(0.0, 4.0));
    assert_arc(poly, 3, p(0.0, 4.0), p(-2.0, 2.0), p(0.0, 0.0));
}

#[test]
fn bulges_of_an_lwpolyline_become_arcs() {
    let report = read_ok(&dxf("", &lwpolyline(&SLOT, true, "")));
    assert_eq!(report.warnings, Vec::<String>::new());
    assert_slot(&polylines(&report.document)[0]);
}

#[test]
fn bulges_of_an_r12_polyline_become_arcs() {
    let vertices = SLOT.map(|(x, y, b)| (x, y, b, 0));
    assert_slot(&only(&dxf("", &polyline(1, &vertices, ""))));
}

/// 負のふくらみは時計回り。1 より大きければ半円を超える。
#[test]
fn negative_and_major_bulges_keep_their_side() {
    let poly = only(&dxf(
        "",
        &lwpolyline(
            &[(0.0, 0.0, -1.0), (10.0, 0.0, 3.0), (10.0, 8.0, 0.5)],
            false,
            "",
        ),
    ));
    assert_arc(&poly, 0, p(0.0, 0.0), p(5.0, 5.0), p(10.0, 0.0));
    // 弧の高さ = 弦長 / 2 × ふくらみ = 12。
    assert_arc(&poly, 1, p(10.0, 0.0), p(22.0, 4.0), p(10.0, 8.0));
    // 開いた線の最後のふくらみは使わないので捨てる。
    assert_eq!(poly.vertices[2].bulge.to_bits(), 0.0_f64.to_bits());
    assert_eq!(poly.segment_count(), 2);
}

/// 頂点 2 つを閉じて円にしたもの。円を描けない CAD の円や、円環の表現によく出てくる。
#[test]
fn two_vertices_with_bulges_make_a_circle() {
    let poly = only(&dxf(
        "",
        &lwpolyline(&[(-3.0, 1.0, 1.0), (3.0, 1.0, 1.0)], true, ""),
    ));
    assert_arc(&poly, 0, p(-3.0, 1.0), p(0.0, -2.0), p(3.0, 1.0));
    assert_arc(&poly, 1, p(3.0, 1.0), p(0.0, 4.0), p(-3.0, 1.0));
}

/// 裏から見た図形は、X が反転し、ふくらむ側も鏡に写る。
#[test]
fn negative_extrusion_mirrors_the_arcs() {
    let vertices = SLOT.map(|(x, y, b)| (x, y, b, 0));
    for text in [
        lwpolyline(&SLOT, true, &from_behind()),
        polyline(1, &vertices, &from_behind()),
    ] {
        let poly = only(&dxf("", &text));
        assert_straight(&poly, 0, p(0.0, 0.0), p(-10.0, 0.0));
        assert_arc(&poly, 1, p(-10.0, 0.0), p(-12.0, 2.0), p(-10.0, 4.0));
        assert_arc(&poly, 3, p(0.0, 4.0), p(2.0, 2.0), p(0.0, 0.0));
    }
}

// ---- ブロックの中 -------------------------------------------------------------

/// 反転（X の倍率が負）と回転をかけて置いたブロックの中でも、ふくらむ側が正しい。
#[test]
fn arcs_inside_a_mirrored_block_bend_the_right_way() {
    let blocks = block("SLOT", &lwpolyline(&SLOT, true, ""));
    let mirrored = insert("SLOT", (100.0, 0.0), &(g(41, -1.0) + &g(42, 1.0)));
    let poly = only(&dxf(&blocks, &mirrored));
    assert_arc(&poly, 1, p(90.0, 0.0), p(88.0, 2.0), p(90.0, 4.0));

    // 倍率 2 で 90 度回す。(x, y) は (-2y, 2x) へ行く。
    let turned = insert(
        "SLOT",
        (0.0, 0.0),
        &(g(41, 2.0) + &g(42, 2.0) + &g(50, 90.0)),
    );
    let poly = only(&dxf(&blocks, &turned));
    assert_arc(&poly, 1, p(0.0, 20.0), p(-4.0, 24.0), p(-8.0, 20.0));
}

/// 縦横の倍率が違うと円弧は楕円になる。折れ線で近似し、そのことを警告する。
#[test]
fn unequal_scales_turn_arcs_into_fine_chords() {
    let blocks = block("SLOT", &lwpolyline(&SLOT, true, ""));
    let ins = insert("SLOT", (0.0, 0.0), &(g(41, 3.0) + &g(42, 1.0)));
    let report = read_ok(&dxf(&blocks, &ins));
    let w = warning_with(&report, "展開");
    assert!(w.contains("ポリラインの円弧の区間"), "{w}");

    let found = polylines(&report.document);
    let poly = &found[0];
    assert!(poly.closed && !poly.has_bulge());
    let count = poly.vertex_count();
    assert!((40..200).contains(&count), "頂点が {count} 個");
    // 元の頂点は残り、足した頂点は横に 3 倍した半円の上にある。
    for corner in [p(0.0, 0.0), p(30.0, 0.0), p(30.0, 4.0), p(0.0, 4.0)] {
        assert!(poly.points().any(|v| v.eq_tol(corner)), "{corner:?} が無い");
    }
    let on_end = |v: Point2, center: Point2| {
        let (dx, dy) = ((v.x - center.x) / 3.0, v.y - center.y);
        eq_len(dx.hypot(dy), 2.0)
    };
    assert!(poly
        .points()
        .all(|v| on_end(v, p(30.0, 2.0)) || on_end(v, p(0.0, 2.0))));
    // いちばん外まで届いている（弦で切り落とされていない）。
    let far = poly.points().map(|v| v.x).fold(f64::MIN, f64::max);
    assert!((35.9..=36.001).contains(&far), "右端 {far}");
}

/// 平らな弧の半径は、弧そのものよりずっと大きい。半径だけを目安に割ると、弧がまっすぐになる。
#[test]
fn unequal_scales_keep_the_rise_of_flat_arcs() {
    // 弦長 200・高さ 2 の弧。半径は (100² + 2²) / (2 × 2) = 2501 で、中心は弦の 2499 下。
    let lid = [(0.0, 0.0, -0.02), (200.0, 0.0, 0.0)];
    let blocks = block("LID", &lwpolyline(&lid, false, ""));
    let ins = insert("LID", (0.0, 0.0), &(g(41, 1.0) + &g(42, 5.0)));
    let poly = only(&dxf(&blocks, &ins));

    // 縦を 1/5 に戻すと、頂点は円の上にあり、弦は弧から離れても差し渡しの半分の 1/1000 まで。
    let back: Vec<Point2> = poly.points().map(|v| p(v.x, v.y / 5.0)).collect();
    let from_center = |v: Point2| v.dist(p(100.0, -2499.0));
    assert!(back.iter().all(|&v| eq_len(from_center(v), 2501.0)));
    for chord in back.windows(2) {
        let gap = 2501.0 - from_center(chord[0].lerp(chord[1], 0.5));
        assert!(gap <= 0.1001, "弦が弧から {gap} 離れている（{chord:?}）");
    }
}

// ---- 曲線あてはめ・3D -----------------------------------------------------------

/// スプラインをあてはめた線では、曲線の外にある制御点を結ばない。
#[test]
fn control_points_of_a_fitted_spline_are_not_drawn() {
    // 制御点（フラグ 16）3 つと、曲線の上の頂点（フラグ 8）。
    let vertices = [
        (0.0, 0.0, 0.0, 16),
        (5.0, 10.0, 0.0, 16),
        (10.0, 0.0, 0.0, 16),
        (0.0, 0.0, 0.0, 8),
        (2.5, 3.75, 0.0, 8),
        (5.0, 5.0, 0.0, 8),
        (7.5, 3.75, 0.0, 8),
        (10.0, 0.0, 0.0, 8),
    ];
    let poly = only(&dxf("", &polyline(4, &vertices, "")));
    let points: Vec<Point2> = poly.points().collect();
    assert_eq!(
        points,
        [
            p(0.0, 0.0),
            p(2.5, 3.75),
            p(5.0, 5.0),
            p(7.5, 3.75),
            p(10.0, 0.0)
        ]
    );
    // 曲線の頂点を書いていないファイルでは、線が消えるより制御点を結ぶほうがよい。
    let poly = only(&dxf("", &polyline(4, &vertices[..3], "")));
    assert_eq!(poly.vertex_count(), 3);
}

/// 円弧をあてはめた線は、足された頂点（フラグ 1）も元の頂点も曲線の上にある。全部使う。
#[test]
fn curve_fitted_polylines_use_every_vertex() {
    let q = (std::f64::consts::PI / 8.0).tan();
    let vertices = [
        (0.0, 0.0, -q, 0),
        (5.0, 5.0, -q, 1),
        (10.0, 0.0, 0.0, 0),
        (10.0, -5.0, 0.0, 1),
    ];
    let poly = only(&dxf("", &polyline(2, &vertices, "")));
    assert_eq!(poly.vertex_count(), 4);
    // 中心 (5, 0)、半径 5 の上半分を四分円 2 つで。
    let half = 5.0 / 2.0_f64.sqrt();
    assert_arc(&poly, 0, p(0.0, 0.0), p(5.0 - half, half), p(5.0, 5.0));
    assert_arc(&poly, 1, p(5.0, 5.0), p(5.0 + half, half), p(10.0, 0.0));
}

/// 3D のポリラインに円弧の区間は無い。42 が書いてあっても直線で結ぶ。
#[test]
fn three_dimensional_polylines_stay_straight() {
    let vertices = [
        (0.0, 0.0, 1.0, 32),
        (4.0, 0.0, 1.0, 32),
        (4.0, 4.0, 0.0, 32),
    ];
    let poly = only(&dxf("", &polyline(8, &vertices, "")));
    assert!(!poly.has_bulge());
    assert_eq!(poly.vertex_count(), 3);
}

// ---- 警告 -------------------------------------------------------------------

/// 太さは表示しない。持っている本数を 1 行で知らせる。
#[test]
fn widths_are_dropped_with_a_warning() {
    let plain = [(0.0, 0.0, 0.0), (5.0, 0.0, 0.0)];
    let vertices = plain.map(|(x, y, b)| (x, y, b, 0));
    let tapered = g(0, "LWPOLYLINE")
        + &(g(8, "0") + &g(90, 2) + &g(70, 0))
        + &(g(10, 0.0) + &g(20, 0.0) + &g(40, 0.0) + &g(41, 2.0))
        + &(g(10, 5.0) + &g(20, 0.0));
    // 既定の太さは無く、1 つ目の頂点だけが持つ `POLYLINE`。
    let tapered_r12 = polyline(0, &vertices, "").replacen(
        &g(20, 0.0),
        &(g(20, 0.0) + &g(40, 0.0) + &g(41, 2.0)),
        1,
    );
    let ents = lwpolyline(&plain, false, &g(43, 0.5))
        + &polyline(0, &vertices, &(g(40, 0.5) + &g(41, 0.5)))
        + &tapered
        + &tapered_r12
        // 太さ 0 と、太さの指定が無いものは数えない。
        + &lwpolyline(&plain, false, &g(43, 0.0))
        + &polyline(0, &vertices, &(g(40, 0.0) + &g(41, 0.0)))
        + &lwpolyline(&plain, false, "");
    let report = read_ok(&dxf("", &ents));
    assert_eq!(report.document.entities().len(), 7, "線としては全部読む");
    assert_eq!(
        warning_with(&report, "太さ"),
        "見た目の一部は表せません: ポリラインの太さ 4 件"
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
}

/// 壊れたふくらみは直線として読み、知らせる。読んだ図面は保存して開き直せる。
#[test]
fn broken_bulges_are_read_as_straight_with_a_warning() {
    let text = lwpolyline(
        &[(0.0, 0.0, 0.0), (5.0, 0.0, 1.0), (5.0, 5.0, 0.0)],
        true,
        "",
    );
    for broken in ["NaN", "inf", "-inf"] {
        let text = text.replacen("42\n0\n", &format!("42\n{broken}\n"), 1);
        assert!(text.contains(broken));
        let report = read_ok(&dxf("", &text));
        let poly = &polylines(&report.document)[0];
        assert_straight(poly, 0, p(0.0, 0.0), p(5.0, 0.0));
        assert_arc(poly, 1, p(5.0, 0.0), p(7.5, 2.5), p(5.0, 5.0));
        assert_eq!(
            warning_with(&report, "壊れている"),
            "ふくらみの値が壊れている頂点 1 個は、直線でつなぎました"
        );
        let saved = cad_core::native::write::write_to_bytes(&report.document);
        assert!(cad_core::native::read::read_from_bytes(&saved).is_ok());
    }
}

// ---- メッシュ（同じ `POLYLINE` で書かれる） ------------------------------------

/// 図面の図形を、頂点の並びと閉じているかで書く（インスタンスは解決する）。
fn lines(doc: &Document) -> Vec<(Vec<(f64, f64)>, bool)> {
    let at = |p: Point2| (p.x, p.y);
    let world = doc.entities().iter().flat_map(|(_, e)| match &e.geom {
        Geometry::Instance(i) => resolve(i, doc.definitions()),
        g => vec![g.clone()],
    });
    world
        .map(|geom| match geom {
            Geometry::Line(l) => (vec![at(l.a), at(l.b)], false),
            Geometry::Polyline(p) => (p.points().map(at).collect(), p.closed),
            geom => panic!("線のはず: {geom:?}"),
        })
        .collect()
}

/// 面を 1 つずつ書くメッシュは、見える辺を 1 本ずつの線分にする。頂点を順に結ばない。
#[test]
fn a_polyface_mesh_becomes_its_visible_edges() {
    // 家の妻側: 四角と、その上の三角。境目（3-4）は、四角の側では見えない。
    let points = [(0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0), (2.0, 5.0)];
    let vertices = points.map(|(x, y)| (x, y, 0.0, 192));
    // 面は、番号（71〜74）を持つ `VERTEX`。座標は 0 で、図には出ない。
    let face = |numbers: &[i32]| {
        let numbers = (71..).zip(numbers).map(|(code, n)| g(code, n));
        g(0, "VERTEX")
            + &g(8, "0")
            + &g(10, 0.0)
            + &g(20, 0.0)
            + &g(70, 128)
            + &numbers.collect::<String>()
    };
    let seqend = g(0, "SEQEND");
    let faces = face(&[1, 2, -3, 4]) + &face(&[3, 5, 4]) + &seqend;
    let mesh = polyline(64, &vertices, &(g(71, 5) + &g(72, 2))).replacen(&seqend, &faces, 1);
    let after = lwpolyline(&[(8.0, 0.0, 0.0), (9.0, 0.0, 0.0)], false, "");
    let report = read_ok(&dxf("", &(mesh.clone() + &after)));
    let [a, b, c, d, top] = points;
    let edge = |from, to| (vec![from, to], false);
    let house = [
        edge(a, b),
        edge(b, c),
        edge(d, a),
        edge(c, top),
        edge(top, d),
        edge(d, c),
    ];
    assert_eq!(lines(&report.document)[..6], house);
    assert_eq!(lines(&report.document).len(), 7, "後ろの図形も読む");
    assert_eq!(
        report.warnings,
        ["立体や曲面のメッシュ 1 件は、上から見た辺の線にしました"]
    );
    assert_eq!(report.lost.len(), 1);
    assert_eq!(
        (report.lost[0].name.as_str(), report.lost[0].count),
        ("メッシュ", 1)
    );

    // ブロックの中でも同じ。縦横の倍率が違えば、辺ごとに写す。
    let ents = insert("HOUSE", (0.0, 0.0), &(g(41, 2.0) + &g(42, 1.0)));
    let doc = read_ok(&dxf(&block("HOUSE", &mesh), &ents)).document;
    assert_eq!(lines(&doc).len(), 6);
    assert_eq!(lines(&doc)[0], edge((0.0, 0.0), (8.0, 0.0)));
}

/// 格子状のメッシュは、行と列の線にする。曲面をあてはめたものは、曲面の上の頂点だけを使う。
#[test]
fn a_grid_mesh_becomes_its_rows_and_columns() {
    // 1 行 3 個 × 2 行。行の向き（32）だけ閉じている。
    let ring = |y| {
        [
            (0.0, y, 0.0, 64),
            (4.0, y, 0.0, 64),
            (2.0, y + 1.0, 0.0, 64),
        ]
    };
    let vertices = [ring(0.0), ring(5.0)].concat();
    let counts = g(71, 2) + &g(72, 3);
    let report = read_ok(&dxf("", &polyline(16 | 32, &vertices, &counts)));
    let row = |y| (vec![(0.0, y), (4.0, y), (2.0, y + 1.0)], true);
    let column = |x, y| (vec![(x, y), (x, y + 5.0)], false);
    let expected = [
        row(0.0),
        row(5.0),
        column(0.0, 0.0),
        column(4.0, 0.0),
        column(2.0, 1.0),
    ];
    assert_eq!(lines(&report.document), expected);
    warning_with(&report, "メッシュ 1 件");

    // 制御点（16）は 2 × 2 個。曲面の上の頂点（8）は 2 × 3 個で、その数は 73・74 にある。
    let control = [(9.0, 9.0, 0.0, 64 | 16); 4];
    let fitted = vertices.iter().map(|&(x, y, b, _)| (x, y, b, 64 | 8));
    let vertices: Vec<_> = control.into_iter().chain(fitted).collect();
    let counts = g(71, 2) + &g(72, 2) + &g(73, 2) + &g(74, 3) + &g(75, 6);
    let report = read_ok(&dxf("", &polyline(16 | 32 | 4, &vertices, &counts)));
    assert_eq!(lines(&report.document), expected);

    // その数が無いと、線は 1 本も引けない。「線にした」とは言わない。
    let counts = g(71, 2) + &g(72, 2);
    let report = read_ok(&dxf("", &polyline(16 | 32 | 4, &vertices, &counts)));
    assert_eq!(lines(&report.document), []);
    assert_eq!(
        report.warnings,
        ["座標や大きさの値が壊れている図形 1 件は読み込みませんでした"]
    );
}
