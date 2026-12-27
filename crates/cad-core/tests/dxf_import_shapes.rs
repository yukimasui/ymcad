//! DXF にあって ymcad に同じ種類の無い図形を、今ある図形の線で出すこと（Issue #132、ADR-0078）。

use cad_core::dxf::read::{self, ReadReport};
use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::{HatchFill, Point2, Vec2};
use cad_core::{AciColor, ColorSpec, Entity, Geometry};

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// 点 1 つ。`code` は x のグループコード。
fn at(code: i32, x: f64, y: f64) -> String {
    g(code, x) + &g(code + 10, y)
}

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn section(name: &str, body: &str) -> String {
    g(0, "SECTION") + &g(2, name) + body + &g(0, "ENDSEC")
}

fn read_ok(text: &str) -> ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

/// `ENTITIES` だけの DXF を読む。
fn entities(body: &str) -> ReadReport {
    read_ok(&(section("ENTITIES", body) + &g(0, "EOF")))
}

/// 図形を、ファイルの順に。
fn shapes(report: &ReadReport) -> Vec<Geometry> {
    let doc = &report.document;
    doc.entities().iter().map(|(_, e)| e.geom.clone()).collect()
}

/// 上書きすると消えるものの、名前と数。
fn lost(report: &ReadReport) -> Vec<(&str, usize)> {
    let lost = report.lost.iter().map(|l| (l.name.as_str(), l.count));
    lost.collect()
}

/// 3 次のスプライン。制御点が 4 つ。`extra` に、重みなどを足す。
fn spline(controls: [(f64, f64); 4], extra: &str) -> String {
    let knots: String = [0, 0, 0, 0, 1, 1, 1, 1].map(|k| g(40, k)).concat();
    let points: String = controls.map(|(x, y)| at(10, x, y)).concat();
    g(0, "SPLINE") + &g(8, "0") + &g(71, 3) + &knots + &points + extra
}

const S_CURVE: [(f64, f64); 4] = [(0.0, 0.0), (10.0, 20.0), (20.0, -20.0), (30.0, 0.0)];

/// 曲線は、円弧をつないだポリラインで出て、近似したことが分かる。
#[test]
fn curves_are_drawn_as_arcs_and_said_to_be_approximate() {
    let ellipse = g(0, "ELLIPSE") + &at(10, 5.0, 5.0) + &at(11, 4.0, 0.0) + &g(40, 0.5);
    let through = g(0, "SPLINE") + &at(11, 0.0, 0.0) + &at(11, 5.0, 5.0) + &at(11, 10.0, 0.0);
    // らせんは、曲線の後ろに、軸などが同じグループコードで続く。
    let helix = spline(
        S_CURVE,
        &(g(100, "AcDbHelix") + &at(10, 9.0, 9.0) + &g(40, 3)),
    );
    let helix = helix.replace("SPLINE\n8\n0\n", "HELIX\n8\n0\n100\nAcDbSpline\n");
    let report = entities(&(ellipse + &spline(S_CURVE, "") + &through + &helix));
    let shapes = shapes(&report);
    assert_eq!(shapes.len(), 4);
    for shape in &shapes {
        let Geometry::Polyline(p) = shape else {
            panic!("ポリラインのはず: {shape:?}")
        };
        assert!(p.has_bulge());
    }
    assert_eq!(shapes[1], shapes[3], "らせんの中の曲線");
    let expected = "自由曲線 3 件、楕円 1 件は、円弧をつないだポリラインで近似しました";
    assert_eq!(report.warnings, [expected]);
    // 上書きすると、ただのポリラインになる。
    assert_eq!(lost(&report), [("自由曲線", 3), ("楕円", 1)]);
    assert!(report.unread.is_empty(), "読まなかったのではない");
}

/// SPLINE の 210 は、平らな曲線の面の向き。座標は動かない。
#[test]
fn the_plane_of_a_spline_does_not_move_it() {
    let back = spline(S_CURVE, &(g(210, 0) + &g(220, 0) + &g(230, -1)));
    let tilted = spline(S_CURVE, &(g(210, 1) + &g(220, 0) + &g(230, 0)));
    let report = entities(&(spline(S_CURVE, "") + &back + &tilted));
    let shapes = shapes(&report);
    assert_eq!(shapes.len(), 3);
    assert!(shapes.iter().all(|s| *s == shapes[0]));
}

/// 値の壊れた曲線は、その 1 本だけ読まずに数え、ファイルは開ける。
#[test]
fn broken_curves_are_counted_and_the_rest_is_read() {
    let too_few_knots = spline(S_CURVE, "").replacen("40\n0\n", "", 1);
    let far = spline([(0.0, 0.0), (1e12, 0.0), (1.0, 1.0), (2.0, 0.0)], "");
    let not_a_number = spline(S_CURVE, &g(41, "x").repeat(4));
    let flat = g(0, "ELLIPSE") + &at(11, 0.0, 0.0) + &g(40, 1);
    let round = g(0, "ELLIPSE") + &at(10, 1.0, 2.0) + &at(11, 3.0, 0.0) + &g(40, 1);
    let report = entities(&(too_few_knots + &far + &not_a_number + &flat + &round));
    let [Geometry::Circle(circle)] = shapes(&report)[..] else {
        panic!("円だけのはず")
    };
    assert_eq!((circle.center, circle.radius), (p(1.0, 2.0), 3.0));
    let expected =
        "座標や大きさの値が壊れている図形 4 件は読み込みませんでした（自由曲線 3 件、楕円 1 件）";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(
        lost(&report),
        [("値の壊れた自由曲線", 3), ("値の壊れた楕円", 1)],
        "円になった楕円は、消えない"
    );
}

