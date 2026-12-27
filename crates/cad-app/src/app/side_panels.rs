//! 画面右の列に積むパネルの中身をつなぐ所（Issue #121）。並べ方は `side_column.rs`。

use cad_core::command::{MoveEntitiesToLayer, SetLayerProperties};

use super::*;
use crate::layer_panel::RowAct;
use crate::ribbon::layer_box::{LayerPress, Target};
use crate::side_column::{Act, Part};

impl CadApp {
    /// 右の列を描き、パネルから返ってきたコマンドを適用する。Ctrl+1 もここで扱う。
    pub(super) fn side_column_area(&mut self, ui: &mut egui::Ui) {
        self.handle_properties_shortcut(ui.ctx());
        let open: Vec<Part> = Part::ALL
            .into_iter()
            .filter(|p| self.is_panel_open(*p))
            .collect();
        let mut side = std::mem::take(&mut self.side);
        // プロパティに打ちかけた値は、いちばん下のそのパネルを描くときに確定する。上のパネルを押して図面が
        // 先に変わると、値が捨てられるので、適用は全部描いた後にする。
        // コンポーネントに打ちかけた値は、その中でも先に入れる。後から押したロックが、1 回目の
        // 取り消しで戻る。図形ごとレイヤを消すと、後からでは入れる先が無い。
        let mut first = Vec::new();
        let mut later = Vec::new();
        let mut insert = None;
        let had = self.refusal_in_panels();
        side.show(ui, &open, |part, ui| match part {
            Part::Layers => {
                later.extend(self.layer_body(ui));
                self.layer_panel.hidden_height()
            }
            Part::Components => {
                let (commands, request) = self.component_body(ui);
                first.extend(commands);
                insert = request;
                0.0
            }
            Part::Properties => {
                self.properties_body(ui);
                0.0
            }
        });
        self.side = side;
        first.append(&mut later);
        let later = first;
        self.tell_refused_value();
        let act = self.side.take_act();
        let row_act = self.layer_panel.take_row_act();
        if !later.is_empty() || row_act.is_some() || insert.is_some() || act.is_some() {
            ui.ctx().request_repaint();
            // 値を確定できなかった理由は、図面が変わるかパネルが消えると、読む前に消える。
            let reason = self
                .refusal_in_panels()
                .filter(|now| had.as_ref() != Some(now));
            if let Some(reason) = reason {
                let text = format!("打った値は入りませんでした: {reason}");
                self.session.cmdline.error(text);
            }
        }
        for command in later {
            self.session.apply_external(command, &mut self.doc);
        }
        match row_act {
            Some(RowAct::Isolate(layer)) => {
                let keep = std::collections::BTreeSet::from([layer]);
                self.session.isolate_layers(&keep, &mut self.doc);
            }
            Some(RowAct::Restore) => self.session.restore_layers(&mut self.doc),
            Some(RowAct::SelectShapes(layer)) => self.session.select_layer(layer, &self.doc),
            None => {}
        }
        if let Some(PanelRequest::Insert(def)) = insert {
            // 名前を打たせずに INSERT を始める。
            self.session.start_tool_directly(
                Box::new(crate::tools::component::InsertTool::for_definition(def)),
                &mut self.doc,
            );
        }
        // たたむ・閉じるのも、打ちかけの値が確定した後。
        if let Some((part, act)) = act {
            match act {
                Act::Fold => self.set_folded(part, !self.side.is_folded(part)),
                Act::Close => {
                    self.side.set_folded(part, false);
                    self.flip_panel(part);
                }
            }
        }
    }

    fn is_panel_open(&self, part: Part) -> bool {
        match part {
            Part::Layers => self.layer_panel.is_open(),
            Part::Components => self.component_panel.is_open(),
            Part::Properties => self.properties_panel.is_open(),
        }
    }

    fn flip_panel(&mut self, part: Part) {
        match part {
            Part::Layers => self.layer_panel.toggle(),
            Part::Components => self.component_panel.toggle(),
            Part::Properties => self.properties_panel.toggle(),
        }
        self.side.forget_content(part);
    }

    /// 打った値を確定できなかった理由（欄の下に出ているもの）。
    ///
    /// コンポーネントのパネルの分は [`Self::tell_refused_value`]。
    fn refusal_in_panels(&self) -> Option<String> {
        self.properties_panel.reason().map(str::to_owned)
    }

    /// パラメータの値が入らなかった理由を、履歴に残す。
    pub(super) fn tell_refused_value(&mut self) {
        if let Some(reason) = self.component_panel.take_refused() {
            let text = format!("打った値は入りませんでした: {reason}");
            self.session.cmdline.error(text);
        }
    }

