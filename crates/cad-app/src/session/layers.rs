//! 図形から操作するレイヤの表示と、絞る前の表示の控え（Issue #133、ADR-0071）。

use std::collections::BTreeSet;

use cad_core::command::{LayerSwitch, SwitchLayers};
use cad_core::{Document, LayerId};

use super::Session;
use crate::cmdline::LineKind;
use crate::tools::layer::{layers_of, IsolateTool};
use crate::tools::Immediate;
use crate::{selection, unseen};

/// 絞り込みの履歴を動かすコマンドの名前（図面の取り消しの履歴に載る）。
const ISOLATE: &str = "LAYISO";
const RESTORE: &str = "LAYISO_END";
const SHOW_ALL: &str = "LAYON";

/// メニューやボタンから頼む、レイヤの操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerAct {
    /// 選んだ図形のレイヤだけを表示する。
    Isolate,
    /// 選んだ図形のレイヤを隠す。
    Hide,
    /// 選んだ図形のレイヤをロックする。
    Lock,
    /// 指した図形のレイヤのロックを外す。
    Unlock,
    /// 選んだ図形のレイヤを現在レイヤにする。
    MakeCurrent,
    /// 全部のレイヤを表示する。
    ShowAll,
    /// 絞る前の表示に戻す。
    Restore,
}

/// レイヤを絞る前の控え。図面には入れない。
#[derive(Clone, Debug)]
pub struct Isolation {
    /// 表示していたレイヤ。
    visible: BTreeSet<LayerId>,
    /// 隠れていたのに、絞るために表示したレイヤ。
    shown: BTreeSet<LayerId>,
    /// 絞る前の現在レイヤと、絞ったときの現在レイヤ。
    from: LayerId,
    to: LayerId,
}

/// 隠れているレイヤの枚数。
#[must_use]
pub fn hidden_count(doc: &Document) -> usize {
    doc.layers().iter().filter(|(_, l)| !l.visible).count()
}

fn is_visible(id: LayerId, doc: &Document) -> bool {
    doc.layers().get(id).is_some_and(|layer| layer.visible)
}

fn name_of(id: LayerId, doc: &Document) -> String {
    unseen::names(doc, &BTreeSet::from([id]))
}

impl Session {
    /// メニューやボタンからの操作。図形を選んでいなければ、コマンドを始めて指してもらう。
    pub fn layer_act(&mut self, act: LayerAct, doc: &mut Document) {
        match act {
            // 描きかけを中断しない（レイヤパネルのチェックと同じ）。
            LayerAct::ShowAll => self.show_all_layers(doc),
            LayerAct::Restore => self.restore_layers(doc),
            LayerAct::Isolate if self.selection.is_empty() || self.tool.is_some() => {
                self.start_tool_directly(Box::new(IsolateTool { narrows: true }), doc);
            }
            LayerAct::Isolate => {
                self.cmdline
                    .push_line(LineKind::Input, format!("> {ISOLATE}"));
                let layers = layers_of(&self.selection, doc);
                self.isolate_layers(&layers, doc);
            }
            LayerAct::Hide => self.start_command_from_ui("LAYOFF", doc),
            LayerAct::Lock => self.start_command_from_ui("LAYLCK", doc),
            LayerAct::Unlock => self.start_command_from_ui("LAYULK", doc),
            LayerAct::MakeCurrent => self.start_command_from_ui("LAYMCUR", doc),
        }
    }

    /// 絞っていて、絞る前の表示に戻せるか。
    #[must_use]
    pub fn can_restore_layers(&self, doc: &Document) -> bool {
        let layers = doc.layers();
        let is_hidden = |id: &LayerId| layers.get(*id).is_some_and(|l| !l.visible);
        let isolation = self.isolation.as_ref();
        isolation.is_some_and(|i| i.visible.iter().any(is_hidden))
    }

