//! レイヤの操作を、でたらめな順に混ぜて確かめる（ADR-0071）。画面からの操作は `app/behavior_tests/layer_tools.rs`。

use std::collections::BTreeSet;

use cad_core::command::{AddEntities, AddLayer, DeleteLayer, SetLayerProperties};
use cad_core::geom::{Line, Point2};
use cad_core::{AciColor, Document, Entity, Geometry, LayerId};

use super::layers::LayerAct;
use super::*;

fn drawing(layers: u32) -> Document {
    let mut doc = Document::new();
    for n in 1..layers {
        let add = AddLayer::new(format!("L{n}"), AciColor::RED);
        doc.apply(Box::new(add)).expect("レイヤ");
    }
    let ids: Vec<LayerId> = doc.layers().iter().map(|(id, _)| id).collect();
    for (y, layer) in (0..).zip(ids) {
        let y = f64::from(y) * 10.0;
        let line = Line::new(Point2::new(0.0, y), Point2::new(5.0, y));
        let line = Entity::new(Geometry::Line(line), layer);
        doc.apply(Box::new(AddEntities::one("LINE", line)))
            .expect("線");
    }
    doc
}

/// 表示とロック。
fn states(doc: &Document) -> Vec<(bool, bool)> {
    let layers = doc.layers().iter();
    layers.map(|(_, l)| (l.visible, l.locked)).collect()
}

/// どんな順に絞り、隠し、戻し、取り消しても、見えていた現在レイヤが、隠れたレイヤに替わらない。
/// 途中で、パネルからレイヤを足し、消し、表示を切り替え、隠れたものも含めて現在レイヤを選ぶ。
/// 取り消し・やり直しのたびに、表示とロックは、そのときのものに戻る。
#[test]
fn no_order_of_steps_leaves_the_current_layer_hidden() {
    let mut seed: u32 = 20_261_226;
    let mut random = move |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    let mut seen = BTreeSet::new();
    for round in 0..400 {
        let mut doc = drawing(6);
        let mut s = Session::new();
        let base = doc.history().len();
        // 取り消しの深さごとの、表示とロック。
        let mut past = vec![states(&doc)];
        let mut at = 0;
        for step in 0..60 {
            let shapes: Vec<EntityId> = selection::selectable_ids(&doc).collect();
            s.selection.clear();
            if !shapes.is_empty() {
                for _ in 0..=random(2) {
                    s.selection.insert(shapes[random(shapes.len())]);
                }
            }
            let depth = doc.history().len();
            let what = random(13);
            let mut moved = None;
            let ids: Vec<LayerId> = doc.layers().iter().map(|(id, _)| id).collect();
            let any = ids[random(ids.len())];
            let is_shown = |doc: &Document| {
                let layers = doc.layers();
                layers.get(layers.current()).is_some_and(|l| l.visible)
            };
            let was_shown = is_shown(&doc);
            match what {
                0 => s.layer_act(LayerAct::Isolate, &mut doc),
                1 => s.start_command_from_ui("LAYISO", &mut doc),
                2 => s.layer_act(LayerAct::Hide, &mut doc),
                3 => s.layer_act(LayerAct::Lock, &mut doc),
                4 => s.layer_act(LayerAct::MakeCurrent, &mut doc),
                5 => s.layer_act(LayerAct::ShowAll, &mut doc),
                6 => s.layer_act(LayerAct::Restore, &mut doc),
                7 if at > 0 => moved = Some(("UNDO", at - 1)),
                8 if at + 1 < past.len() => moved = Some(("REDO", at + 1)),
                9 => {
                    let add = AddLayer::new(format!("N{step}"), AciColor::RED);
                    s.apply_external(Box::new(add), &mut doc);
                    // 足してすぐ、そこに描き始めることが多い。
                    if let Some(new) = doc.layers().by_name(&format!("N{step}")) {
                        s.set_current_layer(new, &mut doc);
                    }
                }
                10 => s.apply_external(Box::new(DeleteLayer::new(any)), &mut doc),
                11 => {
                    let visible = doc.layers().get(any).is_some_and(|l| l.visible);
                    let toggle = SetLayerProperties::new(any).visible(!visible);
                    s.apply_external(Box::new(toggle), &mut doc);
                }
                12 => s.set_current_layer(any, &mut doc),
                _ => continue,
            }
            let place = format!("{round} 回目の {step} 手目（{what}）");
            if let Some((name, to)) = moved {
                s.start_command_from_ui(name, &mut doc);
                at = to;
                assert_eq!(states(&doc), past[at], "{place}");
            } else if doc.history().len() > depth {
                at += 1;
                past.truncate(at);
                past.push(states(&doc));
            }
            s.cancel();
            assert_eq!(doc.history().len(), base + at, "{place}");
            // パネルで隠した・隠れたレイヤを選んだのは、本人が決めたこと。
            let on_purpose = matches!(what, 11 | 12);
            let any_shown = doc.layers().iter().any(|(_, l)| l.visible);
            if was_shown && any_shown && !on_purpose {
                let layers = doc.layers();
                let current = layers.get(layers.current()).expect("ある");
                assert!(current.visible, "{place}: {} が隠れている", current.name);
            }
            seen.insert(what);
        }
    }
    assert_eq!(seen.len(), 13, "前提: 全部の操作を試した");
}

