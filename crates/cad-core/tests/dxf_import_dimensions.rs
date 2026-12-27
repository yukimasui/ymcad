//! DXF の寸法を、寸法の図形として読むこと（Issue #9、ADR-0085）。

use cad_core::command::{AddEntities, DefineComponent, MoveEntities, SetDrawingSettings};
use cad_core::dimension::{ArrowShape, TextPlace};
use cad_core::dxf::read::{self, ReadReport};
use cad_core::dxf::write;
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Point2, Vec2};
use cad_core::settings::DrawingSettings;
use cad_core::{
    ColorSpec, DimShape, DimStyle, Dimension, Document, Entity, Geometry, Instance, LayerId,
    Placement,
};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

// ---- ymcad が書いたファイル ----------------------------------------------------

fn boxed(dim: &Dimension) -> Entity {
    Entity::new(Geometry::Dimension(Box::new(dim.clone())), LayerId::ZERO)
}

fn drawing(dims: &[Dimension]) -> Document {
    let mut doc = Document::new();
    let entities = dims.iter().map(boxed).collect();
    doc.apply(Box::new(AddEntities::many("DIM", entities)))
        .unwrap();
    doc
}

fn dimensions(doc: &Document) -> Vec<Dimension> {
    let geoms = doc.entities().iter().map(|(_, e)| &e.geom);
    let dims = geoms.filter_map(|g| match g {
        Geometry::Dimension(d) => Some((**d).clone()),
        _ => None,
    });
    dims.collect()
}

fn reopened(doc: &Document) -> ReadReport {
    let report = write::write_to_string(doc);
    read::read_from_bytes(&report.bytes()).expect("読める").0
}

/// 画面に出るもの（線・矢印・文字）が、同じ所にあるか。
fn looks_the_same(a: &Dimension, b: &Dimension) -> bool {
    let points = |d: &Dimension| -> Vec<Point2> {
        let parts = d.parts();
        let lines = parts.lines.iter().flat_map(|l| [l.a, l.b]);
        let fills = parts.fills.iter().flat_map(|f| f.outline(0.1));
        let arcs = parts.arcs.iter();
        let arcs = arcs.flat_map(|a| [a.start_point(), a.point_at(0.5), a.end_point()]);
        lines.chain(fills).chain(arcs).collect()
    };
    let (x, y) = (points(a), points(b));
    let [s, t] = [a, b].map(|d| d.parts().text);
    // 角度の寸法は、測る点の順が入れ替わることがある。
    let is_inside = |x: &[Point2], y: &[Point2]| x.iter().all(|p| y.iter().any(|q| p.eq_tol(*q)));
    s.content == t.content
        && s.position.eq_tol(t.position)
        && eq_len(s.height, t.height)
        && eq_angle(s.rotation, t.rotation)
        && x.len() == y.len()
        && is_inside(&x, &y)
        && is_inside(&y, &x)
}

fn width(x: f64, length: f64) -> DimShape {
    DimShape::Linear {
        a: p(x, 0.0),
        b: p(x + length, 3.0),
        angle: Some(0.0),
        line_at: p(x, 10.0),
    }
}

/// 全部の種類。
fn kinds() -> [DimShape; 6] {
    let center = p(1.0, 2.0);
    let angular = |arc_at| DimShape::Angular {
        vertex: p(0.0, 0.0),
        a: p(20.0, 0.0),
        b: p(3.0, 20.0),
        arc_at,
    };
    [
        width(0.0, 1234.5),
        DimShape::Linear {
            a: p(0.0, 0.0),
            b: p(30.0, 40.0),
            angle: None,
            line_at: p(-8.0, 6.0),
        },
        DimShape::Radius {
            center,
            on: p(31.0, 22.0),
        },
        DimShape::Diameter {
            center,
            on: p(31.0, 22.0),
        },
        angular(p(15.0, 15.0)),
        angular(p(-15.0, -15.0)),
    ]
}

/// ymcad が書いた寸法は、開き直しても寸法のまま。値も位置も見た目も、絵には出ない設定も変わらない。
#[test]
fn our_own_dimensions_come_back_as_they_were() {
    let mut dims = Vec::new();
    for shape in kinds() {
        for (n, arrow) in (0u8..).zip(ArrowShape::ALL) {
            let mut dim = Dimension::new(shape, DimStyle::default());
            dim.style.arrow = arrow;
            dims.push(dim.clone());
            dim.style = DimStyle {
                text_height: 3.0,
                arrow_size: 1.7,
                ext_offset: 0.0,
                scale: 0.3,
                decimals: n,
                angle_decimals: n + 1,
                trim_zeros: n % 2 == 0,
                thousands: true,
                measure_factor: 2.0,
                ..dim.style
            };
            dim.text = Some("4-<> {穴}\nあけ".to_owned());
            dims.push(dim.clone());
            dim.text_at = Some(p(17.0, 31.0));
            dims.push(dim);
        }
    }
    // 測る点の間が狭く、矢印が外を向くもの。
    dims.push(Dimension::new(width(0.0, 4.0), DimStyle::default()));
    // 線の間の文字も。動かしたもの・狭いものを混ぜる。
    for text_place in [TextPlace::Between, TextPlace::Level] {
        for scale in [0.3, 1.0, 4.0, 20.0] {
            for shape in kinds() {
                let style = DimStyle {
                    text_place,
                    scale,
                    ..DimStyle::default()
                };
                let dim = Dimension::new(shape, style);
                dims.push(dim.clone());
                dims.push(dim.with_text_moved(Vec2::new(3.0, 2.0)));
            }
        }
    }
    let doc = drawing(&dims);
    let report = reopened(&doc);
    assert_eq!(report.warnings, Vec::<String>::new());
    assert_eq!(report.lost, []);
    let after = dimensions(&report.document);
    assert_eq!(after.len(), dims.len());
    for (before, after) in dims.iter().zip(&after) {
        assert!(looks_the_same(before, after), "{before:?}\n{after:?}");
        assert_eq!(before.style, after.style);
        assert_eq!(before.text_at.is_some(), after.text_at.is_some());
    }
    // もう 1 回書いても、寸法のまま。
    assert_eq!(
        dimensions(&reopened(&report.document).document).len(),
        dims.len()
    );
}

