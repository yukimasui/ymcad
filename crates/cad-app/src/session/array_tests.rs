//! ARRAY（等間隔に並べる）の `Session` での振る舞い（Issue #129、ADR-0088）。

use super::*;
use cad_core::command::{AddEntities, CreateGroup, DefineComponent, InsertInstance};
use cad_core::component::Placement;
use cad_core::geom::{Circle, Line, Polyline, Xline};
use cad_core::{Entity, LayerId};

const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Geometry {
    Geometry::Line(Line::new(p(ax, ay), p(bx, by)))
}

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn click(s: &mut Session, doc: &mut Document, at: Point2) {
    s.set_cursor(Some(at));
    s.handle_click(at, false, PICK, doc, &mut selection::ScanAll);
}

/// `geoms` を描いて、全部を選んだところ。
fn drawing(geoms: impl IntoIterator<Item = Geometry>) -> (Session, Document) {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    doc.apply(Box::new(AddEntities::many("LINE", entities.collect())))
        .expect("描ける");
    let mut s = Session::new();
    s.set_px_len(1.0);
    s.select_all(&doc);
    (s, doc)
}

/// 線分の始点。
fn starts(doc: &Document) -> Vec<(f64, f64)> {
    let start = |e: &Entity| match &e.geom {
        // 丸めの誤差を落とす。
        Geometry::Line(l) => ((l.a.x * 1e6).round() / 1e6, (l.a.y * 1e6).round() / 1e6),
        other => panic!("線分ではない: {other:?}"),
    };
    // -0 を 0 にそろえる。
    let plain = |(x, y): (f64, f64)| (x + 0.0, y + 0.0);
    let all = doc.entities().iter().map(|(_, e)| plain(start(e)));
    all.collect()
}

fn last_error(s: &Session) -> Option<&str> {
    let lines = s.cmdline.history();
    lines
        .filter(|l| l.kind == LineKind::Error)
        .last()
        .map(|l| l.text.as_str())
}

/// マウスだけで縦横に並べる。決める前に、できる図形と個数が見え、見えたとおりになる。`Ctrl+Z` 1 回で戻る。
#[test]
fn a_grid_is_placed_with_the_mouse_alone() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    feed(&mut s, &mut doc, "AR");
    click(&mut s, &mut doc, p(0.0, 0.0));
    assert_eq!(s.preview(Some(p(10.0, 20.0)), &doc).len(), 3, "2 × 2 の隣");
    click(&mut s, &mut doc, p(10.0, 20.0));

    // 端の位置は、いちばん近い個数になる。反対側へも伸ばせる。
    let far = p(-32.0, 41.0);
    s.set_cursor(Some(far));
    assert_eq!(s.preview(Some(far), &doc).len(), 11);
    assert_eq!(
        s.readout(Some(far), &doc).as_deref(),
        Some("4 列 × 3 行（12 個）")
    );
    click(&mut s, &mut doc, far);
    assert_eq!(s.active_command(), None);
    let made = starts(&doc);
    assert_eq!(made.len(), 12);
    assert!(made.contains(&(-30.0, 40.0)) && made.contains(&(-10.0, 20.0)));

    feed(&mut s, &mut doc, "UNDO");
    assert_eq!(starts(&doc).len(), 1);
}

/// 横へまっすぐ動かしたつもりのクリックが少しずれても、1 列に並ぶ。打った座標のわずかな差は、そのまま使う。
#[test]
fn a_nearly_straight_click_makes_a_single_row() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    feed(&mut s, &mut doc, "AR");
    click(&mut s, &mut doc, p(0.0, 0.0));
    click(&mut s, &mut doc, p(50.0, 2.0));
    assert!(s.prompt().starts_with("個数か"), "{}", s.prompt());
    feed(&mut s, &mut doc, "3");
    let made = starts(&doc);
    assert_eq!(made.len(), 3);
    assert!(made.iter().all(|(_, y)| *y == 0.0), "{made:?}");

    // 長さだけを打っても同じ。
    feed(&mut s, &mut doc, "UNDO");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "AR");
    click(&mut s, &mut doc, p(0.0, 0.0));
    s.set_cursor(Some(p(50.0, 2.0)));
    feed(&mut s, &mut doc, "20");
    feed(&mut s, &mut doc, "3");
    assert_eq!(starts(&doc), [(0.0, 0.0), (20.0, 0.0), (40.0, 0.0)]);

    feed(&mut s, &mut doc, "UNDO");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "AR");
    click(&mut s, &mut doc, p(0.0, 0.0));
    feed(&mut s, &mut doc, "@50,2");
    assert!(s.prompt().starts_with("列の数か"), "{}", s.prompt());
}

