//! 囲まれた所の中で、相手のすぐ手前で切れている線の端。

use super::{arc, circle, line, p, rect, sides, PI};
use crate::entity::Geometry;
use crate::geom::tolerance::eq_len;
use crate::geom::{Point2, RegionIndex, Vec2, Xline};

/// 部屋。差し渡し 5000 なので、すき間 25 まで。
fn room() -> Geometry {
    rect(0.0, 0.0, 4000.0, 3000.0)
}

/// `at` を囲む所の、すき間の幅。広い順。回しても、動かしても、見本でも同じになることも確かめる。
#[track_caller]
fn widths(geoms: &[Geometry], at: (f64, f64)) -> Vec<f64> {
    let mut answers: Vec<Vec<f64>> = Vec::new();
    for (angle, by) in [
        (0.0, Vec2::ZERO),
        (0.7, Vec2::new(-300.0, 80.0)),
        (PI, Vec2::ZERO),
    ] {
        let moved = geoms.iter().map(|g| g.rotated(Point2::ORIGIN, angle));
        let moved: Vec<Geometry> = moved.map(|g| g.translated(by)).collect();
        let at = Point2::ORIGIN + p(at.0, at.1).to_vec().rotated(angle) + by;
        let mut index = RegionIndex::new(&moved);
        let shown = index.preview(at, 0.0).expect("囲まれている");
        let found = index.find(at, 0.0).expect("囲まれている");
        assert_eq!(shown, found, "回転 {angle}");
        answers.push(
            found
                .near_misses
                .iter()
                .map(super::super::Gap::width)
                .collect(),
        );
    }
    for other in &answers[1..] {
        let same = |(a, b): (&f64, &f64)| (a - b).abs() < super::CLOSE;
        assert!(
            answers[0].len() == other.len() && answers[0].iter().zip(other).all(same),
            "{answers:?}"
        );
    }
    answers.swap_remove(0)
}

#[track_caller]
fn assert_widths(geoms: &[Geometry], at: (f64, f64), expected: &[f64]) {
    let found = widths(geoms, at);
    let is_same = found.len() == expected.len()
        && found
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < super::CLOSE);
    assert!(is_same, "{found:?} ≠ {expected:?}");
}

/// 間仕切りの片方か両方がわずかに届いていない。どちらの部屋を指しても同じ。形（面積）は変えない。
#[test]
fn a_partition_that_just_misses_the_wall() {
    for (from, to, expected) in [
        (0.0, 2980.0, vec![20.0]),
        (0.0, 2999.99, vec![0.01]),
        (0.0, 2999.99995, vec![0.00005]),
        (5.0, 2980.0, vec![20.0, 5.0]),
        (-100.0, 2980.0, vec![20.0]),
    ] {
        let g = [room(), line(1500.0, from, 1500.0, to)];
        for at in [(700.0, 1000.0), (3000.0, 1000.0)] {
            assert_widths(&g, at, &expected);
            let area = RegionIndex::new(&g)
                .find(p(at.0, at.1), 0.0)
                .unwrap()
                .area();
            assert!(eq_len(area, 12_000_000.0));
        }
    }
    // 斜め・円弧・無限の線・途中で切れた線でも。
    assert_widths(
        &[room(), line(1000.0, 0.0, 2000.0, 2990.0)],
        (500.0, 1000.0),
        &[10.0],
    );
    let door = [room(), line(1000.0, 0.0, 1000.0, 800.0)];
    let swing = |end: f64| arc(1000.0, 0.0, 800.0, end, 90.0);
    let short = (10.0_f64 / 800.0).to_degrees();
    let found = widths(
        &[door[0].clone(), door[1].clone(), swing(short)],
        (3000.0, 2000.0),
    );
    assert!(
        found.len() == 1 && (found[0] - 10.0).abs() < 0.01,
        "{found:?}"
    );
    let beam = Geometry::Xline(Xline::through(p(0.0, 2000.0), p(1.0, 2000.0)).unwrap());
    let g = [room(), beam, line(1500.0, 0.0, 1500.0, 1990.0)];
    assert_widths(&g, (500.0, 1000.0), &[10.0]);
    assert_widths(&g, (500.0, 2500.0), &[]);
    let cut = [
        room(),
        line(1500.0, 0.0, 1500.0, 1000.0),
        line(1500.0, 1015.0, 1500.0, 3000.0),
    ];
    assert_widths(&cut, (500.0, 1000.0), &[15.0]);
}

