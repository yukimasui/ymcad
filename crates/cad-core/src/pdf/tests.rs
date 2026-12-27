//! 紙に置いた図形の場所と大きさ、PDF の構造。画像にして測るのは `tools/validate_pdf.py`。

use std::f64::consts::TAU;

use super::*;
use crate::command::{AddEntities, AddLayer, DefineComponent, InsertInstance, SetLayerProperties};
use crate::component::Placement;
use crate::dimension::{DimShape, DimStyle, Dimension};
use crate::geom::tolerance::eq_len;
use crate::geom::{
    Aabb, Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2, Xline,
};
use crate::layer::LineType;
use crate::{AciColor, ColorSpec, Document, Entity, Geometry, LayerId, Text};

const A3: Paper = Paper::new(420.0, 297.0);
const FULL_SIZE: Zoom = Zoom::Fixed(Ratio::new(1.0, 1.0));
const PEN: Pen = Pen {
    width: 0.18,
    ink: Ink::Black,
};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Line(Line::new(p(x0, y0), p(x1, y1)))
}

fn doc_of(shapes: impl IntoIterator<Item = Geometry>) -> Document {
    let mut doc = Document::new();
    let entities = shapes.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("ADD", entities.collect())))
        .unwrap();
    doc
}

fn add_layer(doc: &mut Document, name: &str, color: u8) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name.to_owned(), AciColor(color))))
        .unwrap();
    doc.layers().by_name(name).unwrap()
}

/// 図面の全体を、A3 横の真ん中に余白 10mm で置く。
fn place(doc: &Document, zoom: Zoom) -> Placed {
    Placed::new(doc.shown_bbox(), A3, 10.0, zoom, true).unwrap()
}

fn sheet(doc: &Document, zoom: Zoom) -> Sheet {
    Sheet::new(doc, place(doc, zoom), PEN, false)
}

/// 道のりの点（制御点は除く）。
fn stops(mark: &Mark) -> Vec<Point2> {
    let stop = |step: &Step| match step {
        Step::Move(p) | Step::Line(p) | Step::Curve(_, _, p) => Some(*p),
        Step::Close => None,
    };
    mark.path.iter().filter_map(stop).collect()
}

/// ベジエを細かくたどった点。
fn along_curves(mark: &Mark) -> Vec<Point2> {
    let mut at = Point2::ORIGIN;
    let mut points = Vec::new();
    for step in &mark.path {
        match *step {
            Step::Move(p) | Step::Line(p) => at = p,
            Step::Curve(a, b, end) => {
                for i in 0..=16 {
                    let t = f64::from(i) / 16.0;
                    let (ab, bc, cd) = (at.lerp(a, t), a.lerp(b, t), b.lerp(end, t));
                    points.push(ab.lerp(bc, t).lerp(bc.lerp(cd, t), t));
                }
                at = end;
            }
            Step::Close => {}
        }
    }
    points
}

fn assert_near(a: Point2, b: Point2) {
    assert!(eq_len(a.x, b.x) && eq_len(a.y, b.y), "{a:?} と {b:?}");
}

// ---- 置く場所 ----

/// 受け入れ基準: 1:1 の 100mm の線が、紙の上で 100mm。真ん中に置く。
#[test]
fn a_100mm_line_is_100mm_on_paper_at_full_size() {
    let doc = doc_of([line(1000.0, 500.0, 1100.0, 500.0)]);
    let sheet = sheet(&doc, FULL_SIZE);
    assert_eq!(sheet.marks.len(), 1);
    let ends = stops(&sheet.marks[0]);
    assert_near(ends[0], p(160.0, 148.5));
    assert_near(ends[1], p(260.0, 148.5));
}

#[test]
fn a_ratio_scales_the_drawing() {
    let doc = doc_of([line(0.0, 0.0, 5000.0, 0.0)]);
    let sheet = sheet(&doc, Zoom::Fixed(Ratio::new(1.0, 50.0)));
    let ends = stops(&sheet.marks[0]);
    assert!(eq_len(ends[0].dist(ends[1]), 100.0), "{ends:?}");
}

/// 紙に合わせると、余白の内側いっぱいになる。きつい向きで決まる。
#[test]
fn fitting_fills_the_paper_inside_the_margin() {
    let fit = |w: f64, h: f64| {
        let area = Aabb::new(p(3.0, 4.0), p(3.0 + w, 4.0 + h));
        Placed::new(area, A3, 10.0, Zoom::Fit, true).unwrap()
    };
    assert!(eq_len(fit(800.0, 10.0).factor, 0.5));
    assert!(eq_len(fit(10.0, 554.0).factor, 0.5));
    // 高さが 0 でも、横で決まる。
    assert!(eq_len(fit(800.0, 0.0).factor, 0.5));
    assert_eq!(fit(800.0, 10.0).fitting, Fitting::Inside);
}

