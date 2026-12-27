//! 面積を測る（AREA。Issue #126 の段階 2）。

use cad_core::command::{AddEntities, SetLayerProperties};
use cad_core::geom::{Circle, Hatch, HatchFill, Line, Point2, Polyline};
use cad_core::{Document, Entity, Geometry, LayerId};
use egui_kittest::Harness;

use super::context_menu::right_click;
use super::redo_ids::{errors, run};
use super::{app, click, frame, hover, press, settle, CadApp, LineKind};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn wall(x1: f64, y1: f64, x2: f64, y2: f64) -> Geometry {
    Geometry::Line(Line::new(p(x1, y1), p(x2, y2)))
}

fn add(doc: &mut Document, geoms: Vec<Geometry>) {
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect::<Vec<_>>());
    doc.apply(Box::new(add)).expect("追加できるはず");
}

/// 線で仕切った 2 部屋。左は 100×100 で、中に半径 10 の柱。右は 200×100。
fn two_rooms() -> Harness<'static, CadApp> {
    with([
        wall(100.0, 100.0, 400.0, 100.0),
        wall(400.0, 100.0, 400.0, 200.0),
        wall(400.0, 200.0, 100.0, 200.0),
        wall(100.0, 200.0, 100.0, 100.0),
        wall(200.0, 100.0, 200.0, 200.0),
        Geometry::Circle(Circle::new(p(150.0, 150.0), 10.0)),
    ])
}

fn with(geoms: impl IntoIterator<Item = Geometry>) -> Harness<'static, CadApp> {
    let mut h = app();
    add(&mut h.state_mut().doc, geoms.into_iter().collect());
    run(&mut h, "Z");
    run(&mut h, "0,0");
    run(&mut h, "500,300");
    h
}

fn screen(h: &Harness<'_, CadApp>, at: Point2) -> egui::Pos2 {
    h.state().viewport.model_to_screen(at)
}

fn click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    click(h, at);
}

fn shift_click_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    let shift = |on| {
        egui::Event::ModifiersChanged(if on {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        })
    };
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::SHIFT,
    };
    frame(
        h,
        [shift(true), egui::Event::PointerMoved(at), button(true)],
    );
    frame(h, [button(false)]);
    frame(h, [shift(false)]);
    settle(h);
}

fn hover_at(h: &mut Harness<'_, CadApp>, at: Point2) {
    let at = screen(h, at);
    hover(h, at);
}

fn readout(h: &Harness<'_, CadApp>) -> Option<String> {
    let app = h.state();
    app.session.readout(app.cursor_model, &app.doc)
}

fn tints(h: &Harness<'_, CadApp>) -> usize {
    let app = h.state();
    app.session.tints(app.cursor_model, &app.doc).len()
}

fn answers(h: &Harness<'_, CadApp>) -> Vec<String> {
    let lines = h.state().session.cmdline.history();
    lines
        .filter(|l| l.kind == LineKind::Answer)
        .map(|l| l.text.clone())
        .collect()
}

const LEFT: &str = "囲まれた所 面積 9685.8407 周の長さ 462.8319";
const RIGHT: &str = "囲まれた所 面積 20000 周の長さ 600";

/// 部屋の中へ動かすと、塗られて面積が見え、クリックで履歴に残る。続けてクリックすると合計。測った所は
/// 塗ったままで、終えると消える。
#[test]
fn clicking_rooms_adds_them_up() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    hover_at(&mut h, p(50.0, 50.0));
    assert_eq!((readout(&h), tints(&h)), (None, 0), "囲まれていない所");
    hover_at(&mut h, p(120.0, 120.0));
    assert_eq!(readout(&h).as_deref(), Some(LEFT));
    assert_eq!(tints(&h), 1);
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h), [LEFT]);

    hover_at(&mut h, p(300.0, 150.0));
    assert_eq!(tints(&h), 2);
    let total = format!("{RIGHT} 合計 29685.8407");
    let beside = total.replace(" 合計", "\n合計");
    assert_eq!(readout(&h), Some(beside));
    click_at(&mut h, p(300.0, 150.0));
    assert_eq!(answers(&h), [LEFT, &total]);

    press(&mut h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool());
    assert_eq!(tints(&h), 0);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// `Shift` を押しながらか、`S` の後のクリックは引く。同じ所は 2 度足さず、`U` で 1 つ戻る。