/// 絞る前の表示は、図面を入れ替えたら忘れる。
#[test]
fn another_drawing_forgets_the_view_before_isolating() {
    let mut doc = drawing(4);
    let mut s = Session::new();
    s.isolate_layers(&BTreeSet::from([LayerId::ZERO]), &mut doc);
    assert!(s.can_restore_layers(&doc));
    s.document_replaced();
    assert!(!s.can_restore_layers(&doc));
}

fn id(doc: &Document, name: &str) -> LayerId {
    doc.layers().by_name(name).expect("ある")
}

fn current(doc: &Document) -> &str {
    let layers = doc.layers();
    &layers.get(layers.current()).expect("ある").name
}

fn shown(doc: &Document) -> Vec<&str> {
    let layers = doc.layers().iter();
    let shown = layers.filter(|(_, l)| l.visible);
    shown.map(|(_, l)| l.name.as_str()).collect()
}

fn isolate(s: &mut Session, doc: &mut Document, name: &str) {
    let keep = BTreeSet::from([id(doc, name)]);
    s.isolate_layers(&keep, doc);
}

fn show(s: &mut Session, doc: &mut Document, name: &str, visible: bool) {
    let cmd = SetLayerProperties::new(id(doc, name)).visible(visible);
    s.apply_external(Box::new(cmd), doc);
}

fn run(s: &mut Session, doc: &mut Document, name: &'static str) {
    s.start_command_from_ui(name, doc);
}

/// 現在レイヤにした新しいレイヤが取り消しで消え、レイヤ 0 も隠れていたら、見えるレイヤに替えて知らせる。
#[test]
fn when_the_current_layer_goes_away_a_visible_one_takes_over() {
    let told = |s: &Session| {
        let mut lines = s.cmdline.history();
        lines.any(|l| {
            l.text == "現在レイヤが無くなり、レイヤ 0 も隠れているので、「L1」に替えました"
        })
    };
    // 足したのを取り消す。
    let mut doc = drawing(3);
    let mut s = Session::new();
    isolate(&mut s, &mut doc, "L1");
    let add = AddLayer::new("X", AciColor::RED);
    s.apply_external(Box::new(add), &mut doc);
    s.set_current_layer(id(&doc, "X"), &mut doc);
    run(&mut s, &mut doc, "UNDO");
    assert_eq!(current(&doc), "L1");
    assert!(told(&s));
    // MANUAL に書いたとおり、やり直しても、替わったまま。
    run(&mut s, &mut doc, "REDO");
    assert_eq!(current(&doc), "L1");

    // 消したのをやり直す。
    let mut doc = drawing(3);
    let mut s = Session::new();
    let x = id(&doc, "L2");
    show(&mut s, &mut doc, "0", false);
    s.set_current_layer(id(&doc, "L1"), &mut doc);
    s.apply_external(Box::new(DeleteLayer::new(x)), &mut doc);
    run(&mut s, &mut doc, "UNDO");
    s.set_current_layer(x, &mut doc);
    run(&mut s, &mut doc, "REDO");
    assert_eq!(current(&doc), "L1");
    assert!(told(&s));
}