/// 絵に出ない設定を書いていない、前の版の ymcad のファイルも、見た目の同じ寸法で開く。
#[test]
fn files_from_older_versions_keep_their_look() {
    let dims: Vec<Dimension> = kinds()
        .into_iter()
        .zip(
            [ArrowShape::Oblique, ArrowShape::Dot, ArrowShape::Open]
                .into_iter()
                .cycle(),
        )
        .map(|(shape, arrow)| {
            let style = DimStyle {
                arrow,
                decimals: 3,
                thousands: true,
                ..DimStyle::default()
            };
            Dimension::new(shape, style)
        })
        .collect();
    let text = write::write_to_string(&drawing(&dims)).text;
    let rows: Vec<&str> = text.lines().collect();
    let old = rows
        .chunks(2)
        .filter(|pair| !matches!(pair[0].trim(), "1001" | "1070"));
    let old: String = old
        .map(|pair| format!("{}\n{}\n", pair[0], pair[1]))
        .collect();
    assert_ne!(old.len(), text.len());
    let after = dimensions(&read_ok(&old).document);
    assert_eq!(after.len(), dims.len());
    for (before, after) in dims.iter().zip(&after) {
        assert!(looks_the_same(before, after), "{before:?}\n{after:?}");
    }
}

/// 開いた図面でこれから置く寸法も、その図面の寸法と同じ見た目になる。寸法が無ければ決めない。
#[test]
fn new_dimensions_follow_the_ones_in_the_file() {
    let scaled = |scale| DimStyle {
        scale,
        ..DimStyle::default()
    };
    let dims = [50.0, 100.0, 100.0].map(|scale| Dimension::new(width(0.0, 9000.0), scaled(scale)));
    let mut doc = drawing(&dims);
    // 図面の設定は、DXF に書く所が無い。
    let settings = DrawingSettings {
        dim_style: Some(scaled(7.0)),
    };
    doc.apply(Box::new(SetDrawingSettings::new("DIM", settings)))
        .unwrap();
    // 値の倍率は、詳細図の寸法のもの。次の寸法には掛けない。
    let detail = DimStyle {
        measure_factor: 0.2,
        ..scaled(5.0)
    };
    let details = [1000.0, 2000.0].map(|x| Dimension::new(width(x, 900.0), detail));
    let detailed = reopened(&drawing(&details)).document;
    assert_eq!(detailed.settings().dim_style, Some(scaled(5.0)));
    assert_eq!(dimensions(&detailed)[0].label(), "180");

    let mut opened = reopened(&doc).document;
    assert_eq!(opened.settings().dim_style, Some(scaled(100.0)));
    assert!(!opened.is_dirty());
    assert_eq!(
        opened.undo().unwrap(),
        None,
        "開いただけなら、取り消すものは無い"
    );
    assert_eq!(
        reopened(&Document::new()).document.settings().dim_style,
        None
    );
}

// ---- ほかの CAD のファイル -----------------------------------------------------

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// 点 1 つ。`code` は x のグループコード。
fn at(code: i32, x: f64, y: f64) -> String {
    g(code, x) + &g(code + 10, y)
}

fn section(name: &str, body: &str) -> String {
    g(0, "SECTION") + &g(2, name) + body + &g(0, "ENDSEC")
}

fn read_ok(text: &str) -> ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

/// `styles` の表と `blocks` のある図面。
fn file(styles: &str, blocks: &str, entities: &str) -> ReadReport {
    let table = g(0, "TABLE") + &g(2, "DIMSTYLE") + styles + &g(0, "ENDTAB");
    read_ok(
        &(section("TABLES", &table)
            + &section("BLOCKS", blocks)
            + &section("ENTITIES", entities)
            + &g(0, "EOF")),
    )
}

fn block(name: &str, body: &str) -> String {
    g(0, "BLOCK") + &g(2, name) + &g(70, 1) + &at(10, 0.0, 0.0) + body + &g(0, "ENDBLK")
}

fn line(from: (f64, f64), to: (f64, f64)) -> String {
    g(0, "LINE") + &g(8, "0") + &at(10, from.0, from.1) + &at(11, to.0, to.1)
}

/// 文字の高さ 2.5、斜線の矢印（長さ 2）、桁は 1 つ。
fn style(name: &str, extra: &str) -> String {
    let sizes = [
        (41, 2.0),
        (42, 1.0),
        (44, 1.5),
        (140, 2.5),
        (142, 1.0),
        (147, 0.5),
    ];
    let sizes: String = sizes.map(|(code, v)| g(code, v)).concat();
    g(0, "DIMSTYLE") + &g(2, name) + &sizes + &g(77, 1) + &g(271, 1) + extra
}

