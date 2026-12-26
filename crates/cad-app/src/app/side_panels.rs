//! 画面右の列に積むパネルの中身をつなぐ所（Issue #121）。並べ方は `side_column.rs`。

use cad_core::command::{MoveEntitiesToLayer, SetLayerProperties};

use super::*;
use crate::ribbon::layer_box::{LayerPress, Target};
use crate::side_column::{Act, Part};

impl CadApp {
    /// 右の列を描き、パネルから返ってきたコマンドを適用する。Ctrl+1 もここで扱う。
    pub(super) fn side_column_area(&mut self, ui: &mut egui::Ui) {
        self.handle_properties_shortcut(ui.ctx());
        match self.side.take_act() {
            Some((part, Act::Fold)) => self.set_folded(part, !self.side.is_folded(part)),
            Some((part, Act::Close)) => {
                self.side.set_folded(part, false);
                self.flip_panel(part);
            }
            None => {}
        }
        let open: Vec<Part> = Part::ALL
            .into_iter()
            .filter(|p| self.is_panel_open(*p))
            .collect();
        let mut side = std::mem::take(&mut self.side);
        side.show(ui, &open, |part, ui| match part {
            Part::Layers => self.layer_body(ui),
            Part::Components => self.component_body(ui),
            Part::Properties => self.properties_body(ui),
        });
        self.side = side;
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

    fn set_folded(&mut self, part: Part, folded: bool) {
        // たたむ前に、打ちかけのものを閉じたときと同じに片づける。
        match part {
            Part::Layers => self.layer_panel.put_away(),
            Part::Components => {}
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
        } else {
            self.flip_panel(part);
        }
    }

    fn layer_body(&mut self, ui: &mut egui::Ui) {
        let commands = self.layer_panel.show(
            ui,
            &self.doc,
            &self.session.selection,
            self.session.active_command().is_some(),
            self.session.is_gripping(),
            self.session.drop_note(&self.doc),
        );
        for cmd in commands {
            self.session.apply_external(cmd, &mut self.doc);
        }
        if let Some(layer) = self.layer_panel.take_chosen() {
            self.choose_current_layer(layer);
        }
        match self.layer_panel.take_notice() {
            Some(PanelNotice::Info(text)) => self.session.cmdline.info(text),
            Some(PanelNotice::Warning(text)) => self.session.cmdline.warn(text),
            Some(PanelNotice::Error(text)) => self.session.cmdline.error(text),
            None => {}
        }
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
            LayerPress::Show(id, visible) => Box::new(SetLayerProperties::new(id).visible(visible)),
            LayerPress::Lock(id, locked) => Box::new(SetLayerProperties::new(id).locked(locked)),
        };
        self.session.apply_external(command, &mut self.doc);
    }

    fn component_body(&mut self, ui: &mut egui::Ui) {
        let (commands, request) = self.component_panel.show(
            ui,
            &self.doc,
            &self.session.selection,
            self.session.editing(),
        );
        for cmd in commands {
            self.session.apply_external(cmd, &mut self.doc);
        }
        if let Some(PanelRequest::Insert(def)) = request {
            // 名前を打たせずに INSERT を始める。
            self.session.start_tool_directly(
                Box::new(crate::tools::component::InsertTool::for_definition(def)),
                &mut self.doc,
            );
        }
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
    }
}