/// 図に合わせた紙は、長いほうの辺が決めた長さで、縁の線も切れない。
#[test]
fn a_paper_around_the_drawing_has_only_the_margin() {
    let around = |w: f64, h: f64, zoom| {
        let area = Aabb::new(p(3.0, 4.0), p(3.0 + w, 4.0 + h));
        Placed::around(area, zoom, 160.0, 2.0, 1.0)
    };
    // 余白 2mm ずつと、線の太さの半分ずつ。
    for (w, h) in [(310.0, 100.0), (100.0, 310.0), (310.0, 310.0)] {
        let placed = around(w, h, Zoom::Fit).unwrap();
        let paper = placed.paper;
        assert!(eq_len(placed.factor, 0.5), "{placed:?}");
        assert!(eq_len(paper.width, w / 2.0 + 5.0) && eq_len(paper.height, h / 2.0 + 5.0));
        assert_near(placed.origin, p(2.5, 2.5));
        assert_eq!(placed.fitting, Fitting::Inside);
    }
    // 尺度を決めれば、紙の大きさが変わる。
    let scaled = around(310.0, 100.0, FULL_SIZE).unwrap();
    assert!(eq_len(scaled.paper.width, 315.0) && eq_len(scaled.paper.height, 105.0));
    // 1 本線でも紙になり、線は真ん中を通る。
    let thin = around(310.0, 0.0, Zoom::Fit).unwrap();
    assert!(eq_len(thin.paper.height, 10.0) && eq_len(thin.origin.y, 5.0));
    assert_eq!(thin.fitting, Fitting::Inside);

    // 細長い図も、短いほうの辺が紙に使える大きさを割らない。
    for ratio in [200.0, 1.0e6] {
        for (w, h) in [(310.0, 310.0 / ratio), (310.0 / ratio, 310.0)] {
            let placed = around(w, h, Zoom::Fit).unwrap();
            let sides = [placed.paper.width, placed.paper.height];
            assert!(sides.iter().all(|side| Paper::SIDE.contains(side)));
            assert!(eq_len(sides[0].max(sides[1]), 160.0) && eq_len(placed.factor, 0.5));
            assert_eq!(placed.fitting, Fitting::Inside);
            assert!(placed
                .paper
                .rect()
                .contains(placed.area_on_paper().center()));
        }
    }

    // 点 1 つは、尺度を決めれば置ける。
    assert_eq!(around(0.0, 0.0, Zoom::Fit), Err(PlaceError::NoSize));
    let dot = around(0.0, 0.0, FULL_SIZE).unwrap();
    assert_eq!(
        (dot.paper, dot.origin),
        (Paper::new(10.0, 10.0), p(5.0, 5.0))
    );
    let empty = Placed::around(Aabb::EMPTY, Zoom::Fit, 160.0, 2.0, 0.25);
    assert_eq!(empty, Err(PlaceError::Empty));
    let endless = around(f64::MAX, f64::MAX, FULL_SIZE);
    assert!(endless.is_err());
    assert_eq!(around(6000.0, 10.0, FULL_SIZE), Err(PlaceError::Paper));
    let area = Aabb::new(p(0.0, 0.0), p(10.0, 10.0));
    let tight = Placed::around(area, Zoom::Fit, 160.0, 80.0, 0.25);
    assert_eq!(tight, Err(PlaceError::Margin));
}

#[test]
fn without_centering_the_drawing_sits_at_the_margin_corner() {
    let at = |size: f64| {
        let area = Aabb::new(p(-5.0, -5.0), p(size - 5.0, 20.0));
        let placed = Placed::new(area, A3, 10.0, FULL_SIZE, false).unwrap();
        (placed.origin, placed.fitting)
    };
    assert_eq!(at(100.0), (p(10.0, 10.0), Fitting::Inside));
    // 余白にかかる大きさなら、紙に収まる所まで寄せる。
    assert_eq!(at(415.0), (p(5.0, 10.0), Fitting::OverMargin));
    assert_eq!(at(500.0), (p(0.0, 10.0), Fitting::OverPaper));
}

