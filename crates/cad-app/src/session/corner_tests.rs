//! 角の処理（FILLET / CHAMFER）を、使う順に通す（ADR-0081）。形の計算そのものは `cad-core` で確かめる。

use super::*;
use crate::test_util::Lcg;
use cad_core::command::{
    AddEntities, DefineComponent, InsertInstance, SetBinding, SetDefinitionParams,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Arc, Circle, Line, PolyVertex, Polyline};
use cad_core::LayerId;

/// クリックの拾い半径（モデル空間）。
const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn feed(s: &mut Session, doc: &mut Document, texts: &[&str]) {
    for t in texts {
        s.handle_submission(Submission::Text((*t).to_owned()), doc);
    }
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), false, PICK, doc, &mut selection::ScanAll);
}

fn shift_click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), true, PICK, doc, &mut selection::ScanAll);
}

fn lines_of(s: &Session, kind: LineKind) -> Vec<String> {
    let of_kind = s.cmdline.history().filter(|l| l.kind == kind);
    of_kind.map(|l| l.text.clone()).collect()
}

fn errors(s: &Session) -> Vec<String> {
    lines_of(s, LineKind::Error)
}

fn shapes(doc: &Document) -> Vec<(EntityId, Geometry)> {
    let all = doc.entities().iter();
    all.map(|(id, e)| (id, e.geom.clone())).collect()
}

fn polylines(doc: &Document) -> Vec<Polyline> {
    let all = doc.entities().iter();
    all.filter_map(|(_, e)| match &e.geom {
        Geometry::Polyline(p) => Some(p.clone()),
        _ => None,
    })
    .collect()
}

fn ends(doc: &Document) -> Vec<Point2> {
    let all = doc.entities().iter();
    all.filter_map(|(_, e)| match &e.geom {
        Geometry::Line(l) => Some([l.a, l.b]),
        _ => None,
    })
    .flatten()
    .collect()
}

/// 端がどれも、ほかの線の端とぴったり重なるか（部屋が閉じている）。
fn is_closed(doc: &Document) -> bool {
    let ends = ends(doc);
    let meets = |e: &Point2| ends.iter().filter(|o| o.eq_tol(*e)).count() == 2;
    ends.iter().all(meets)
}

/// `LINE` 4 本の部屋を外へ OFFSET すると、外側の 4 隅が開く。半径 0 で 1 回のコマンドのまま全部つなげる。
/// CHAMFER の距離 0 でも同じ（Issue #151）。
#[test]
fn a_room_opened_by_offset_can_be_closed_with_a_zero_radius() {
    for zero in [["F", "R", "0"], ["CHA", "D", "0"]] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(
            &mut s,
            &mut doc,
            &["L", "0,0", "40,0", "40,30", "0,30", "C"],
        );
        feed(&mut s, &mut doc, &["O", "2"]);
        for (on, out) in [
            ((20.0, 0.0), (20.0, -9.0)),
            ((40.0, 15.0), (49.0, 15.0)),
            ((20.0, 30.0), (20.0, 39.0)),
            ((0.0, 15.0), (-9.0, 15.0)),
        ] {
            click(&mut s, &mut doc, on.0, on.1);
            click(&mut s, &mut doc, out.0, out.1);
        }
        enter(&mut s, &mut doc);
        assert_eq!(doc.entities().len(), 8);
        assert!(!is_closed(&doc), "前提: 外側の隅が開いている");

        feed(&mut s, &mut doc, &zero);
        let sides = [(20.0, -2.0), (42.0, 15.0), (20.0, 32.0), (-2.0, 15.0)];
        for i in 0..4 {
            let (a, b) = (sides[i], sides[(i + 1) % 4]);
            click(&mut s, &mut doc, a.0, a.1);
            click(&mut s, &mut doc, b.0, b.1);
        }
        enter(&mut s, &mut doc);
        assert_eq!(errors(&s), Vec::<String>::new());
        assert!(!s.has_active_tool());
        assert_eq!(doc.entities().len(), 8, "何も増えない");
        assert!(is_closed(&doc), "{:?}", ends(&doc));
        assert!(ends(&doc).iter().any(|e| e.eq_tol(p(42.0, 32.0))));
    }
}