/// 画層表。名前と、色の番号。
fn layers(all: &[(&str, i32)]) -> String {
    let one = |(name, color): &(&str, i32)| g(0, "LAYER") + &g(2, name) + &g(70, 0) + &g(62, color);
    let all: String = all.iter().map(one).collect();
    section(
        "TABLES",
        &(g(0, "TABLE") + &g(2, "LAYER") + &all + &g(0, "ENDTAB")),
    )
}

fn block(name: &str, contents: &str) -> String {
    g(0, "BLOCK") + &g(2, name) + &g(70, 1) + &at(10, 0.0, 0.0) + contents + &g(0, "ENDBLK")
}

fn line(layer: &str, color: i32, x: f64) -> String {
    g(0, "LINE") + &g(8, layer) + &g(62, color) + &at(10, x, 0.0) + &at(11, x, 5.0)
}

/// `kind` の図形。絵は `block` に描いてある。
fn picture(kind: &str, block: &str, extra: &str) -> String {
    g(0, kind)
        + &g(100, "AcDbEntity")
        + &g(8, "DIM")
        + &g(62, 3)
        + &g(100, "x")
        + &g(2, block)
        + extra
}

fn insert(block: &str, extra: &str) -> String {
    g(0, "INSERT") + &g(8, "0") + &g(2, block) + &at(10, 0.0, 0.0) + extra
}

/// レイヤ DIM（色 5）・WALL（色 1）と、`blocks`・`entities` の図面を読む。
fn drawing(blocks: &str, entities: &str) -> ReadReport {
    let blocks = section("BLOCKS", blocks);
    let entities = section("ENTITIES", entities);
    let layers = layers(&[("0", 7), ("DIM", 5), ("WALL", 1)]);
    read_ok(&(layers + &blocks + &entities + &g(0, "EOF")))
}

/// 図形ごとの、レイヤの名前・色・グループの名前。
fn looks(report: &ReadReport) -> Vec<(String, ColorSpec, Option<String>)> {
    let doc = &report.document;
    let look = |e: &Entity| {
        let layer = doc.layers().get(e.layer).expect("あるレイヤ");
        let group = e.group.and_then(|id| doc.groups().get(id));
        (layer.name.clone(), e.color, group.map(|g| g.name.clone()))
    };
    doc.entities().iter().map(|(_, e)| look(e)).collect()
}

/// 寸法と表は、絵のブロックの線を、1 つずつのグループにして出す。コンポーネントは増えない。
#[test]
fn dimensions_and_tables_are_groups_of_lines() {
    // 1 本目は測った所の印も持つ。読めないが、寸法 1 件のうちなので、別には数えない。
    let note = g(0, "POINT") + &at(10, 1.0, 1.0);
    let blocks = block("*D1", &(line("0", 0, 1.0) + &line("0", 0, 2.0) + &note))
        + &block("*D2", &(line("0", 0, 30.0) + &line("0", 0, 40.0)))
        + &block("*T1", &(line("0", 0, 0.0) + &line("0", 0, 7.0)));
    // 表のマスの色（62）が、表の色より後ろにある。
    let table =
        at(10, 100.0, 50.0) + &at(11, 0.0, 1.0) + &g(2, "x") + &g(62, 1) + &at(10, 0.0, 0.0);
    let entities = picture("DIMENSION", "*D1", "")
        + &picture("ARC_DIMENSION", "*d2", &at(12, 0.0, 100.0))
        + &picture("ACAD_TABLE", "*T1", &table)
        + &picture("DIMENSION", "*D1", &(g(210, 0) + &g(220, 0) + &g(230, -1)));
    let report = drawing(&blocks, &entities);

    let ends: Vec<(Point2, Point2)> = shapes(&report)
        .iter()
        .map(|shape| match shape {
            Geometry::Line(l) => (l.a, l.b),
            _ => panic!("線分のはず: {shape:?}"),
        })
        .collect();
    let expected = [
        (p(1.0, 0.0), p(1.0, 5.0)),
        (p(2.0, 0.0), p(2.0, 5.0)),
        (p(30.0, 100.0), p(30.0, 105.0)),
        (p(40.0, 100.0), p(40.0, 105.0)),
        // 表は、置く所へ、横の向きを合わせて置く。
        (p(100.0, 50.0), p(95.0, 50.0)),
        (p(100.0, 57.0), p(95.0, 57.0)),
        // 裏から見た面に描いた寸法。
        (p(-1.0, 0.0), p(-1.0, 5.0)),
        (p(-2.0, 0.0), p(-2.0, 5.0)),
    ];
    assert_eq!(ends.len(), expected.len());
    for (got, want) in ends.iter().zip(expected) {
        assert!(
            is_zero_len(got.0.dist(want.0) + got.1.dist(want.1)),
            "{got:?} {want:?}"
        );
    }

    let names = [
        "寸法1", "寸法1", "寸法2", "寸法2", "表1", "表1", "寸法3", "寸法3",
    ];
    let own = |name: &str| {
        (
            "DIM".to_owned(),
            ColorSpec::Aci(AciColor(3)),
            Some(name.to_owned()),
        )
    };
    assert_eq!(looks(&report), names.map(own), "レイヤと色は、寸法のもの");
    assert!(report.document.definitions().is_empty());
    let expected = "寸法 3 件、表 1 件は、線と文字のまとまりにしました";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(lost(&report), [("寸法", 3), ("表", 1)]);
}