/// 折れた間仕切り・島に付いた間仕切り・2 か所。相手が線の途中でも、別の線の端でも。
#[test]
fn a_partition_made_of_several_lines() {
    let bent = [
        room(),
        line(1500.0, 0.0, 1500.0, 1500.0),
        line(1500.0, 1510.0, 1500.0, 2000.0),
        line(1500.0, 2000.0, 3992.0, 2000.0),
    ];
    assert_widths(&bent, (500.0, 1000.0), &[10.0, 8.0]);
    let pillar = [
        room(),
        rect(1400.0, 1400.0, 1600.0, 1600.0),
        line(1500.0, 0.0, 1500.0, 1400.0),
        line(1500.0, 1612.0, 1500.0, 3000.0),
    ];
    assert_widths(&pillar, (500.0, 1000.0), &[12.0]);
    // 間仕切りの 1 本だけがつながっていて、もう 1 本は片方がわずかに離れている。
    let two = [
        room(),
        line(1500.0, 0.0, 1500.0, 2980.0),
        line(2500.0, 0.0, 2500.0, 2990.0),
    ];
    assert_widths(&two, (500.0, 1000.0), &[20.0, 10.0]);
    let doubled = [
        room(),
        line(1500.0, 0.0, 1500.0, 2980.0),
        line(1500.0, 0.0, 1500.0, 2980.0),
    ];
    assert_widths(&doubled, (500.0, 1000.0), &[20.0]);
    // 厚みのある間仕切り。もう 1 本が届いていれば、部屋は分かれていて、残るのは厚みの分だけ。
    let thick = |other: f64| {
        let side = |x: f64, to: f64| line(x, 0.0, x, to);
        [room(), side(1500.0, 2980.0), side(1522.0, other)]
    };
    assert_widths(&thick(2985.0), (500.0, 1000.0), &[20.0, 15.0]);
    assert_widths(&thick(3000.0), (500.0, 1000.0), &[]);
}

/// T 字や十字の所で線を分けて描いた間仕切りも、続けて測った長さで見る。曲がって続くものは、別の線。
#[test]
fn a_partition_cut_at_a_junction_is_one_run() {
    let stem = |from: f64, to: f64| line(1500.0, from, 1500.0, to);
    let shelf = line(1500.0, 2900.0, 0.0, 2900.0);
    let cut = [
        room(),
        stem(0.0, 2900.0),
        stem(2900.0, 2980.0),
        shelf.clone(),
    ];
    assert_widths(&cut, (3000.0, 1000.0), &[20.0]);
    // T 字が 2 つ。どの 1 本も、向きも、描いた順によらない。
    let pieces = [
        line(1500.0, 2980.0, 1500.0, 2900.0),
        shelf,
        line(1500.0, 2850.0, 1500.0, 2900.0),
        line(1500.0, 2850.0, 1600.0, 2850.0),
        stem(0.0, 2850.0),
        room(),
    ];
    assert_widths(&pieces, (3000.0, 1000.0), &[20.0]);
    // 壁の途中から出た短い線には、曲がった先の壁の長さを足さない。
    let shelves = [
        line(0.0, 2900.0, 1500.0, 2900.0),
        line(1500.0, 2900.0, 4000.0, 2900.0),
    ];
    let peg = [&[room(), stem(2900.0, 2980.0)][..], &shelves].concat();
    assert_widths(&peg, (500.0, 2950.0), &[]);
}

/// 横のもののほうが近くても、向いている先の壁までのすき間を言う。
#[test]
fn something_beside_the_end_does_not_hide_the_gap() {
    let wall = |x: f64| line(x, 0.0, x, 2980.0);
    let pillar = [room(), wall(1500.0), rect(1515.0, 2800.0, 1800.0, 2990.0)];
    assert_widths(&pillar, (500.0, 1000.0), &[20.0]);
    let round = [room(), wall(1500.0), circle(1615.0, 2980.0, 100.0)];
    assert_widths(&round, (500.0, 1000.0), &[20.0]);
    assert_widths(
        &[room(), wall(1500.0), wall(1515.0)],
        (500.0, 1000.0),
        &[20.0, 20.0],
    );
}

/// 部屋がいくつもある間取りで、間仕切りが何本も届いていなければ、全部答える。
#[test]
fn many_partitions_that_miss_are_all_told() {
    // 差し渡し 10000 なので、すき間 50 まで。3 × 2 の 6 部屋。
    let house = rect(0.0, 0.0, 8000.0, 6000.0);
    let partition = |x: f64, y: f64| line(x, y + 20.0, x, y + 2980.0);
    let floating = [
        house.clone(),
        line(30.0, 3000.0, 7970.0, 3000.0),
        partition(2700.0, 0.0),
        partition(5400.0, 0.0),
        partition(2700.0, 3000.0),
        partition(5400.0, 3000.0),
    ];
    let widths = [&[30.0; 2][..], &[20.0; 8]].concat();
    assert_widths(&floating, (1000.0, 1000.0), &widths);
    // 厚みのある間仕切り。片方だけが届いていない。
    let mut thick = vec![house];
    thick.extend([3000.0, 3100.0].map(|y| line(0.0, y, 7980.0, y)));
    for x in [2700.0, 2800.0, 5400.0, 5500.0] {
        thick.push(line(x, 0.0, x, 2980.0));
        thick.push(line(x, 6000.0, x, 3120.0));
    }
    assert_widths(&thick, (1000.0, 1000.0), &[20.0; 10]);
}

