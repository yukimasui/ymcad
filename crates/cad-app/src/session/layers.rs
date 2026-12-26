//! 図形から操作するレイヤの表示と、絞る前の表示の控え（Issue #133、ADR-0071）。

use std::collections::BTreeSet;

use cad_core::command::{LayerSwitch, SetLayerProperties, SwitchLayers};
use cad_core::{Document, LayerId};

use super::Session;
use crate::cmdline::LineKind;
use crate::tools::layer::{layers_of, IsolateTool, SwitchTool};
use crate::tools::{Immediate, LockedShapes, Tool};
use crate::{selection, unseen};

/// 絞り込みの履歴を動かすコマンドの名前（図面の取り消しの履歴に載る）。
pub(super) const ISOLATE: &str = "LAYISO";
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
    /// このレイヤを表示する。
    Show(LayerId),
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

/// 絞る前の控えと現在レイヤの、ある 1 手の前か後の姿。取り消し・やり直しで戻す。
#[derive(Clone, Debug)]
pub(super) struct View {
    isolation: Option<Isolation>,
    /// 実際に現在レイヤだったもの。
    current: LayerId,
    /// その手の反対の側の現在レイヤ。今もこれなら `current` に戻し、替わっていたら本人の選んだものを残す。
    opposite: LayerId,
}

/// 手で全部を表示して終わった絞り。その表示を取り消したら、また戻せるようにする。
#[derive(Clone, Debug)]
pub(super) struct Ended {
    /// 終わらせた手の前の、取り消しの履歴の長さ。
    depth: usize,
    isolation: Isolation,
}

/// 隠れているレイヤの枚数。
#[must_use]
pub fn hidden_count(doc: &Document) -> usize {
    doc.layers().iter().filter(|(_, l)| !l.visible).count()
}

fn is_visible(id: LayerId, doc: &Document) -> bool {
    doc.layers().get(id).is_some_and(|layer| layer.visible)
}