/// 個数を打ってからクリックすると、打った数で決まる。クリックした所の個数にはならない。
#[test]
fn a_typed_count_wins_over_the_place_clicked() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    feed(&mut s, &mut doc, "AR");
    feed(&mut s, &mut doc, "0,0");
    feed(&mut s, &mut doc, "@10,10");
    s.cmdline.set_input_for_test("4");
    let far = p(85.0, 21.0);
    s.set_cursor(Some(far));
    assert_eq!(s.preview(Some(far), &doc).len(), 11, "4 列 × 3 行が見える");
    click(&mut s, &mut doc, far);
    assert!(s.prompt().contains("4 列"), "{}", s.prompt());
    s.cmdline.set_input_for_test("2");
    assert_eq!(s.preview(Some(far), &doc).len(), 7);
    click(&mut s, &mut doc, far);
    assert_eq!(starts(&doc).len(), 8);
    assert!(!s.cmdline.has_input(), "次へ漏れない");
}

/// 円形に並べる。1 周なら最後の 1 個は元に重ならない。角度を決めれば、その端にも置く。
#[test]
fn a_ring_is_placed_around_a_center() {
    let (mut s, mut doc) = drawing([line(9.0, 0.0, 11.0, 0.0)]);
    for text in ["AR", "P"] {
        feed(&mut s, &mut doc, text);
    }
    click(&mut s, &mut doc, p(0.0, 0.0));
    // 真ん中が右にあるので、真上は 90°。
    assert_eq!(s.readout(Some(p(1.0, 12.0)), &doc).as_deref(), Some("4 個"));
    click(&mut s, &mut doc, p(1.0, 12.0));
    assert_eq!(
        starts(&doc),
        [(9.0, 0.0), (0.0, 9.0), (-9.0, 0.0), (0.0, -9.0)]
    );

    // 時計回りに 90° の中へ 3 個、向きは変えない。
    feed(&mut s, &mut doc, "UNDO");
    s.select_all(&doc);
    for text in ["AR", "P", "0,0", "A", "-90", "T", "3"] {
        feed(&mut s, &mut doc, text);
    }
    let made = starts(&doc);
    assert_eq!(made.len(), 3);
    assert_eq!(made[2], (-1.0, -10.0), "真ん中が真下に来て、向きはそのまま");

    // 次に始めるときは、縦横・1 周・図形も回すに戻る。覚えているのは個数だけ。
    feed(&mut s, &mut doc, "UNDO");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "AR");
    assert_eq!(s.prompt(), "基点を指定 [円形(P)]:");
    for text in ["P", "0,0"] {
        feed(&mut s, &mut doc, text);
    }
    let prompt = s.prompt();
    assert!(
        prompt.contains("[全体の角度(A)=360/図形も回す(T)=オン] <Enter で 3 個>"),
        "{prompt}"
    );
    enter(&mut s, &mut doc);
    assert_eq!(starts(&doc).len(), 3);
}

