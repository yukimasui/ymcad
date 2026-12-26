//! レイヤの操作を、でたらめな順に混ぜて確かめる（ADR-0071）。画面からの操作は `app/behavior_tests/layer_tools.rs`。

use std::collections::BTreeSet;

use cad_core::command::{AddEntities, AddLayer};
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

/// どんな順に絞り、隠し、戻し、取り消しても、隠れたレイヤが現在レイヤのまま残らない。
/// 取り消し・やり直しのたびに、表示とロックは、そのときのものに戻る。
#[test]
fn no_order_of_steps_leaves_the_current_layer_hidden() {
    let mut seed: u32 = 20_261_226;
    let mut random = move |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    let mut seen = BTreeSet::new();
    for round in 0..60 {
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
            let what = random(9);
            let mut moved = None;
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
            let layers = doc.layers();
            let current = layers.get(layers.current()).expect("ある");
            assert!(current.visible, "{place}: {} が隠れている", current.name);
            seen.insert(what);
        }
    }
    assert_eq!(seen.len(), 9, "前提: 全部の操作を試した");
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