/// 絵の中身のレイヤと色。自分のものがあれば自分の、無ければ寸法のもの。
#[test]
fn the_parts_of_a_dimension_follow_it_where_they_did() {
    let nested = insert("ARROW", &(g(62, 0) + &g(41, 2.0)));
    let blocks = block(
        "*D1",
        &(line("0", 0, 1.0)
            + &line("0", 256, 2.0)
            + &line("WALL", 0, 3.0)
            + &line("WALL", 256, 4.0)
            + &line("WALL", 6, 5.0)
            + &nested
            + &insert("ARROW", "")),
    ) + &block("ARROW", &(line("0", 0, 6.0) + &line("WALL", 0, 7.0)));
    let colored = picture("DIMENSION", "*D1", "");
    let plain = colored.replace("62\n3\n", "62\n256\n");
    let of = |entities: &str| {
        let looks = looks(&drawing(&blocks, entities)).into_iter();
        looks
            .map(|(layer, color, _)| (layer, color))
            .collect::<Vec<_>>()
    };
    let aci = |n| ColorSpec::Aci(AciColor(n));
    let look = |(layer, color): (&str, ColorSpec)| (layer.to_owned(), color);
    let expected = [
        ("DIM", aci(3)),
        // レイヤ 0 の BYLAYER は、寸法のレイヤの色。
        ("DIM", ColorSpec::ByLayer),
        ("WALL", aci(3)),
        ("WALL", ColorSpec::ByLayer),
        ("WALL", aci(6)),
        // 横に伸ばして置いた矢印は、中身まで展開される。
        ("DIM", aci(3)),
        ("WALL", aci(3)),
        // 同じ比で置いた矢印は、部品のまま。
        ("DIM", ColorSpec::ByLayer),
    ];
    assert_eq!(of(&colored), expected.map(look));
    let expected = [
        ("DIM", ColorSpec::ByLayer),
        ("DIM", ColorSpec::ByLayer),
        // 寸法のレイヤの色。
        ("WALL", aci(5)),
        ("WALL", ColorSpec::ByLayer),
        ("WALL", aci(6)),
        ("DIM", ColorSpec::ByLayer),
        ("WALL", aci(5)),
        ("DIM", ColorSpec::ByLayer),
    ];
    assert_eq!(of(&plain), expected.map(look));
}

/// 縦横の倍率が違うブロック参照を展開しても、レイヤ 0 の中身は、置いた側のレイヤと色で出る。
#[test]
fn a_stretched_block_keeps_the_look_of_the_reference() {
    let blocks = block("DOOR", &(line("0", 256, 1.0) + &line("WALL", 256, 2.0)));
    let door = insert("DOOR", &(g(41, 2.0) + &g(62, 3))).replace("8\n0\n", "8\nDIM\n");
    let looks = looks(&drawing(&blocks, &door));
    let green = ColorSpec::Aci(AciColor(3));
    let expected = [("DIM", green), ("WALL", ColorSpec::ByLayer)];
    assert_eq!(
        looks,
        expected.map(|(layer, color)| (layer.to_owned(), color, None))
    );
}

/// ブロックの中の寸法は、そのコンポーネントの中身の線になる。
#[test]
fn a_dimension_inside_a_block_becomes_part_of_the_component() {
    let blocks = block("*D1", &(line("0", 0, 1.0) + &line("0", 0, 2.0)))
        + &block("PART", &picture("DIMENSION", "*D1", "")).replace("70\n1\n", "70\n0\n");
    let report = drawing(&blocks, &(insert("PART", "") + &insert("PART", "")));
    let doc = &report.document;
    assert_eq!((doc.definitions().len(), doc.entities().len()), (1, 2));
    let (_, part) = doc.definitions().iter().next().expect("1 つ");
    assert_eq!(part.entities.len(), 2);
    assert!(part.entities.iter().all(|e| e.group.is_none()));
    assert_eq!(lost(&report), [("寸法", 1)], "ファイルにある数");
}

/// 絵の無い寸法は、今までどおり読まずに数える。
#[test]
fn dimensions_without_a_picture_are_counted_as_not_read() {
    let blocks = block("*D1", "") + &block("*D2", &(g(0, "TEXT") + &g(1, " ")));
    let entities = picture("DIMENSION", "*D1", "")
        + &picture("DIMENSION", "*D2", "")
        + &picture("DIMENSION", "NOWHERE", "")
        + &g(0, "DIMENSION")
        + &picture("DIMENSION", "*D1", &at(12, f64::NAN, 0.0));
    let report = drawing(&blocks, &entities);
    assert!(report.document.entities().is_empty());
    let expected = [
        "読み込めない種類の図形は飛ばしました: 寸法 4 件",
        "座標や大きさの値が壊れている図形 1 件は読み込みませんでした（寸法 1 件）",
    ];
    assert_eq!(report.warnings, expected);
    assert_eq!(report.unread["DIMENSION"], 5);
}