    /// `keep` のレイヤだけを表示する。現在レイヤが隠れるなら、残したレイヤに替える。
    pub fn isolate_layers(&mut self, keep: &BTreeSet<LayerId>, doc: &mut Document) {
        let Some(first) = keep.first().copied() else {
            return;
        };
        let layers = doc.layers();
        let current = layers.current();
        let to = if keep.contains(&current) {
            current
        } else {
            first
        };
        let turns = |visible: bool| -> BTreeSet<LayerId> {
            let turned = layers
                .iter()
                .filter(|(id, layer)| layer.visible != visible && keep.contains(id) == visible);
            turned.map(|(id, _)| id).collect()
        };
        let (hides, shows) = (turns(false), turns(true));
        if hides.is_empty() && shows.is_empty() {
            self.cmdline
                .info("ほかに表示しているレイヤはないので、このままです");
            return;
        }
        // 絞っている間にさらに絞っても、戻る先は最初の表示。
        let active = self.isolation.clone();
        let mut next = active
            .filter(|_| self.can_restore_layers(doc))
            .unwrap_or_else(|| Isolation {
                visible: BTreeSet::new(),
                shown: BTreeSet::new(),
                from: current,
                to,
            });
        next.to = to;
        next.visible.extend(hides.difference(&next.shown).copied());
        next.shown.extend(shows.difference(&next.visible).copied());

        let on = shows.iter().map(|id| (*id, LayerSwitch::Visible(true)));
        let off = hides.iter().map(|id| (*id, LayerSwitch::Visible(false)));
        if !self.switch(ISOLATE, on.chain(off).collect(), Some(next), doc) {
            return;
        }
        let mut note = format!("レイヤ{}だけを表示しています", unseen::names(doc, keep));
        if to != current {
            self.put_current(to, doc);
            note += &format!("。現在レイヤは{}にしました", name_of(to, doc));
        }
        self.cmdline.info(note + "（もう一度 LAYISO で元に戻す）");
    }

    /// 絞る前の表示と現在レイヤに戻す。間に変えたレイヤは、そのままにする。
    pub fn restore_layers(&mut self, doc: &mut Document) {
        let Some(old) = self
            .isolation
            .clone()
            .filter(|_| self.can_restore_layers(doc))
        else {
            self.cmdline.info("レイヤの表示は絞っていません");
            return;
        };
        let current = doc.layers().current();
        let back = old.visible.contains(&old.from) || is_visible(old.from, doc);
        let current = if current == old.to && back {
            old.from
        } else {
            current
        };
        let shows = old.visible.iter().filter(|id| !is_visible(**id, doc));
        let shows = shows.map(|id| (*id, LayerSwitch::Visible(true)));
        let hides = old.shown.iter().filter(|id| **id != current);
        let hides = hides.map(|id| (*id, LayerSwitch::Visible(false)));
        let exists = |(id, _): &(LayerId, _)| doc.layers().get(*id).is_some();
        let changes = shows.chain(hides).filter(exists).collect();
        if self.switch(RESTORE, changes, None, doc) {
            self.put_current(current, doc);
            self.cmdline.info("レイヤの表示を、絞る前に戻しました");
        }
    }

    /// 全部のレイヤを表示する。
    pub fn show_all_layers(&mut self, doc: &mut Document) {
        let hidden = doc.layers().iter().filter(|(_, layer)| !layer.visible);
        let shows = hidden.map(|(id, _)| (id, LayerSwitch::Visible(true)));
        let shows: Vec<_> = shows.collect();
        let count = shows.len();
        if count == 0 {
            self.cmdline.info("隠れているレイヤはありません");
        } else if self.switch(SHOW_ALL, shows, None, doc) {
            self.cmdline
                .info(format!("隠れていたレイヤ {count} 枚を表示しました"));
        }
    }

    /// まとめて切り替えて、絞る前の控えを `next` にする。できたかを返す。
    fn switch(
        &mut self,
        name: &'static str,
        changes: Vec<(LayerId, LayerSwitch)>,
        next: Option<Isolation>,
        doc: &mut Document,
    ) -> bool {
        let before = doc.revision();
        self.apply_external(Box::new(SwitchLayers::new(name, changes)), doc);
        let applied = doc.revision() != before;
        if applied {
            let old = std::mem::replace(&mut self.isolation, next.clone());
            self.isolations.push(old, next);
        }
        applied
    }