#[test]
fn rooms_can_be_taken_off_and_steps_undone() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    // まだ何も測っていなければ、`Shift` を押していても足す。
    shift_click_at(&mut h, p(300.0, 150.0));
    assert_eq!(answers(&h), [RIGHT]);
    click_at(&mut h, p(310.0, 150.0));
    assert_eq!(
        errors(&h),
        ["もう測った所です（引くなら S か Shift+クリック）"]
    );
    shift_click_at(&mut h, p(120.0, 120.0));
    let removed = format!("引く {LEFT} 合計 10314.1593");
    assert_eq!(answers(&h), [RIGHT, &removed]);

    run(&mut h, "U");
    run(&mut h, "S");
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h), [RIGHT, &removed, &removed]);
    run(&mut h, "A");
    click_at(&mut h, p(120.0, 120.0));
    let last = answers(&h).pop().expect("答え");
    assert!(last.ends_with("合計 20000"), "{last}");
}

/// 同じ部屋は、どこをクリックしても 2 度数えない。囲まれた所の輪は、探し始めた点で並びが変わる。クリックした
/// 後も同じ部屋にいる間は、今の合計だけを見せて、足す色で塗らない。
#[test]
fn the_same_room_is_never_counted_twice() {
    let columns = [30.0, 70.0].map(|x| Geometry::Circle(Circle::new(p(x, 50.0), 5.0)));
    let room = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(100.0, 100.0)));
    let mut h = with([room].into_iter().chain(columns));
    let (first, second) = (p(50.0, 42.0), p(10.0, 42.0));
    let area = "9842.9204";
    let refused = "もう測った所です（引くなら S か Shift+クリック）";
    // すぐ次に・囲まれていない所をクリックした後に・`P` から戻った後に。
    let detours: [&[&str]; 3] = [
        &[],
        &["150,50"],
        &["P", "120,0", "140,0", "140,20", "", "U", "U", "U", "U", "U"],
    ];
    for detour in detours {
        run(&mut h, "AA");
        click_at(&mut h, first);
        let before = answers(&h).len();
        assert_eq!(readout(&h), Some(format!("合計 {area}")), "{detour:?}");
        assert_eq!(tints(&h), 1);
        for text in detour {
            run(&mut h, text);
        }
        let after = answers(&h).len();
        assert_eq!(after - before, usize::from(detour.len() > 1), "{detour:?}");
        for at in [second, first, second] {
            hover_at(&mut h, at);
            assert_eq!(
                readout(&h),
                Some(format!("合計 {area}")),
                "{detour:?} {at:?}"
            );
            assert_eq!(tints(&h), 1);
            click_at(&mut h, at);
            assert_eq!(errors(&h).last().map(String::as_str), Some(refused));
        }
        assert_eq!(answers(&h).len(), after);

        // 足した所は、別の点からでも引ける。引いたら、また足せる。
        shift_click_at(&mut h, second);
        let last = answers(&h).pop().expect("答え");
        assert!(
            last.starts_with("引く ") && last.ends_with(" 合計 0"),
            "{last}"
        );
        // 続けては引けない。引いた後は、今の合計だけを見せる。
        run(&mut h, "S");
        for at in [first, second] {
            hover_at(&mut h, at);
            assert_eq!(readout(&h).as_deref(), Some("合計 0"));
            click_at(&mut h, at);
            let error = errors(&h).pop();
            assert_eq!(error.as_deref(), Some("もう引いた所です"));
        }
        run(&mut h, "A");
        click_at(&mut h, first);
        assert!(answers(&h)
            .pop()
            .is_some_and(|a| a.ends_with(" 合計 9842.9204")));
        press(&mut h, egui::Key::Escape);
    }
}

