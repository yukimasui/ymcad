//! コンポーネントの編集で、作業が失われないこと（Issue #131、ADR-0067）。
//!
//! 直す前は、どれも黙って起きた。
//!
//! - 編集中にもう 1 つの編集へ入ると、先の編集の中身がばらの図形になって図面に残った
//! - 編集に入って終えるだけで、入口の配置のパラメータ・レイヤ・色・グループが消えた
//! - 編集中のコンポーネントを REDEFINE しても、ENDCOMP で元に戻った
//! - 編集中に保存したファイルを開き直すと、配置が無くなり、中身がばらの図形になっていた

use std::path::Path;

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DeleteLayer, SetBinding,
    SetDefinitionParams, Ungroup,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::expr::{parse, Value};
use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Line, Point2};
use cad_core::{
    native, AciColor, ColorSpec, Document, Entity, EntityId, Geometry, Instance, LayerId, Text,
};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::context_menu::{choose, right_click};
use super::file_dialog::{ctrl, ctrl_shift, lines_of, request_close, write_drawing};
use super::redo_ids::{click_model, drawing, enter_edit, errors, run, select_at};
use super::{
    app_with_dynamic, click, hover, press, press_ribbon, press_tab, settle, CadApp, P1, P2,
};
use crate::cmdline::LineKind;
use crate::file_dialog::{DialogReply, FakeDialogs};
use crate::file_ops::FileOps;
use crate::test_util::TempDir;

/// 入口にする「枠」の配置の、線の上の点。
const ON_FRAME: Point2 = Point2 { x: 110.0, y: 100.0 };
/// もう 1 つの「枠」の配置の、線の上の点。
const ON_OTHER_FRAME: Point2 = Point2 { x: 110.0, y: 140.0 };
/// 「窓」の配置の、線の上の点。
const ON_WINDOW: Point2 = Point2 { x: 110.0, y: 180.0 };

/// 編集の中で EDITCOMP を断る理由。
const NESTED: &str = "「枠」を編集中です。先に ENDCOMP で終えてください";
/// 編集を終えたときの案内。
const ENDED: &str = "コンポーネントの編集を終えました";
const ENDED_UNTOUCHED: &str = "コンポーネントの編集を終えました（変更はありません）";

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

/// 中に別のコンポーネントがあれば、それを直すときの入り方も出す。終えてから同じ所をクリックしても
/// 外側の編集に入るだけなので、別に配置したものから入る。言われたとおりにすれば、中のものが変わる。
#[test]
fn a_nested_component_is_edited_from_a_placement_of_its_own() {
    /// 「枠」を含む「扉」の配置の、線の上の点。
    const ON_DOOR: Point2 = Point2 { x: 110.0, y: 60.0 };
    let (mut doc, _) = dressed_frame();
    let frame = doc.definitions().by_name("枠").expect("ある");
    let instance = |def, at| {
        let geom = Geometry::Instance(Instance::new(def, Placement::at(at)));
        Entity::new(geom, LayerId::ZERO)
    };
    let inside = vec![instance(frame, Point2::ORIGIN)];
    let define = DefineComponent::new("COMPONENT", "扉", Point2::ORIGIN, inside);
    doc.apply(Box::new(define)).expect("定義");
    let door = doc.definitions().by_name("扉").expect("作った");
    let placed = instance(door, Point2::new(100.0, 60.0));
    let place = AddEntities::one("INSERT", placed);
    doc.apply(Box::new(place)).expect("配置");
    let mut h = app_with_dynamic(false);
    h.state_mut().doc = doc;
    settle(&mut h);
    hover(&mut h, P1);
    let edited = |h: &Harness<'_, CadApp>| h.state().session.editing().map(|e| e.definition());

    enter_edit(&mut h, ON_DOOR);
    run(&mut h, "EDITCOMP");
    let told = "「扉」を編集中です。先に ENDCOMP で終えてください\n  \
        中のコンポーネントを直すなら、終えてから図面に別に配置して、そちらを EDITCOMP してください";
    assert_eq!(errors(&h), [told]);
    run(&mut h, "ENDCOMP");
    enter_edit(&mut h, ON_DOOR);
    assert_eq!(edited(&h), Some(door), "同じ所からは、また外側に入る");
    run(&mut h, "ENDCOMP");

    run(&mut h, "INSERT");
    run(&mut h, "枠");
    click(&mut h, P2);
    press(&mut h, egui::Key::Enter);
    press(&mut h, egui::Key::Enter);
    let at = h.state().viewport.screen_to_model(P2);
    enter_edit(&mut h, Point2::new(at.x + 10.0, at.y));
    assert_eq!(edited(&h), Some(frame));
    draw_inside(&mut h);
    run(&mut h, "ENDCOMP");
    assert_eq!(frame_parts(&h), 2, "「扉」の中の「枠」も、同じ定義で描く");
    assert_eq!(errors(&h), [told]);
}

