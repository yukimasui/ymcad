use super::*;
use crate::geom::tolerance::{eq_len, EPS_LEN};
use std::f64::consts::PI;

fn budget() -> Budget {
    Budget::new(usize::MAX, usize::MAX)
}

/// `"10 0 20 5"` のように、グループコードと値を交互に書いたもの。
fn pairs(text: &str) -> Vec<Pair<'_>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .as_chunks()
        .0
        .iter()
        .map(|&[code, value]| Pair {
            code: code.parse().unwrap(),
            value,
            line: 0,
        })
        .collect()
}

fn read(text: &str) -> Option<RawShape> {
    hatch(&pairs(text), &mut budget())
}

fn filled(text: &str) -> Hatch {
    match read(text) {
        Some(RawShape::Geom(Geometry::Hatch(h))) => h,
        Some(RawShape::Lines(lines)) => panic!("塗れるはず: {lines:?}"),
        _ => panic!("塗れるはず"),
    }
}

fn outlined(text: &str) -> usize {
    match read(text) {
        Some(RawShape::Lines(lines)) => lines.len(),
        _ => panic!("輪郭だけになるはず"),
    }
}

/// 塗りつぶし 1 つ。`loops` は、92 から始まる輪のデータ。
fn solid(style: u8, loops: &str) -> String {
    format!("10 0 20 0 30 0 210 0 220 0 230 1 2 SOLID 70 1 71 0 91 1 {loops} 75 {style} 76 1 98 1 10 3 20 4")
}

/// 折れ線の輪。左下が `(at, at)` で一辺が `size` の正方形。
fn square(flags: i32, at: f64, size: f64) -> String {
    let end = at + size;
    format!("92 {flags} 72 0 73 1 93 4 10 {at} 20 {at} 10 {end} 20 {at} 10 {end} 20 {end} 10 {at} 20 {end} 97 0 ")
}

fn area(hatch: &Hatch) -> f64 {
    hatch.area().unwrap()
}

#[test]
fn polyline_loops_and_their_bulges_are_read() {
    let ring = filled(&solid(0, &square(3, 1.0, 4.0)));
    assert_eq!(ring.fill, HatchFill::Solid);
    assert_eq!(ring.loops[0].vertices.len(), 4, "起点（98）は輪に入れない");
    assert!(eq_len(area(&ring), 16.0));
    // ふくらみ 1 が 2 つで円。始点を終わりにもう一度書いたものも、同じ形。
    for again in ["", "10 -2 20 0 42 0"] {
        let circle =
            format!("92 7 72 1 73 1 93 2 10 -2 20 0 42 1 10 2 20 0 42 1 {again} 97 1 330 1F");
        let circle = filled(&solid(0, &circle));
        assert_eq!(circle.loops[0].vertices.len(), 2);
        assert!(eq_len(area(&circle), 4.0 * PI));
    }
}

/// 半円（中心 (0,0)・半径 2）と、その直径。円弧の向きは 2 通りに書ける。
#[test]
fn arcs_are_read_in_both_directions() {
    let line = "72 1 10 -2 20 0 11 2 21 0";
    // 上の半円。時計回りなら、角度も時計回りに測る（-180 度から 0 度まで = 180 から 360）。
    for arc in ["50 0 51 180 73 1", "50 180 51 360 73 0"] {
        let hatch = filled(&solid(
            0,
            &format!("92 1 93 2 {line} 72 2 10 0 20 0 40 2 {arc} 97 0"),
        ));
        assert!((area(&hatch) - 2.0 * PI).abs() < EPS_LEN);
        assert!(hatch.is_inside(Point2::new(0.0, 1.0)), "{arc}");
    }
    // 下の半円。
    for arc in ["50 180 51 360 73 1", "50 0 51 180 73 0"] {
        let hatch = filled(&solid(
            0,
            &format!("92 1 93 2 72 2 10 0 20 0 40 2 {arc} {line} 97 0"),
        ));
        assert!((area(&hatch) - 2.0 * PI).abs() < EPS_LEN);
        assert!(hatch.is_inside(Point2::new(0.0, -1.0)), "{arc}");
    }
    // 1 周と、ほとんど 1 周。
    let circle = filled(&solid(
        0,
        "92 1 93 1 72 2 10 5 20 0 40 2 50 0 51 360 73 1 97 0",
    ));
    assert!((area(&circle) - 4.0 * PI).abs() < EPS_LEN);
}