/// 自分を指す寸法と、寸法・ブロック参照が互いを指す輪は、輪を閉じる 1 件だけを飛ばす。
#[test]
fn dimensions_that_refer_to_themselves_are_cut_once() {
    let own = |x| line("0", 0, x);
    // 自分を指す。
    let blocks = block(
        "*D1",
        &(own(1.0) + &picture("DIMENSION", "*D1", "") + &own(2.0)),
    );
    let report = drawing(&blocks, &picture("DIMENSION", "*D1", ""));
    assert_eq!(shapes(&report).len(), 2);
    let cycle = "循環参照になるブロック参照 1 件を読み込みませんでした（*D1）";
    assert!(
        report.warnings.iter().any(|w| w == cycle),
        "{:?}",
        report.warnings
    );

    // 寸法 → 参照 → 寸法。
    let blocks = block(
        "*D1",
        &(own(1.0) + &insert("A", "") + &insert("A", &g(41, 2.0))),
    ) + &block("A", &(own(2.0) + &picture("DIMENSION", "*D1", "")));
    // A は、名前のある部品。
    let blocks = blocks.replace("A\n70\n1\n", "A\n70\n0\n");
    for entities in [
        picture("DIMENSION", "*D1", ""),
        insert("A", ""),
        insert("A", &g(41, 3.0)),
        String::new(),
    ] {
        let report = drawing(&blocks, &entities);
        let cycles = report.warnings.iter().filter(|w| w.contains("循環参照"));
        assert_eq!(cycles.count(), 1, "{:?}", report.warnings);
        assert_eq!(report.document.entities().is_empty(), entities.is_empty());
    }
}

/// 寸法を何段も入れ子にした小さなファイルで、図形が掛け算で増え続けない。
#[test]
fn nested_dimensions_stop_at_the_limit() {
    let ten = |name: &str| picture("DIMENSION", name, "").repeat(10);
    let blocks: String = (1..=12)
        .map(|n| block(&format!("*D{n}"), &ten(&format!("*D{}", n - 1))))
        .collect();
    let blocks = block("*D0", &line("0", 0, 1.0)) + &blocks;
    let report = drawing(&blocks, &picture("DIMENSION", "*D12", ""));
    assert!(report.document.entities().len() <= 1_000_000);
    assert!(report.warnings.iter().any(|w| w.contains("打ち切り")));
}

/// 引き出し線の点。
fn leader(points: &[(f64, f64)], extra: &str) -> String {
    let points: String = points.iter().map(|&(x, y)| at(10, x, y)).collect();
    g(0, "LEADER") + &g(8, "0") + &g(62, 0) + &g(3, "Note") + extra + &points
}

/// ヘッダの変数 1 つ。
fn setting(name: &str, code: i32, value: impl std::fmt::Display) -> String {
    g(9, name) + &g(code, value)
}

/// 矢印の輪郭の、先・付け根の中央・付け根の幅。
fn arrow(shape: &Geometry) -> (Point2, Point2, f64) {
    let Geometry::Polyline(outline) = shape else {
        panic!("矢印のはず: {shape:?}")
    };
    let points: Vec<Point2> = outline.points().collect();
    assert!(outline.closed && points.len() == 3);
    let base = points[1].lerp(points[2], 0.5);
    (points[0], base, points[1].dist(points[2]))
}

/// 引き出し線は、折れ線と矢印のグループ。矢印の長さは、図形・スタイル・ヘッダの順に見て決まる。
#[test]
fn leaders_are_a_line_and_an_arrow() {
    let path = [(0.0, 0.0), (30.0, 0.0), (40.0, 10.0)];
    let header = setting("$DIMASZ", 40, 3) + &setting("$DIMSCALE", 40, 2);
    let style = |values: &str| {
        let style = g(0, "DIMSTYLE") + &g(2, "NOTE") + values;
        section(
            "TABLES",
            &(g(0, "TABLE") + &g(2, "DIMSTYLE") + &style + &g(0, "ENDTAB")),
        )
    };
    let own = |values: &str| g(1001, "ACAD") + &g(1000, "DSTYLE") + &g(1002, "{") + values;
    let read = |tables: &str, entity: &str| {
        let header = section("HEADER", &header);
        read_ok(&(header + tables + &section("ENTITIES", entity) + &g(0, "EOF")))
    };
    let own_size = own(&(g(1070, 176) + &g(1070, 1) + &g(1070, 41) + &g(1040, 1.5)));
    for (tables, extra, length) in [
        (String::new(), String::new(), 6.0),
        (style(&(g(40, 1) + &g(41, 5))), String::new(), 5.0),
        // 書いていないほうは、ヘッダの値。倍率 0 は、倍率ではない。
        (style(&g(41, 4)), String::new(), 8.0),
        (style(&(g(40, 0) + &g(41, 4))), String::new(), 4.0),
        (style(&(g(40, 1) + &g(41, 5))), own_size, 1.5),
    ] {
        let report = read(&tables, &(leader(&path, "") + &extra));
        let shapes = shapes(&report);
        let [Geometry::Polyline(line), triangle] = &shapes[..] else {
            panic!("折れ線と矢印のはず: {shapes:?}")
        };
        assert!(!line.closed && line.points().eq(path.map(|(x, y)| p(x, y))));
        let (tip, base, width) = arrow(triangle);
        assert_eq!((tip, base), (p(0.0, 0.0), p(length, 0.0)));
        assert!(is_zero_len(width - length / 3.0));
        let color = if extra.is_empty() {
            ColorSpec::ByLayer
        } else {
            ColorSpec::Aci(AciColor::RED)
        };
        let look = ("0".to_owned(), color, Some("引き出し線1".to_owned()));
        assert_eq!(looks(&report), [look.clone(), look]);
        let expected = "引き出し線 1 件は、線と文字のまとまりにしました";
        assert_eq!(report.warnings[0], expected);
        assert_eq!(lost(&report), [("引き出し線", 1)]);
    }

    // 矢印を付けないもの・最初の区間が短いもの・壊れた大きさ。1 本だけなら、グループにしない。
    let short = [(0.0, 0.0), (11.0, 0.0), (40.0, 10.0)];
    for (points, extra) in [
        (path, g(71, 0)),
        (short, g(71, 1)),
        (path, own(&(g(1070, 41) + &g(1040, "x")))),
    ] {
        let report = read("", &leader(&points, &extra));
        assert_eq!(looks(&report), [("0".to_owned(), ColorSpec::ByLayer, None)]);
    }
}