/// 2 部屋を足して片方を引いたら、続けてもう 1 回は引かない。
#[test]
fn a_room_is_not_taken_off_twice_in_a_row() {
    let square = |x: f64| Geometry::Polyline(Polyline::rectangle(p(x, 100.0), p(x + 100.0, 200.0)));
    let mut h = with([square(100.0), square(200.0)]);
    run(&mut h, "AA");
    click_at(&mut h, p(150.0, 150.0));
    click_at(&mut h, p(250.0, 150.0));
    shift_click_at(&mut h, p(250.0, 150.0));
    shift_click_at(&mut h, p(260.0, 140.0));
    let error = errors(&h).pop();
    assert_eq!(error.as_deref(), Some("もう引いた所です"));
    run(&mut h, "S");
    hover_at(&mut h, p(240.0, 160.0));
    assert_eq!(readout(&h).as_deref(), Some("合計 10000"));
    assert_eq!(tints(&h), 3);
    assert_eq!(answers(&h).len(), 3);
}

/// 中庭と、その中の建物の部屋を全部足したら、建物の輪郭でまとめて引ける。
#[test]
fn a_building_can_be_taken_off_once_its_rooms_are_added() {
    let rect = |a, b| Geometry::Polyline(Polyline::rectangle(a, b));
    let yard = rect(p(100.0, 100.0), p(300.0, 200.0));
    let house = rect(p(150.0, 130.0), p(250.0, 170.0));
    let mut h = with([yard, house, wall(200.0, 130.0, 200.0, 170.0)]);
    run(&mut h, "AA");
    click_at(&mut h, p(120.0, 120.0));
    shift_click_at(&mut h, p(150.0, 140.0));
    let error = errors(&h).pop();
    assert_eq!(error.as_deref(), Some("ここは始めから抜いてあります"));
    click_at(&mut h, p(175.0, 150.0));
    click_at(&mut h, p(225.0, 150.0));
    shift_click_at(&mut h, p(150.0, 140.0));
    assert!(answers(&h)
        .pop()
        .is_some_and(|a| a.ends_with(" 合計 16000")));
}

/// 中庭（建物を抜いて測る）と、建物の部屋を 1 つだけ足したとき、まだ足していない隣の部屋は引けない。
#[test]
fn a_room_not_added_yet_is_not_taken_off_with_its_neighbour() {
    let rect = |a, b| Geometry::Polyline(Polyline::rectangle(a, b));
    let yard = rect(p(100.0, 100.0), p(300.0, 200.0));
    let house = rect(p(150.0, 130.0), p(250.0, 170.0));
    let mut h = with([yard, house, wall(200.0, 130.0, 200.0, 170.0)]);
    run(&mut h, "AA");
    click_at(&mut h, p(120.0, 120.0));
    click_at(&mut h, p(175.0, 150.0));
    let told = answers(&h);
    shift_click_at(&mut h, p(225.0, 150.0));
    let error = errors(&h).pop();
    assert_eq!(error.as_deref(), Some("ここは始めから抜いてあります"));
    assert_eq!(answers(&h), told, "合計は減らない");
    shift_click_at(&mut h, p(175.0, 150.0));
    assert!(answers(&h)
        .pop()
        .is_some_and(|a| a.ends_with(" 合計 16000")));
}

/// 部屋を 1 つだけ足したときは、建物の輪郭ごとは引けない。足していない部屋の分まで減る。
#[test]
fn a_building_with_a_room_not_added_is_not_taken_off_whole() {
    let rect = |a, b| Geometry::Polyline(Polyline::rectangle(a, b));
    let yard = rect(p(100.0, 100.0), p(300.0, 200.0));
    let house = rect(p(150.0, 130.0), p(250.0, 170.0));
    let mut h = with([yard, house, wall(200.0, 130.0, 200.0, 170.0)]);
    run(&mut h, "AA");
    click_at(&mut h, p(120.0, 120.0));
    click_at(&mut h, p(175.0, 150.0));
    let told = answers(&h);
    shift_click_at(&mut h, p(150.0, 140.0));
    let error = errors(&h).pop();
    assert!(error.is_some_and(|e| e.starts_with("足していない所も入っています")));
    assert_eq!(answers(&h), told, "合計は減らない");
    // もう 1 つの部屋も足せば引ける。
    click_at(&mut h, p(225.0, 150.0));
    shift_click_at(&mut h, p(150.0, 140.0));
    let last = answers(&h).pop();
    assert!(last.is_some_and(|a| a.ends_with(" 合計 16000")));
}