#[test]
fn the_reason_is_returned_when_it_cannot_be_placed() {
    let place = |area, paper, margin, zoom| Placed::new(area, paper, margin, zoom, true);
    let dot = Aabb::new(p(1.0, 1.0), p(1.0, 1.0));
    let square = Aabb::new(p(0.0, 0.0), p(10.0, 10.0));
    let huge = Aabb::new(p(-f64::MAX, 0.0), p(f64::MAX, 1.0));
    let zero = Zoom::Fixed(Ratio::new(0.0, 1.0));
    let cases = [
        (place(Aabb::EMPTY, A3, 10.0, Zoom::Fit), PlaceError::Empty),
        (place(dot, A3, 10.0, Zoom::Fit), PlaceError::NoSize),
        (place(huge, A3, 10.0, Zoom::Fit), PlaceError::TooLarge),
        (
            place(Aabb::UNBOUNDED, A3, 10.0, Zoom::Fit),
            PlaceError::TooLarge,
        ),
        (place(square, A3, 148.5, Zoom::Fit), PlaceError::Margin),
        (place(square, A3, f64::NAN, Zoom::Fit), PlaceError::Margin),
        (place(square, A3, 10.0, zero), PlaceError::Ratio),
        (
            place(square, Paper::new(0.0, 100.0), 0.0, Zoom::Fit),
            PlaceError::Paper,
        ),
    ];
    for (result, expected) in cases {
        assert_eq!(result.unwrap_err(), expected);
    }
    // 点 1 つでも、尺度を決めれば置ける。
    assert!(place(dot, A3, 10.0, FULL_SIZE).is_ok());
}

#[test]
fn the_paper_turns_to_the_side_that_fits() {
    let a4 = PAPERS[0].1;
    let wide = Aabb::new(p(0.0, 0.0), p(20.0, 10.0));
    let tall = Aabb::new(p(0.0, 0.0), p(10.0, 20.0));
    assert_eq!(a4.turned_for(wide), Paper::new(297.0, 210.0));
    assert_eq!(a4.turned_for(tall), a4);
}

#[test]
fn the_suggested_ratio_is_the_largest_round_one_that_fits() {
    let cases = [
        (1.0 / 47.3, "1:50"),
        (1.0 / 50.0, "1:50"),
        (0.9, "1:2"),
        (1.0, "1:1"),
        (3.7, "2:1"),
        (270.0, "200:1"),
        (1.0 / 1500.0, "1:2000"),
        (1.0 / 60_000.0, "1:100000"),
    ];
    for (factor, expected) in cases {
        let suggested = suggest(factor).unwrap().to_string();
        assert_eq!(suggested, expected, "{factor}");
    }
    for factor in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MIN_POSITIVE] {
        assert_eq!(suggest(factor), None, "{factor}");
    }
}

// ---- 線と塗り ----

/// 円とポリラインの円弧は、どこも半径から 0.002mm もずれない。
#[test]
fn curves_stay_on_the_circle() {
    let circle = Geometry::Circle(Circle::new(p(0.0, 0.0), 140.0));
    let half = Geometry::Polyline(Polyline::with_bulges(
        vec![
            PolyVertex::new(p(-100.0, 0.0), 1.0),
            PolyVertex::new(p(100.0, 0.0), 0.0),
        ],
        true,
    ));
    let sheet = sheet(&doc_of([circle, half]), FULL_SIZE);
    for (mark, radius) in sheet.marks.iter().zip([140.0, 100.0]) {
        let points = along_curves(mark);
        assert!(points.len() > 60, "{}", points.len());
        for q in points {
            let off = (q.dist(p(210.0, 148.5)) - radius).abs();
            assert!(off < 0.002, "{q:?} は {off} ずれている");
        }
        assert_eq!(mark.path.last(), Some(&Step::Close));
    }
}