/// 曲線の引き出し線は、点を全部通る。
#[test]
fn a_curved_leader_passes_its_points() {
    let path = [(0.0, 0.0), (30.0, 10.0), (40.0, 40.0), (80.0, 45.0)];
    let report = entities(&leader(&path, &(g(71, 1) + &g(72, 1))));
    let shapes = shapes(&report);
    let Geometry::Polyline(curve) = &shapes[0] else {
        panic!("ポリラインのはず")
    };
    assert!(curve.has_bulge() && !curve.closed);
    for (x, y) in path {
        assert!(
            curve.points().any(|q| is_zero_len(q.dist(p(x, y)))),
            "{x} {y}"
        );
    }
    assert_eq!(shapes.len(), 2, "矢印");
}

/// 点が足りないか、値の壊れた引き出し線は、その 1 件だけ読まない。
#[test]
fn broken_leaders_are_counted() {
    let far = leader(&[(0.0, 0.0), (1e12, 0.0)], "");
    let not_a_number = leader(&[(0.0, 0.0), (f64::NAN, 0.0), (3.0, 3.0)], &g(72, 1));
    let one = leader(&[(1.0, 1.0)], "");
    let good = leader(&[(0.0, 0.0), (1.0, 1.0)], "");
    let report = entities(&(far + &not_a_number + &one + &leader(&[], "") + &good));
    assert_eq!(report.unread["LEADER"], 4);
    assert_eq!(
        lost(&report),
        [("値の壊れた引き出し線", 4), ("引き出し線", 1)]
    );
}

/// マルチ引き出し線。線が 2 本集まって、水平の部分から文字へ続く。
#[test]
fn the_lines_of_a_multileader_are_drawn() {
    let one = |points: &str| g(304, "LEADER_LINE{") + points + &g(91, 0) + &g(305, "}");
    let ends = at(10, 50.0, 20.0) + &at(11, 1.0, 0.0) + &g(90, 0) + &g(40, 8);
    let lines = one(&at(10, 0.0, 0.0)) + &one(&(at(10, 0.0, 40.0) + &at(10, 20.0, 40.0)));
    let leaders = g(302, "LEADER{") + &g(290, 1) + &ends + &lines + &g(303, "}");
    let context = |leaders: &str| {
        let head = g(300, "CONTEXT_DATA{") + &g(40, 9) + &at(10, 60.0, 20.0) + &g(140, 3);
        let text = g(290, 1) + &g(304, "note") + &at(11, 0.0, 0.0) + &at(12, 60.0, 20.0);
        head + &text + leaders + &g(301, "}")
    };
    let whole = |leaders: &str, style: &str| {
        let head = g(0, "MULTILEADER") + &g(100, "AcDbEntity") + &g(8, "0");
        head + &g(100, "AcDbMLeader") + &context(leaders) + &g(8, "x") + style
    };
    let points = |report: &ReadReport| {
        let line = |shape: &Geometry| match shape {
            Geometry::Line(l) => vec![(l.a.x, l.a.y), (l.b.x, l.b.y)],
            Geometry::Polyline(q) => q.points().map(|q| (q.x, q.y)).collect(),
            _ => panic!("線のはず: {shape:?}"),
        };
        shapes(report).iter().map(line).collect::<Vec<_>>()
    };

    let report = entities(&whole(&leaders, &(g(170, 1) + &g(291, 1))));
    let drawn = points(&report);
    assert_eq!(drawn.len(), 4, "線 2 本と、矢印 2 つ");
    assert_eq!(drawn[0], [(0.0, 0.0), (50.0, 20.0), (58.0, 20.0)]);
    assert_eq!(drawn[2], [(0.0, 40.0), (20.0, 40.0), (50.0, 20.0)]);
    assert_eq!(drawn[3][0], (0.0, 40.0), "矢印の先");
    let group = Some("引き出し線1".to_owned());
    assert!(looks(&report)
        .iter()
        .all(|look| look.0 == "0" && look.2 == group));

    // 水平の部分を付けないなら、どの線も文字の所までまっすぐ届く。曲線でも、そこで終わる。
    let report = entities(&whole(&leaders, &(g(170, 1) + &g(291, 0))));
    let drawn = points(&report);
    assert_eq!(drawn[0], [(0.0, 0.0), (58.0, 20.0)]);
    assert_eq!(drawn[2], [(0.0, 40.0), (20.0, 40.0), (58.0, 20.0)]);
    let report = entities(&whole(&leaders, &(g(170, 2) + &g(291, 1))));
    assert_eq!(points(&report)[2].last(), Some(&(58.0, 20.0)));
    // 線を出さないもの・文字だけのもの・組が途中で終わるもの。
    let cut = g(302, "LEADER{") + &ends + &g(304, "LEADER_LINE{");
    for (leaders, style) in [(&*leaders, 0), ("", 1), (&*cut, 1)] {
        let report = entities(&whole(leaders, &g(170, style)));
        assert!(report.document.entities().is_empty());
        assert_eq!(lost(&report), [("引き出し線", 1)]);
    }
}

/// 4 つの角。
fn corners(kind: &str, all: &[(f64, f64)], extra: &str) -> String {
    let all: String = (10..)
        .zip(all)
        .map(|(code, &(x, y))| at(code, x, y))
        .collect();
    g(0, kind) + &g(8, "0") + &all + extra
}