/// 絞る前の現在レイヤが、絞っている間に消されていたら、戻しても、今の現在レイヤを隠さない。
#[test]
fn restoring_keeps_the_current_layer_when_the_old_one_was_deleted() {
    let mut doc = drawing(4);
    let mut s = Session::new();
    s.set_current_layer(id(&doc, "L1"), &mut doc);
    show(&mut s, &mut doc, "L3", false);
    isolate(&mut s, &mut doc, "L3");
    let gone = id(&doc, "L1");
    s.apply_external(Box::new(DeleteLayer::new(gone)), &mut doc);
    run(&mut s, &mut doc, "LAYISO");
    assert_eq!(shown(&doc), ["0", "L2", "L3"]);
    assert_eq!(current(&doc), "L3");
}

/// 取り消し・やり直しでは、その手の前と後に実際に使っていた現在レイヤになる。
#[test]
fn undo_and_redo_go_back_to_the_layers_that_were_really_current() {
    let mut doc = drawing(4);
    let mut s = Session::new();
    isolate(&mut s, &mut doc, "L1");
    run(&mut s, &mut doc, "LAYON");
    run(&mut s, &mut doc, "UNDO");
    run(&mut s, &mut doc, "REDO");
    assert_eq!(current(&doc), "L1");

    let mut doc = drawing(4);
    let mut s = Session::new();
    isolate(&mut s, &mut doc, "L1");
    show(&mut s, &mut doc, "L3", true);
    s.set_current_layer(id(&doc, "L3"), &mut doc);
    isolate(&mut s, &mut doc, "L2");
    assert_eq!(current(&doc), "L2");
    run(&mut s, &mut doc, "UNDO");
    assert_eq!(current(&doc), "L3");
    run(&mut s, &mut doc, "REDO");
    assert_eq!(current(&doc), "L2");
}

/// 隠したものを手で全部表示したら、絞りは終わり。次の LAYISO は、また絞る。その表示を取り消せば、戻せる。
#[test]
fn showing_everything_by_hand_ends_the_isolation() {
    let mut doc = drawing(3);
    let mut s = Session::new();
    isolate(&mut s, &mut doc, "L1");
    show(&mut s, &mut doc, "0", true);
    assert!(s.can_restore_layers(&doc));
    show(&mut s, &mut doc, "L2", true);
    // 後から隠したものは、絞ったせいではない。
    show(&mut s, &mut doc, "L2", false);
    assert!(!s.can_restore_layers(&doc));
    let line = selection::selectable_ids(&doc).next().expect("ある");
    s.selection.insert(line);
    run(&mut s, &mut doc, "LAYISO");
    assert_eq!(shown(&doc), ["0"]);

    for _ in 0..3 {
        run(&mut s, &mut doc, "UNDO");
    }
    assert_eq!(shown(&doc), ["0", "L1"]);
    assert!(s.can_restore_layers(&doc));
    run(&mut s, &mut doc, "REDO");
    assert!(!s.can_restore_layers(&doc));
    run(&mut s, &mut doc, "UNDO");
    s.selection.clear();
    run(&mut s, &mut doc, "LAYISO");
    assert_eq!(shown(&doc), ["0", "L1", "L2"]);
}

/// 取り消しの履歴が上限に達していても、手で全部表示して終わった絞りは、別の手の取り消しでは戻らない。
#[test]
fn an_ended_isolation_stays_ended_when_the_history_is_full() {
    let mut doc = drawing(3);
    let mut s = Session::new();
    for n in 0..300 {
        let add = AddLayer::new(format!("N{n}"), AciColor::RED);
        s.apply_external(Box::new(add), &mut doc);
    }
    isolate(&mut s, &mut doc, "L1");
    let len = doc.history().len();
    let hidden: Vec<LayerId> = {
        let layers = doc.layers().iter();
        layers
            .filter(|(_, l)| !l.visible)
            .map(|(id, _)| id)
            .collect()
    };
    for id in hidden {
        let show = SetLayerProperties::new(id).visible(true);
        s.apply_external(Box::new(show), &mut doc);
    }
    assert_eq!(doc.history().len(), len, "前提: 上限に達している");
    show(&mut s, &mut doc, "L2", false);
    run(&mut s, &mut doc, "UNDO");
    show(&mut s, &mut doc, "0", false);
    assert!(!s.can_restore_layers(&doc));
}