/// 紙の外の分は書かない。巨大な円・遠くの線・作図線も、紙のそばの座標だけになる。
#[test]
fn nothing_far_off_the_paper_is_written() {
    const FAR: f64 = 1.0e9;
    let mut doc = doc_of([
        line(-FAR, 10.0, FAR, 10.0),
        // 下の縁が (0, 0) を通る円と、右の縁が (50, 0) を通る円弧。
        Geometry::Circle(Circle::new(p(0.0, FAR), FAR)),
        Geometry::Arc(Arc::new(p(50.0 - FAR, 0.0), FAR, -1.0, 1.0)),
        Geometry::Xline(Xline::vertical(p(20.0, 0.0))),
        // ほとんど平らな円弧の区間。
        Geometry::Polyline(Polyline::with_bulges(
            vec![
                PolyVertex::new(p(-FAR, 30.0), 1.0 / FAR),
                PolyVertex::new(p(FAR, 30.0), 0.0),
            ],
            false,
        )),
        // 紙から離れていて、出てこないもの。
        line(FAR, FAR, FAR + 1.0, FAR),
        Geometry::Circle(Circle::new(p(0.0, 0.0), 5000.0)),
    ]);
    let area = Aabb::new(p(-100.0, -100.0), p(100.0, 100.0));
    let placed = Placed::new(area, A3, 10.0, FULL_SIZE, true).unwrap();
    let on_paper = Sheet::new(&doc, placed, PEN, false);
    assert_eq!(on_paper.marks.len(), 5);
    let near = on_paper.clip.expanded(5.0);
    for mark in &on_paper.marks {
        for q in stops(mark).into_iter().chain(along_curves(mark)) {
            assert!(near.contains(q), "{q:?} は紙から遠い");
        }
    }
    // 円は紙の真ん中のすぐ上を、水平に通る。
    let bottom = along_curves(&on_paper.marks[1]);
    assert!(
        bottom.iter().all(|q| (q.y - 148.5).abs() < 0.01),
        "{bottom:?}"
    );
    assert!(on_paper.marks[1].path.last() != Some(&Step::Close));

    // 計算があふれる図形があっても、ほかは出る。
    doc.apply(Box::new(AddEntities::many(
        "ADD",
        vec![Entity::new(
            line(-f64::MAX, -f64::MAX, f64::MAX, f64::MAX),
            LayerId::ZERO,
        )],
    )))
    .unwrap();
    let text =
        String::from_utf8_lossy(&write(&Sheet::new(&doc, placed, PEN, false), "")).into_owned();
    assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
}

/// 窓で選んだ所だけを出すときは、範囲の外を切り抜く。線の太さの半分だけ広い。
#[test]
fn a_chosen_area_is_cut_out() {
    let doc = doc_of([line(0.0, 0.0, 300.0, 0.0), line(0.0, 200.0, 300.0, 200.0)]);
    let area = Aabb::new(p(0.0, 0.0), p(100.0, 100.0));
    let placed = Placed::new(area, A3, 10.0, FULL_SIZE, true).unwrap();
    let sheet = Sheet::new(&doc, placed, PEN, true);
    assert_eq!(sheet.marks.len(), 1);
    assert_near(sheet.clip.min, p(160.0 - 0.09, 98.5 - 0.09));
    assert_near(sheet.clip.max, p(260.0 + 0.09, 198.5 + 0.09));
}

/// 作図線は紙の縁まで。図面の全体の大きさには数えない。
#[test]
fn construction_lines_reach_the_edge_of_the_paper() {
    let doc = doc_of([
        line(0.0, 0.0, 100.0, 0.0),
        Geometry::Xline(Xline::horizontal(p(0.0, 0.0))),
    ]);
    let sheet = sheet(&doc, FULL_SIZE);
    let ends = stops(&sheet.marks[1]);
    assert!(ends[0].x.min(ends[1].x) < 0.0 && ends[0].x.max(ends[1].x) > 420.0);
}

/// 破線は紙の mm。文字と寸法は破線のレイヤでも実線（画面と同じ）。
#[test]
fn dashes_are_measured_on_paper() {
    let mut doc = doc_of([
        line(0.0, 0.0, 1000.0, 0.0),
        Geometry::Text(Text::new(p(0.0, 0.0), 100.0, "字")),
        Geometry::Dimension(Box::new(dimension())),
    ]);
    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Center),
    ))
    .unwrap();
    let sheet = sheet(&doc, Zoom::Fixed(Ratio::new(1.0, 10.0)));
    let lines: Vec<_> = sheet.marks.iter().map(|m| m.kind).collect();
    assert_eq!(lines[0], MarkKind::Line(&[6.0, 1.5, 1.5, 1.5]));
    assert!(lines[1..]
        .iter()
        .all(|kind| matches!(kind, MarkKind::Line([]) | MarkKind::Fill)));
    // 画面と紙で、模様の割合は同じ。
    for linetype in LineType::all() {
        let (px, mm) = (linetype.dash_pattern_px(), linetype.dash_pattern_mm());
        assert_eq!(px.len(), mm.len());
        assert!(px.iter().zip(mm).all(|(px, mm)| eq_len(px / 2.0, *mm)));
    }
}

fn dimension() -> Dimension {
    let shape = DimShape::Linear {
        a: p(0.0, 0.0),
        b: p(1000.0, 0.0),
        angle: None,
        line_at: p(500.0, 100.0),
    };
    let style = DimStyle {
        text_height: 50.0,
        arrow_size: 50.0,
        ..DimStyle::default()
    };
    Dimension::new(shape, style)
}