/// (`x`, 0) から幅 40 の寸法。
fn dim_40(x: f64, block: &str, extra: &str) -> String {
    let points = at(10, x + 40.0, 10.0) + &at(13, x, 0.0) + &at(14, x + 40.0, 0.0);
    g(0, "DIMENSION") + &g(8, "0") + &g(2, block) + &g(3, "S") + &g(70, 0) + &points + extra
}

/// `dim_40` の絵。`value` は文字、`lift` は文字を上げる量。
fn picture_40(x: f64, value: &str, lift: f64) -> String {
    let tick = |x: f64| line((x - 1.0, 9.0), (x + 1.0, 11.0));
    let text = g(0, "MTEXT") + &at(10, x + 20.0, 11.75 + lift) + &g(40, 2.5) + &g(71, 5);
    line((x, 1.0), (x, 11.5))
        + &line((x + 40.0, 1.0), (x + 40.0, 11.5))
        + &line((x, 10.0), (x + 40.0, 10.0))
        + &tick(x)
        + &tick(x + 40.0)
        + &text
        + &g(8, "0")
        + &g(1, value)
}

fn count(report: &ReadReport) -> usize {
    dimensions(&report.document).len()
}

/// 絵と同じに見える寸法だけを、寸法にする。値・文字の場所・線・色のどれかが違えば、絵のまま。
#[test]
fn only_dimensions_that_match_their_picture_become_dimensions() {
    let one = |picture: &str, extra: &str| {
        file(
            &style("S", ""),
            &block("*D1", picture),
            &dim_40(0.0, "*D1", extra),
        )
    };
    let same = one(&picture_40(0.0, "40", 0.0), "");
    assert_eq!(count(&same), 1);
    assert_eq!(same.warnings, Vec::<String>::new());
    assert_eq!(same.lost, []);
    assert!(same.document.groups().is_empty());

    let whole = picture_40(0.0, "40", 0.0);
    let without_a_line = whole.replacen(&line((0.0, 1.0), (0.0, 11.5)), "", 1);
    assert_ne!(whole, without_a_line);
    for (why, picture) in [
        ("値", picture_40(0.0, "41", 0.0)),
        ("小数点", picture_40(0.0, "40,0", 0.0)),
        ("分数", picture_40(0.0, "3'-4\"", 0.0)),
        ("線が無い", without_a_line),
        ("線が多い", whole.clone() + &line((50.0, 0.0), (60.0, 0.0))),
        (
            "塗った矢印",
            whole.clone()
                + &g(0, "SOLID")
                + &at(10, 0.0, 10.0)
                + &at(11, 2.0, 10.2)
                + &at(12, 2.0, 9.8),
        ),
        ("色", whole + &g(62, 3)),
    ] {
        let report = one(&picture, "");
        assert_eq!(count(&report), 0, "{why}");
        assert_eq!(report.document.groups().iter().count(), 1, "{why}");
        assert_eq!(
            report.warnings,
            ["寸法 1 件は、線と文字のまとまりにしました"]
        );
    }
    // 幅を縮めた字は、寸法の図形では表せない。
    let narrow = |factor: f64| {
        let text = g(0, "TEXT") + &g(8, "0") + &at(10, 0.0, 0.0) + &at(11, 20.0, 11.75);
        let text = text + &g(40, 2.5) + &g(41, factor) + &g(72, 1) + &g(73, 2) + &g(1, "40");
        let whole = picture_40(0.0, "40", 0.0);
        let lines = &whole[..whole.find("0\nMTEXT").unwrap()];
        count(&one(&(lines.to_owned() + &text), ""))
    };
    assert_eq!([narrow(1.0), narrow(0.6)], [1, 0]);
    // 動かした文字は、動かした所にある。
    let moved = one(&picture_40(0.0, "40", 9.0), "");
    let moved = &dimensions(&moved.document)[0];
    assert!(moved.parts().text.position.dist(p(20.0, 20.75)) < 0.25);
}

/// 線の間に文字を置いた `dim_40` の絵。`half` は、文字の真ん中から線の切れ目まで。
fn split_picture_40(half: f64) -> String {
    let whole = picture_40(0.0, "40", -1.75);
    let ends = [(0.0, 20.0 - half), (20.0 + half, 40.0)];
    let split = ends.map(|(from, to)| line((from, 10.0), (to, 10.0)));
    let out = whole.replacen(&line((0.0, 10.0), (40.0, 10.0)), &split.concat(), 1);
    assert_ne!(out, whole);
    out
}