#[test]
fn ellipses_and_splines_become_arcs() {
    let ellipse = "92 1 93 1 72 3 10 0 20 0 11 4 21 0 40 0.5 50 0 51 360 73 1 97 0";
    assert!((area(&filled(&solid(0, ellipse))) - 8.0 * PI).abs() < 0.001);
    let half = "72 3 10 0 20 0 11 4 21 0 40 0.5 50 0 51 180 73 1 72 1 10 -4 20 0 11 4 21 0";
    let half = filled(&solid(0, &format!("92 1 93 2 {half} 97 0")));
    assert!((area(&half) - 4.0 * PI).abs() < 0.001);
    // 4 分の 1 と、2 本の半径。角度は、中心から見た向き（45 度なら (x, x) の上）。
    let to = (16.0_f64 / 5.0).sqrt();
    let sides = format!("72 1 10 {to} 20 {to} 11 0 21 0 72 1 10 0 20 0 11 4 21 0");
    for (arc, y) in [("50 0 51 45 73 1", 0.5), ("50 315 51 360 73 0", 0.5)] {
        let part = format!("92 1 93 3 72 3 10 0 20 0 11 4 21 0 40 0.5 {arc} {sides} 97 0");
        let hatch = filled(&solid(0, &part));
        assert!(hatch.is_inside(Point2::new(2.0, y)), "{arc}");
        assert!(hatch.loops[0].closed);
    }
    // 3 次のスプラインと、端をつなぐ線。面積は、放物線のような山の 6 割。
    let bump = "72 4 94 3 73 0 74 0 95 8 96 4 40 0 40 0 40 0 40 0 40 1 40 1 40 1 40 1 \
                10 0 20 0 10 0 20 10 10 10 20 10 10 10 20 0 97 0";
    let hatch = filled(&solid(
        0,
        &format!("92 1 93 2 {bump} 72 1 10 10 20 0 11 0 21 0 97 0"),
    ));
    assert!((area(&hatch) - 60.0).abs() < 0.01, "{}", area(&hatch));
    // 重みがどれも -1 なら、重みの無いものと同じ。
    let same = bump
        .replace("20 0 10", "20 0 42 -1 10")
        .replace("20 10 10", "20 10 42 -1 10");
    let same = same.replace("20 0 97", "20 0 42 -1 97");
    assert_eq!(same.matches("42 -1").count(), 4);
    let again = filled(&solid(
        0,
        &format!("92 1 93 2 {same} 72 1 10 10 20 0 11 0 21 0 97 0"),
    ));
    assert_eq!(again, hatch);
}

/// 辺の順と向きがばらばらでも、輪が 2 つ入っていても、つなげる。
#[test]
fn edges_are_joined_in_any_order() {
    let edge =
        |a: (i32, i32), b: (i32, i32)| format!("72 1 10 {} 20 {} 11 {} 21 {} ", a.0, a.1, b.0, b.1);
    let (a, b, c, d) = ((0, 0), (4, 0), (4, 4), (0, 4));
    let mixed = edge(b, a) + &edge(c, d) + &edge(a, d) + &edge(b, c);
    let hatch = filled(&solid(0, &format!("92 1 93 4 {mixed} 97 0")));
    assert!(hatch.loops.len() == 1 && eq_len(area(&hatch), 16.0));

    let (e, f, h) = ((1, 1), (2, 1), (2, 2));
    let two = edge(a, b)
        + &edge(b, c)
        + &edge(c, d)
        + &edge(d, a)
        + &edge(e, f)
        + &edge(f, h)
        + &edge(h, e);
    let hatch = filled(&solid(0, &format!("92 1 93 7 {two} 97 0")));
    assert!(hatch.loops.len() == 2 && eq_len(area(&hatch), 15.5));
}

/// わずかなすき間は埋める。開いているものは、塗らずに線にする。
#[test]
fn small_gaps_are_bridged_and_open_loops_stay_lines() {
    let last = |y: f64| {
        format!("92 1 93 3 72 1 10 0 20 0 11 9 21 0 72 1 10 9 20 0 11 9 21 9 72 1 10 9 20 9 11 0 21 {y} 97 0")
    };
    assert_eq!(filled(&solid(0, &last(0.001))).loops[0].vertices.len(), 3);
    assert_eq!(outlined(&solid(0, &last(3.0))), 1);
    // 塗れる輪と一緒でも、どこまで塗るか分からないので、全部を線にする。
    let both = square(3, -20.0, 50.0) + &last(3.0);
    assert_eq!(outlined(&solid(0, &both)), 2);
}

/// 島の扱い（75）。外から 40・20・10 の 3 重の輪と、離れた輪。印（92）は、どれにも書いていない。
#[test]
fn styles_choose_the_loops() {
    let nested = square(2, 0.0, 40.0) + &square(2, 10.0, 20.0) + &square(2, 15.0, 10.0);
    let loops = nested + &square(2, 100.0, 10.0);
    for (style, expected) in [
        (0, 1_600.0 - 400.0 + 100.0),
        (1, 1_600.0 - 400.0),
        (2, 1_600.0),
    ] {
        let hatch = filled(&solid(style, &loops));
        assert!(eq_len(area(&hatch), expected + 100.0), "{style}");
    }
}

/// 文字の枠は、塗る所の中にあれば抜き、外にあれば塗らない。
#[test]
fn text_boxes_are_only_cut_out() {
    let loops = square(3, 0.0, 40.0) + &square(11, 10.0, 10.0) + &square(11, 100.0, 10.0);
    for (style, expected) in [(0, 1_500.0), (1, 1_500.0), (2, 1_600.0)] {
        let hatch = filled(&solid(style, &loops));
        assert!(eq_len(area(&hatch), expected), "{style}");
    }
}