/// 寸法は、線・矢印の塗り・文字になる。
#[test]
fn a_dimension_has_lines_arrows_and_text() {
    let doc = doc_of([Geometry::Dimension(Box::new(dimension()))]);
    let kinds: Vec<_> = sheet(&doc, Zoom::Fit)
        .marks
        .iter()
        .map(|m| m.kind)
        .collect();
    let line = MarkKind::Line(&[]);
    assert_eq!(kinds, [line, MarkKind::Fill, MarkKind::Fill, line]);
}

/// 塗りも、紙の外の分は書かない。
#[test]
fn a_fill_is_cut_at_the_edge_of_the_paper() {
    let doc = doc_of([Geometry::Dimension(Box::new(dimension()))]);
    // 左の矢印の先だけが見える窓。
    let area = Aabb::new(p(-1.0, 99.0), p(1.0, 101.0));
    let placed = Placed::new(area, A3, 10.0, Zoom::Fit, true).unwrap();
    let sheet = Sheet::new(&doc, placed, PEN, true);
    let fills: Vec<_> = sheet
        .marks
        .iter()
        .filter(|m| m.kind == MarkKind::Fill)
        .collect();
    assert_eq!(fills.len(), 1);
    let near = sheet.clip.expanded(5.0);
    assert!(stops(fills[0]).iter().all(|q| near.contains(*q)));
}

fn hatch(loops: Vec<Polyline>, fill: HatchFill) -> Geometry {
    Geometry::Hatch(Hatch::new(loops, fill).unwrap())
}

fn stripes(spacing: f64) -> HatchFill {
    HatchFill::Lines(vec![HatchLine::parallel(
        p(0.0, spacing / 2.0),
        0.0,
        spacing,
    )])
}

/// 塗りつぶしは、穴を 1 つの道のりに入れて、白と混ぜた色で塗る。あとから描いた塗りも、線の下になる。
#[test]
fn a_hatch_is_a_pale_fill_under_the_lines() {
    let square = Polyline::rectangle(p(0.0, 0.0), p(40.0, 40.0));
    let hole = Polyline::rectangle(p(10.0, 10.0), p(30.0, 30.0));
    let mut doc = doc_of([
        line(0.0, 0.0, 40.0, 40.0),
        hatch(vec![square, hole], HatchFill::Solid),
    ]);
    let red = add_layer(&mut doc, "赤", 1);
    let small = Polyline::rectangle(p(0.0, 0.0), p(5.0, 5.0));
    let part = Entity::new(hatch(vec![small], HatchFill::Solid), LayerId::ZERO);
    let define = DefineComponent::new("DEF", "部品", p(0.0, 0.0), vec![part]);
    doc.apply(Box::new(define)).unwrap();
    let definition = doc.definitions().by_name("部品").unwrap();
    let place_at = Placement::at(p(30.0, 0.0));
    let insert = InsertInstance::new("INSERT", definition, place_at, red);
    doc.apply(Box::new(insert)).unwrap();

    let marks = |ink| Sheet::new(&doc, place(&doc, FULL_SIZE), Pen { ink, ..PEN }, false).marks;
    let black = marks(Ink::Black);
    let kinds: Vec<_> = black.iter().map(|m| (m.kind, m.rgb)).collect();
    let pale = (MarkKind::Fill, (127, 127, 127));
    let ink = (MarkKind::Line(&[]), (0, 0, 0));
    assert_eq!(kinds, [pale, pale, ink]);
    let closed = |m: &Mark| m.path.iter().filter(|s| **s == Step::Close).count();
    assert_eq!((closed(&black[0]), closed(&black[1])), (2, 1));
    assert_eq!(marks(Ink::Color)[1].rgb, (255, 127, 127));
}

/// 模様は、線の数だけの線。紙の上で潰れる細かさなら、薄い塗りになる。
#[test]
fn a_pattern_is_drawn_unless_it_would_clog() {
    let square = || vec![Polyline::rectangle(p(0.0, 0.0), p(40.0, 40.0))];
    let doc = doc_of([hatch(square(), stripes(4.0))]);
    let at_ratio = |ratio: f64| {
        let mut marks = sheet(&doc, Zoom::Fixed(Ratio::new(1.0, ratio))).marks;
        assert_eq!(marks.len(), 1);
        marks.remove(0)
    };
    let full = at_ratio(1.0);
    assert_eq!(full.kind, MarkKind::Line(&[]));
    assert_eq!(stops(&full).len(), 20);
    // 間隔 0.4mm は線、0.2mm は（0.18mm のペンでは）塗り。
    assert_eq!(at_ratio(10.0).kind, MarkKind::Line(&[]));
    let fine = at_ratio(20.0);
    assert_eq!((fine.kind, fine.rgb), (MarkKind::Fill, (191, 191, 191)));
}

