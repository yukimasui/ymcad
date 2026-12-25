//! DXF にあって ymcad に同じ種類の無い図形を、今ある図形の線で出すこと（Issue #132、ADR-0078）。

use cad_core::dxf::read::{self, ReadReport};
use cad_core::geom::Point2;
use cad_core::Geometry;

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
    let expected = "座標や大きさの値が壊れている図形 4 件は読み込みませんでした";
    assert_eq!(report.warnings, [expected]);
    assert_eq!(
        lost(&report),
        [("値の壊れた図形", 4)],
        "円になった楕円は、消えない"
    );
}
