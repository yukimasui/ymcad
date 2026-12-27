//! 端のつながる線を 1 本にまとめる（JOIN。ADR-0087）を、使う順に通す。形の計算そのものは `cad-core` で確かめる。

use super::*;
use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, InsertInstance, SetBinding,
    SetDefinitionParams,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::geom::{Circle, Line, Polyline};
use cad_core::{AciColor, LayerId};

/// クリックの拾い半径（モデル空間）。
const PICK: f64 = 0.5;

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn feed(s: &mut Session, doc: &mut Document, text: &str) {
    s.handle_submission(Submission::Text(text.to_owned()), doc);
}

fn enter(s: &mut Session, doc: &mut Document) {
    s.handle_submission(Submission::Empty, doc);
}

fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
    s.handle_click(p(x, y), false, PICK, doc, &mut selection::ScanAll);
}

fn line(a: (f64, f64), b: (f64, f64)) -> Entity {
    let line = Line::new(p(a.0, a.1), p(b.0, b.1));
    Entity::new(Geometry::Line(line), LayerId::ZERO)
}

fn drawing(entities: Vec<Entity>) -> (Session, Document, Vec<EntityId>) {
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("描ける");
    let ids = doc.entities().ids().collect();
    (Session::new(), doc, ids)
}

fn of_kind(s: &Session, kind: LineKind) -> Vec<String> {
    let lines = s.cmdline.history().filter(|l| l.kind == kind);
    lines.map(|l| l.text.clone()).collect()
}

/// 部屋の 4 辺。右下の角が 0.02 離れている。
fn open_room() -> Vec<Entity> {
    vec![
        line((0.0, 0.0), (99.98, 0.0)),
        line((100.0, 0.0), (100.0, 60.0)),
        line((100.0, 60.0), (0.0, 60.0)),
        line((0.0, 60.0), (0.0, 0.0)),
    ]
}

fn only_polyline(doc: &Document) -> Polyline {
    assert_eq!(doc.entities().len(), 1);
    match &doc.entities().iter().next().expect("ある").1.geom {
        Geometry::Polyline(p) => p.clone(),
        other => panic!("ポリラインのはず: {other:?}"),
    }
}

/// ぴったりつながるなら、選んでおいて `J` だけ。始めてから選んでも同じ。取り消しは 1 回。
#[test]
fn lines_that_meet_need_no_more_questions() {
    for chosen_first in [true, false] {
        let mut shapes = open_room();
        shapes[0] = line((0.0, 0.0), (100.0, 0.0));
        let (mut s, mut doc, ids) = drawing(shapes);
        if chosen_first {
            s.select_all(&doc);
            feed(&mut s, &mut doc, "J");
        } else {
            feed(&mut s, &mut doc, "JOIN");
            feed(&mut s, &mut doc, "ALL");
            enter(&mut s, &mut doc);
        }
        assert_eq!(s.active_command(), None);
        assert!(only_polyline(&doc).closed);
        let told = of_kind(&s, LineKind::Info);
        assert!(
            told.contains(&"4 本を 1 本につなぎました（閉じた形）".to_owned()),
            "{told:?}"
        );
        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().ids().collect::<Vec<_>>(), ids);
        feed(&mut s, &mut doc, "REDO");
        assert!(only_polyline(&doc).closed);
    }
}

/// 離れていれば、いくつ・どれだけかを言って、つないだ形を見せる。`F` 1 つで、そこまでつなぐ。
/// 許したすき間は次も使うが、黙ってはつながない。
#[test]
fn a_gap_is_told_and_one_key_bridges_it() {
    let (mut s, mut doc, _) = drawing(open_room());
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), Some("JOIN"));
    let told = of_kind(&s, LineKind::Info);
    assert!(
        told.contains(&"端が離れています（すき間 0.02）".to_owned()),
        "{told:?}"
    );
    assert_eq!(s.gaps().len(), 1, "印を付ける");
    let shown = s.outcome(None, &doc).expect("見せる").made;
    assert!(matches!(&shown[..], [Geometry::Polyline(p)] if !p.closed));

    feed(&mut s, &mut doc, "F");
    assert!(s.gaps().is_empty());
    let shown = s.outcome(None, &doc).expect("見せる").made;
    assert_eq!(doc.entities().len(), 4, "まだ変えない");
    enter(&mut s, &mut doc);
    let made = only_polyline(&doc);
    assert_eq!(shown, [Geometry::Polyline(made.clone())], "見えたとおり");
    assert!(made.closed);
    assert_eq!(made.vertices.len(), 4, "余分な頂点は残らない");

    feed(&mut s, &mut doc, "U");
    feed(&mut s, &mut doc, "ALL");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), Some("JOIN"), "見せてから");
    assert!(s.gaps().is_empty(), "前のすき間でつながっている");
    assert_eq!(s.bridged_gaps().len(), 1, "埋める所の印");
    let told = of_kind(&s, LineKind::Info);
    let filled = "1 か所のすき間（0.02）を埋めます".to_owned();
    assert!(told.contains(&filled), "{told:?}");
    enter(&mut s, &mut doc);
    assert!(only_polyline(&doc).closed);
}

