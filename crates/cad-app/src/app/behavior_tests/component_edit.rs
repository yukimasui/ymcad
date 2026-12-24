//! コンポーネントの編集で、作業が失われないこと（Issue #131、ADR-0067）。
//!
//! 直す前は、どれも黙って起きた。
//!
//! - 編集中にもう 1 つの編集へ入ると、先の編集の中身がばらの図形になって図面に残った
//! - 編集に入って終えるだけで、入口の配置のパラメータ・レイヤ・色・グループが消えた
//! - 編集中のコンポーネントを REDEFINE しても、ENDCOMP で元に戻った

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteLayer, SetBinding,
    SetDefinitionParams, Ungroup,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::expr::{parse, Value};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, ColorSpec, Document, Entity, EntityId, Geometry, Instance, LayerId};
use egui_kittest::Harness;

use super::context_menu::{choose, right_click};
use super::file_dialog::lines_of;
use super::redo_ids::{click_model, drawing, enter_edit, errors, run};
use super::{
    app_with_dynamic, click, hover, press, press_ribbon, press_tab, settle, CadApp, P1, P2,
};
use crate::cmdline::LineKind;

/// 入口にする「枠」の配置の、線の上の点。
const ON_FRAME: Point2 = Point2 { x: 110.0, y: 100.0 };
/// 「窓」の配置の、線の上の点。
const ON_WINDOW: Point2 = Point2 { x: 110.0, y: 180.0 };

/// 編集の中で EDITCOMP を断る理由。
const NESTED: &str = "「枠」を編集中です。先に ENDCOMP で終えてください";
/// 編集を終えたときの案内。
const ENDED: &str = "コンポーネントの編集を終えました";

fn line(length: f64, layer: LayerId) -> Entity {
    let line = Line::new(Point2::ORIGIN, Point2::new(length, 0.0));
    Entity::new(Geometry::Line(line), layer)
}