/// 線の間の文字も、寸法として読む。水平に置くかは、スタイルから決まる（水平な線では、絵は同じ）。
#[test]
fn text_between_the_line_is_read_as_such() {
    let open = |styles: &str, picture: &str| {
        // 先に書いてある方を読む。
        let style = style("S", "").replacen("77\n1\n", styles, 1);
        let report = file(&style, &block("*D1", picture), &dim_40(0.0, "*D1", ""));
        let dims = dimensions(&report.document);
        dims.first().map(|d| (d.style.text_place, d.text_at))
    };
    let text = Dimension::new(width(0.0, 40.0), DimStyle::default()).parts();
    let half = 0.5 * text.text.layout().width() + 0.5;
    let between = g(77, 0) + &g(73, 0);
    let level = g(77, 0);
    let split = split_picture_40(half);
    assert_eq!(open(&between, &split), Some((TextPlace::Between, None)));
    assert_eq!(open(&level, &split), Some((TextPlace::Level, None)));
    // スタイルと違っても、絵のとおりにする。
    let above = open(&between, &picture_40(0.0, "40", 0.0));
    assert_eq!(above, Some((TextPlace::Above, None)));
    let by_picture = open(&g(77, 1), &split);
    assert_eq!(by_picture, Some((TextPlace::Between, None)));
    // 切れ目の広さは、字の幅の違いの分だけ違ってよい。
    for more in [-0.4, 1.2] {
        let split = split_picture_40(half + more);
        assert_eq!(open(&level, &split), Some((TextPlace::Level, None)));
    }
    // 切れずに文字を貫く線は、線の上の文字を動かしたもの。大きく切れているものは、絵のまま。
    let crossed = open(&level, &picture_40(0.0, "40", -1.75));
    assert_eq!(crossed.map(|(place, _)| place), Some(TextPlace::Above));
    assert_eq!(open(&level, &split_picture_40(half + 2.0)), None);

    // 絵が無ければ、スタイルのとおり。どれも書いていなければ、CAD の初期値で、線の間に水平。
    for (styles, place) in [
        (g(77, 1), TextPlace::Above),
        (between, TextPlace::Between),
        (level, TextPlace::Level),
        (String::new(), TextPlace::Level),
        (g(77, 0) + &g(73, 1), TextPlace::Level),
        (g(77, 1) + &g(73, 1), TextPlace::Above),
    ] {
        let style = style("S", "").replacen("77\n1\n", &styles, 1);
        let dims = dimensions(&file(&style, "", &dim_40(0.0, "*D1", "")).document);
        assert_eq!(dims[0].style.text_place, place, "{styles}");
    }
}

/// 切れ目のずれを許すのは、寸法線の上だけ。文字のすぐそばでも、矢印や寸法線の違うものは絵のまま。
#[test]
fn only_the_cut_of_the_line_may_differ() {
    // 幅 3 の寸法に、高さ 2.5 の 1 文字。文字と矢印と補助線が、どれも近い。
    let shape = DimShape::Linear {
        a: p(0.0, 0.0),
        b: p(3.0, 0.0),
        angle: Some(0.0),
        line_at: p(3.0, 10.0),
    };
    let points = at(10, 3.0, 10.0) + &at(13, 0.0, 0.0) + &at(14, 3.0, 0.0);
    let dim = g(0, "DIMENSION") + &g(8, "0") + &g(2, "*D1") + &g(3, "S") + &g(70, 0) + &points;
    let text = g(0, "MTEXT") + &at(10, 1.5, 10.0) + &g(40, 2.5) + &g(71, 5) + &g(8, "0");
    let text = text + &g(1, "3");
    // `gap` は文字と線の離れ。
    let open = |place: TextPlace, gap: f64, heads: &str, sides: [bool; 2]| {
        let codes = match place {
            TextPlace::Between => g(77, 0) + &g(73, 0) + &g(74, 0),
            _ => g(77, 0),
        };
        let style = style("S", "").replacen("77\n1\n", &codes, 1);
        let style = style.replacen("142\n1\n", "142\n0.5\n", 1);
        let style = style.replacen("147\n0.5\n", &g(147, gap), 1);
        let own = Dimension::new(
            shape,
            DimStyle {
                text_place: place,
                text_height: 2.5,
                text_gap: gap,
                arrow: ArrowShape::Oblique,
                arrow_size: 1.0,
                ..DimStyle::default()
            },
        );
        let half = 0.5 * own.parts().text.layout().width() + gap;
        assert!(half < 1.4, "線の残る幅: {half}");
        let ends = [(0.0, 1.5 - half), (1.5 + half, 3.0)];
        let lines = ends.iter().zip(sides).filter(|(_, is_there)| *is_there);
        let lines: String = lines
            .map(|((from, to), _)| line((*from, 10.0), (*to, 10.0)))
            .collect();
        let sides = [0.0, 3.0].map(|x| line((x, 1.0), (x, 11.5))).concat();
        let picture = sides + &lines + heads + &text;
        let report = file(&style, &block("*D1", &picture), &dim);
        let dims = dimensions(&report.document);
        dims.first().map(|d| (d.style.text_place, d.style.arrow))
    };
    let tick = |x: f64, up: f64| line((x - 0.5, 10.0 - up), (x + 0.5, 10.0 + up));
    let right = tick(0.0, 0.5) + &tick(3.0, 0.5);
    let wrong = tick(0.0, -0.5) + &tick(3.0, -0.5);
    let crossed = right.clone() + &wrong;
    let both = [true, true];
    for place in [TextPlace::Between, TextPlace::Level] {
        let same = Some((place, ArrowShape::Oblique));
        assert_eq!(open(place, 0.2, &right, both), same);
        let bare = Some((place, ArrowShape::None));
        assert_eq!(open(place, 0.2, "", both), bare, "矢印が無い");
        assert_eq!(open(place, 0.2, &wrong, both), None, "逆向き {place:?}");
        assert_eq!(open(place, 0.2, &crossed, both), None, "×印 {place:?}");
        let stray = right.clone() + &line((0.4, 10.0), (0.4, 9.55));
        assert_eq!(open(place, 0.2, &stray, both), None, "余計な線 {place:?}");
        let one = [true, false];
        assert_eq!(open(place, 0.0, &right, one), None, "片側だけ {place:?}");
        // 離れが 0 でも、文字を貫く線は、線の間の文字ではない。
        let through = right.clone() + &line((0.0, 10.0), (3.0, 10.0));
        let read = open(place, 0.0, &through, both).map(|(place, _)| place);
        assert!(!matches!(read, Some(TextPlace::Between | TextPlace::Level)));
    }
}