/// 図形を、点の並びと閉じているかで書く。
fn outlines(report: &ReadReport) -> Vec<(Vec<(f64, f64)>, bool)> {
    let one = |shape: &Geometry| match shape {
        Geometry::Line(l) => (vec![(l.a.x, l.a.y), (l.b.x, l.b.y)], false),
        Geometry::Polyline(q) => (q.points().map(|q| (q.x, q.y)).collect(), q.closed),
        // 塗りは、いつも閉じている。
        Geometry::Hatch(h) if h.fill == HatchFill::Solid && h.loops.len() == 1 => {
            let ring = h.loops[0].points();
            (ring.map(|q| (q.x, q.y)).collect(), true)
        }
        _ => panic!("線か塗りのはず: {shape:?}"),
    };
    shapes(report).iter().map(one).collect()
}

/// `SOLID` と `TRACE` は塗り。角は 1・2・4・3 の順につなぐ。つぶれて線になったものだけは、線にする。
#[test]
fn filled_shapes_are_filled() {
    let [a, b, c, d] = [(0.0, 0.0), (4.0, 0.0), (0.0, 3.0), (4.0, 3.0)];
    let back = g(210, 0) + &g(220, 0) + &g(230, -1);
    let report = entities(
        &(corners("SOLID", &[a, b, c, d], "")
            + &corners("TRACE", &[a, b, c, c], "")
            + &corners("SOLID", &[a, b, c], "")
            + &corners("SOLID", &[a, b, c, c], &back)
            + &corners("SOLID", &[a, b, a, b], "")),
    );
    let expected = [
        (vec![a, b, d, c], true),
        (vec![a, b, c], true),
        (vec![a, b, c], true),
        (vec![a, (-4.0, 0.0), c], true),
        (vec![a, b], false),
    ];
    assert_eq!(outlines(&report), expected);
    let is_hatch = |g: &&Geometry| matches!(g, Geometry::Hatch(_));
    assert_eq!(shapes(&report).iter().filter(is_hatch).count(), 4);
    let expected = "塗りつぶし 1 件は、輪郭だけを読み込みました";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(lost(&report), [("塗りつぶし", 1)]);
    // 書くと、同じ `SOLID` に戻る。
    let written = cad_core::dxf::write::write_to_string(&report.document);
    assert_eq!(written.text.matches("\nSOLID\n").count(), 4);
    assert!(!written.text.contains("*X"));
    assert_eq!(shapes(&read_ok(&written.text)), {
        // 塗りは、ほかの図形より先に書く。
        shapes(&report)
    });

    // 点につぶれたもの・角の足りないもの・値の壊れたもの。
    let report = entities(
        &(corners("SOLID", &[a, a, a, a], "")
            + &corners("SOLID", &[a, b], "")
            + &corners("SOLID", &[a, (f64::NAN, 0.0), c], "")
            + &corners("TRACE", &[a, (1e12, 0.0), c], "")),
    );
    assert_eq!(lost(&report), [("値の壊れた塗りつぶし", 4)]);
}

/// 面は、上から見た辺。見えない辺は描かない。
#[test]
fn faces_are_drawn_as_their_visible_edges() {
    let [a, b, c, d] = [(0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)];
    let face = |all: &[(f64, f64)], hidden: i32| corners("3DFACE", all, &g(70, hidden));
    let report = entities(
        &(face(&[a, b, c, d], 0)
            + &face(&[a, b, c, c], 0)
            // 横から見た面は、線になる。
            + &face(&[a, b, b, a], 0)
            // 2 つ目と 4 つ目の辺が見えない。
            + &face(&[a, b, c, d], 0b1010)
            + &face(&[a, b, c, d], 0b1111)),
    );
    let expected = [
        (vec![a, b, c, d], true),
        (vec![a, b, c], true),
        (vec![a, b], false),
        (vec![a, b], false),
        (vec![c, d], false),
    ];
    assert_eq!(outlines(&report), expected);
    let expected = [
        "読み込めない種類の図形は飛ばしました: 立体や面 1 件",
        "立体や面 4 件は、上から見た辺の線にしました",
    ];
    assert_eq!(report.warnings, expected);
    assert_eq!(lost(&report), [("立体や面", 4), ("立体や面", 1)]);
}

/// 作図線は、作図線のまま読む。片側だけのもの（RAY）は、今ある図形で表せない。
#[test]
fn construction_lines_stay_construction_lines() {
    let line = |kind: &str, dx: f64, dy: f64, dz: f64| {
        g(0, kind) + &at(10, 5.0, 6.0) + &at(11, dx, dy) + &g(31, dz)
    };
    // 斜め上へ伸びるものは、向きの長さが 1 より短く見える。
    let entities = entities(
        &(line("XLINE", 0.0, 0.5, 0.8)
            + &line("XLINE", 0.0, 0.0, 1.0)
            + &line("XLINE", f64::NAN, 0.0, 0.0)
            + &line("RAY", 1.0, 0.0, 0.0)),
    );
    let [Geometry::Xline(line)] = shapes(&entities)[..] else {
        panic!("作図線 1 本のはず")
    };
    assert_eq!((line.origin, line.direction), (p(5.0, 6.0), Vec2::Y));
    let expected = "読み込めない種類の図形は飛ばしました: 作図線 1 件、片側だけの作図線 1 件";
    assert_eq!(entities.warnings[0], expected);
    // そのまま読めていても、上書きすると長い線分になるので、読めなかったものとは分けて数える。
    let each = entities.lost.iter();
    let each: Vec<_> = each.map(|l| (&*l.name, l.count, l.is_drawn)).collect();
    let expected = [
        ("作図線", 1, false),
        ("片側だけの作図線", 1, false),
        ("作図線", 1, true),
        ("値の壊れた作図線", 1, false),
    ];
    assert_eq!(each, expected);
    assert_eq!(entities.warnings.len(), 2, "{:?}", entities.warnings);
}