/// 面は透けないので、後に描いた塗りつぶしも、模様の線の下にする。
#[test]
fn a_later_solid_does_not_hide_a_pattern() {
    let square = || vec![Polyline::rectangle(p(0.0, 0.0), p(40.0, 40.0))];
    let doc = doc_of([
        line(0.0, 0.0, 40.0, 40.0),
        hatch(square(), stripes(4.0)),
        hatch(square(), HatchFill::Solid),
    ]);
    let marks = sheet(&doc, FULL_SIZE).marks;
    let steps: Vec<_> = marks.iter().map(|m| (m.kind, m.path.len())).collect();
    let solid = (MarkKind::Fill, 5);
    let (pattern, diagonal) = ((MarkKind::Line(&[]), 20), (MarkKind::Line(&[]), 2));
    assert_eq!(steps, [solid, pattern, diagonal]);
}

/// 線にすると潰れる模様の薄い面は、後に描いてあっても塗りつぶしの下。上にすると、地の色を付けた所が薄くなる。
/// 塗りつぶしどうしは、描いた順のまま。
#[test]
fn a_clogged_pattern_does_not_hide_a_solid() {
    let square = |size| vec![Polyline::rectangle(p(0.0, 0.0), p(size, size))];
    let mut doc = doc_of([hatch(square(40.0), HatchFill::Solid)]);
    let red = add_layer(&mut doc, "赤", 1);
    let blue = add_layer(&mut doc, "青", 5);
    let more = vec![
        Entity::new(hatch(square(30.0), stripes(0.1)), red),
        Entity::new(hatch(square(20.0), HatchFill::Solid), blue),
        Entity::new(hatch(square(10.0), stripes(4.0)), red),
    ];
    doc.apply(Box::new(AddEntities::many("TEST", more)))
        .unwrap();
    let pen = Pen {
        ink: Ink::Color,
        ..PEN
    };
    let marks = Sheet::new(&doc, place(&doc, FULL_SIZE), pen, false).marks;
    let seen: Vec<_> = marks.iter().map(|m| (m.kind, m.rgb)).collect();
    let face = |rgb| (MarkKind::Fill, rgb);
    let lines = (MarkKind::Line(&[]), (255, 0, 0));
    assert_eq!(
        seen,
        [
            face((255, 191, 191)),
            face((127, 127, 127)),
            face((127, 127, 255)),
            lines
        ]
    );
}

/// 大きな塗りの一部だけを出すときは、紙の外の線を作らない。全部を作ると多すぎて、薄い塗りになる。
#[test]
fn only_the_lines_on_the_paper_are_made() {
    let huge = Polyline::rectangle(p(0.0, 0.0), p(1.0e6, 1.0e6));
    let doc = doc_of([hatch(vec![huge], stripes(1.0))]);
    let area = Aabb::new(p(5.0e5, 5.0e5), p(5.0e5 + 100.0, 5.0e5 + 100.0));
    let placed = Placed::new(area, A3, 10.0, FULL_SIZE, true).unwrap();
    let sheet = Sheet::new(&doc, placed, PEN, true);
    assert_eq!(sheet.marks.len(), 1);
    assert_eq!(sheet.marks[0].kind, MarkKind::Line(&[]));
    let near = sheet.clip.expanded(5.0);
    let ends = stops(&sheet.marks[0]);
    assert!((200..=210).contains(&ends.len()), "{}", ends.len());
    assert!(ends.iter().all(|q| near.contains(*q)));
}

/// 見える・見えない、コンポーネントの中身の色は、画面と同じ（ADR-0077）。
#[test]
fn it_shows_what_the_screen_shows() {
    let mut doc = Document::new();
    let hidden = add_layer(&mut doc, "隠す", 1);
    let blue = add_layer(&mut doc, "青", 5);
    let contents = vec![
        Entity::new(line(0.0, 0.0, 10.0, 0.0), LayerId::ZERO),
        Entity::new(line(0.0, 5.0, 10.0, 5.0), hidden),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "DEF",
        "部品",
        p(0.0, 0.0),
        contents,
    )))
    .unwrap();
    let definition = doc.definitions().by_name("部品").unwrap();
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        definition,
        Placement::at(p(0.0, 0.0)),
        blue,
    )))
    .unwrap();
    doc.apply(Box::new(SetLayerProperties::new(hidden).visible(false)))
        .unwrap();
    let pen = Pen {
        ink: Ink::Color,
        ..PEN
    };
    let sheet = Sheet::new(&doc, place(&doc, FULL_SIZE), pen, false);
    assert_eq!(sheet.marks.len(), 1);
    assert_eq!(sheet.marks[0].rgb, (0, 0, 255));
}