/// もともと離れている線は、離れているとは言わない。つなぐなら幅を打つ。打った幅も、次に黙って使わない。
#[test]
fn ends_far_apart_are_joined_only_by_a_typed_gap() {
    let apart = || {
        vec![
            line((0.0, 0.0), (10.0, 0.0)),
            line((14.0, 0.0), (20.0, 0.0)),
        ]
    };
    let (mut s, mut doc, _) = drawing(apart());
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), Some("JOIN"), "幅を打てる");
    assert!(s.gaps().is_empty());
    let told = of_kind(&s, LineKind::Info);
    assert!(told.iter().any(|t| t.contains("離れた端は")), "{told:?}");
    feed(&mut s, &mut doc, "F");
    assert_eq!(of_kind(&s, LineKind::Error).len(), 1, "候補は無い");
    feed(&mut s, &mut doc, "5");
    enter(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 1);

    feed(&mut s, &mut doc, "U");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    let shown = s.outcome(None, &doc).expect("見せる").made;
    assert_eq!(shown, [], "覚えた 5 では結ばない");
    enter(&mut s, &mut doc);
    assert_eq!(doc.entities().len(), 2);
}

/// 許すすき間の途中の 1 手も戻せる。
#[test]
fn a_typed_gap_can_be_taken_back() {
    let (mut s, mut doc, _) = drawing(open_room());
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    feed(&mut s, &mut doc, "1");
    assert!(s.gaps().is_empty());
    feed(&mut s, &mut doc, "U");
    assert_eq!(s.active_command(), Some("JOIN"));
    assert_eq!(s.gaps().len(), 1);
    feed(&mut s, &mut doc, "-1");
    assert_eq!(of_kind(&s, LineKind::Error).len(), 1);
}

/// 見た目とグループは、先に選んだ線のもの。違うものが混ざっていたら知らせる。
#[test]
fn the_line_chosen_first_gives_its_layer() {
    for (first, second, red) in [
        ((2.0, 0.0), (10.0, 3.0), false),
        ((10.0, 3.0), (2.0, 0.0), true),
    ] {
        let (mut s, mut doc, _) = drawing(vec![line((0.0, 0.0), (10.0, 0.0))]);
        doc.apply(Box::new(AddLayer::new("壁", AciColor::RED)))
            .expect("足せる");
        let wall = doc.layers().by_name("壁").expect("足した");
        let mut other = line((10.0, 0.0), (10.0, 6.0));
        other.layer = wall;
        doc.apply(Box::new(AddEntities::one("TEST", other)))
            .expect("描ける");
        let walls: Vec<EntityId> = doc.entities().ids().skip(1).collect();
        doc.apply(Box::new(CreateGroup::new("GROUP", "柱", walls.clone())))
            .expect("まとめられる");

        feed(&mut s, &mut doc, "J");
        for (x, y) in [first, second] {
            click(&mut s, &mut doc, x, y);
        }
        enter(&mut s, &mut doc);
        let (id, made) = doc.entities().iter().next().expect("ある");
        assert_eq!(doc.entities().len(), 1);
        assert_eq!(made.layer == wall, red);
        assert_eq!(made.group.is_some(), red, "先に選んだ線のグループに残る");
        assert_eq!(id == walls[0], red);
        let warned = of_kind(&s, LineKind::Warning);
        assert!(
            warned.iter().any(|t| t.contains("先に選んだ線に")),
            "{warned:?}"
        );
    }
}