/// 原点から遠くても、中と輪郭で同じ部屋を 2 度足さない。壁が突き当たる所の丸めで、面積がわずかにずれる。
#[test]
fn a_room_far_from_the_origin_is_not_counted_twice() {
    let far = p(8_000_000.3, 8_000_000.7);
    let at = |x: f64, y: f64| p(far.x + x, far.y + y);
    let corners = [
        (0.0, 0.0),
        (91.7, 13.1),
        (77.3, 88.9),
        (31.9, 97.7),
        (-9.1, 70.3),
    ];
    let corners = corners.map(|(x, y)| at(x, y)).to_vec();
    let edge = corners[0].lerp(corners[1], 0.5);
    // 外から、辺の途中に突き当たる壁。
    let center = at(40.0, 50.0);
    let sides = corners.iter().zip(corners.iter().cycle().skip(1));
    let walls = sides.map(|(a, b)| {
        let end = a.lerp(*b, 0.3);
        Geometry::Line(Line::new(end, center.lerp(end, 1.5)))
    });
    let mut geoms: Vec<_> = walls.collect();
    geoms.push(Geometry::Polyline(Polyline::new(corners, true)));
    let mut h = with(geoms);
    run(&mut h, "Z");
    for corner in [at(-50.0, -50.0), at(150.0, 150.0)] {
        run(&mut h, &format!("{},{}", corner.x, corner.y));
    }
    for inside in [
        at(40.0, 20.0),
        at(70.0, 50.0),
        at(50.0, 80.0),
        at(10.0, 70.0),
        at(10.0, 30.0),
    ] {
        run(&mut h, "AA");
        click_at(&mut h, inside);
        let count = answers(&h).len();
        click_at(&mut h, edge);
        assert_eq!(answers(&h).len(), count, "{inside:?}");
        press(&mut h, egui::Key::Escape);
    }
}

/// 部屋を測ったときに抜けている柱は、もう 1 回は引かない。柱も入る測り方（輪郭の図形）をしたとき、柱も足して
/// あるとき、隣の部屋は引ける。
#[test]
fn a_column_left_out_from_the_start_is_not_taken_off_again() {
    let square = |x: f64| Geometry::Polyline(Polyline::rectangle(p(x, 100.0), p(x + 100.0, 200.0)));
    let column = Geometry::Circle(Circle::new(p(150.0, 150.0), 10.0));
    let mut h = with([square(100.0), column, square(200.0)]);
    let last = |h: &Harness<'_, CadApp>| answers(h).pop().expect("答え");
    run(&mut h, "AA");
    click_at(&mut h, p(120.0, 120.0));
    run(&mut h, "S");
    // 柱の中と、柱の線の上。
    for at in [p(150.0, 150.0), p(160.0, 150.0)] {
        hover_at(&mut h, at);
        let expected = "ここは始めから抜いてあります\n合計 9685.8407";
        assert_eq!(readout(&h).as_deref(), Some(expected));
        assert_eq!(tints(&h), 1);
        click_at(&mut h, at);
        let error = errors(&h).pop();
        assert_eq!(error.as_deref(), Some("ここは始めから抜いてあります"));
        let shown_at = |h: &Harness<'_, CadApp>, later: f64| {
            let app = h.state();
            let now = h.ctx.input(|i| i.time) + later;
            app.session.readout_at(app.cursor_model, &app.doc, now)
        };
        // 断った理由が赤く出ている間は、同じ文を並べない。消えたら、また出す。
        assert_eq!(shown_at(&h, 0.0).as_deref(), Some("合計 9685.8407"));
        assert_eq!(shown_at(&h, 60.0).as_deref(), Some(expected));
    }
    assert_eq!(answers(&h).len(), 1);
    click_at(&mut h, p(250.0, 150.0));
    assert!(last(&h).ends_with("合計 -314.1593"), "{}", last(&h));
    // 柱も足せば、それは引ける。
    run(&mut h, "A");
    click_at(&mut h, p(150.0, 150.0));
    shift_click_at(&mut h, p(160.0, 150.0));
    assert!(last(&h).ends_with("合計 -314.1593"), "{}", last(&h));
    let count = answers(&h).len();
    shift_click_at(&mut h, p(150.0, 150.0));
    assert_eq!(answers(&h).len(), count, "柱は 1 回だけ引ける");
    press(&mut h, egui::Key::Escape);

    run(&mut h, "AA");
    click_at(&mut h, p(100.0, 130.0));
    assert!(last(&h).starts_with("閉じた図形 面積 10000 "));
    shift_click_at(&mut h, p(150.0, 150.0));
    assert!(last(&h).ends_with("合計 9685.8407"), "{}", last(&h));
}