// ---- 選んでから始める -------------------------------------------------------------

/// 配置を 1 つだけ選んであれば、クリックせずにその編集に入る（打っても、リボンのボタンでも）。
/// ほかの図形も選んであるときと、配置でない図形だけのときは、今までどおりクリックを待つ。
#[test]
fn editcomp_enters_the_selected_part_at_once() {
    type Start = fn(&mut Harness<'static, CadApp>);
    const STARTS: [(&str, Start); 2] = [
        ("名前を打つ", |h| run(h, "EDITCOMP")),
        ("リボンのボタン", |h| {
            press_tab(h, "コンポーネント");
            press_ribbon(h, "EDITCOMP");
        }),
    ];
    for on in [false, true] {
        for (what, start) in STARTS {
            let (mut h, _) = app_with_a_dressed_frame(on);
            let id = select_at(&mut h, ON_OTHER_FRAME);
            start(&mut h);
            let session = &h.state().session;
            let editing = session.editing().expect("編集に入った");
            assert_eq!(editing.entrance(), id, "{what}（動的入力 {on}）");
            assert!(!session.has_active_tool(), "{what}（動的入力 {on}）");
            assert!(session.selection.is_empty(), "{what}（動的入力 {on}）");
            assert_eq!(errors(&h), Vec::<String>::new());
        }
    }

    let (mut h, _) = app_with_a_dressed_frame(false);
    select_at(&mut h, ON_OTHER_FRAME);
    click_model(&mut h, ON_WINDOW);
    assert_eq!(h.state().session.selection.len(), 2, "前提: 2 つ選んだ");
    run(&mut h, "EDITCOMP");
    assert!(h.state().session.editing().is_none(), "どちらか分からない");
    click_model(&mut h, ON_WINDOW);
    assert!(h.state().session.editing().is_some(), "クリックで決める");
}

/// 編集に入ったら、外で選んであったものは選択から外れる。中身を消すつもりの Delete で、薄く出ている外の
/// 図面が消えないように。取り消し・やり直しで出入りしたときと、編集を終えたときも同じ（ADR-0079）。
#[test]
fn entering_an_edit_drops_the_selection() {
    let (mut h, _) = app_with_a_dressed_frame(true);
    let whole = drawing(&h);
    let select_all = |h: &mut Harness<'_, CadApp>| {
        run(h, "SELECTALL");
        assert!(!h.state().session.selection.is_empty(), "前提: 選んだ");
    };
    let nothing_goes = |h: &mut Harness<'_, CadApp>, what: &str| {
        let before = drawing(h);
        assert!(h.state().session.selection.is_empty(), "{what}");
        press(h, egui::Key::Delete);
        assert_eq!(drawing(h), before, "{what}");
    };

    select_all(&mut h);
    run(&mut h, "BE");
    click_model(&mut h, ON_FRAME);
    assert!(h.state().session.editing().is_some(), "前提: 編集に入った");
    nothing_goes(&mut h, "編集に入った");

    // 外の図形を選んでから、入ったのを取り消す。
    click_model(&mut h, ON_WINDOW);
    assert_eq!(h.state().session.selection.len(), 1, "前提: 外を選んだ");
    run(&mut h, "U");
    assert_eq!(drawing(&h), whole, "前提: 入る前に戻った");
    nothing_goes(&mut h, "入ったのを取り消した");

    select_all(&mut h);
    run(&mut h, "REDO");
    assert!(h.state().session.editing().is_some(), "前提: 入り直した");
    nothing_goes(&mut h, "やり直しで入った");

    click_model(&mut h, ON_WINDOW);
    assert_eq!(h.state().session.selection.len(), 1, "前提: 外を選んだ");
    run(&mut h, "BC");
    assert!(h.state().session.editing().is_none(), "前提: 編集を終えた");
    nothing_goes(&mut h, "編集を終えた");
}