/// 現在レイヤにしたレイヤがロックしていることの知らせ。描いた図形をすぐに選べない。
fn locked_note(id: LayerId, doc: &Document) -> &'static str {
    let locked = doc.layers().get(id).is_some_and(|layer| layer.locked);
    if locked {
        "。ロックしているので、描いた図形は選べません"
    } else {
        ""
    }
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
            LayerAct::Show(layer) => {
                let before = doc.revision();
                let show = SetLayerProperties::new(layer).visible(true);
                self.apply_external(Box::new(show), doc);
                if doc.revision() != before {
                    let name = name_of(layer, doc);
                    self.cmdline.info(format!("レイヤ{name}を表示しました"));
                }
            }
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

    /// 右クリックのメニューのレイヤの操作の対象。選んだ図形のレイヤか、指したロック中の図形のレイヤ。
    pub fn menu_layers(&self, doc: &Document) -> BTreeSet<LayerId> {
        let locked = self.menu_layer.map(|id| BTreeSet::from([id]));
        locked.unwrap_or_else(|| layers_of(&self.selection, doc))
    }

    /// 右クリックのメニューを、選んである図形の上でない所で開いたか。
    pub fn menu_is_away(&self) -> bool {
        self.menu_away
    }

    /// 右クリックのメニューからのレイヤの操作。
    pub fn menu_layer_act(&mut self, act: LayerAct, doc: &mut Document) {
        let Some(layer) = self.menu_layer.take() else {
            return self.layer_act(act, doc);
        };
        // ロックした図形は選べないので、指したレイヤにじかに効かせる。
        let only = BTreeSet::from([layer]);
        let tool = match act {
            LayerAct::Hide => SwitchTool::hide(),
            LayerAct::Lock => SwitchTool::lock(),
            LayerAct::Unlock => SwitchTool::unlock(),
            LayerAct::Isolate => return self.isolate_layers(&only, doc),
            LayerAct::MakeCurrent => return self.make_current(layer, doc),
            LayerAct::ShowAll | LayerAct::Restore | LayerAct::Show(_) => {
                return self.layer_act(act, doc);
            }
        };
        let switched = tool.command(only, &self.ctx(doc));
        match switched {
            Ok((command, note)) => {
                let before = doc.revision();
                self.apply_external(Box::new(command), doc);
                if doc.revision() != before {
                    self.cmdline.info(note);
                }
            }
            Err(why) => self.cmdline.error(why),
        }
    }

    /// 選べなくなった図形を選択から外す。ロックした図形も指せる `LAYISO` の選択待ちでは、それは残す。
    pub(super) fn retain_choosable(&mut self, doc: &Document) {
        let picks_locked = |t: &dyn Tool| t.locked_shapes() != LockedShapes::Skip;
        if self.awaiting_selection && self.tool.as_deref().is_some_and(picks_locked) {
            self.selection.retain_shown(doc);
        } else {
            self.selection.retain_editable(doc);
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
        if !self.switch(ISOLATE, on.chain(off).collect(), Some(next), to, doc) {
            return;
        }
        let mut note = format!("レイヤ{}だけを表示しています", unseen::names(doc, keep));
        if to != current {
            let locked = locked_note(to, doc);
            note += &format!("。現在レイヤは{}にしました{locked}", name_of(to, doc));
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
        // 絞っている間に消されたレイヤへは戻せない。
        let exists = |id: LayerId| doc.layers().get(id).is_some();
        let back =
            exists(old.from) && (old.visible.contains(&old.from) || is_visible(old.from, doc));
        let current = if current == old.to && back {
            old.from
        } else {
            current
        };
        let shows = old.visible.iter().filter(|id| !is_visible(**id, doc));
        let shows = shows.map(|id| (*id, LayerSwitch::Visible(true)));
        let hides = old.shown.iter().filter(|id| **id != current);
        let hides = hides.map(|id| (*id, LayerSwitch::Visible(false)));
        let changes = shows.chain(hides).filter(|(id, _)| exists(*id));
        if self.switch(RESTORE, changes.collect(), None, current, doc) {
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
        } else if self.switch(SHOW_ALL, shows, None, doc.layers().current(), doc) {
            self.cmdline
                .info(format!("隠れていたレイヤ {count} 枚を表示しました"));
        }
    }

    /// まとめて切り替えて、絞る前の控えを `next`、現在レイヤを `to` にする。できたかを返す。
    fn switch(
        &mut self,
        name: &'static str,
        changes: Vec<(LayerId, LayerSwitch)>,
        next: Option<Isolation>,
        to: LayerId,
        doc: &mut Document,
    ) -> bool {
        let before = doc.revision();
        let from = doc.layers().current();
        // 適用した後の「絞りは終わったか」の判定に、前の控えを使わせない。
        let old = self.isolation.take();
        self.apply_external(Box::new(SwitchLayers::new(name, changes)), doc);
        let applied = doc.revision() != before;
        if !applied {
            self.isolation = old;
            return false;
        }
        self.isolation.clone_from(&next);
        self.put_current(to, doc);
        let to = doc.layers().current();
        let view = |isolation, current, opposite| {
            Some(View {
                isolation,
                current,
                opposite,
            })
        };
        self.isolations
            .push(view(old, from, to), view(next, to, from));
        true
    }

    /// 隠したものが手で全部表示されていたら、絞りを終える（直前の手を適用した後に呼ぶ）。
    ///
    /// 控えを残すと、後で別のレイヤを隠したときに、`LAYISO` が「絞る」でなく「戻す」になる。
    pub(super) fn end_isolation_if_shown(&mut self, doc: &Document) {
        if self.can_restore_layers(doc) {
            return;
        }
        let Some(isolation) = self.isolation.take() else {
            return;
        };
        let depth = doc.history().len().saturating_sub(1);
        // やり直せなくなった手の分は、もう使わない。
        self.ended.retain(|ended| ended.depth < depth);
        self.ended.push(Ended { depth, isolation });
    }

    /// 絞りを終わらせた手が取り消されていたら、また戻せるようにする。
    ///
    /// 履歴が上限に達すると長さが動かず、別の手の取り消しでも `depth` が合う。隠したものが見えたままなら、
    /// 終わったままにする。
    fn resume_isolation(&mut self, doc: &Document) {
        let depth = doc.history().len();
        if self.isolation.is_none() {
            if let Some(ended) = self.ended.pop_if(|ended| ended.depth == depth) {
                self.isolation = Some(ended.isolation);
                if !self.can_restore_layers(doc) {
                    self.isolation = None;
                }
            }
        }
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
            let locked = locked_note(id, doc);
            self.cmdline
                .info(format!("現在レイヤを{name}にしました{locked}"));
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
            let view = match cmd {
                Immediate::Undo => self.isolations.undo(),
                _ => self.isolations.redo(),
            };
            if let Some(view) = view {
                self.isolation = view.isolation;
                if doc.layers().current() == view.opposite && is_visible(view.current, doc) {
                    self.put_current(view.current, doc);
                }
            }
        }
        match cmd {
            Immediate::Undo => self.resume_isolation(doc),
            _ => self.end_isolation_if_shown(doc),
        }
        // 現在レイヤごと消えると、レイヤ 0 が代わりになる。それも隠れていることがある。
        let Some(shown) = shown.filter(|_| !is_visible(doc.layers().current(), doc)) else {
            return;
        };
        let next = {
            let layers = doc.layers();
            let usable = Some(layers.current_on_open(None)).filter(|id| is_visible(*id, doc));
            let first = || layers.iter().find(|(_, l)| l.visible).map(|(id, _)| id);
            usable.or_else(first)
        };
        if let Some(id) = next {
            self.put_current(id, doc);
            let why = match doc.layers().get(shown) {
                Some(_) => "現在レイヤが隠れたので",
                None => "現在レイヤが無くなり、レイヤ 0 も隠れているので",
            };
            self.cmdline
                .info(format!("{why}、{}に替えました", name_of(id, doc)));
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
        // グループの一員なら、ほかのレイヤの図形も一緒に選ばれる。
        let count = self.selection.len();
        self.cmdline
            .info(format!("レイヤ{name}の図形を選びました（選択 {count} 個）"));
    }
}