/// CAD の開いた矢印は、6 分の 1 の傾き。ymcad のものより細くても、寸法として読む。
#[test]
fn the_slender_open_arrow_of_cad_is_accepted() {
    let head = |x: f64, back: f64, slope: f64| {
        let side = 2.5 * slope;
        line((x, 10.0), (x + back, 10.0 + side)) + &line((x, 10.0), (x + back, 10.0 - side))
    };
    let open = |slope: f64| {
        let whole = picture_40(0.0, "40", 0.0);
        let heads = [(0.0, 2.5), (40.0, -2.5)];
        let picture = heads.iter().fold(whole, |picture, (x, back)| {
            let tick = line((x - 1.0, 9.0), (x + 1.0, 11.0));
            picture.replacen(&tick, &head(*x, *back, slope), 1)
        });
        // 矢印は、文字と同じ大きさ。
        let style = style("S", "").replacen("41\n2\n", "41\n2.5\n", 1);
        let report = file(&style, &block("*D1", &picture), &dim_40(0.0, "*D1", ""));
        dimensions(&report.document).first().map(|d| d.style.arrow)
    };
    assert_eq!(open(1.0 / 6.0), Some(ArrowShape::Open));
    assert_eq!(open(1.0 / 8.0), None);
}

/// 上書きと、文字の前後に付ける字。寸法ごとに違う見た目を、そのまま持つ。
#[test]
fn each_dimension_keeps_its_own_style() {
    let own =
        |body: &str| g(1001, "ACAD") + &g(1000, "DSTYLE") + &g(1002, "{") + body + &g(1002, "}");
    // 測った長さの 25 倍。
    let factor = own(&(g(1070, 144) + &g(1040, 25.0)));
    let blocks = block("*D1", &picture_40(0.0, "40", 0.0))
        + &block("*D2", &picture_40(100.0, "1000", 0.0))
        + &block("*D3", &picture_40(200.0, "4-40 穴", 0.0));
    let dims = dim_40(0.0, "*D1", "")
        + &dim_40(100.0, "*D2", &factor)
        + &dim_40(200.0, "*D3", &g(1, "4-<> 穴"));
    let report = file(&style("S", ""), &blocks, &dims);
    let dims = dimensions(&report.document);
    let labels: Vec<String> = dims.iter().map(Dimension::label).collect();
    assert_eq!(labels, ["40", "1000", "4-40 穴"]);
    assert!(eq_len(dims[1].style.measure_factor, 25.0));
    assert_eq!(dims[2].text.as_deref(), Some("4-<> 穴"));
}

/// 一部だけが寸法になったら、両方の数を知らせる。上書きで失うのは、線と文字になったものだけ。
#[test]
fn the_notice_tells_how_many_became_dimensions() {
    let blocks = block("*D1", &picture_40(0.0, "40", 0.0))
        + &block("*D2", &picture_40(100.0, "1'-4\"", 0.0));
    let dims = dim_40(0.0, "*D1", "") + &dim_40(100.0, "*D2", "");
    let report = file(&style("S", ""), &blocks, &dims);
    assert_eq!(
        report.warnings,
        ["寸法 1 件は、線と文字のまとまりにしました（ほかの寸法 1 件は、寸法として読み込みました）"]
    );
    let lost: Vec<(&str, usize)> = report.lost.iter().map(|l| (&*l.name, l.count)).collect();
    assert_eq!(lost, [("寸法", 1)]);
}

/// 絵の無いファイルの寸法も出る。値の書き方が分からないもの（フィートなど）は、読めない種類のまま。
#[test]
fn dimensions_without_a_picture_are_drawn() {
    let plain = file(&style("S", ""), "", &dim_40(0.0, "*D1", ""));
    assert_eq!(count(&plain), 1);
    assert_eq!(dimensions(&plain.document)[0].label(), "40.0");
    assert_eq!(plain.warnings, Vec::<String>::new());
    let feet = file(&style("S", &g(277, 4)), "", &dim_40(0.0, "*D1", ""));
    assert!(feet.document.entities().is_empty());
    assert_eq!(feet.unread["DIMENSION"], 1);

    // 2 本の線の間の角度。弧の点（16）のある側を測る。
    let lines = at(13, 0.0, 0.0) + &at(14, 20.0, 0.0) + &at(15, 0.0, 5.0) + &at(10, 0.0, 20.0);
    let angle = |x, y| {
        let dim = g(0, "DIMENSION") + &g(3, "S") + &g(70, 2) + &lines + &at(16, x, y);
        dimensions(&file(&style("S", ""), "", &dim).document)[0].clone()
    };
    assert_eq!(angle(10.0, 10.0).label(), "90°");
    let other_side = angle(-10.0, 10.0);
    assert!(other_side.bbox().min.x < -9.0 && other_side.bbox().max.x < 9.0);
}