/// 図面に置いたものは、画面ではどこでも「配置」と呼ぶ。「インスタンス」は出さない。
#[test]
fn the_screen_calls_a_placed_component_a_placement() {
    let (mut h, _) = app_with_a_dressed_frame(true);
    let clean = |h: &Harness<'_, CadApp>, what: &str| {
        let shapes = h.output().shapes.iter();
        let texts: Vec<_> = shapes
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(texts.iter().any(|t| t.contains("配置")), "{what}");
        let old = texts.iter().find(|t| t.contains("インスタンス"));
        assert_eq!(old, None, "{what}");
    };
    h.state_mut().component_panel.toggle();
    settle(&mut h);
    clean(&h, "コンポーネントのパネル");
    for command in ["BE", "PS"] {
        run(&mut h, command);
        clean(&h, command);
        // 何も無い所を押したときの断り。
        click_model(&mut h, Point2::new(-20.0, -20.0));
        clean(&h, command);
        press(&mut h, egui::Key::Escape);
    }
    run(&mut h, "PR");
    select_at(&mut h, ON_OTHER_FRAME);
    clean(&h, "プロパティパネル");
    for command in crate::tools::COMMANDS {
        let help = crate::cmdline::command_help::description(command.name);
        let texts = format!("{} {help:?}", command.summary);
        assert!(!texts.contains("インスタンス"), "{texts}");
    }
}

// ---- 入口の配置の持ち物 -----------------------------------------------------------

/// 何も変えずに終えたら、図面は入る前と同じで、履歴にも残らない（ADR-0079）。続けて `Ctrl+Z` を押すと、
/// 編集の前の操作が戻る。間違えて終えたら、やり直しで編集に戻れる。
#[test]
fn an_edit_without_changes_leaves_the_drawing_as_it_was() {
    let (mut h, _) = app_with_a_dressed_frame(false);
    let before = drawing(&h);
    enter_edit(&mut h, ON_FRAME);
    let inside = drawing(&h);
    assert_ne!(inside, before, "前提: 中身が図面に出ている");
    run(&mut h, "ENDCOMP");
    assert_eq!(drawing(&h), before);
    assert!(h.state().session.editing().is_none());
    let told = lines_of(&h, LineKind::Info);
    assert_eq!(told.last().map(String::as_str), Some(ENDED_UNTOUCHED));

    run(&mut h, "REDO");
    assert_eq!(drawing(&h), inside, "編集に戻る");
    assert!(h.state().session.editing().is_some());
    draw_inside(&mut h);
    run(&mut h, "ENDCOMP");
    assert_eq!(frame_parts(&h), 2, "戻った編集で描いた線も定義に入る");

    run(&mut h, "U");
    run(&mut h, "U");
    run(&mut h, "ENDCOMP");
    assert_eq!(drawing(&h), before);
    let groups = |h: &Harness<'_, CadApp>| h.state().doc.groups().iter().count();
    assert_eq!(groups(&h), 1, "前提: 編集の前に、組にした");
    run(&mut h, "U");
    assert_eq!(groups(&h), 0, "編集の前の操作が戻る");
    assert_eq!(errors(&h), Vec::<String>::new());
}