/// 島の無い部屋は、中を指しても、輪郭の図形を指しても同じ所。
#[test]
fn a_room_and_its_outline_are_the_same_place() {
    let room = Polyline::rectangle(p(100.0, 100.0), p(200.0, 200.0));
    let mut h = with([Geometry::Polyline(room)]);
    run(&mut h, "AA");
    click_at(&mut h, p(150.0, 150.0));
    click_at(&mut h, p(100.0, 130.0));
    assert_eq!(answers(&h), ["囲まれた所 面積 10000 周の長さ 400"]);
    assert_eq!(errors(&h).len(), 1);
}

/// 丸い部屋の壁に柱が内から触れていても、面積は正確。輪から求め直すと、弦で近似する分がずれる。
#[test]
fn a_column_touching_a_round_wall_does_not_blur_the_area() {
    // 中心どうしの距離は 400。
    let circles = [(500.0, 500.0, 500.0), (740.0, 820.0, 100.0)];
    let circles = circles.map(|(x, y, r)| Geometry::Circle(Circle::new(p(x, y), r)));
    let mut h = with(circles);
    run(&mut h, "AA");
    run(&mut h, "300,300");
    let answer = answers(&h).pop().expect("答え");
    assert!(answer.contains("面積 753982.2369 "), "{answer}");
}

/// 線の上なら、その図形。中の島は抜かない。塗りは縁を指したときだけで、中では囲まれた所。線の無い所に
/// ある塗りは、中でも測れる。
#[test]
fn a_figure_is_measured_by_its_line() {
    let square = |x: f64| Polyline::rectangle(p(x, 100.0), p(x + 100.0, 200.0));
    let fill = |x: f64| {
        let hatch = Hatch::new(vec![square(x)], HatchFill::Solid).expect("塗れる");
        Geometry::Hatch(hatch)
    };
    let mut h = with([
        Geometry::Polyline(square(100.0)),
        Geometry::Circle(Circle::new(p(150.0, 150.0), 10.0)),
        fill(300.0),
    ]);
    run(&mut h, "AA");
    let cases = [
        (p(100.0, 130.0), "閉じた図形 面積 10000 周の長さ 400"),
        (p(160.0, 150.0), "閉じた図形 面積 314.1593 周の長さ 62.8319"),
        (p(150.0, 150.0), "囲まれた所 面積 314.1593 周の長さ 62.8319"),
        (p(120.0, 120.0), LEFT),
        (p(300.0, 150.0), "塗り 面積 10000 周の長さ 400"),
        (p(350.0, 150.0), "塗り 面積 10000 周の長さ 400"),
    ];
    for (at, expected) in cases {
        hover_at(&mut h, at);
        assert_eq!(readout(&h).as_deref(), Some(expected), "{at:?}");
        assert_eq!(tints(&h), 1);
        click_at(&mut h, at);
        assert_eq!(answers(&h).last().map(String::as_str), Some(expected));
        run(&mut h, "U");
    }
    // ロックしたレイヤの図形も測れる。ふつうの線が重なっていても。
    let over = wall(100.0, 100.0, 100.0, 200.0);
    add(&mut h.state_mut().doc, vec![over]);
    let lock = SetLayerProperties::new(LayerId::ZERO).locked(true);
    let app = h.state_mut();
    app.doc.apply(Box::new(lock)).expect("ロックできる");
    settle(&mut h);
    click_at(&mut h, p(100.0, 130.0));
    assert_eq!(answers(&h).last().map(String::as_str), Some(cases[0].1));
}