/// 絵が無いとき、寸法の図形で表せない指定のあるものは、値や形を黙って変えずに、読めない種類として数える。
#[test]
fn dimensions_that_would_change_are_not_read_without_a_picture() {
    // 測る長さは 40.25。
    let dim = |extra: &str| dim_40(0.0, "*D1", extra).replace("14\n40\n", "14\n40.25\n");
    let open = |styles: &str, extra: &str| file(&style("S", styles), "", &dim(extra));
    for (why, styles, extra) in [
        ("斜めの補助線", String::new(), g(52, "30.0")),
        ("回した文字", String::new(), g(53, "45.5")),
        ("値の丸め", g(45, "0.5"), String::new()),
        ("古い版の単位", g(270, 4), String::new()),
        ("新しい版の単位", g(270, 2) + &g(277, 4), String::new()),
        ("小数点", g(278, 44), String::new()),
        ("先頭の 0", g(78, 4) + &g(144, 0.01), String::new()),
        ("動かした場所が無い", String::new(), g(70, 128)),
        ("寸法拘束", String::new(), g(8, "*ADSK_CONSTRAINTS")),
        ("寸法拘束", String::new(), g(8, "ADSK_CONSTRAINTS")),
    ] {
        // 先に書いてある方を読むので、上書きする組は前に置く。
        let extra_first = dim("").replacen("DIMENSION\n", &format!("DIMENSION\n{extra}"), 1);
        let report = file(&style("S", &styles), "", &extra_first);
        assert!(report.document.entities().is_empty(), "{why}");
        assert_eq!(report.unread["DIMENSION"], 1, "{why}");
        assert_eq!(report.document.settings().dim_style, None, "{why}");
    }
    for (styles, extra, label) in [
        ("", g(52, "0.0") + &g(53, "0.0"), "40.3"),
        (
            &*(g(45, "0.0") + &g(270, 4) + &g(277, 2)),
            String::new(),
            "40.3",
        ),
        (&*g(270, 2), String::new(), "40.3"),
        // 測った値を出さないなら、小数点の字は関わらない。
        (&*g(278, 44), g(1, "2.5 穴"), "2.5 穴"),
    ] {
        let dims = dimensions(&open(styles, &extra).document);
        assert_eq!(dims.len(), 1, "{styles}{extra}");
        assert_eq!(dims[0].label(), label);
    }
    // 小数点の出ない値なら、小数点の字は関わらない。
    let whole = file(
        &style("S", &(g(278, 44) + &g(78, 8))),
        "",
        &dim_40(0.0, "*D1", ""),
    );
    assert_eq!(dimensions(&whole.document)[0].label(), "40");
}

/// スタイルに書いていない値は、CAD の初期値。長さは 4 桁、角度は 0 桁、文字の高さは 0.18。ヘッダの値は、スタイルの
/// 無い寸法だけに使う。
#[test]
fn values_the_file_leaves_out_are_the_ones_cad_starts_with() {
    let header = section(
        "HEADER",
        &(g(9, "$DIMDEC") + &g(70, 1) + &g(9, "$DIMRND") + &g(40, "0.0")),
    );
    let open = |styles: &str, header: &str, name: &str| {
        let table = g(0, "TABLE") + &g(2, "DIMSTYLE") + styles + &g(0, "ENDTAB");
        let report = read_ok(
            &(header.to_owned()
                + &section("TABLES", &table)
                + &section("ENTITIES", &dim_40(0.0, "*D1", "").replace("3\nS\n", name))
                + &g(0, "EOF")),
        );
        dimensions(&report.document).pop()
    };
    let bare = g(0, "DIMSTYLE") + &g(2, "S");
    let dim = open(&bare, &header, "3\nS\n").unwrap();
    assert_eq!(dim.label(), "40.0000");
    assert_eq!(dim.style.angle_decimals, 0);
    assert!(eq_len(dim.style.text_height, 0.18));
    for name in ["", "3\nStandard\n"] {
        assert_eq!(open("", &header, name).unwrap().label(), "40.0");
        assert!(open("", &header.replace("0.0", "0.5"), name).is_none());
    }
    // 名前で指したスタイルが無ければ、値の書き方が分からない。
    assert!(open("", &header, "3\nS\n").is_none());
}

/// 絵が無くても、動かした文字は、動かした所（11）が真ん中になる。
#[test]
fn text_moved_in_the_file_stays_there_without_a_picture() {
    let moved = at(11, 90.0, 30.0);
    let dim = dim_40(0.0, "*D1", &moved).replace("70\n0\n", "70\n128\n");
    let middle = |dim: &Dimension| {
        let text = dim.parts().text;
        let line = &text.layout().lines[0];
        text.to_model(line.origin + Vec2::new(line.width, text.height) * 0.5)
    };
    let report = file(&style("S", ""), "", &dim);
    assert!(middle(&dimensions(&report.document)[0]).dist(p(90.0, 30.0)) < 0.01);

    // 3 倍で置いたブロックの中なら、3 倍の所。
    let part = g(0, "BLOCK") + &g(2, "PART") + &at(10, 0.0, 0.0) + &dim + &g(0, "ENDBLK");
    let insert = g(0, "INSERT") + &g(2, "PART") + &at(10, 0.0, 0.0) + &g(41, 3) + &g(42, 3);
    let doc = file(&style("S", ""), &part, &(insert + &g(50, 90))).document;
    let (_, entity) = doc.entities().iter().next().unwrap();
    let Geometry::Instance(instance) = &entity.geom else {
        panic!("インスタンスのはず");
    };
    let shown = cad_core::component::resolve(instance, doc.definitions());
    let [Geometry::Dimension(dim)] = &shown[..] else {
        panic!("寸法 1 つのはず");
    };
    assert!(middle(dim).dist(p(-90.0, 270.0)) < 0.01);
}