/// 塗りの矢印を持つ寸法は、寸法 1 件。塗りつぶしとしては数えない。
#[test]
fn arrows_inside_a_dimension_belong_to_it() {
    let arrow = corners("SOLID", &[(0.0, 0.0), (3.0, 1.0), (3.0, -1.0)], "");
    let blocks = block("*D1", &(line("0", 0, 1.0) + &arrow));
    let report = drawing(&blocks, &picture("DIMENSION", "*D1", ""));
    assert_eq!(report.document.entities().len(), 2);
    assert_eq!(lost(&report), [("寸法", 1)]);
    assert_eq!(report.warnings.len(), 1);
}

fn with_handle(entity: &str, handle: &str) -> String {
    entity.replacen("8\n", &format!("5\n{handle}\n8\n"), 1)
}

/// まとまり（GROUP）は読まない。黙って落とさず、中の図形が 2 つ以上あるものを数える。
#[test]
fn groups_are_said_to_be_lost() {
    let entities: String = ["A1", "A2", "A3"]
        .map(|handle| with_handle(&line("0", 1, 0.0), handle))
        .concat();
    let group = |members: &[&str]| {
        let members: String = members.iter().map(|m| g(340, m)).collect();
        g(0, "GROUP") + &g(5, "F0") + &g(330, "A1") + &g(300, "") + &members
    };
    // 1 つしか残らないもの・空のものは、まとまりではない。
    let groups = group(&["A1", "a2"]) + &group(&["A3", "BB"]) + &group(&[]) + &group(&["0", "x"]);
    let text = section("ENTITIES", &entities) + &section("OBJECTS", &groups) + &g(0, "EOF");
    let report = read_ok(&text);
    let expected =
        "グループ 1 件は、まとまりを読み込みませんでした（中の図形は、1 つずつ選べます）";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(lost(&report), [("グループ", 1)]);
}

/// 切り抜いて表示するブロック参照は、切り抜かずに全部を出していると知らせる。
#[test]
fn clipped_references_are_said_to_be_shown_whole() {
    let references: String = ["B1", "B2", "B3"]
        .map(|handle| with_handle(&insert("DOOR", ""), handle))
        .concat();
    // 参照 → 拡張辞書 → ACAD_FILTER の辞書 → 切り抜き。
    let dictionary = |handle: &str, owner: &str| {
        let reactor = g(102, "{ACAD_REACTORS") + &g(330, "99") + &g(102, "}");
        g(0, "DICTIONARY") + &g(5, handle) + &reactor + &g(330, owner)
    };
    let filter = |owner: &str, is_on: i32| {
        g(0, "SPATIAL_FILTER") + &g(5, "E9") + &g(330, owner) + &g(71, is_on)
    };
    let objects = dictionary("C1", "B1")
        + &dictionary("D1", "C1")
        + &filter("D1", 1)
        // 切り抜きを切ってあるもの。
        + &filter("D2", 0)
        + &dictionary("D2", "C2")
        + &dictionary("C2", "B2")
        // 持ち主のいないもの。
        + &filter("77", 1);
    let blocks = section("BLOCKS", &block("DOOR", &line("0", 1, 0.0)));
    let entities = section("ENTITIES", &references);
    let report = read_ok(&(blocks + &entities + &section("OBJECTS", &objects) + &g(0, "EOF")));
    assert_eq!(report.document.entities().len(), 3);
    let expected = "切り抜いて表示するブロック参照 1 件は、切り抜かずに全部を表示しています";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(lost(&report), [("ブロック参照の切り抜き", 1)]);
}

/// 線にして読んだものは、上書きしても線が残る。同じ種類の、読めなかったものとは分けて数える。
#[test]
fn lost_shapes_say_whether_their_lines_are_in_the_drawing() {
    let blocks = block("*D1", &line("0", 0, 1.0));
    let read = picture("DIMENSION", "*D1", "");
    let missing = picture("DIMENSION", "*D9", "");
    let flat = g(0, "SOLID") + &at(10, 0.0, 0.0) + &at(11, 5.0, 0.0) + &at(12, 0.0, 0.0);
    let of = |entities: &str| {
        let report = drawing(&blocks, entities);
        let lost = report.lost.iter();
        lost.map(|l| (l.name.clone(), l.count, l.is_drawn))
            .collect::<Vec<_>>()
    };
    let dimension = |count, is_drawn| ("寸法".to_owned(), count, is_drawn);
    let fill = ("塗りつぶし".to_owned(), 1, true);
    assert_eq!(of(&(read.repeat(2) + &flat)), [dimension(2, true), fill]);
    let apart = [dimension(1, false), dimension(1, true)];
    assert_eq!(of(&(read + &missing)), apart);
}