/// つながらない線と、使えない図形は数を言う。つなぐものが無ければ、理由を言って終わる。
#[test]
fn what_could_not_be_joined_is_told() {
    let circle = Geometry::Circle(Circle::new(p(50.0, 50.0), 5.0));
    let (mut s, mut doc, _) = drawing(vec![
        line((0.0, 0.0), (10.0, 0.0)),
        line((0.0, 0.0), (0.0, 9.0)),
        line((0.0, 0.0), (-5.0, 2.0)),
        line((10.0, 0.0), (10.0, 9.0)),
        Entity::new(circle, LayerId::ZERO),
    ]);
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), None, "つながったので、聞かずに終わる");
    let warned = of_kind(&s, LineKind::Warning);
    for part in [
        "2 本を 1 本に",
        "3 つ以上集まる",
        "2 本残り",
        "1 個は使いません",
    ] {
        assert!(
            warned.iter().any(|t| t.contains(part)),
            "{part}: {warned:?}"
        );
    }

    let circle = Geometry::Circle(Circle::new(p(50.0, 50.0), 5.0));
    for shapes in [
        vec![Entity::new(circle, LayerId::ZERO)],
        vec![line((0.0, 0.0), (10.0, 0.0))],
    ] {
        let (mut s, mut doc, _) = drawing(shapes);
        let revision = doc.revision();
        s.select_all(&doc);
        feed(&mut s, &mut doc, "J");
        assert_eq!(s.active_command(), None);
        assert_eq!(of_kind(&s, LineKind::Error).len(), 1);
        assert_eq!(doc.revision(), revision);
    }
}

/// 式で動く線は、つなぐと式が黙って外れるので使わない（#55）。
#[test]
fn a_line_moved_by_an_expression_is_not_joined() {
    let mut doc = Document::new();
    let contents = vec![
        line((0.0, 0.0), (10.0, 0.0)),
        line((10.0, 0.0), (10.0, 6.0)),
        line((10.0, 6.0), (0.0, 6.0)),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "B",
        "BOX",
        Point2::ORIGIN,
        contents,
    )))
    .expect("作れる");
    let def = doc.definitions().by_name("BOX").expect("ある");
    let width = ParamDecl::number("幅", 0.0);
    doc.apply(Box::new(SetDefinitionParams::new("PA", def, vec![width])))
        .expect("宣言できる");
    let bound = Binding::new(
        0,
        Slot::LineAx,
        cad_core::expr::parse("幅").expect("読める"),
    );
    doc.apply(Box::new(SetBinding::new("BIND", def, bound)))
        .expect("束縛できる");
    let place = Placement::at(Point2::ORIGIN);
    doc.apply(Box::new(InsertInstance::new(
        "I",
        def,
        place,
        LayerId::ZERO,
    )))
    .expect("置ける");
    let mut s = Session::new();
    feed(&mut s, &mut doc, "BE");
    click(&mut s, &mut doc, 10.0, 3.0);
    assert!(s.editing().is_some(), "前提: 編集中");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(doc.entities().len(), 2, "式の付いた線は残る");
    let warned = of_kind(&s, LineKind::Warning);
    assert!(warned.iter().any(|t| t.contains("式で動く")), "{warned:?}");
}

/// 開いたまま終わったら、そう言って、端の間と閉じ方を添える。もう 1 本しか無ければ、次の `J` でも言う。
#[test]
fn a_path_left_open_says_how_to_close_it() {
    let (mut s, mut doc, _) = drawing(vec![
        line((0.0, 0.0), (100.0, 0.0)),
        line((100.0, 0.0), (100.0, 50.0)),
        line((100.0, 50.0), (0.0, 50.0)),
    ]);
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    let told = of_kind(&s, LineKind::Info);
    let wanted =
        "3 本を 1 本につなぎました（開いた形。端の間 50）。閉じるなら、線を右クリック →「閉じる」";
    assert!(told.iter().any(|t| t == wanted), "{told:?}");
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    let errors = of_kind(&s, LineKind::Error);
    assert!(errors[0].contains("「閉じる」"), "{errors:?}");
}

/// もともと離れている端があると、聞かずに終わる。つなぐ方法を添え、言うとおりにすればつながる。
#[test]
fn ends_left_apart_say_how_to_join_them() {
    let (mut s, mut doc, _) = drawing(vec![
        line((0.0, 0.0), (100.0, 0.0)),
        line((100.0, 0.0), (100.0, 50.0)),
        line((60.0, 50.0), (0.0, 50.0)),
    ]);
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), None);
    let warned = of_kind(&s, LineKind::Warning);
    for part in [
        "2 本を 1 本につなぎました（開いた形。端の間",
        "1 本残りました。離れた端もつなぐなら、もう一度 J で",
    ] {
        assert!(warned.iter().any(|t| t.contains(part)), "{warned:?}");
    }
    s.select_all(&doc);
    feed(&mut s, &mut doc, "J");
    assert_eq!(s.active_command(), Some("JOIN"));
    feed(&mut s, &mut doc, "40");
    enter(&mut s, &mut doc);
    assert_eq!(only_polyline(&doc).vertices.len(), 4);
    let told = [of_kind(&s, LineKind::Info), of_kind(&s, LineKind::Warning)].concat();
    let again = told.iter().filter(|t| t.contains("もう一度 J")).count();
    assert_eq!(again, 1, "聞いた後は言わない");
}