/// 指した点のわずかなずれは捨てるだけで、間隔は伸びない。COPY の `A` も同じで、列が傾かない。
#[test]
fn a_nearly_straight_click_does_not_stretch_the_spacing() {
    let along = |points: Vec<(f64, f64)>| points.last().copied();
    for (at, end) in [
        (p(50.0, 2.0), (200.0, 0.0)),
        (p(-50.0, -3.0), (-200.0, 0.0)),
        (p(1.0, 70.0), (0.0, 280.0)),
    ] {
        for words in [&["AR", "0,0"][..], &["CO", "0,0", "A"]] {
            let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
            for text in words {
                feed(&mut s, &mut doc, text);
            }
            // 見えているとおりになる。
            s.set_cursor(Some(at));
            let shown = s.preview(Some(at), &doc);
            let by = Point2::new(end.0 / 4.0, end.1 / 4.0) - Point2::ORIGIN;
            assert_eq!(shown, [line(0.0, 0.0, 5.0, 0.0).translated(by)]);
            click(&mut s, &mut doc, at);
            feed(&mut s, &mut doc, "5");
            assert_eq!(along(starts(&doc)), Some(end), "{words:?} {at:?}");
        }
    }
    // 覚える間隔も。
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    for _ in 0..2 {
        s.select_all(&doc);
        feed(&mut s, &mut doc, "AR");
        feed(&mut s, &mut doc, "0,0");
        if doc.entities().len() == 1 {
            click(&mut s, &mut doc, p(50.0, 2.0));
            feed(&mut s, &mut doc, "2");
        }
    }
    assert!(s.prompt().contains("間隔 50,0>"), "{}", s.prompt());

    // 最後の位置で決めるときも。長さだけを打てば、その長さの列になる。打った座標は、そのまま使う。
    for (texts, end) in [
        (&["F", "#"][..], (90.0, 0.0)),
        (&["30"], (60.0, 0.0)),
        (&["@30,1"], (60.0, 2.0)),
    ] {
        let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
        for text in ["CO", "0,0", "A"] {
            feed(&mut s, &mut doc, text);
        }
        s.set_cursor(Some(p(90.0, -4.0)));
        for text in texts {
            if *text == "#" {
                click(&mut s, &mut doc, p(90.0, -4.0));
            } else {
                feed(&mut s, &mut doc, text);
            }
        }
        feed(&mut s, &mut doc, "3");
        assert_eq!(along(starts(&doc)), Some(end), "{texts:?}");
    }
}

/// 縦横の値も次回に使え、`Enter` だけで同じものが並ぶ。
#[test]
fn the_last_grid_is_repeated_with_enter() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    for text in ["AR", "0,0", "@10,-20", "3", "2"] {
        feed(&mut s, &mut doc, text);
    }
    let made = starts(&doc);
    assert_eq!(made.len(), 6);
    feed(&mut s, &mut doc, "UNDO");
    s.select_all(&doc);
    for text in ["AR", "0,0"] {
        feed(&mut s, &mut doc, text);
    }
    enter(&mut s, &mut doc);
    enter(&mut s, &mut doc);
    assert_eq!(starts(&doc), made);
}

/// 多すぎる数は、決める前から理由が出て、作らずに断る。同じ段階のまま打ち直せる。
#[test]
fn too_many_copies_are_refused_before_anything_is_made() {
    let dense = Polyline::new((0..99).map(|i| p(f64::from(i), 0.0)).collect(), false);
    let (mut s, mut doc) = drawing([Geometry::Polyline(dense)]);
    for text in ["AR", "0,0", "@0,10"] {
        feed(&mut s, &mut doc, text);
    }
    // 頂点も数えるので、線 1 本でも 100 個ぶん。
    feed(&mut s, &mut doc, "502");
    let why = "多すぎます（この図形は 501 個まで並べられます）";
    assert_eq!(last_error(&s), Some(why));
    assert_eq!(s.readout(Some(p(0.0, 9e9)), &doc).as_deref(), Some(why));
    assert!(s.preview(Some(p(0.0, 9e9)), &doc).is_empty());
    for bad in ["1", "2.5", "-3"] {
        feed(&mut s, &mut doc, bad);
        assert_eq!(doc.entities().len(), 1, "{bad}");
        assert_eq!(s.active_command(), Some("ARRAY"), "{bad}");
    }
    feed(&mut s, &mut doc, "501");
    assert_eq!(doc.entities().len(), 501);
}