/// 白は黒に、黄色は濃くなる。黒なら全部が黒、灰色なら色みが無い。
#[test]
fn light_colors_are_readable_on_paper() {
    assert_eq!(Ink::Color.rgb(AciColor::WHITE), (0, 0, 0));
    assert_eq!(Ink::Color.rgb(AciColor(1)), (255, 0, 0));
    let (r, g, b) = Ink::Color.rgb(AciColor(2));
    assert!(r == g && r < 170 && b == 0, "黄: {r} {g} {b}");
    assert_eq!(Ink::Black.rgb(AciColor(1)), (0, 0, 0));
    let (r, g, b) = Ink::Gray.rgb(AciColor(1));
    assert!(r == g && g == b && (60..100).contains(&r), "赤の灰色: {r}");
}

// ---- PDF ----

fn pdf_text(sheet: &Sheet) -> String {
    String::from_utf8_lossy(&write(sheet, "図")).into_owned()
}

#[test]
fn the_same_drawing_gives_the_same_bytes() {
    let doc = doc_of([line(0.0, 0.0, 100.0, 0.0)]);
    let sheet = sheet(&doc, FULL_SIZE);
    assert_eq!(write(&sheet, "a"), write(&sheet, "a"));
}

#[test]
fn the_page_has_the_size_of_the_paper_and_the_line_its_place() {
    let doc = doc_of([line(0.0, 0.0, 100.0, 0.0)]);
    let text = pdf_text(&sheet(&doc, FULL_SIZE));
    assert!(
        text.contains("/MediaBox [0 0 1190.5511 841.8897]"),
        "{text}"
    );
    assert!(
        text.contains("\n0.18 w\n") || text.contains(" 0.18 w\n"),
        "{text}"
    );
    assert!(text.contains("\n160 148.5 m\n260 148.5 l\nS\n"), "{text}");
    assert!(text.contains("/Title <FEFF56F3>"), "{text}");
}

/// 黒は灰色の命令で書く（色のインクを混ぜない）。色と破線の命令は、変わるときだけ書く。
#[test]
fn colors_and_dashes_are_written_only_when_they_change() {
    let mut doc = doc_of([line(0.0, 0.0, 9.0, 0.0), line(0.0, 1.0, 9.0, 1.0)]);
    let mut red = Entity::new(line(0.0, 2.0, 9.0, 2.0), LayerId::ZERO);
    red.color = ColorSpec::Aci(AciColor(1));
    doc.apply(Box::new(AddEntities::many("ADD", vec![red])))
        .unwrap();
    let pen = Pen {
        ink: Ink::Color,
        ..PEN
    };
    let text = pdf_text(&Sheet::new(&doc, place(&doc, FULL_SIZE), pen, false));
    assert_eq!(text.matches("\n0 G\n").count(), 1);
    assert_eq!(text.matches("\n1 0 0 RG\n").count(), 1);
    assert_eq!(text.matches(" 0 d\n").count(), 0);
}

/// 破線の端は平ら、実線の端は丸い。丸い端の破線は、太い線では隙間が埋まる。
#[test]
fn dashes_have_flat_ends() {
    // 文字は、破線のレイヤでも実線。
    let text = Geometry::Text(Text::new(p(0.0, 5.0), 5.0, "字"));
    let mut doc = doc_of([line(0.0, 0.0, 9.0, 0.0), text]);
    let dashed = SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed);
    doc.apply(Box::new(dashed)).unwrap();
    let text = pdf_text(&Sheet::new(&doc, place(&doc, FULL_SIZE), PEN, false));
    let caps: Vec<&str> = text.lines().filter(|l| l.contains(" J")).collect();
    assert_eq!(caps, ["1 J 1 j 0.18 w", "0 J [3 2] 0 d", "1 J [] 0 d"]);
}

/// 目次（xref）の位置は、`tools/validate_pdf.py` が別の実装で調べる。ここでは、書くものが無くても
/// 紙 1 枚になることだけ。
#[test]
fn a_blank_sheet_is_still_one_page() {
    let area = Aabb::new(p(0.0, 0.0), p(10.0, 10.0));
    let placed = Placed::new(area, A3, 10.0, Zoom::Fit, true).unwrap();
    let sheet = Sheet::new(&Document::new(), placed, PEN, false);
    assert!(sheet.marks.is_empty());
    let text = pdf_text(&sheet);
    assert!(text.starts_with("%PDF-") && text.ends_with("%%EOF\n"));
}