/// 裏返して回した配置から入っても、終えたときに、中の文字と式は変わらない（Issue #151）。何も変えないときも、
/// 線を足したとき（中身を定義の座標へ戻す）も。
#[test]
fn editing_through_a_flipped_placement_keeps_the_text_and_the_bindings() {
    for draws in [false, true] {
        let (mut doc, _) = dressed_frame();
        let mut text = Text::new(Point2::new(3.0, 7.0), 2.5, "玄関");
        text.rotation = 0.4;
        let note = Entity::new(Geometry::Text(text.clone()), LayerId::ZERO);
        let contents = vec![line(30.0, LayerId::ZERO), note];
        let define = DefineComponent::new("COMPONENT", "札", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("札").expect("作った");
        for (entity, slot, expr) in [(0, Slot::LineBx, "10 * 3"), (1, Slot::TextHeight, "5 / 2")] {
            let bound = Binding::new(entity, slot, parse(expr).expect("式"));
            doc.apply(Box::new(SetBinding::new("BIND", def, bound)))
                .expect("束縛");
        }
        let at = Placement::new(Point2::new(200.0, 60.0), 0.9, 2.0, true).expect("置ける");
        let placed = Entity::new(Geometry::Instance(Instance::new(def, at)), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("INSERT", placed)))
            .expect("置ける");
        let before = doc.definitions().get(def).expect("ある").clone();

        let mut h = app_with_dynamic(false);
        h.state_mut().doc = doc;
        settle(&mut h);
        let on_line =
            cad_core::component::place(&line(20.0, LayerId::ZERO).geom, Point2::ORIGIN, at);
        let Geometry::Line(on_line) = on_line else {
            panic!("線のはず");
        };
        enter_edit(&mut h, on_line.b);
        if draws {
            draw_inside(&mut h);
        }
        run(&mut h, "ENDCOMP");
        assert_eq!(errors(&h), Vec::<String>::new());

        let after = h.state().doc.definitions().get(def).expect("ある");
        assert_eq!(after.bindings, before.bindings);
        if !draws {
            assert_eq!(after.entities, before.entities);
            continue;
        }
        assert_eq!(after.entities.len(), 3);
        let Geometry::Text(now) = &after.entities[1].geom else {
            panic!("文字のはず");
        };
        assert!(now.position.eq_tol(text.position), "{now:?}");
        assert!(eq_len(now.height, text.height) && eq_angle(now.rotation, text.rotation));
        assert_eq!((&now.content, now.align), (&text.content, text.align));
    }
}