/// 模様の値は、角度（52）と尺度（41）を当てはめ済み。もう一度は掛けない。使えない束は外す。
#[test]
fn pattern_lines_are_taken_as_they_are() {
    let pattern = "52 30 41 5 77 0 78 3 \
        53 45 43 1 44 2 45 -3 46 3 79 2 49 1.5 49 -0.5 \
        53 0 43 0 44 0 45 0 46 0 79 0 \
        53 90 43 0 44 0 45 -2 46 0 79 0 98 1 10 1 20 1";
    let text = solid(0, &square(3, 0.0, 10.0)).replace("70 1", "70 0");
    let text = text.replace("98 1 10 3 20 4", pattern);
    let HatchFill::Lines(lines) = filled(&text).fill else {
        panic!("模様のはず")
    };
    assert_eq!(lines.len(), 2);
    assert!(eq_len(lines[0].angle, PI / 4.0));
    assert_eq!(lines[0].base, Point2::new(1.0, 2.0));
    assert_eq!(lines[0].offset, Vec2::new(-3.0, 3.0));
    assert_eq!(lines[0].dashes, [1.5, -0.5]);
    assert!(eq_len(lines[1].spacing(), 2.0) && lines[1].dashes.is_empty());
    // 線の定義の無い模様は、何で塗るか分からない。
    let none = solid(0, &square(3, 0.0, 10.0)).replace("70 1", "70 0");
    assert_eq!(outlined(&none), 1);
}

#[test]
fn hatches_without_a_loop_or_with_broken_values_are_not_filled() {
    assert!(read("70 1 91 0 75 0").is_none());
    assert!(read("").is_none());
    // 途中で切れたもの・数が合わないもの。
    assert!(read("70 1 91 5 92 1 93 9 72 1").is_none());
    let broken = solid(
        0,
        &square(3, 0.0, 10.0).replace("10 10 20 0", "10 abc 20 0"),
    );
    assert_eq!(outlined(&broken), 1);
}

/// 数でない値の楕円や円弧が並んでいても、すぐに読み終わる。
#[test]
fn broken_curved_edges_do_not_take_forever() {
    let start = std::time::Instant::now();
    for bad in [
        "72 3 10 abc 20 0 11 4 21 0 40 0.5 50 0 51 90 73 1 ",
        "72 3 10 0 20 0 11 4 21 abc 40 0.5 50 0 51 90 73 1 ",
        "72 3 10 0 20 0 11 4 21 0 40 abc 50 0 51 90 73 1 ",
        "72 3 10 0 20 0 11 1e300 21 0 40 0.5 50 0 51 90 73 1 ",
        "72 2 10 0 20 abc 40 2 50 0 51 90 73 1 ",
        "72 2 10 0 20 0 40 abc 50 0 51 90 73 1 ",
    ] {
        let all = bad.repeat(10_000);
        assert!(
            read(&solid(0, &format!("92 1 93 10000 {all} 97 0"))).is_none(),
            "{bad}"
        );
    }
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// 1 本目が、逆向きに書いた円弧やスプラインでも、並びの順につながる。離れた相手は、探す範囲に入らない。
#[test]
fn a_reversed_curve_can_come_first() {
    // 右から左へ進む上の半円と、右の端から下を回って左へ戻る折れ線（多くの線）。
    let arc = "72 2 10 0 20 0 40 2 50 0 51 180 73 1 ";
    let spline =
        "72 4 94 1 73 0 74 0 95 5 96 3 40 0 40 0 40 1 40 2 40 2 10 2 20 0 10 0 20 2 10 -2 20 0 ";
    let below: String = (0..200)
        .map(|i| {
            let x = |i: i32| 2.0 - f64::from(i) / 50.0;
            let y = |i: i32| if i == 0 || i == 200 { 0.0 } else { -1.0 };
            let (a, b) = (i, i + 1);
            format!("72 1 10 {} 20 {} 11 {} 21 {} ", x(a), y(a), x(b), y(b))
        })
        .collect();
    for first in [arc, spline] {
        let hatch = filled(&solid(0, &format!("92 1 93 201 {first}{below} 97 0")));
        assert_eq!(hatch.loops.len(), 1, "{first}");
        assert!(hatch.is_inside(Point2::new(0.0, 1.0)) && hatch.is_inside(Point2::new(0.0, -0.5)));
    }
}

/// 頂点が多すぎて入れ子を調べないときは、印に従う。
#[test]
fn heavy_loops_follow_their_flags() {
    let dense = |flags: i32, size: f64| {
        let points: String = (0..12_000)
            .map(|i| {
                let (y, x) = (std::f64::consts::TAU * f64::from(i) / 12_000.0).sin_cos();
                format!("10 {} 20 {} ", x * size, y * size)
            })
            .collect();
        format!("92 {flags} 72 0 73 1 93 12000 {points} 97 0 ")
    };
    let loops = dense(3, 20.0) + &dense(18, 10.0) + &dense(2, 5.0);
    for (style, expected) in [(0, 325.0), (1, 300.0), (2, 400.0)] {
        let hatch = filled(&solid(style, &loops));
        assert!((area(&hatch) - expected * PI).abs() < 0.01, "{style}");
    }
}