/// 「枠」（長さがパラメータ「幅」の線 1 本）と「窓」。枠は 2 つ、窓は 1 つ置いてある。
///
/// 1 つ目の枠（返す ID）は、幅 45・レイヤ「建具」・個別の色で、1 本の線と組になっている。
fn dressed_frame() -> (Document, EntityId) {
    fn apply(doc: &mut Document, cmd: impl cad_core::Command + 'static) {
        doc.apply(Box::new(cmd)).expect("下ごしらえ");
    }
    let doc = &mut Document::new();
    apply(doc, AddLayer::new("建具", AciColor::RED));
    let define = |doc: &mut Document, name| {
        let contents = vec![line(30.0, LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", name, Point2::ORIGIN, contents);
        apply(doc, define);
        doc.definitions().by_name(name).expect("作った")
    };
    let (frame, window) = (define(doc, "枠"), define(doc, "窓"));
    let width = vec![ParamDecl::number("幅", 30.0)];
    apply(doc, SetDefinitionParams::new("PARAM", frame, width));
    let bound = Binding::new(0, Slot::LineBx, parse("幅").expect("式"));
    apply(doc, SetBinding::new("BIND", frame, bound));

    let place = |def, y| {
        let instance = Instance::new(def, Placement::at(Point2::new(100.0, y)));
        Entity::new(Geometry::Instance(instance), LayerId::ZERO)
    };
    let mut dressed = place(frame, 100.0);
    dressed.layer = doc.layers().by_name("建具").expect("作った");
    dressed.color = ColorSpec::Aci(AciColor(3));
    if let Geometry::Instance(i) = &mut dressed.geom {
        i.overrides.insert("幅".to_owned(), Value::Number(45.0));
    }
    let partner = line(10.0, LayerId::ZERO);
    let placed = vec![dressed, partner, place(frame, 140.0), place(window, 180.0)];
    apply(doc, AddEntities::many("TEST", placed));
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    apply(doc, CreateGroup::new("GROUP", "組", ids[..2].to_vec()));
    (std::mem::take(doc), ids[0])
}

/// [`dressed_frame`] を開いたアプリ。
fn app_with_a_dressed_frame(dynamic: bool) -> (Harness<'static, CadApp>, EntityId) {
    let mut h = app_with_dynamic(dynamic);
    let (doc, entry) = dressed_frame();
    h.state_mut().doc = doc;
    settle(&mut h);
    hover(&mut h, P1);
    (h, entry)
}

fn entity(h: &Harness<'_, CadApp>, id: EntityId) -> Option<Entity> {
    h.state().doc.entities().get(id).cloned()
}

/// 「枠」の中身の数。
fn frame_parts(h: &Harness<'_, CadApp>) -> usize {
    let defs = h.state().doc.definitions();
    let frame = defs.by_name("枠").and_then(|id| defs.get(id));
    frame.expect("ある").entities.len()
}

/// 編集の中で線を 1 本描く。
fn draw_inside(h: &mut Harness<'_, CadApp>) {
    run(h, "L");
    click(h, P1);
    click(h, P2);
    press(h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool(), "前提: LINE を終えた");
}

// ---- 編集の中で、別の編集に入らない ---------------------------------------------

/// どこから始めても、理由と次にすることを出して断り、編集は続く。
#[test]
fn a_second_edit_is_refused_from_every_entrance() {
    type Entrance = (&'static str, fn(&mut Harness<'static, CadApp>));
    const ENTRANCES: [Entrance; 5] = [
        ("名前を打つ", |h| run(h, "EDITCOMP")),
        ("エイリアスを打つ", |h| run(h, "be")),
        ("リボン", |h| {
            press_tab(h, "コンポーネント");
            press_ribbon(h, "EDITCOMP");
        }),
        // 直前のコマンドは、いまの編集に入った EDITCOMP。
        ("空の Enter", |h| press(h, egui::Key::Enter)),
        ("右クリックの「繰り返す」", |h| {
            right_click(h, P2);
            choose(h, "EDITCOMP を繰り返す Enter");
        }),
    ];
    for (what, enter) in ENTRANCES {
        for on in [false, true] {
            let what = format!("{what}（動的入力 {on}）");
            let (mut h, _) = app_with_a_dressed_frame(on);
            enter_edit(&mut h, ON_FRAME);
            let before = drawing(&h);

            enter(&mut h);
            assert_eq!(errors(&h), [NESTED], "{what}");
            assert!(!h.state().session.has_active_tool(), "{what}");
            // 断られずに始まっていたら、ここで別の編集に入る。
            click_model(&mut h, ON_WINDOW);
            assert_eq!(drawing(&h), before, "{what}");
            assert!(h.state().session.editing().is_some(), "{what}");

            press(&mut h, egui::Key::Escape);
            run(&mut h, "ENDCOMP");
            assert!(h.state().session.editing().is_none(), "{what}");
            // 終えれば、次の編集に入れる。
            enter_edit(&mut h, ON_WINDOW);
        }
    }
}

/// 断られた EDITCOMP は、空の Enter で繰り返す対象にならない（その前のコマンドのまま）。
#[test]
fn a_refused_edit_is_not_repeated() {
    let (mut h, _) = app_with_a_dressed_frame(false);
    enter_edit(&mut h, ON_FRAME);
    draw_inside(&mut h);
    run(&mut h, "EDITCOMP");
    assert_eq!(errors(&h), [NESTED]);
    press(&mut h, egui::Key::Enter);
    assert_eq!(h.state().session.active_command(), Some("LINE"));
}

// ---- 入口の配置の持ち物 -----------------------------------------------------------

/// 何も変えずに終えたら、図面は入る前と同じ。取り消し・やり直しでも同じ。
#[test]
fn an_edit_without_changes_leaves_the_drawing_as_it_was() {
    let (mut h, _) = app_with_a_dressed_frame(false);
    let before = drawing(&h);
    enter_edit(&mut h, ON_FRAME);
    let inside = drawing(&h);
    assert_ne!(inside, before, "前提: 中身が図面に出ている");
    run(&mut h, "ENDCOMP");
    assert_eq!(drawing(&h), before);

    run(&mut h, "U");
    assert_eq!(drawing(&h), inside, "編集の続きに戻る");
    run(&mut h, "U");
    assert_eq!(drawing(&h), before, "入る前に戻る");
    run(&mut h, "REDO");
    run(&mut h, "REDO");
    assert_eq!(drawing(&h), before);
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 中身を変えたら、変わるのは定義だけ。入口の配置も、ほかの配置も、持ち物は同じ。
#[test]
fn an_edit_changes_only_the_definition() {
    let (mut h, _) = app_with_a_dressed_frame(false);
    let before = drawing(&h);
    enter_edit(&mut h, ON_FRAME);
    draw_inside(&mut h);
    run(&mut h, "ENDCOMP");
    assert_eq!(drawing(&h), before);
    assert_eq!(frame_parts(&h), 2, "描いた線が定義に入った");
    let told = lines_of(&h, LineKind::Info);
    assert_eq!(
        told.last().map(String::as_str),
        Some(ENDED),
        "ほかは出さない"
    );
}

/// 編集している間に元のレイヤが消えていたら、入口の配置は現在レイヤに戻し、そのことを伝える。
/// 上書きと色は残る。グループを解いていたら、所属なしに戻る。
#[test]
fn an_instance_whose_layer_is_gone_comes_back_on_the_current_layer() {
    let (mut h, entry) = app_with_a_dressed_frame(false);
    let before = entity(&h, entry).expect("ある");
    enter_edit(&mut h, ON_FRAME);
    let app = h.state_mut();
    let layer = Box::new(DeleteLayer::new(before.layer));
    app.session.apply_external(layer, &mut app.doc);
    let group = before.group.expect("前提: グループの一員");
    let ungroup = Box::new(Ungroup::new("UNGROUP", group));
    app.session.apply_external(ungroup, &mut app.doc);

    run(&mut h, "ENDCOMP");
    assert_eq!(errors(&h), Vec::<String>::new());
    let expected = Entity {
        layer: h.state().doc.layers().current(),
        group: None,
        ..before
    };
    assert_eq!(entity(&h, entry), Some(expected));
    let told = lines_of(&h, LineKind::Info);
    let moved = "「枠」は、元のレイヤが削除されているので、現在レイヤ「0」に戻しました";
    assert_eq!(told[told.len() - 2..], [ENDED, moved]);
}

// ---- 編集中のコンポーネントの REDEFINE ------------------------------------------

/// 編集中のコンポーネントは名前を決めた時点で断り、別の名前を打ち直せる。
#[test]
fn redefine_refuses_the_component_being_edited_and_asks_again() {
    for on in [false, true] {
        let (mut h, _) = app_with_a_dressed_frame(on);
        enter_edit(&mut h, ON_FRAME);
        draw_inside(&mut h);
        let drawn = drawing(&h).last().expect("描いた線").0;
        let before = drawing(&h);
        let session = &mut h.state_mut().session;
        session.selection.clear();
        session.selection.insert(drawn);

        run(&mut h, "REDEFINE");
        click(&mut h, P1);
        run(&mut h, "枠");
        assert_eq!(
            errors(&h),
            ["「枠」は編集中なので差し替えられません。先に ENDCOMP で終えてください"],
            "動的入力 {on}"
        );
        assert_eq!(drawing(&h), before, "動的入力 {on}");
        assert_eq!(
            h.state().session.prompt(),
            "差し替えるコンポーネント名:",
            "打ち直せる（動的入力 {on}）"
        );

        // 編集していないコンポーネントは差し替えられる。
        run(&mut h, "窓");
        assert_eq!(drawing(&h).len(), before.len() - 1, "動的入力 {on}");
        assert_eq!(errors(&h).len(), 1, "動的入力 {on}");
        assert!(h.state().session.editing().is_some(), "動的入力 {on}");
    }
}