/// 中を見ただけでは、タイトルに `*` が付かない。変えて終えれば付く。変えたのを取り消してから終えても付かない。
#[test]
fn just_looking_inside_leaves_nothing_to_save() {
    type Look = fn(&mut Harness<'static, CadApp>);
    const WAYS: [(&str, bool, Look); 3] = [
        ("見ただけ", false, |_| {}),
        ("描いて取り消した", false, |h| {
            draw_inside(h);
            run(h, "U");
        }),
        ("描いた", true, draw_inside),
    ];
    for (what, marked, look) in WAYS {
        let (mut h, _) = app_with_a_dressed_frame(false);
        h.state_mut().doc.mark_saved(Some("/tmp/枠.ymc".into()));
        settle(&mut h);
        assert_eq!(h.state().window_title(), "枠.ymc — ymcad", "前提");
        enter_edit(&mut h, ON_FRAME);
        look(&mut h);
        run(&mut h, "ENDCOMP");
        assert!(h.state().session.editing().is_none(), "{what}");
        let title = h.state().window_title();
        assert_eq!(title.starts_with('*'), marked, "{what}: {title}");
    }
}

/// 編集中に保存したら、ファイルは編集を終えた形をしている。そのまま終えれば、もう保存するものは無い。
#[test]
fn ending_an_edit_right_after_saving_leaves_nothing_to_save() {
    let dir = TempDir::new("save-then-endcomp");
    for draws in [false, true] {
        let (mut h, _) = app_with_a_dressed_frame(false);
        enter_edit(&mut h, ON_FRAME);
        if draws {
            draw_inside(&mut h);
        }
        let path = dir.path().join(format!("{draws}.ymc"));
        save(&mut h, &path);
        run(&mut h, "ENDCOMP");
        assert!(!h.state().doc.is_dirty(), "描いた: {draws}");
        let opened = native::read::read_from_file(&path).expect("開ける");
        assert_eq!(described(&opened), described(&h.state().doc));

        run(&mut h, "U");
        assert!(h.state().doc.is_dirty(), "ファイルと違う図面に戻った");
    }
}

/// `Ctrl+Z` で保存したときの図面まで戻れば、`*` が消える。やり直せばまた付く。
#[test]
fn undoing_back_to_the_saved_drawing_clears_the_mark() {
    let (mut h, _) = app_with_a_dressed_frame(false);
    h.state_mut().doc.mark_saved(Some("/tmp/枠.ymc".into()));
    draw_inside(&mut h);
    ctrl(&mut h, egui::Key::Z);
    assert_eq!(h.state().window_title(), "枠.ymc — ymcad");
    ctrl(&mut h, egui::Key::Y);
    assert_eq!(h.state().window_title(), "*枠.ymc — ymcad");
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
    assert_eq!(told.last().map(String::as_str), Some(ENDED));
    // 頼んでいないのに配置が変わったので、灰色ではなく橙で。
    let moved = "「枠」は、元のレイヤが削除されているので、現在レイヤ「0」に戻しました";
    assert_eq!(lines_of(&h, LineKind::Warning), [moved]);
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

// ---- 編集中の保存 -----------------------------------------------------------------

/// 保存先を `path` にして Ctrl+S を押す。
fn save(h: &mut Harness<'_, CadApp>, path: &Path) {
    h.state_mut().doc.mark_saved(Some(path.to_path_buf()));
    ctrl(h, egui::Key::S);
    assert!(path.exists(), "保存した: {:?}", errors(h));
    assert!(!h.state().doc.is_dirty());
}

/// 図形の見た目と持ち物。ID とレイヤの番号はファイルごとに振り直されるので、名前にする。
fn described(doc: &Document) -> Vec<String> {
    let describe = |e: &Entity| {
        let layer = doc.layers().get(e.layer).map(|l| &l.name);
        let group = e.group.and_then(|g| doc.groups().get(g)).map(|g| &g.name);
        let geom = match &e.geom {
            Geometry::Instance(i) => {
                let def = doc.definitions().get(i.definition).map(|d| &d.name);
                format!("{def:?} {:?} {:?}", i.placement, i.overrides)
            }
            geom => format!("{geom:?}"),
        };
        format!("{geom} {layer:?} {:?} {group:?}", e.color)
    };
    let placed = doc.entities().iter().map(|(_, e)| describe(e));
    let defined = doc.definitions().iter().flat_map(|(_, d)| {
        let inside = d.entities.iter().map(describe);
        std::iter::once(format!("{} {:?}", d.name, d.bindings)).chain(inside)
    });
    placed.chain(defined).collect()
}

/// 保存の入り口。保存先は決めてあり、未保存の変更がある。
pub(super) type Save = (&'static str, fn(&mut Harness<'static, CadApp>, &Path));
pub(super) const SAVES: [Save; 3] = [
    ("Ctrl+S", |h, _| ctrl(h, egui::Key::S)),
    ("名前を付けて保存", |h, path| {
        let fake = FakeDialogs::default();
        h.state_mut().files = FileOps::with_backend(Box::new(fake.clone()));
        ctrl_shift(h, egui::Key::S);
        assert!(fake.reply(DialogReply::Picked(path.to_path_buf())));
        settle(h);
    }),
    ("終了する前の「保存する」", |h, _| {
        request_close(h);
        press(h, egui::Key::Enter);
    }),
];

/// 編集中に保存したファイルは、どこから保存しても、どちらの形式でも、ENDCOMP の後に保存したものと
/// 同じ。図面は編集中のままで、続けられる。
#[test]
fn a_drawing_saved_during_an_edit_is_the_same_as_after_endcomp() {
    let dir = TempDir::new("edit_saved");
    let note = "編集中の「枠」は、ファイルには編集を終えた形で書きました";
    for (what, save_from) in SAVES {
        for extension in ["ymc", "dxf"] {
            let what = format!("{what}（.{extension}）");
            let (mut h, _) = app_with_a_dressed_frame(false);
            let during = dir.join(&format!("編集中.{extension}"));
            h.state_mut().doc.mark_saved(Some(during.clone()));
            enter_edit(&mut h, ON_FRAME);
            draw_inside(&mut h);
            let before = drawing(&h);
            let steps = h.state().doc.history().len();

            save_from(&mut h, &during);
            assert!(!h.state().doc.is_dirty(), "{what}");
            let told = lines_of(&h, LineKind::Info);
            assert!(told.last().is_some_and(|l| l.contains(note)), "{told:?}");
            let warned = lines_of(&h, LineKind::Warning).join("\n");
            assert_eq!(warned.is_empty(), extension == "ymc", "{what}: {warned}");
            assert!(!warned.contains("編集"), "{what}: {warned}");
            assert_eq!(drawing(&h), before, "{what}");
            assert_eq!(h.state().doc.history().len(), steps, "{what}");
            assert!(h.state().session.editing().is_some(), "{what}");
            let written = std::fs::read(&during).expect("書いた");

            run(&mut h, "ENDCOMP");
            let after = dir.join(&format!("終えた後.{extension}"));
            save(&mut h, &after);
            assert_eq!(errors(&h), Vec::<String>::new(), "{what}");
            assert!(written == std::fs::read(&after).expect("書いた"), "{what}");
            if extension == "ymc" {
                let opened = native::read::read_from_file(&during).expect("開ける");
                assert_eq!(described(&opened), described(&h.state().doc), "{what}");
            }
            std::fs::remove_file(&during).expect("次も同じ名前で書く");
        }
    }
}

// ---- 終えられない編集の保存 --------------------------------------------------------

/// 「枠」の中に「枠」が入ったまま保存した後の警告と、その直し方。
const SAVED_LOOSE: &str = "「枠」の編集を終えられないまま保存しました。\
    開き直すと配置が外れて、中身はばらの図形になります";
const HOW_TO_FIX: &str = "コンポーネント「枠」の中に「枠」自身は入れられません。\
    編集中に置いた（複写した）「枠」を消すか、U で戻して ENDCOMP してから、保存し直してください";

/// 「枠」の編集に入り、外に置いてある「枠」を複写する。複写も中身に入るので、編集を終えられない。
fn copy_the_frame_into_its_own_edit(h: &mut Harness<'_, CadApp>) {
    enter_edit(h, ON_FRAME);
    select_at(h, ON_OTHER_FRAME);
    run(h, "COPY");
    click(h, P1);
    click(h, P2);
    press(h, egui::Key::Enter);
    assert!(!h.state().session.has_active_tool(), "前提: COPY を終えた");
}

/// 履歴の終わりの `n` 行。
fn last_lines(h: &Harness<'_, CadApp>, n: usize) -> Vec<(LineKind, String)> {
    let history = h.state().session.cmdline.history();
    let all: Vec<_> = history.map(|l| (l.kind, l.text.clone())).collect();
    all[all.len() - n..].to_vec()
}

/// 終えられないまま保存しても、ファイルは書き、保存先も覚える。ただし未保存のままにして、直し方を
/// 警告する。直して終えて保存し直せば、ふつうの保存になる。
#[test]
fn saving_an_edit_that_cannot_end_warns_and_leaves_the_drawing_unsaved() {
    let dir = TempDir::new("edit_saved_loose");
    let warning = format!("{SAVED_LOOSE}\n  {HOW_TO_FIX}");
    // DXF で失われるもの。直し方と離れないように、編集の警告より先に出る。
    let of_dxf =
        "まとまり（グループ）1 個は、DXF に保存できません。次に開くと 1 つずつの図形になります\n  \
        コンポーネント 1 件のパラメータは DXF R12 に無いため失われます\
        （形はそのまま残ります）\n  ";
    // 決まっている保存先へ書いたときと、別の名前にしたとき。3 つ目の入り口（終了の前の確認）は
    // `saving_from_the_prompt_goes_on_even_if_the_edit_cannot_end` で見る。
    let old_names = ["間取り", "名前を付ける前"];
    for ((what, save_from), old_name) in SAVES.iter().zip(old_names) {
        for extension in ["ymc", "dxf"] {
            let what = format!("{what}（.{extension}）");
            let (mut h, _) = app_with_a_dressed_frame(false);
            let path = dir.join(&format!("間取り.{extension}"));
            let old = dir.join(&format!("{old_name}.{extension}"));
            h.state_mut().doc.mark_saved(Some(old));
            copy_the_frame_into_its_own_edit(&mut h);
            let before = drawing(&h);

            save_from(&mut h, &path);
            assert!(h.state().doc.is_dirty(), "{what}");
            let title = format!("*間取り.{extension} — ymcad");
            assert_eq!(h.state().window_title(), title, "{what}");
            assert_eq!(h.state().doc.path(), Some(path.as_path()), "{what}");
            assert_eq!(h.state().recent.list(), std::slice::from_ref(&path));
            let [saved, warned] = &last_lines(&h, 2)[..] else {
                panic!("2 行")
            };
            assert_eq!(saved.0, LineKind::Info, "{what}");
            assert!(saved.1.starts_with("保存しました: "), "{what}: {saved:?}");
            let first = if extension == "dxf" { of_dxf } else { "" };
            let expected = format!("注意: {first}{warning}");
            assert_eq!(warned, &(LineKind::Warning, expected.clone()), "{what}");
            assert_eq!(drawing(&h), before, "図面は編集中のまま（{what}）");
            if extension == "ymc" {
                let opened = native::read::read_from_file(&path).expect("開ける");
                assert_eq!(opened.entities().len(), before.len(), "{what}");
            }

            run(&mut h, "U");
            run(&mut h, "ENDCOMP");
            ctrl(&mut h, egui::Key::S);
            assert!(!h.state().doc.is_dirty(), "{what}");
            let warned = lines_of(&h, LineKind::Warning);
            assert_eq!(warned[0], expected, "{what}");
            let again = warned.iter().filter(|w| w.contains(SAVED_LOOSE)).count();
            assert_eq!(again, 1, "直したら言わない（{what}）");
            assert_eq!(errors(&h), Vec::<String>::new(), "{what}");
            request_close(&mut h);
            assert!(h.state().quitting, "もう聞かずに終わる（{what}）");
        }
    }
}

/// 図面を捨てる前に確認を挟む操作と、それが済んだか。渡すパスは、代わりに開く図面。
type Next = (
    &'static str,
    fn(&mut Harness<'static, CadApp>, &Path),
    fn(&CadApp, &Path) -> bool,
);
const NEXTS: [Next; 4] = [
    ("✕", |h, _| request_close(h), |app, _| app.quitting),
    (
        "新規",
        |h, _| ctrl(h, egui::Key::N),
        |app, _| app.doc.path().is_none() && app.doc.entities().is_empty(),
    ),
    (
        "開く",
        |h, _| ctrl(h, egui::Key::O),
        |app, other| app.doc.path() == Some(other),
    ),
    (
        "ドロップ・最近使ったファイル",
        |h, other| {
            h.state_mut().open_path(other);
            settle(h);
        },
        |app, other| app.doc.path() == Some(other),
    ),
];

/// 終えられないまま保存した後も、図面を捨てる前にもう一度聞く。やめれば、編集を続けられる。
#[test]
fn an_edit_that_cannot_end_is_asked_about_even_after_saving() {
    let dir = TempDir::new("edit_loose_asked");
    let other = dir.join("別の図面.ymc");
    write_drawing(&other, 1);
    let (mut h, _) = app_with_a_dressed_frame(false);
    let mine = Some(dir.join("間取り.ymc"));
    h.state_mut().doc.mark_saved(mine.clone());
    copy_the_frame_into_its_own_edit(&mut h);
    ctrl(&mut h, egui::Key::S);
    let before = drawing(&h);

    for (what, ask, done) in NEXTS {
        ask(&mut h, &other);
        assert!(h.state().files.is_confirming(), "{what}");
        press(&mut h, egui::Key::Escape);
        assert!(!h.state().files.is_modal(), "{what}");
        assert!(!done(h.state(), &other), "{what}");
        assert_eq!(drawing(&h), before, "{what}");
        assert_eq!(h.state().doc.path(), mine.as_deref(), "{what}");
        assert!(h.state().session.editing().is_some(), "{what}");
    }
}

/// 確認で「保存する」を選んだら、終えられないまま（未保存のまま）でも、保存して次の操作へ進む。
/// 同じ確認は繰り返さない。保存の警告は、保存の案内と、次の操作の案内の間に出る。進んだ先の図面では
/// もう直せないので、直し方は言わない（確認で見せてある）。
#[test]
fn saving_from_the_prompt_goes_on_even_if_the_edit_cannot_end() {
    let dir = TempDir::new("edit_loose_goes_on");
    let other = dir.join("別の図面.ymc");
    write_drawing(&other, 1);
    for (next, ask, done) in NEXTS {
        for has_place in [true, false] {
            let what = format!("{next}（保存先が決まっている {has_place}）");
            let (mut h, _) = app_with_a_dressed_frame(false);
            let fake = FakeDialogs::default();
            h.state_mut().files = FileOps::with_backend(Box::new(fake.clone()));
            let mine = dir.join("間取り.ymc");
            if has_place {
                h.state_mut().doc.mark_saved(Some(mine.clone()));
            }
            copy_the_frame_into_its_own_edit(&mut h);
            let shapes = drawing(&h).len();
            let told = h.state().session.cmdline.history().count();

            ask(&mut h, &other);
            assert!(h.state().files.is_confirming(), "前提: {what}");
            press(&mut h, egui::Key::Enter);
            let where_to_save = (!has_place).then_some(&mine);
            let which_to_open = (next == "開く").then_some(&other);
            for pick in where_to_save.into_iter().chain(which_to_open) {
                assert!(fake.reply(DialogReply::Picked(pick.clone())), "{what}");
                settle(&mut h);
            }
            assert!(!h.state().files.is_modal(), "{what}");
            assert!(done(h.state(), &other), "{what}");

            let saved = native::read::read_from_file(&mine).expect("保存した");
            assert_eq!(saved.entities().len(), shapes, "{what}");
            let told = last_lines(&h, h.state().session.cmdline.history().count() - told);
            let [saved, warned, next @ ..] = &told[..] else {
                panic!("{what}: {told:?}")
            };
            assert!(saved.1.starts_with("保存しました: "), "{what}: {told:?}");
            let loose = format!("注意: {SAVED_LOOSE}");
            assert_eq!(warned, &(LineKind::Warning, loose), "{what}");
            let quits = h.state().quitting;
            assert_eq!(next.len(), usize::from(!quits), "{what}: {told:?}");
            std::fs::remove_file(&mine).expect("次も同じ名前で書く");
        }
    }
}

/// 終了する前の確認でも、終えられない編集なら、保存を選ぶ前に、どうなるかと直し方が読める。
/// 終えられるなら何も足さない。
#[test]
fn the_save_prompt_warns_about_an_edit_that_cannot_end() {
    /// 中身に「枠」自身がある。
    const LOOSE: &str = "注意: 「枠」の編集を終えられないまま保存すると、\
        開き直したときに配置が外れて、中身はばらの図形になります\n\
        コンポーネント「枠」の中に「枠」自身は入れられません。配置を残すには、キャンセルして、\
        編集中に置いた（複写した）「枠」を消すか、U で戻して ENDCOMP してから、保存してください";
    /// 中身が 1 つも無い。図形も残らないので、ばらの図形になるとは言わない。
    const EMPTY: &str = "注意: 「枠」の編集を終えられないまま保存すると、\
        開き直したときに配置が無くなります\n\
        中身がすべて消されています。配置を残すには、キャンセルして、\
        U で戻すか、1 つ以上描いて ENDCOMP してから、保存してください";
    /// 確認に、注意として出ている文。
    fn told(h: &mut Harness<'_, CadApp>) -> Vec<&'static str> {
        request_close(h);
        assert!(h.state().files.is_confirming(), "前提: 確認が出ている");
        let noted = h.query_all_by_label_contains("注意: ").count();
        let told = [LOOSE, EMPTY].into_iter();
        let told: Vec<_> = told.filter(|t| h.query_by_label(t).is_some()).collect();
        assert_eq!(told.len(), noted, "ほかの注意は出ない");
        press(h, egui::Key::Escape);
        told
    }
    let (mut h, _) = app_with_a_dressed_frame(false);
    enter_edit(&mut h, ON_FRAME);
    assert!(told(&mut h).is_empty(), "保存すれば残る");
    select_at(&mut h, ON_FRAME);
    run(&mut h, "ERASE");
    assert_eq!(told(&mut h), [EMPTY]);
    run(&mut h, "U");
    assert!(told(&mut h).is_empty(), "前の確認の注意が残らない");
    run(&mut h, "ENDCOMP");
    copy_the_frame_into_its_own_edit(&mut h);
    assert_eq!(told(&mut h), [LOOSE]);
}