/// 囲まれていない所は理由を言って、すき間に印を付ける。印は、次に測れたら消える。終えても残り、
/// 何もしていないときの `Esc` か、次に測り始めたときに消える。
#[test]
fn an_open_room_shows_where_it_leaks() {
    let mut h = with([
        wall(100.0, 100.0, 195.0, 100.0),
        wall(200.0, 100.0, 200.0, 200.0),
        wall(200.0, 200.0, 100.0, 200.0),
        wall(100.0, 200.0, 100.0, 100.0),
        Geometry::Circle(Circle::new(p(300.0, 150.0), 20.0)),
    ]);
    let is_marked = |h: &Harness<'_, CadApp>| h.state().session.region_gap().is_some();
    run(&mut h, "AA");
    click_at(&mut h, p(150.0, 150.0));
    assert_eq!(
        errors(&h),
        ["囲まれていません。線の間が開いています（幅 5）"]
    );
    assert!(is_marked(&h));
    click_at(&mut h, p(300.0, 150.0));
    assert!(!is_marked(&h));
    click_at(&mut h, p(150.0, 150.0));
    assert!(is_marked(&h));
    press(&mut h, egui::Key::Escape);
    assert!(is_marked(&h), "線を直しに行く目当てになる");
    press(&mut h, egui::Key::Escape);
    assert!(!is_marked(&h));
    run(&mut h, "AA");
    click_at(&mut h, p(150.0, 150.0));
    press(&mut h, egui::Key::Enter);
    assert!(is_marked(&h));
    run(&mut h, "AA");
    assert!(!is_marked(&h));
}

/// 囲まれていない所は、点を順に指して測る。角にスナップが効き、測ったらまたクリックで足せる。
#[test]
fn an_open_place_is_measured_point_by_point() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    click_at(&mut h, p(300.0, 150.0));
    run(&mut h, "P");
    for corner in [p(100.0, 100.0), p(400.0, 100.0)] {
        let near = screen(&h, corner) + egui::vec2(3.0, 3.0);
        click(&mut h, near);
    }
    press(&mut h, egui::Key::Enter);
    assert!(errors(&h)[0].starts_with("囲む点を 3 つ以上"));
    for text in ["400,50", "300,50", "U", "100,50"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Enter);
    let polygon = "点で囲んだ所 面積 15000 周の長さ 700 合計 35000";
    assert_eq!(answers(&h), [RIGHT, polygon]);
    click_at(&mut h, p(120.0, 120.0));
    assert_eq!(answers(&h).len(), 3, "囲まれた所を指す段階に戻っている");
    right_click(&mut h, egui::pos2(500.0, 400.0));
    assert!(!h.state().session.has_active_tool());
}

/// 大きい面積には ㎡ を添える。
#[test]
fn a_large_area_is_also_told_in_square_meters() {
    let mut h = with([Geometry::Polyline(Polyline::rectangle(
        p(0.0, 0.0),
        p(3640.0, 2730.1),
    ))]);
    run(&mut h, "AA");
    run(&mut h, "1000,1000");
    assert_eq!(
        answers(&h),
        ["囲まれた所 面積 9937564（9.94 ㎡） 周の長さ 12740.2"]
    );
}

/// 測っても図面は変わらない。「変更あり」にならず、取り消しも、やり直しもそのまま。
#[test]
fn measuring_an_area_leaves_the_drawing_alone() {
    let mut h = two_rooms();
    add(&mut h.state_mut().doc, vec![wall(0.0, 0.0, 9.0, 0.0)]);
    run(&mut h, "U");
    h.state_mut().doc.mark_saved(None);
    let before = h.state().doc.revision();
    for end in [egui::Key::Enter, egui::Key::Escape] {
        run(&mut h, "AREA");
        click_at(&mut h, p(300.0, 150.0));
        shift_click_at(&mut h, p(120.0, 120.0));
        press(&mut h, end);
    }
    assert_eq!(answers(&h).len(), 4);
    assert_eq!(h.state().doc.revision(), before);
    assert!(!h.state().doc.is_dirty());
    run(&mut h, "REDO");
    assert_eq!(h.state().doc.entities().len(), 7, "やり直しが残っている");
}