/// 2 本目を `Shift` を押しながら指すと、半径を変えずに角をつなぐ。次はまた覚えた半径。
#[test]
fn shift_on_the_second_pick_makes_a_sharp_corner() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["L", "0,0", "30,0"]);
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["L", "40,10", "40,50"]);
    enter(&mut s, &mut doc);
    feed(&mut s, &mut doc, &["F", "R", "5"]);
    click(&mut s, &mut doc, 10.0, 0.0);
    shift_click(&mut s, &mut doc, 40.0, 30.0);
    assert_eq!(doc.entities().len(), 2);
    assert_eq!(
        ends(&doc).iter().filter(|e| e.eq_tol(p(40.0, 0.0))).count(),
        2
    );

    click(&mut s, &mut doc, 10.0, 0.0);
    click(&mut s, &mut doc, 40.0, 30.0);
    assert_eq!(doc.entities().len(), 3, "半径 5 で丸まる");
    assert_eq!(errors(&s), Vec::<String>::new());
}

/// 矩形の角を、分解せずに 1 つずつ・まとめて。1 か所ごとに Ctrl+Z 1 回で戻る。
#[test]
fn a_rectangle_is_rounded_without_exploding() {
    for (name, value, corners) in [("F", ["R", "5"], 8), ("CHA", ["D", "5"], 8)] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        feed(&mut s, &mut doc, &["REC", "0,0", "40,20"]);
        let before = shapes(&doc);
        feed(&mut s, &mut doc, &[name, value[0], value[1]]);
        if name == "CHA" {
            enter(&mut s, &mut doc); // 2 本目の距離は 10 のまま
            feed(&mut s, &mut doc, &["D", "5", "5"]);
        }
        click(&mut s, &mut doc, 20.0, 0.0);
        click(&mut s, &mut doc, 40.0, 10.0);
        assert_eq!(polylines(&doc)[0].vertex_count(), 5);
        // 閉じる辺をはさむ角も。
        click(&mut s, &mut doc, 0.0, 10.0);
        click(&mut s, &mut doc, 20.0, 0.0);
        assert_eq!(polylines(&doc)[0].vertex_count(), 6);
        assert_eq!(shapes(&doc)[0].0, before[0].0, "同じ図形のまま");
        feed(&mut s, &mut doc, &["U", "U", "U", "U"]);
        assert_eq!(shapes(&doc), before);

        feed(&mut s, &mut doc, &["P"]);
        click(&mut s, &mut doc, 20.0, 0.0);
        assert_eq!(polylines(&doc)[0].vertex_count(), corners);
        assert_eq!(errors(&s), Vec::<String>::new());
        assert!(s.has_active_tool(), "続けて次のポリラインへ");
        enter(&mut s, &mut doc);
        assert!(!s.has_active_tool());
        feed(&mut s, &mut doc, &["U"]);
        assert_eq!(shapes(&doc), before, "まとめた分は 1 回で戻る");
    }
}

/// まとめて丸めるとき、収まらない角は飛ばして数を言う。1 つも収まらなければ断る。
#[test]
fn corners_that_do_not_fit_are_skipped_and_counted() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(
        &mut s,
        &mut doc,
        &["REC", "0,0", "40,10", "F", "R", "6", "P"],
    );
    click(&mut s, &mut doc, 20.0, 0.0);
    let said = lines_of(&s, LineKind::Warning);
    let note = "2 か所は、半径が大きすぎて丸められませんでした".to_owned();
    assert!(said.contains(&note), "{said:?}");
    feed(&mut s, &mut doc, &["U", "R", "50"]);
    let before = shapes(&doc);
    click(&mut s, &mut doc, 20.0, 0.0);
    assert_eq!(errors(&s), ["半径が大きすぎます。R で小さくしてください"]);
    assert_eq!(shapes(&doc), before);
}