/// 数が多いときの仮の形は、枠だけにして、いつも数えられるほどに抑える。
#[test]
fn the_ghost_stays_light_for_many_copies() {
    let circles = (0..50).map(|i| Geometry::Circle(Circle::new(p(f64::from(i), 0.0), 0.4)));
    let (mut s, mut doc) = drawing(circles);
    for text in ["AR", "0,0", "@100,100"] {
        feed(&mut s, &mut doc, text);
    }
    let boxes = s.preview(Some(p(1900.0, 1900.0)), &doc);
    assert_eq!(boxes.len(), 400, "1 個ずつの枠（最後の 1 つは重ねる）");
    assert!(boxes.iter().all(|g| matches!(g, Geometry::Polyline(_))));
    let edges = s.preview(Some(p(2900.0, 2900.0)), &doc);
    assert_eq!(edges.len(), 900, "900 個もまだ全部");
    s.handle_submission(Submission::Cancel, &mut doc);

    // 作図線には枠が無いので、線のまま間を引く。
    let across = Geometry::Xline(Xline::new(p(0.0, 0.0), cad_core::geom::Vec2::Y).unwrap());
    let (mut s, mut doc) = drawing([across]);
    for text in ["AR", "0,0", "@1,0"] {
        feed(&mut s, &mut doc, text);
    }
    let lines = s.preview(Some(p(40_000.0, 0.0)), &doc);
    assert!((500..=1001).contains(&lines.len()), "{}", lines.len());
}

/// グループと部品は、COPY と同じく元のグループ・元の定義のまま増える。
#[test]
fn groups_and_parts_are_copied_like_copy_does() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    let part = vec![Entity::new(line(0.0, 0.0, 1.0, 1.0), LayerId::ZERO)];
    let define = DefineComponent::new("TEST", "窓", Point2::ORIGIN, part);
    doc.apply(Box::new(define)).unwrap();
    let def = doc.definitions().by_name("窓").unwrap();
    let place = Placement {
        origin: p(20.0, 0.0),
        rotation: 0.0,
        scale: 1.0,
        flipped: false,
    };
    doc.apply(Box::new(InsertInstance::new(
        "TEST",
        def,
        place,
        LayerId::ZERO,
    )))
    .unwrap();
    let all = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "組", all)))
        .unwrap();
    s.select_all(&doc);
    for text in ["AR", "0,0", "@0,10", "3"] {
        feed(&mut s, &mut doc, text);
    }
    let group = doc.groups().by_name("組");
    assert_eq!(doc.entities().len(), 6);
    assert!(doc.entities().iter().all(|(_, e)| e.group == group));
    let parts = doc.entities().iter();
    let parts =
        parts.filter(|(_, e)| matches!(&e.geom, Geometry::Instance(i) if i.definition == def));
    assert_eq!(parts.count(), 3);
}

/// 回さずに円形に並べるとき、図形の真ん中が中心にあると、全部が重なるので断る。
#[test]
fn copies_that_would_all_overlap_are_refused() {
    let (mut s, mut doc) = drawing([line(-1.0, 0.0, 1.0, 0.0)]);
    for text in ["AR", "P", "0,0", "T", "4"] {
        feed(&mut s, &mut doc, text);
    }
    assert_eq!(doc.entities().len(), 1);
    assert!(last_error(&s).is_some_and(|e| e.contains("回します")));
    feed(&mut s, &mut doc, "T");
    feed(&mut s, &mut doc, "4");
    assert_eq!(doc.entities().len(), 4);
}

// ---- COPY の等間隔 -------------------------------------------------------------

/// `次の 1 個` は指した間隔で、`最後の 1 個` は指した所までを等分して並ぶ。個数を決める段階で切り替えても、
/// 仮の形と結果が同じになる。
#[test]
fn copy_puts_a_row_by_the_next_or_the_last_position() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    for text in ["CO", "0,0", "A", "30,0"] {
        feed(&mut s, &mut doc, text);
    }
    let far = p(89.0, 3.0);
    s.set_cursor(Some(far));
    assert_eq!(s.preview(Some(far), &doc).len(), 3);
    assert_eq!(
        s.readout(Some(far), &doc).as_deref(),
        Some("元も入れて 4 個（間隔 30）")
    );
    click(&mut s, &mut doc, far);
    let row = [(0.0, 0.0), (30.0, 0.0), (60.0, 0.0), (90.0, 0.0)];
    assert_eq!(starts(&doc), row);
    assert_eq!(s.active_command(), Some("COPY"), "続けて置ける");
    assert!(s.prompt().contains("複写 3 個"), "{}", s.prompt());

    // 途中の Ctrl+Z は、並べた分をまとめて戻す。
    feed(&mut s, &mut doc, "UNDO");
    assert_eq!(starts(&doc).len(), 1);
    s.cancel();

    s.select_all(&doc);
    for text in ["CO", "0,0", "A", "30,0", "F"] {
        feed(&mut s, &mut doc, text);
    }
    // 10 の所に次の 1 個が来る → 30 までを 3 等分。
    s.set_cursor(Some(p(11.0, 0.0)));
    assert_eq!(
        s.readout(Some(p(11.0, 0.0)), &doc).as_deref(),
        Some("元も入れて 4 個（間隔 10）")
    );
    enter(&mut s, &mut doc);
    let split = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)];
    assert_eq!(starts(&doc), split, "前の 4 個");
}