/// 点で囲んだ形が自分と交わっても、囲んだ所を測る。向きが逆の所を打ち消して「面積が無い」と断らない。
#[test]
fn a_bow_tie_drawn_by_points_is_measured() {
    let mut h = two_rooms();
    run(&mut h, "AA");
    run(&mut h, "P");
    for text in ["100,100", "140,140", "140,100", "100,140"] {
        run(&mut h, text);
    }
    press(&mut h, egui::Key::Enter);
    let answers = answers(&h);
    assert!(
        answers.len() == 1 && answers[0].starts_with("点で囲んだ所 面積 800 "),
        "{answers:?} {:?}",
        errors(&h)
    );
}

/// 400×200 の部屋。間仕切りが、上の壁に `gap` だけ届かない。
fn nearly_two_rooms(gap: f64) -> Vec<Geometry> {
    vec![
        wall(50.0, 40.0, 450.0, 40.0),
        wall(450.0, 40.0, 450.0, 240.0),
        wall(450.0, 240.0, 50.0, 240.0),
        wall(50.0, 240.0, 50.0, 40.0),
        wall(250.0, 40.0, 250.0, 240.0 - gap),
    ]
}

/// 間仕切りがわずかに届かない所は、測れるが、見本の段階から印を付けて知らせる。答えの行にも、後の合計にも残る。
#[test]
fn a_partition_that_just_misses_is_told_with_the_area() {
    let small = Geometry::Circle(Circle::new(p(150.0, 270.0), 10.0));
    let mut h = with(nearly_two_rooms(2.0).into_iter().chain([small]));
    let marks = |h: &Harness<'_, CadApp>| h.state().session.gaps().len();
    let told = "中の線の端が離れています（すき間 2）";
    run(&mut h, "AA");
    hover_at(&mut h, p(150.0, 100.0));
    settle(&mut h);
    let shown = "囲まれた所 面積 80000 周の長さ 1200";
    assert_eq!(readout(&h), Some(format!("{shown}\n{told}")));
    assert_eq!(marks(&h), 1, "クリックする前から");
    click_at(&mut h, p(150.0, 100.0));
    assert_eq!(answers(&h), [format!("{shown} {told}")]);
    assert_eq!(errors(&h), Vec::<String>::new(), "止めない");

    click_at(&mut h, p(150.0, 270.0));
    let last = answers(&h).pop().expect("答え");
    assert!(
        last.ends_with("合計 80314.1593（線の端が離れた所を含む）"),
        "{last}"
    );
    assert_eq!(marks(&h), 1, "ほかの所を測っても残る");
    // 引いてしまえば、合計には入っていない。
    shift_click_at(&mut h, p(350.0, 100.0));
    hover_at(&mut h, p(150.0, 270.0));
    settle(&mut h);
    assert_eq!(readout(&h).as_deref(), Some("合計 314.1593"));

    press(&mut h, egui::Key::Escape);
    assert_eq!(marks(&h), 1, "線を直しに行く目当てになる");
    press(&mut h, egui::Key::Escape);
    assert_eq!(marks(&h), 0);
}

/// つながっている間仕切りと、出入り口の空いた間仕切りでは、何も言わない。
#[test]
fn rooms_as_drawn_on_purpose_are_not_told() {
    for (gap, area) in [(0.0, "40000"), (50.0, "80000")] {
        let mut h = with(nearly_two_rooms(gap));
        run(&mut h, "AA");
        hover_at(&mut h, p(150.0, 100.0));
        settle(&mut h);
        assert!(h.state().session.gaps().is_empty(), "{gap}");
        click_at(&mut h, p(150.0, 100.0));
        let told = answers(&h).pop().expect("答え");
        assert!(
            told.contains(&format!("面積 {area} ")) && !told.contains("離れて"),
            "{told}"
        );
    }
}