/// 引き出し線の色は、スタイルに色が書いていなければ、引き出し線のもの。ヘッダの色（これから描く寸法の色）では
/// 塗り替えない。
#[test]
fn the_header_color_does_not_repaint_leaders_with_a_style() {
    let leader = |style: &str| {
        let points = at(10, 0.0, 0.0) + &at(10, 30.0, 0.0);
        g(0, "LEADER") + &g(8, "0") + &g(62, 3) + &g(3, style) + &g(71, 0) + &points
    };
    let header = section("HEADER", &setting("$DIMCLRD", 70, 178));
    let style = |name: &str, values: &str| g(0, "DIMSTYLE") + &g(2, name) + values;
    let styles = style("PLAIN", "") + &style("RED", &g(176, 1));
    let tables = g(0, "TABLE") + &g(2, "DIMSTYLE") + &styles + &g(0, "ENDTAB");
    let leaders = leader("plain") + &leader("Red") + &leader("NONE");
    let entities = section("ENTITIES", &leaders);
    let report = read_ok(&(header + &section("TABLES", &tables) + &entities + &g(0, "EOF")));
    let colors = report.document.entities().iter().map(|(_, e)| e.color);
    let expected = [3, 1, 178].map(|n| ColorSpec::Aci(AciColor(n)));
    assert_eq!(colors.collect::<Vec<_>>(), expected);
}

/// 色や面の向きの値が壊れていても、ファイルは開ける（ADR-0070 の決定 4）。
#[test]
fn a_broken_color_or_plane_does_not_refuse_the_file() {
    let no_color = spline(S_CURVE, &g(62, "red"));
    let no_plane = spline(S_CURVE, &g(210, "x"));
    let endless = g(0, "SOLID") + &at(10, 0.0, 0.0) + &at(11, 1.0, 0.0) + &at(12, 0.0, 1.0);
    let report = entities(&(no_color + &no_plane + &endless + &g(230, "inf")));
    let doc = &report.document;
    let colors: Vec<ColorSpec> = doc.entities().iter().map(|(_, e)| e.color).collect();
    assert_eq!(colors, [ColorSpec::ByLayer; 2], "色の無いものと同じ");
    let expected = [("自由曲線", 2), ("値の壊れた塗りつぶし", 1)];
    assert_eq!(lost(&report), expected);

    // 線や円でも同じ。線・3D のポリライン・自由曲線は、ワールド座標なので、面の向きが読めなくても形は変わらない。
    let red_line = line("0", 1, 0.0).replace("62\n1\n", "62\nred\n") + &g(210, "x");
    let circle = g(0, "CIRCLE") + &at(10, 0.0, 0.0) + &g(40, 1);
    let polyline = |flags: i32| {
        let vertex = |x: f64| g(0, "VERTEX") + &at(10, x, 0.0);
        let head = g(0, "POLYLINE") + &g(70, flags) + &g(230, "?");
        head + &vertex(0.0) + &vertex(1.0) + &g(0, "SEQEND")
    };
    let shapes = red_line + &polyline(8) + &polyline(0) + &circle + &circle + &g(220, "1,5,0");
    let report = entities(&shapes);
    let doc = &report.document;
    let entities: Vec<&Entity> = doc.entities().iter().map(|(_, e)| e).collect();
    assert!(entities.iter().all(|e| e.color == ColorSpec::ByLayer));
    let geoms: Vec<&Geometry> = entities.iter().map(|e| &e.geom).collect();

    assert!(
        matches!(
            geoms[..],
            [
                Geometry::Line(_),
                Geometry::Polyline(_),
                Geometry::Circle(_)
            ]
        ),
        "{geoms:?}"
    );
    let expected = [("値の壊れた図形", 2)];
    assert_eq!(lost(&report), expected);

    // 形を決める値は、今までどおり、場所を言って断る。
    let text = section("ENTITIES", &(g(0, "CIRCLE") + &g(40, "big")));
    let err = read::read_from_str(&(text + &g(0, "EOF"))).expect_err("読めない");
    assert!(err.to_string().contains("グループコード 40"), "{err}");
}

/// 寸法や表の絵の中で欠けた線は、黙って消えない。文字や、値 0 の倍率のほかの知らせとは別に、件数を 1 行で言う。
#[test]
fn pictures_with_missing_lines_are_said() {
    let good = line("0", 0, 0.0);
    let far = line("0", 0, 1e12);
    let tilted = g(0, "CIRCLE") + &at(10, 0.0, 0.0) + &g(40, 1) + &g(210, 1) + &g(230, 0);
    let xref = g(0, "BLOCK") + &g(2, "XREF") + &g(70, 4) + &at(10, 0.0, 0.0) + &g(0, "ENDBLK");
    let huge = insert("ARROW", &(g(70, 32767) + &g(71, 32767)));
    let text = g(0, "MTEXT") + &g(40, 1) + &g(1, "12");
    let missing = [
        insert("NOWHERE", ""),
        insert("XREF", ""),
        huge,
        far,
        tilted,
        insert("ARROW", &g(10, 1e12)),
        // 絵の中の絵。
        picture("DIMENSION", "*D0", ""),
    ];
    let mut blocks = xref + &block("ARROW", &good);
    let mut dimensions = String::new();
    for (i, body) in missing.iter().enumerate() {
        blocks += &block(&format!("*D{i}"), &(good.clone() + body));
        dimensions += &picture("DIMENSION", &format!("*D{i}"), "");
    }
    blocks += &(block("*D90", &(good.clone() + &text)) + &block("*T1", &(good + &missing[0])));
    dimensions += &(picture("DIMENSION", "*D90", "") + &picture("ACAD_TABLE", "*T1", ""));
    let report = drawing(&blocks, &dimensions);
    let expected = [
        "寸法 8 件、表 1 件は、線と文字のまとまりにしました",
        "寸法 7 件、表 1 件は、中の線や文字の一部を読み込めませんでした（外部参照・壊れた値など）",
    ];
    assert_eq!(report.warnings, expected);
}