/// 床の目地のように、わざと離して並べた線では何も言わない。数えるのは、離れた端の数。
#[test]
fn a_pattern_of_lines_drawn_apart_is_not_told() {
    // 上と下が、どちらも `gap` 離れた目地を `count` 本。
    let joints = |count: u8, gap: f64| {
        let pitch = 4000.0 / f64::from(count + 1);
        let at = |i| pitch * f64::from(i);
        let joint = |i| line(at(i), gap, at(i), 3000.0 - gap);
        [vec![room()], (1..=count).map(joint).collect()].concat()
    };
    assert_widths(&joints(19, 10.0), (3990.0, 5.0), &[]);
    assert_widths(&joints(7, 10.0), (3990.0, 5.0), &[]);
    assert_widths(&joints(6, 10.0), (3990.0, 5.0), &[10.0; 12]);
    for few in 2..=4 {
        let told = vec![10.0; 2 * usize::from(few)];
        assert_widths(&joints(few, 10.0), (3990.0, 5.0), &told);
    }
    // 片方の端だけが離れた目地。離れた端が 12 までなら出す。
    let one_end = |count: u8| {
        let pitch = 4000.0 / f64::from(count + 1);
        let at = |i| pitch * f64::from(i);
        let joint = |i| line(at(i), 0.0, at(i), 2990.0);
        [vec![room()], (1..=count).map(joint).collect()].concat()
    };
    assert_widths(&one_end(12), (3990.0, 5.0), &[10.0; 12]);
    assert_widths(&one_end(13), (3990.0, 5.0), &[]);
    // 線の間隔が、すき間より狭い。
    let comb = (1..1000).map(|i| line(4.0 * f64::from(i), 0.0, 4.0 * f64::from(i), 2990.0));
    let comb = [vec![room()], comb.collect()].concat();
    assert_widths(&comb, (3990.0, 2995.0), &[]);
}

/// 同じ所を指している間は探し直さず、別の所を指せばその所のものを答える。
#[test]
fn the_gaps_of_a_place_are_looked_for_once() {
    let g = [
        room(),
        line(2000.0, 0.0, 2000.0, 3000.0),
        line(1000.0, 0.0, 1000.0, 2990.0),
        line(3000.0, 0.0, 3000.0, 2985.0),
        rect(500.0, 500.0, 600.0, 600.0),
    ];
    let mut index = RegionIndex::new(&g);
    for (x, width) in [
        (200.0, 10.0),
        (1500.0, 10.0),
        (450.0, 10.0),
        (2500.0, 15.0),
        (700.0, 10.0),
    ] {
        let shape = index.preview(p(x, 550.0), 0.0).expect("囲まれている");
        let found: Vec<f64> = shape
            .near_misses
            .iter()
            .map(super::super::Gap::width)
            .collect();
        assert!(
            found.len() == 1 && (found[0] - width).abs() < super::CLOSE,
            "{x}: {found:?}"
        );
    }
    assert_eq!(index.faces.searched, 2);
}

/// 直しても所が分かれない線と、わざと離して描いた線では、何も言わない。
#[test]
fn lines_drawn_apart_on_purpose_are_not_told() {
    let cases: [(&str, Vec<Geometry>); 13] = [
        ("出入り口", vec![line(1500.0, 0.0, 1500.0, 2200.0)]),
        (
            "すき間の広い間仕切り",
            vec![line(1500.0, 0.0, 1500.0, 2960.0)],
        ),
        (
            "開いた扉",
            vec![
                line(1000.0, 0.0, 1000.0, 800.0),
                arc(1000.0, 0.0, 800.0, 10.0, 90.0),
            ],
        ),
        (
            "片方だけが壁に近い線",
            vec![line(1500.0, 10.0, 1500.0, 1500.0)],
        ),
        ("閉じた家具", vec![rect(10.0, 10.0, 900.0, 600.0)]),
        ("丸い柱", vec![circle(210.0, 210.0, 200.0)]),
        // 端は 3 つの壁のどれにも近い。
        ("壁に沿った手すり", vec![line(20.0, 20.0, 3980.0, 20.0)]),
        (
            "横の壁にもっと近い手すり",
            vec![line(5.0, 20.0, 3995.0, 20.0)],
        ),
        ("角の短い印", vec![line(5.0, 60.0, 60.0, 5.0)]),
        (
            "引き違いの戸",
            vec![
                line(1500.0, 0.0, 1500.0, 1520.0),
                line(1520.0, 1480.0, 1520.0, 3000.0),
            ],
        ),
        (
            "破線を 1 本ずつ",
            (0..60)
                .map(|i| f64::from(i) * 50.0)
                .map(|y| line(1500.0, y, 1500.0, y + 35.0))
                .collect(),
        ),
        (
            "離して並べた線",
            (1..100)
                .map(|i| f64::from(i) * 20.0)
                .map(|x| line(x, 500.0, x, 1500.0))
                .collect(),
        ),
        (
            "開いた家具",
            sides(&[(500.0, 500.0), (900.0, 500.0), (900.0, 900.0)])[..2].to_vec(),
        ),
    ];
    for (name, lines) in cases {
        let g: Vec<Geometry> = std::iter::once(room()).chain(lines).collect();
        assert_eq!(widths(&g, (2500.0, 2500.0)), [0.0; 0], "{name}");
    }
}