/// 断られても 1 本目は覚えたまま。値を変えるか、別の線を指して続けられる。負の値と文字は断る。
#[test]
fn a_refusal_keeps_the_first_pick() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    feed(&mut s, &mut doc, &["REC", "0,0", "40,20", "F", "R", "-1"]);
    assert_eq!(errors(&s), ["0 以上の値を指定してください"]);
    feed(&mut s, &mut doc, &["30"]);
    click(&mut s, &mut doc, 20.0, 0.0);
    click(&mut s, &mut doc, 20.0, 20.0);
    click(&mut s, &mut doc, 40.0, 10.0);
    assert_eq!(
        errors(&s)[1..],
        [
            "隣り合う 2 辺を指してください",
            "半径が大きすぎます。R で小さくしてください"
        ]
    );
    // 覚えているあいだは、指した辺だけに印が付く。終われば消える。
    let held = s.held_parts(&doc);
    assert_eq!(held.len(), 1, "1 本目の印");
    assert!(eq_len(length(&held[0]), 40.0), "{held:?}");
    feed(&mut s, &mut doc, &["R", "3"]);
    assert_eq!(s.held_parts(&doc).len(), 1);
    click(&mut s, &mut doc, 40.0, 10.0);
    assert_eq!(polylines(&doc)[0].vertex_count(), 5);
    assert_eq!(s.held_parts(&doc), []);
}

/// 面取りの片方だけを 0 にはできない。1 本目を 0 にすれば、2 本目は聞かない。
#[test]
fn chamfer_distances_are_both_zero_or_neither() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let distances = |s: &Session| (s.settings.chamfer_d1, s.settings.chamfer_d2);
    feed(&mut s, &mut doc, &["CHA", "D", "3", "0"]);
    assert_eq!(errors(&s), ["0 より大きい値を指定してください"]);
    feed(&mut s, &mut doc, &["4"]);
    assert_eq!(distances(&s), (3.0, 4.0));
    feed(&mut s, &mut doc, &["D", "0"]);
    assert_eq!(distances(&s), (0.0, 0.0));
    assert!(s.prompt().starts_with("1 本目の線"), "{}", s.prompt());
    feed(&mut s, &mut doc, &["D", "2"]);
    enter(&mut s, &mut doc);
    assert_eq!(distances(&s), (2.0, 2.0));
}

/// 式で動くポリラインは、頂点の番号が変わると式が別の頂点に効くので断る。ほかの図形との角でも断る。
#[test]
fn a_polyline_driven_by_an_expression_is_refused() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
    let post = Geometry::Line(Line::new(p(60.0, 0.0), p(60.0, 20.0)));
    let contents = [Geometry::Polyline(rect), post].map(|g| Entity::new(g, LayerId::ZERO));
    let contents = contents.to_vec();
    let apply = |doc: &mut Document, c: Box<dyn cad_core::Command>| doc.apply(c).expect("通る");
    apply(
        &mut doc,
        Box::new(DefineComponent::new("B", "枠", Point2::ORIGIN, contents)),
    );
    let def = doc.definitions().iter().next().expect("ある").0;
    let width = ParamDecl::number("幅", 40.0);
    apply(
        &mut doc,
        Box::new(SetDefinitionParams::new("PARAM", def, vec![width])),
    );
    let bound = Binding::new(
        0,
        Slot::PolylineVx(2),
        cad_core::expr::parse("幅").expect("式"),
    );
    apply(&mut doc, Box::new(SetBinding::new("BIND", def, bound)));
    apply(
        &mut doc,
        Box::new(InsertInstance::new(
            "I",
            def,
            Placement::at(Point2::ORIGIN),
            LayerId::ZERO,
        )),
    );
    feed(&mut s, &mut doc, &["EDITCOMP"]);
    click(&mut s, &mut doc, 20.0, 0.0);
    assert!(s.editing().is_some(), "前提: 編集に入った {:?}", errors(&s));
    let before = shapes(&doc);
    feed(&mut s, &mut doc, &["F", "R", "3"]);
    click(&mut s, &mut doc, 20.0, 0.0);
    click(&mut s, &mut doc, 60.0, 10.0);
    click(&mut s, &mut doc, 40.0, 10.0);
    feed(&mut s, &mut doc, &["P"]);
    click(&mut s, &mut doc, 20.0, 0.0);
    let said = errors(&s);
    assert!(
        said.len() == 3 && said.iter().all(|e| e.starts_with("式で動く")),
        "{said:?}"
    );
    assert_eq!(shapes(&doc), before);
}

fn length(g: &Geometry) -> f64 {
    match g {
        Geometry::Line(l) => l.length(),
        Geometry::Arc(a) => a.length(),
        Geometry::Polyline(p) => p.length(),
        _ => 0.0,
    }
}