/// 縦横の倍率が違うブロック参照の中で寸法にならなかったものは、ファイルにある数だけ知らせる。
#[test]
fn dimensions_lost_in_a_stretched_block_are_counted_once() {
    let insert =
        |x: f64, sy: f64| g(0, "INSERT") + &g(2, "PART") + &at(10, x, 0.0) + &g(41, 1) + &g(42, sy);
    let part =
        |dims: &str| g(0, "BLOCK") + &g(2, "PART") + &at(10, 0.0, 0.0) + dims + &g(0, "ENDBLK");
    let picture = block("*D1", &picture_40(0.0, "40", 0.0));
    let drawn = part(&dim_40(0.0, "*D1", ""));
    let bare = part(&dim_40(0.0, "*D9", ""));
    let lost = |report: &ReadReport| -> Vec<(String, usize, bool)> {
        let dims = report.lost.iter().filter(|l| l.name == "寸法");
        dims.map(|l| (l.name.clone(), l.count, l.is_drawn))
            .collect()
    };
    for inserts in [
        insert(0.0, 2.0),
        insert(0.0, 2.0) + &insert(100.0, 3.0),
        insert(0.0, 2.0) + &insert(100.0, 1.0),
    ] {
        let report = file(&style("S", ""), &(picture.clone() + &drawn), &inserts);
        assert_eq!(lost(&report), [("寸法".to_owned(), 1, true)]);
        let notice = "寸法 1 件は、線と文字のまとまりにしました";
        assert!(
            report.warnings.iter().any(|w| w == notice),
            "{:?}",
            report.warnings
        );
        assert_eq!(report.unread.get("DIMENSION"), None);

        let report = file(&style("S", ""), &bare, &inserts);
        assert_eq!(lost(&report), [("寸法".to_owned(), 1, false)]);
        assert_eq!(report.unread["DIMENSION"], 1);
        let notice = "読み込めない種類の図形は飛ばしました: 寸法 1 件";
        assert!(
            report.warnings.iter().any(|w| w == notice),
            "{:?}",
            report.warnings
        );
    }
    let same = file(&style("S", ""), &bare, &insert(0.0, 1.0));
    assert_eq!(lost(&same), []);
}

/// ブロックの中の寸法。1 つの倍率で置いたものは、置いた絵と同じ値と大きさの寸法になる。いろいろな倍率で
/// 置いたもの・縦横の倍率が違うものは、どれも同じ値の絵なので、線と文字のまま。
#[test]
fn dimensions_in_blocks_show_what_the_file_shows() {
    let insert = |x: f64, sx: f64, sy: f64| {
        g(0, "INSERT") + &g(2, "PART") + &at(10, x, 0.0) + &g(41, sx) + &g(42, sy)
    };
    let blocks = block("*D1", &picture_40(0.0, "40", 0.0));
    let part = g(0, "BLOCK") + &g(2, "PART") + &at(10, 0.0, 0.0);
    let blocks = blocks + &part + &dim_40(0.0, "*D1", "") + &g(0, "ENDBLK");
    let open = |inserts: &str| file(&style("S", ""), &blocks, inserts);
    // 画面に出る文字の、中身・高さ・種類。
    let shown = |report: &ReadReport| -> Vec<(String, f64, bool)> {
        let doc = &report.document;
        let geoms = doc.entities().iter().flat_map(|(_, e)| match &e.geom {
            Geometry::Instance(i) => cad_core::component::resolve(i, doc.definitions()),
            other => vec![other.clone()],
        });
        let texts = geoms.filter_map(|g| match g {
            Geometry::Dimension(d) => Some((d.label(), d.parts().text.height, true)),
            Geometry::Text(t) => Some((t.content, t.height, false)),
            _ => None,
        });
        texts.collect()
    };
    let large = open(&(insert(0.0, 3.0, 3.0) + &insert(500.0, 3.0, 3.0)));
    assert_eq!(shown(&large), vec![("40".to_owned(), 7.5, true); 2]);
    let both = shown(&open(&(insert(0.0, 1.0, 1.0) + &insert(500.0, 2.0, 2.0))));
    assert_eq!(
        both,
        [("40".to_owned(), 2.5, false), ("40".to_owned(), 5.0, false)]
    );
    let stretched = shown(&open(&insert(0.0, 1.0, 2.0)));
    assert_eq!(stretched.len(), 1);
    assert!(!stretched[0].2);
    // 絵が無くても同じ。いろいろな倍率で置いたものは、どの値を出すかが決まらない。
    let bare = part.clone() + &dim_40(0.0, "*D1", "") + &g(0, "ENDBLK");
    let large = file(&style("S", ""), &bare, &insert(0.0, 3.0, 3.0));
    assert_eq!(shown(&large), [("40.0".to_owned(), 7.5, true)]);
    let two = insert(0.0, 1.0, 1.0) + &insert(500.0, 2.0, 2.0);
    let both = file(&style("S", ""), &bare, &two);
    assert_eq!(shown(&both), []);
    assert_eq!(both.unread["DIMENSION"], 1);
    // 置いていないブロックは、そのままの大きさ。
    let unused = open("");
    let definition = unused.document.definitions().iter().next().unwrap().1;
    assert!(matches!(
        definition.entities[..],
        [Entity {
            geom: Geometry::Dimension(_),
            ..
        }]
    ));
}