/// 打った個数は、クリックで決めても使われる。並べられない数は、そのまま待つ。
#[test]
fn copy_uses_the_typed_count_and_refuses_what_cannot_be_placed() {
    let (mut s, mut doc) = drawing([line(0.0, 0.0, 5.0, 0.0)]);
    for text in ["CO", "0,0", "A"] {
        feed(&mut s, &mut doc, text);
    }
    feed(&mut s, &mut doc, "0,0");
    assert_eq!(last_error(&s), Some("基点と同じ点です"));
    feed(&mut s, &mut doc, "10,0");
    for (text, why) in [
        ("1", "並べる個数は 2 以上を指定してください"),
        ("2.5", "個数は 1 以上の整数を指定してください"),
        ("60000", "多すぎます（この図形は 50001 個まで並べられます）"),
    ] {
        feed(&mut s, &mut doc, text);
        assert_eq!(last_error(&s), Some(why));
        assert_eq!(doc.entities().len(), 1);
    }
    s.cmdline.set_input_for_test("5");
    click(&mut s, &mut doc, p(200.0, 0.0));
    assert_eq!(doc.entities().len(), 5);
}

/// 円形の全体の角度に、元の図形と同じ向きは使えない。ごくわずかにずれていても、最後の 1 個が元に重なる。
/// 打った 360 は 1 周。
#[test]
fn the_whole_angle_cannot_point_at_the_original() {
    let (mut s, mut doc) = drawing([line(9.0, 0.0, 11.0, 0.0)]);
    for text in ["AR", "P", "0,0", "A"] {
        feed(&mut s, &mut doc, text);
    }
    let why = "元の図形と同じ向きです。離れた向きを指定してください";
    // 画面で 1px（ここでは 1）未満。
    let hair = 1.0 / 10_000_000.0;
    for y in [0.0, hair, -hair, 0.9, -0.9] {
        let at = p(20.0, y);
        assert_eq!(s.readout(Some(at), &doc).as_deref(), Some(why), "{y}");
        assert!(s.preview(Some(at), &doc).is_empty(), "{y}");
        click(&mut s, &mut doc, at);
        assert_eq!(last_error(&s), Some(why), "{y}");
        assert!(s.prompt().starts_with("全体の角度か"), "{y}");
    }
    feed(&mut s, &mut doc, "0");
    assert_eq!(last_error(&s), Some(why));
    feed(&mut s, &mut doc, "360");
    feed(&mut s, &mut doc, "4");
    assert_eq!(starts(&doc).len(), 4);
}

/// 1 つだけでも重すぎる図形には、「分けて選んで」とは言わない。
#[test]
fn a_single_heavy_shape_is_not_told_to_be_split() {
    let dense = |y: f64| {
        let points = (0..50_100).map(|i| p(f64::from(i), y));
        Geometry::Polyline(Polyline::new(points.collect(), false))
    };
    for (shapes, why) in [
        (vec![dense(0.0)], "この図形は、中身が多すぎて並べられません"),
        (
            vec![dense(0.0), dense(5.0)],
            "選んだ図形が多すぎて並べられません。分けて選んでください",
        ),
    ] {
        let (mut s, mut doc) = drawing(shapes);
        for text in ["AR", "0,0", "0,10", "3"] {
            feed(&mut s, &mut doc, text);
        }
        assert_eq!(last_error(&s), Some(why));
    }
}