/// 乱数の図面で、乗せたときに見える形・断る理由と、クリックした結果が必ず同じ（ADR-0043）。
#[test]
fn what_is_shown_is_what_a_click_does() {
    let mut rng = Lcg::new(81);
    let (mut made, mut refused) = (0, 0);
    for _ in 0..3_000 {
        let mut at = || p(rng.next_f64(0.0, 60.0), rng.next_f64(0.0, 60.0));
        let points: Vec<Point2> = (0..10).map(|_| at()).collect();
        let chain = |q: &[Point2], bulge: f64| {
            let vertices = q.iter().map(|v| PolyVertex::new(*v, bulge)).collect();
            Geometry::Polyline(Polyline::with_bulges(vertices, bulge < 0.3))
        };
        let geoms = [
            Geometry::Line(Line::new(points[0], points[1])),
            Geometry::Circle(Circle::new(points[2], 12.0)),
            Geometry::Arc(Arc::new(points[3], 15.0, points[4].x, points[4].y)),
            chain(&points[4..7], 0.0),
            chain(&points[7..10], 0.4),
        ];
        let entities = geoms.map(|g| Entity::new(g, LayerId::ZERO));
        let (mut s, mut doc) = (Session::new(), Document::new());
        doc.apply(Box::new(AddEntities::many("T", entities.to_vec())))
            .expect("足せる");
        let name = ["F", "CHA"][rng.below(3) as usize / 2];
        feed(&mut s, &mut doc, &[name]);
        s.settings.fillet_radius = f64::from(rng.below(12));
        if rng.below(4) == 0 {
            feed(&mut s, &mut doc, &["P"]);
        }
        for _ in 0..4 {
            let shift = rng.below(4) == 0;
            // 図形のどれかの上を指す。
            let all = shapes(&doc);
            let (_, on) = &all[rng.below(u32::try_from(all.len()).unwrap()) as usize];
            let t = rng.next_f64(0.0, 1.0);
            let q = match on {
                Geometry::Line(l) => l.point_at(t),
                Geometry::Arc(a) => a.point_at(t),
                Geometry::Circle(c) => c.point_at_angle(t * 6.0),
                Geometry::Polyline(p) => {
                    let sides: Vec<_> = p.segments().collect();
                    sides[rng.below(u32::try_from(sides.len()).unwrap()) as usize].point_at(t)
                }
                _ => continue,
            };
            s.set_shift(shift);
            let target = s.click_target(q, PICK, shift, &doc, &mut selection::ScanAll);
            let preview = s.entity_preview(&target, &doc, &mut Boundaries::default());
            let refusal = preview.clone().err();
            let shown = preview.ok().flatten();
            let known = errors(&s).len();
            s.handle_click(q, shift, PICK, &mut doc, &mut selection::ScanAll);
            let after = shapes(&doc);

            assert_eq!(errors(&s)[known..], Vec::from_iter(refusal.clone()));
            assert_eq!(shown.is_some(), after != all, "見えたとおりに変わる");
            refused += usize::from(refusal.is_some());
            if let Some(shown) = shown {
                made += 1;
                let sum = |g: &[Geometry]| g.iter().map(length).sum::<f64>();
                let total =
                    |all: &[(EntityId, Geometry)]| all.iter().map(|(_, g)| length(g)).sum::<f64>();
                let expected = total(&all) + sum(&shown.added) - sum(&shown.removed);
                assert!(
                    eq_len(total(&after), expected) || (total(&after) - expected).abs() < 0.0001
                );
            }
        }
    }
    assert!(made > 1_000 && refused > 1_000, "{made} {refused}");
}