/// 円弧の途中が紙の外に出るときは、見える所だけが別々の線になる。
#[test]
fn an_arc_leaving_the_paper_is_split() {
    let doc = doc_of([Geometry::Circle(Circle::new(p(0.0, 0.0), 180.0))]);
    let sheet = sheet(&doc, FULL_SIZE);
    let starts = |mark: &Mark| {
        let is_start = |step: &&Step| matches!(step, Step::Move(_));
        mark.path.iter().filter(is_start).count()
    };
    // 上と下がはみ出す。始点（右の端）で区切れるので、右側は 2 本。
    assert_eq!(starts(&sheet.marks[0]), 3);
    let lengths: f64 = {
        let seen: Vec<_> = along_curves(&sheet.marks[0]);
        let steps = seen.windows(2).map(|w| w[0].dist(w[1]));
        steps.filter(|d| *d < 20.0).sum()
    };
    let hidden = 4.0 * (148.5_f64 / 180.0).acos();
    let expected = 180.0 * (TAU - hidden);
    assert!((lengths - expected).abs() < 15.0, "{lengths} と {expected}");
}

/// 図面の右と上が、紙の右と上になる。
#[test]
fn right_and_up_stay_right_and_up() {
    let placed = place(&doc_of([line(0.0, 0.0, 10.0, 10.0)]), Zoom::Fit);
    let moved = placed.to_paper(p(1.0, 2.0)) - placed.to_paper(p(0.0, 0.0));
    assert!(moved.eq_tol(Vec2::new(1.0, 2.0) * placed.factor));
    assert_near(placed.to_model(placed.to_paper(p(3.0, 7.0))), p(3.0, 7.0));
}

fn svg_text(sheet: &Sheet) -> String {
    write_svg(sheet, "図 <1> & \u{1}2", SvgSize::Paper, false)
}

/// 大きさは紙の mm で、上下を裏返して書く。題の記号で壊れない。
#[test]
fn the_svg_is_in_millimeters_and_the_right_way_up() {
    let doc = doc_of([line(0.0, 0.0, 100.0, 50.0)]);
    let sheet = sheet(&doc, FULL_SIZE);
    let text = svg_text(&sheet);
    assert!(text.contains(r#"width="420mm" height="297mm" viewBox="0 0 420 297""#));
    assert!(text.contains(r#"d="M160 173.5L260 123.5""#), "{text}");
    assert!(text.contains("<title>図 &lt;1&gt; &amp; 2</title>"));
    assert!(!text.contains("#ffffff"), "塗らなければ透明");
    assert!(!text.contains("clip"), "はみ出さなければ切り抜かない");

    let pixels = write_svg(&sheet, "", SvgSize::Pixels(1654, 1169), true);
    assert!(pixels.contains(r#"width="1654" height="1169" viewBox="0 0 420 297""#));
    assert!(pixels.contains(r##"<rect width="420" height="297" fill="#ffffff"/>"##));
}

/// 破線だけ端が平ら。塗りは偶奇。
#[test]
fn the_svg_draws_dashes_and_fills_like_the_pdf() {
    let mut doc = doc_of([hatch(
        vec![Polyline::rectangle(p(0.0, 0.0), p(40.0, 40.0))],
        HatchFill::Solid,
    )]);
    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed),
    ))
    .unwrap();
    doc.apply(Box::new(AddEntities::many(
        "ADD",
        vec![Entity::new(line(0.0, 0.0, 40.0, 40.0), LayerId::ZERO)],
    )))
    .unwrap();
    let text = svg_text(&sheet(&doc, FULL_SIZE));
    let paths: Vec<&str> = text.lines().filter(|l| l.starts_with("<path")).collect();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].contains(r#"fill-rule="evenodd""#) && !paths[0].contains("stroke"));
    let is_dashed = |l: &str| l.contains("stroke-dasharray") && l.contains(r#"linecap="butt""#);
    assert!(is_dashed(paths[1]), "{}", paths[1]);
}

/// 選んだ範囲の外へ出る線は、SVG でも切り抜く。
#[test]
fn a_chosen_area_is_cut_out_of_the_svg_too() {
    let doc = doc_of([line(-500.0, 5.0, 500.0, 5.0)]);
    let area = Aabb::new(p(0.0, 0.0), p(100.0, 10.0));
    let placed = Placed::new(area, A3, 10.0, FULL_SIZE, true).unwrap();
    let text = svg_text(&Sheet::new(&doc, placed, PEN, true));
    assert!(text.contains(r#"<rect x="159.91" y="143.41" width="100.18" height="10.18"/>"#));
    assert!(text.contains(r#"clip-path="url(#paper)""#), "{text}");
}