/// 壁からはみ出した線の端は、届いていないのではない。
#[test]
fn an_overshoot_is_not_told() {
    let g = [
        room(),
        rect(-100.0, -100.0, 4100.0, 3100.0),
        line(1500.0, -90.0, 1500.0, 3000.0),
    ];
    assert_widths(&g, (-50.0, 1000.0), &[]);
    assert_widths(&g, (500.0, 1000.0), &[]);
}

/// 島の中・隣の部屋のすき間は、この所のものではない。
#[test]
fn only_the_gaps_of_this_place() {
    let g = [
        room(),
        rect(1000.0, 1000.0, 2000.0, 2000.0),
        line(1500.0, 1000.0, 1500.0, 1995.0),
        line(3000.0, 0.0, 3000.0, 3000.0),
        line(3000.0, 1500.0, 3997.0, 1500.0),
    ];
    assert_widths(&g, (500.0, 500.0), &[]);
    assert_widths(&g, (1200.0, 1500.0), &[5.0]);
    assert_widths(&g, (3500.0, 500.0), &[3.0]);
}

/// 何万本もの線がある所でも、すき間を見つける。
#[test]
fn a_gap_among_many_lines() {
    let g = crowded(20_000);
    let found = RegionIndex::new(&g).find(p(3990.0, 10.0), 0.0).unwrap();
    assert_eq!(found.near_misses.len(), 1);
}

/// 部屋と、わずかに届かない間仕切りと、どこにも届いていない短い線 `count` 本。
fn crowded(count: u32) -> Vec<Geometry> {
    let mut g = vec![room(), line(1501.0, 0.0, 1501.0, 2990.0)];
    let columns = f64::from(count).sqrt().ceil();
    let (dx, dy) = (3900.0 / columns, 2900.0 / columns);
    g.extend((0..count).map(|i| {
        let row = (f64::from(i) / columns).floor();
        let (x, y) = (f64::from(i) - row * columns, row);
        let (x, y) = (50.0 + x * dx, 50.0 + y * dy);
        line(x, y, x + 0.3 * dx, y + 0.3 * dy)
    }));
    g
}

/// 速さを測る。`cargo test --release -p cad-core -- --ignored time_to_tell --nocapture`
#[test]
#[ignore = "速さを測るだけ"]
fn time_to_tell() {
    let comb = |count: u32, reach: f64| {
        let teeth = (0..count).map(|i| {
            let x = 4000.0 * f64::from(i) / f64::from(count);
            line(x, 0.0, x, reach)
        });
        std::iter::once(room()).chain(teeth).collect::<Vec<_>>()
    };
    let columns = |count: u32| {
        let circles = (0..count).map(|i| {
            let (x, y) = (f64::from(i % 100), f64::from(i / 100));
            circle(50.0 + 39.0 * x, 100.0 + 30.0 * y, 10.0)
        });
        let wall = line(3990.0, 5.0, 3990.0, 2990.0);
        [room(), wall]
            .into_iter()
            .chain(circles)
            .collect::<Vec<_>>()
    };
    let cases = [
        ("短い線 10 万本", crowded(100_000)),
        ("壁に届かない櫛 1 万本", comb(10_000, 2990.0)),
        ("柱 1,000 個", columns(1000)),
        ("柱 9,000 個", columns(9000)),
    ];
    for (name, g) in cases {
        let mut index = RegionIndex::new(&g);
        for turn in ["初めて", "2 回目"] {
            let start = std::time::Instant::now();
            let found = index.preview(p(3995.0, 2.0), 0.0);
            let took = start.elapsed();
            let told = found.map(|f| (f.holes.len(), f.near_misses.len()));
            println!("{name} {turn}: {took:?} {told:?}");
        }
    }
}