/// 壊れた値・自分を指す絵・深い入れ子でも落ちず、図面を壊さない。
#[test]
fn broken_dimensions_do_not_break_the_drawing() {
    let good = picture_40(0.0, "40", 0.0);
    let to_self = block("*D1", &dim_40(0.0, "*D1", ""));
    let insert = |name: &str| g(0, "INSERT") + &g(2, name) + &at(10, 0.0, 0.0);
    let loops = block("*D1", &(good.clone() + &insert("A")))
        + &block("A", &insert("B").repeat(100))
        + &block("B", &insert("A").repeat(100));
    let dim = dim_40(0.0, "*D1", "");
    for (blocks, dim) in [
        (to_self, dim.clone()),
        (loops, dim.clone()),
        (block("*D1", &good.repeat(500)), dim.clone()),
        (block("*D1", &good), dim.replace("40\n", "nan\n")),
        (String::new(), dim.replace("40\n", "nan\n")),
        (String::new(), dim.replace("40\n", "1e300\n")),
        (String::new(), dim.replace("40\n", "0\n") + &g(1, " ")),
    ] {
        let report = file(&style("S", ""), &blocks, &dim);
        assert_eq!(count(&report), 0, "{:?}", report.warnings);
        let bbox = report.document.bbox();
        assert!(bbox.is_empty() || bbox.max.x.is_finite() && bbox.max.x < 1000.0);
    }
    // 見た目の値が壊れていても、大きさ 0 の文字や矢印は作らない。
    for code in [40, 41, 140, 144] {
        for value in ["nan", "-1", "0", "1e300"] {
            let broken = style("S", "") + &g(code, value);
            file(&broken, "", &dim_40(0.0, "*D1", ""));
        }
    }
}

/// 開いた寸法は、ふつうの寸法として動く。ブロック参照の中でない寸法の値は、動かしても変わらない。
#[test]
fn a_dimension_from_a_file_can_be_edited() {
    let blocks = block("*D1", &picture_40(0.0, "40", 0.0));
    let mut doc = file(&style("S", ""), &blocks, &dim_40(0.0, "*D1", "")).document;
    let ids: Vec<_> = doc.entities().ids().collect();
    let step = Vec2::new(5.0, 0.0);
    doc.apply(Box::new(MoveEntities::new("MOVE", ids, step)))
        .unwrap();
    let moved = &dimensions(&doc)[0];
    assert_eq!(moved.label(), "40");
    assert!(moved.parts().text.position.dist(p(25.0, 11.75)) < 0.25);
}

/// 反転して置いたコンポーネントの中の寸法も、寸法のまま。
#[test]
fn mirrored_components_keep_their_dimensions() {
    let mut doc = Document::new();
    let dim = Dimension::new(width(0.0, 50.0), DimStyle::default());
    let define = DefineComponent::new("C", "PART", Point2::ORIGIN, vec![boxed(&dim)]);
    doc.apply(Box::new(define)).unwrap();
    let id = doc.definitions().by_name("PART").unwrap();
    for (x, turn, scale) in [(0.0, 0.0, 1.0), (300.0, 0.4, 2.0)] {
        let place = Placement::new(p(x, 0.0), turn, scale, true).unwrap();
        let geom = Geometry::Instance(Instance::new(id, place));
        let entity = Entity::new(geom, LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("INSERT", entity)))
            .unwrap();
    }
    let shown = |doc: &Document| -> Vec<Dimension> {
        let entities = doc.entities().iter();
        let parts = entities.flat_map(|(_, e)| match &e.geom {
            Geometry::Instance(i) => cad_core::component::resolve(i, doc.definitions()),
            _ => Vec::new(),
        });
        let dims = parts.filter_map(|g| match g {
            Geometry::Dimension(d) => Some(*d),
            _ => None,
        });
        dims.collect()
    };
    let (before, after) = (shown(&doc), shown(&reopened(&doc).document));
    assert_eq!(after.len(), 2);
    for (before, after) in before.iter().zip(&after) {
        assert!(looks_the_same(before, after), "{before:?}\n{after:?}");
    }
}

/// 色とレイヤは、絵のもの。絵が無ければ、寸法線の色。
#[test]
fn the_color_comes_from_the_picture() {
    let red = picture_40(0.0, "40", 0.0).replace("8\n0\n", "8\n0\n62\n1\n");
    let report = file(
        &style("S", ""),
        &block("*D1", &red),
        &dim_40(0.0, "*D1", ""),
    );
    let (_, entity) = report.document.entities().iter().next().unwrap();
    assert!(matches!(entity.geom, Geometry::Dimension(_)));
    assert_eq!(entity.color, ColorSpec::Aci(cad_core::AciColor(1)));

    for (number, color) in [
        (0, ColorSpec::Aci(cad_core::AciColor(3))),
        (5, ColorSpec::Aci(cad_core::AciColor(5))),
        (256, ColorSpec::ByLayer),
    ] {
        let dim = dim_40(0.0, "*D1", &g(62, 3));
        let report = file(&style("S", &g(176, number)), "", &dim);
        let (_, entity) = report.document.entities().iter().next().unwrap();
        assert_eq!(entity.color, color, "{number}");
    }
}