/// 受け入れ基準: 平行な 2 本を、両側で 1 回ずつつなぐと長穴になる。設定の半径は変わらず、クリックの前に見える。
#[test]
fn two_parallel_lines_become_a_slot() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    for (a, b) in [(p(0.0, 0.0), p(40.0, 0.0)), (p(5.0, 20.0), p(30.0, 20.0))] {
        let line = Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("LINE", line))).unwrap();
    }
    feed(&mut s, &mut doc, &["F", "R", "3"]);
    for (x, notes) in [(38.0, "平行なので、半円でつなぎます（半径 10）"), (2.0, "")]
    {
        click(&mut s, &mut doc, x, 0.0);
        let x = x.clamp(6.0, 29.0);
        let target = s.click_target(p(x, 20.0), PICK, false, &doc, &mut selection::ScanAll);
        let shown = s.entity_preview(&target, &doc, &mut Boundaries::default());
        assert!(!shown.unwrap().unwrap().added.is_empty());
        let note = s.entity_note(&target, &doc);
        assert!(note.is_some_and(|n| n.contains(notes)));
        click(&mut s, &mut doc, x, 20.0);
    }
    assert_eq!(errors(&s), Vec::<String>::new());
    assert!(eq_len(s.settings.fillet_radius, 3.0));
    let arcs: Vec<Arc> = shapes(&doc)
        .into_iter()
        .filter_map(|(_, g)| match g {
            Geometry::Arc(a) => Some(a),
            _ => None,
        })
        .collect();
    assert_eq!(arcs.len(), 2);
    assert!(arcs.iter().all(|a| eq_len(a.radius, 10.0)));
    let round: Vec<Point2> = arcs
        .iter()
        .flat_map(|a| [a.start_point(), a.end_point()])
        .collect();
    let is_met = |e: &Point2| round.iter().any(|q| q.eq_tol(*e));
    assert!(ends(&doc).iter().all(is_met), "{:?}", ends(&doc));
}

/// 矩形を 1 つ選んでから始めると、全部の角が処理された形が見え、`Enter` だけで決まる。
#[test]
fn a_chosen_rectangle_needs_only_enter() {
    for (command, value, count) in [("F", ["R", "2"], 8), ("CHA", ["D", "2"], 8)] {
        let (mut s, mut doc) = (Session::new(), Document::new());
        let rect = Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0));
        let rect = Entity::new(Geometry::Polyline(rect), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("REC", rect))).unwrap();
        let id = doc.entities().ids().next().unwrap();
        s.selection.insert(id);
        feed(&mut s, &mut doc, &[command]);
        assert!(
            s.prompt().contains("<Enter で選んだ図形>"),
            "{}",
            s.prompt()
        );
        let far = Some(p(90.0, 90.0));
        assert_eq!(s.preview(far, &doc).len(), 1, "カーソルがどこでも見える");

        // 大きすぎる値では、理由が出て、値を直せる。
        feed(&mut s, &mut doc, &[value[0], "50"]);
        if command == "CHA" {
            enter(&mut s, &mut doc);
        }
        assert!(s.preview(far, &doc).is_empty());
        assert!(s
            .readout(far, &doc)
            .is_some_and(|t| t.contains("大きすぎます")));
        enter(&mut s, &mut doc);
        assert_eq!(errors(&s).len(), 1);
        assert!(s.active_command().is_some());

        feed(&mut s, &mut doc, &value);
        if command == "CHA" {
            feed(&mut s, &mut doc, &["2"]);
        }
        let shown = s.preview(far, &doc);
        enter(&mut s, &mut doc);
        assert_eq!(s.active_command(), None, "1 回で終わる");
        let made = polylines(&doc);
        assert_eq!(made[0].vertex_count(), count);
        assert_eq!(shown, [Geometry::Polyline(made[0].clone())]);

        // `P` で、1 か所ずつに切り替えられる。
        doc.undo().unwrap();
        feed(&mut s, &mut doc, &[command, "P"]);
        assert!(s.prompt().starts_with("1 本目の線"), "{}", s.prompt());
        assert!(s.preview(far, &doc).is_empty());
        click(&mut s, &mut doc, 30.0, 0.0);
        click(&mut s, &mut doc, 40.0, 10.0);
        assert_eq!(polylines(&doc)[0].vertex_count(), 5);
    }
}

/// 角の無いもの・2 つ以上選んだときは、今までどおり 1 本目を聞く。
#[test]
fn other_selections_start_as_before() {
    let (mut s, mut doc) = (Session::new(), Document::new());
    let rect = Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(40.0, 20.0)));
    let line = Geometry::Line(Line::new(p(50.0, 0.0), p(60.0, 0.0)));
    let entities = [rect, line].map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.to_vec());
    doc.apply(Box::new(add)).unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    for chosen in [&ids[1..], &ids[..]] {
        s.selection.clear();
        for id in chosen {
            s.selection.insert(*id);
        }
        feed(&mut s, &mut doc, &["F"]);
        assert!(s.prompt().starts_with("1 本目の線"), "{}", s.prompt());
        enter(&mut s, &mut doc);
        assert_eq!(s.active_command(), None);
    }
}