    pub(super) fn set_folded(&mut self, part: Part, folded: bool) {
        // たたむ前に、打ちかけのものを閉じたときと同じに片づける。
        match part {
            Part::Layers => self.layer_panel.put_away(),
            Part::Components => {
                self.finish_panel_content();
                self.component_panel.put_away();
            }
            Part::Properties => {
                self.finish_panel_content();
                self.properties_panel.put_away();
            }
        }
        self.side.set_folded(part, folded);
    }

    /// パネルを開け閉めする（コマンド・ボタン・キー）。たたんであれば、閉じずに中身を出す。
    pub(super) fn toggle_panel(&mut self, part: Part) {
        if self.is_panel_open(part) && self.side.is_folded(part) {
            self.set_folded(part, false);
        } else if self.is_panel_open(part) {
            // 打ちかけの値が消えないように、× と同じ道を通る。
            self.side.close_later(part);
        } else {
            self.flip_panel(part);
        }
    }

    /// レイヤパネルの中身。返すコマンドは、列を全部描いてから適用する。
    fn layer_body(&mut self, ui: &mut egui::Ui) -> Vec<Box<dyn cad_core::Command>> {
        self.layer_panel.isolated = self.session.can_restore_layers(&self.doc);
        let commands = self.layer_panel.show(
            ui,
            &self.doc,
            &self.session.selection,
            self.session.active_command().is_some(),
            self.session.is_gripping(),
            self.session.drop_note(&self.doc),
        );
        if let Some(layer) = self.layer_panel.take_chosen() {
            self.choose_current_layer(layer);
        }
        match self.layer_panel.take_notice() {
            Some(PanelNotice::Info(text)) => self.session.cmdline.info(text),
            Some(PanelNotice::Warning(text)) => self.session.cmdline.warn(text),
            Some(PanelNotice::Error(text)) => self.session.cmdline.error(text),
            None => {}
        }
        commands
    }

    /// 現在レイヤを切り替える（ADR-0082）。
    pub(super) fn choose_current_layer(&mut self, layer: cad_core::LayerId) {
        let before = self.doc.revision();
        self.session.set_current_layer(layer, &mut self.doc);
        // 打ちかけの値は、このあとプロパティパネルが確定する。
        self.properties_panel
            .follow_revision(before, self.doc.revision());
    }

    /// リボンのレイヤの欄に出すもの。
    ///
    /// コマンドの実行中は、選んでいる図形があっても現在レイヤにする。描きながらレイヤを替えられ、
    /// ツールが覚えている図形を横から動かさない。
    pub(super) fn layer_target(&mut self) -> Target {
        if self.session.active_command().is_some() {
            return Target::Current;
        }
        self.properties_panel
            .chosen_layer(&self.doc, &self.session.selection)
            .map_or(Target::Current, |(layer, count)| {
                Target::Chosen(layer, count)
            })
    }

    pub(super) fn layer_pressed(&mut self, press: LayerPress) {
        let command: Box<dyn cad_core::Command> = match press {
            LayerPress::MakeCurrent(id) => return self.choose_current_layer(id),
            LayerPress::MoveChosen(id) => Box::new(MoveEntitiesToLayer::new(
                self.session.selection.to_vec(),
                id,
            )),
            LayerPress::Act(act) => {
                self.session.layer_act(act, &mut self.doc);
                return self.drain_session_actions();
            }
            LayerPress::Show(id, visible) => Box::new(SetLayerProperties::new(id).visible(visible)),
            LayerPress::Lock(id, locked) => Box::new(SetLayerProperties::new(id).locked(locked)),
        };
        self.session.apply_external(command, &mut self.doc);
    }

    /// コンポーネントパネルの中身。返すコマンドと依頼は、列を全部描いてから効かせる。
    fn component_body(
        &mut self,
        ui: &mut egui::Ui,
    ) -> (Vec<Box<dyn cad_core::Command>>, Option<PanelRequest>) {
        self.component_panel.show(
            ui,
            &self.doc,
            &self.session.selection,
            self.session.editing(),
        )
    }

    fn properties_body(&mut self, ui: &mut egui::Ui) {
        let input = PanelInput {
            doc: &self.doc,
            selection: &self.session.selection,
            // 選択待ちを含め、コマンドを実行している間は表示だけにする。
            busy: self.session.active_command().is_some(),
            gripping: self.session.is_gripping(),
            drop_note: self.session.drop_note(&self.doc),
            component_edit: self.session.editing(),
            length_step: self.viewport.px_to_model_len(1.0),
        };
        let commands = self.properties_panel.show(ui, &input);
        // 選択から外れたときの案内は `Session::apply_external` が出す（レイヤパネルと共通）。
        for cmd in commands {
            self.session.apply_external(cmd, &mut self.doc);
        }
        if let Some(lost) = self.properties_panel.take_lost() {
            self.session.cmdline.warn(lost);
        }
        if let Some(kind) = self.properties_panel.take_narrow() {
            self.session.keep_only(kind, &self.doc);
        }
    }
}