    /// 現在レイヤを替えて、そう知らせる（LAYMCUR）。
    pub(super) fn make_current(&mut self, id: LayerId, doc: &mut Document) {
        let name = name_of(id, doc);
        if doc.layers().current() == id {
            self.cmdline.info(format!("{name}は、もう現在レイヤです"));
            return;
        }
        self.set_current_layer(id, doc);
        if doc.layers().current() == id {
            self.cmdline.info(format!("現在レイヤを{name}にしました"));
        }
    }

    fn put_current(&mut self, id: LayerId, doc: &mut Document) {
        let before = doc.revision();
        if doc.set_current_layer(id).is_ok() {
            self.follow_revision(before, doc);
        }
    }

    /// 取り消し・やり直し（`cmd`）の後に、絞る前の控えと現在レイヤも合わせる。
    ///
    /// 現在レイヤの切り替えは取り消しの履歴に無い（ADR-0082）ので、そのままにすると、隠れたレイヤが
    /// 現在レイヤのまま残る。`shown` … その前に見えていた現在レイヤ。
    pub(super) fn follow_layers(
        &mut self,
        cmd: Immediate,
        name: &str,
        shown: Option<LayerId>,
        doc: &mut Document,
    ) {
        if [ISOLATE, RESTORE, SHOW_ALL].contains(&name) {
            let now = match cmd {
                Immediate::Undo => self.isolations.undo(),
                _ => self.isolations.redo(),
            };
            let was = std::mem::replace(&mut self.isolation, now.clone());
            // 絞っている間は `to`、外では、相手の `from`。
            let place = |own: &Option<Isolation>, other: &Option<Isolation>| {
                let inside = own.as_ref().map(|i| i.to);
                inside.or(other.as_ref().map(|i| i.from))
            };
            let current = doc.layers().current();
            if let (Some(old), Some(new)) = (place(&was, &now), place(&now, &was)) {
                if current == old && is_visible(new, doc) {
                    self.put_current(new, doc);
                }
            }
        }
        let current = doc.layers().current();
        if shown != Some(current) || is_visible(current, doc) {
            return;
        }
        let next = {
            let layers = doc.layers();
            let usable = Some(layers.current_on_open(None)).filter(|id| is_visible(*id, doc));
            let first = || layers.iter().find(|(_, l)| l.visible).map(|(id, _)| id);
            usable.or_else(first)
        };
        if let Some(id) = next {
            self.put_current(id, doc);
            self.cmdline.info(format!(
                "現在レイヤが隠れたので、{}に替えました",
                name_of(id, doc)
            ));
        }
    }

    /// `layer` の図形をすべて選ぶ（レイヤパネルの行の右クリック）。選択待ちなら選び足す。
    pub fn select_layer(&mut self, layer: LayerId, doc: &Document) {
        if !self.can_select_all() {
            self.info_once("コマンドを終えるか、「オブジェクトを選択」のときに使えます");
            return;
        }
        let entities = doc.entities();
        let on_layer: Vec<_> = selection::selectable_ids(doc)
            .filter(|id| entities.get(*id).is_some_and(|e| e.layer == layer))
            .filter(|id| self.editing.as_ref().is_none_or(|e| e.contains(*id)))
            .collect();
        let name = name_of(layer, doc);
        if on_layer.is_empty() {
            let state = doc.layers().get(layer);
            let why = match state.map(|l| (l.visible, l.locked)) {
                Some((false, _)) => "は非表示なので、図形を選べません",
                Some((true, true)) => "はロックしているので、図形を選べません",
                _ => "に、選べる図形はありません",
            };
            self.cmdline.info(format!("レイヤ{name}{why}"));
            return;
        }
        let before = self.checkpoint(doc);
        if !self.awaiting_selection {
            self.drop_selection();
        }
        self.forget_stale_windows();
        for id in &on_layer {
            self.select_whole(*id);
        }
        self.record_selecting(before, false, doc);
        self.cmdline.info(format!(
            "レイヤ{name}の図形 {} 個を選びました",
            on_layer.len()
        ));
    }
}
