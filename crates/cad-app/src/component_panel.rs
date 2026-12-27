//! コンポーネントのパネル。
//!
//! # なぜ作ったか
//!
//! パラメータをコマンドラインから打つ形（`PARAM` / `BIND` / `PSET`）は、
//! **日本語入力を通すたびに手が止まって使い物にならなかった**。
//! 数値ひとつ変えるのに IME の確定を挟むのは、CAD の操作として重すぎる。
//!
//! そこで**打たずに操作できる**パネルを用意した。
//!
//! - 数値 … ドラッグで変える（範囲があればスライダ）
//! - 真偽 … チェックボックス
//! - 選択 … ドロップダウン
//! - 配置 … 一覧から選んでボタン
//!
//! **文字を打つのは名前を付けるときだけ**にする、というのが方針。
//!
//! # `Document` は変更しない
//!
//! パネルは [`Command`] を返すだけで、適用は呼び出し側が行う
//! （`docs/DECISIONS.md` の ADR-0012。レイヤパネルと同じ）。

use std::cell::Cell;

use cad_core::command::{MacroCommand, SetDefinitionParams, SetInstanceOverride};
use cad_core::component::{DefinitionId, Instance, ParamDecl};
use cad_core::expr::{ParamType, Value};
use cad_core::{Command, Document, EntityId, Geometry};

use crate::editing::EditSession;
use crate::properties_edit::read_value;
use crate::properties_panel::{is_drag_canceled, STALE_NOTE};
use crate::selection::Selection;

mod definitions;
use definitions::DefinitionList;

/// 数値をドラッグで変えるときの 1 px あたりの変化量。
///
/// 図面の寸法は 3〜4 桁が普通なので、1 px = 1 単位だと動かしすぎる。
const DRAG_SPEED: f64 = 0.5;

/// パネルからの依頼のうち、コマンドで表せないもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelRequest {
    /// この定義を配置したい（`INSERT` を名前入力なしで始める）。
    Insert(DefinitionId),
}

/// 新しく宣言するパラメータの下書き。
///
/// **名前だけは打つしかない**（新しい名前を決める作業なので）。
/// 型と既定値はウィジェットで選ぶ。
#[derive(Debug, Clone)]
struct ParamDraft {
    name: String,
    ty: DraftType,
    number: f64,
    /// 打ちかけの `number` を、`Esc` でやめたところか。
    is_given_up: bool,
    /// 引いている間だけ、`number` を引き始める前の値。
    pulled_from: Option<f64>,
    boolean: bool,
    /// 選択肢を `|` で区切ったもの。
    options: String,
}

impl Default for ParamDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            ty: DraftType::Number,
            number: 0.0,
            is_given_up: false,
            pulled_from: None,
            boolean: false,
            options: String::new(),
        }
    }
}

/// 下書きの型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DraftType {
    Number,
    Bool,
    Choice,
}

/// コンポーネントのパネル。
#[derive(Debug, Default)]
pub struct ComponentPanel {
    open: bool,
    /// 新しいパラメータの下書き。
    draft: ParamDraft,
    /// 打ちかけの値。欄にフォーカスがある間だけある。
    typing: Option<TypedValue>,
    /// 引いている値。
    pulling: Option<PulledValue>,
    /// 値の欄の上でボタンを押したままか（[`Self::take_held`]）。
    is_held: bool,
    /// パラメータの値の欄に打って、入らなかった理由。
    note: Option<ValueNote>,
    /// 並べ直した定義の一覧。
    definitions: Option<DefinitionList>,
    /// 履歴に残す分の、入らなかった理由（[`Self::take_refused`]）。
    refused: Option<String>,
}

/// 値の欄に打ちかけている値。**図面へは、打ち終えたときに 1 回だけ入れる**（`Enter`・欄を離れたとき・保存の前）。
/// 1 文字ごとに入れると、取り消しも 1 文字ずつになり、`100/0` では途中の 100 が残る。
#[derive(Debug)]
struct TypedValue {
    /// 打っている欄。
    field: egui::Id,
    /// 打ち始めたときに選んでいた配置。入れる先は、いまの選択ではなくこれ。
    targets: Vec<EntityId>,
    param: String,
    /// 読めた値か、読めない理由。まだ何も打っていなければ `None`。
    read: Option<Result<f64, String>>,
    /// 最後に読めた値。欄にはこれを渡し続ける。違う値を渡すと、`DragValue` が打ちかけの文字を捨てる。
    shown: f64,
}

/// 欄かつまみを引いて動かしている値。**図面へは、離したときに 1 回だけ入れる**（プロパティパネルと同じ。ADR-0041）。
/// 引いている間は [`ComponentPanel::pulled`] の形を、図面のものの代わりに描く。
#[derive(Debug)]
struct PulledValue {
    targets: Vec<EntityId>,
    param: String,
    /// まだ動かしていなければ `None`。
    value: Option<f64>,
    /// 引き始めたときの図面の版。打ちかけの値を入れてから引き始めたら、入った後の版になるまで `None`。
    revision: Option<u64>,
}

/// 値の欄に打った文字が入らなかった理由。
#[derive(Debug)]
struct ValueNote {
    targets: Vec<EntityId>,
    param: String,
    text: String,
    /// 欄を離れたときの図面の版。
    revision: u64,
}

impl ComponentPanel {
    /// 初期状態（閉じている）。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 開いているか。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 開閉を切り替える。引いている値は捨てる（閉じている間は [`Self::show`] が呼ばれない）。
    pub fn toggle(&mut self) {
        self.put_away();
        self.open = !self.open;
    }

    /// パネルを描画し、実行すべきコマンドと依頼を返す。
    #[must_use]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        selection: &Selection,
        editing: Option<&EditSession>,
    ) -> (Vec<Box<dyn Command>>, Option<PanelRequest>) {
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        let mut request = None;
        let targets = selected_instances(doc, selection);
        // 閉じたか、選び直した。打ちかけの値は、打ち始めた配置に入れる。
        let stays = |t: &TypedValue| self.open && t.targets == targets;
        if self.typing.as_ref().is_some_and(|t| !stays(t)) {
            commands.extend(self.finish_value(doc));
        }
        // 引いている間に、閉じたか、選択が変わったか、図形が消えた。
        self.pulling.take_if(|p| !self.open || p.targets != targets);
        if let Some(pulling) = &mut self.pulling {
            pulling.revision.get_or_insert(doc.revision());
        }
        if !self.open {
            return (commands, request);
        }

        self.show_definitions(ui, doc, editing, &mut request);
        ui.separator();
        self.show_parameters(ui, doc, &targets, &mut commands);
        // 引いている間に、欄が無くなった。
        if !ui.input(|i| i.pointer.primary_down()) {
            self.pulling = None;
            self.draft.pulled_from = None;
        }
        let is_left = |t: &TypedValue| !ui.memory(|m| m.has_focus(t.field));
        if self.typing.as_ref().is_some_and(is_left) {
            commands.extend(self.finish_value(doc));
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                // 目は欄にあり、欄の下の理由が読める。
                self.refused = None;
            }
            // 理由の行は、次に描くときに出る。
            ui.ctx().request_repaint();
        }

        // 宣言は「いま対象になっている定義」に対して行う。
        // パネル専用の選択状態を増やさずに済む。
        if let Some(def) = target_definition(doc, selection, editing) {
            ui.separator();
            self.show_declarations(ui, doc, def, &mut commands);
        }

        (commands, request)
    }

    /// 図面が丸ごと入れ替わった（NEW / OPEN）。前の図面の図形を指すものを捨てる。開閉と、新しいパラメータの
    /// 下書きは残す。
    pub fn document_replaced(&mut self) {
        let Self {
            open: _,
            draft: _,
            typing,
            pulling,
            is_held,
            note,
            definitions,
            refused,
        } = self;
        *typing = None;
        *pulling = None;
        *is_held = false;
        *note = None;
        *definitions = None;
        *refused = None;
    }

    /// 定義の一覧。
    fn show_definitions(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        editing: Option<&EditSession>,
        request: &mut Option<PanelRequest>,
    ) {
        ui.label("定義");
        if doc.definitions().is_empty() {
            ui.weak("（まだありません。選択して COMPONENT で作れます）");
            return;
        }
        DefinitionList::of(&mut self.definitions, doc).show(ui, doc, editing, request);
    }

    /// 選択中のインスタンスのパラメータ。
    fn show_parameters(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        targets: &[EntityId],
        commands: &mut Vec<Box<dyn Command>>,
    ) {
        ui.label("パラメータ");

        // 別のものを選んだ、値が変わった（Undo など）なら、前の理由は古い。
        let revision = doc.revision();
        self.note
            .take_if(|n| n.targets != targets || n.revision != revision);
        if targets.is_empty() {
            ui.weak("（図面に置いたものを選ぶと、ここに出ます）");
            return;
        }
        // **同じ定義のインスタンスなら、まとめて変えられる。**
        // 値は先頭のものを見せ、変更は全部へ流す。
        let definitions: Vec<_> = targets
            .iter()
            .filter_map(|id| match &doc.entities().get(*id)?.geom {
                Geometry::Instance(i) => Some(i.definition),
                _ => None,
            })
            .collect();
        if definitions.windows(2).any(|w| w[0] != w[1]) {
            ui.weak("（別々のコンポーネントが混ざっています）");
            return;
        }
        if targets.len() > 1 {
            ui.weak(format!("（{} 個をまとめて変更します）", targets.len()));
        }

        let id = targets[0];
        let Some(entity) = doc.entities().get(id) else {
            return;
        };
        let Geometry::Instance(inst) = &entity.geom else {
            return;
        };
        let Some(def) = doc.definitions().get(inst.definition) else {
            return;
        };
        if def.params.is_empty() {
            ui.weak(format!("（「{}」にパラメータはありません）", def.name));
            return;
        }

        let env = def.param_env(&inst.overrides);
        for decl in &def.params {
            let overridden = inst.overrides.contains_key(&decl.name);
            let current = env.get(&decl.name).cloned();
            // 欄の ID を、並び順ではなく（配置, パラメータ）で決める。理由の行が出入りしても、打っている欄が
            // フォーカスを失わず、選び直した配置の欄が前の打ちかけを引き継がない（`properties_panel` と同じ）。
            let row = egui::Id::new(("component_param", targets, &decl.name));
            ui.scope_builder(egui::UiBuilder::new().id(row), |ui| {
                self.show_param_row(ui, doc, targets, decl, current, overridden, commands);
            });
            let note = self.note.as_ref();
            if let Some(note) = note.filter(|n| n.param == decl.name) {
                ui.colored_label(ui.visuals().error_fg_color, &note.text);
            }
        }
    }

    /// パラメータ 1 行。
    #[allow(clippy::too_many_arguments)]
    fn show_param_row(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        targets: &[EntityId],
        decl: &ParamDecl,
        current: Option<Value>,
        overridden: bool,
        commands: &mut Vec<Box<dyn Command>>,
    ) {
        // 狭いパネル（3 枚を開いたとき）でも中身が切れないよう、収まらなければ折り返す。
        ui.horizontal_wrapped(|ui| {
            // 上書き中は名前を強調する。何を変えたかが一目で分かる。
            if overridden {
                ui.strong(&decl.name);
            } else {
                ui.label(&decl.name);
            }

            let Some(value) = current else {
                ui.weak("（値を決められません）");
                return;
            };

            if let Some(new_value) = self.value_widget(ui, doc, targets, decl, &value, commands) {
                // 選択中のすべてへ流す。
                commands.extend(set_values(targets, &decl.name, Some(&new_value)));
            }

            // 上書きしているときだけ戻せる。
            if overridden
                && ui
                    .button("戻す")
                    .on_hover_text("定義の既定値へ戻す")
                    .clicked()
            {
                // 同じ欄に打ちかけていた値は捨てる。後から入ると、戻した値がまた変わる。
                self.typing.take_if(|t| t.param == decl.name);
                commands.extend(set_values(targets, &decl.name, None));
            }
        });
    }

    /// パラメータの宣言と、いま効いている束縛。
    ///
    /// **宣言はコマンドラインを通さずここで完結させる**（Issue #15）。
    fn show_declarations(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        def: DefinitionId,
        commands: &mut Vec<Box<dyn Command>>,
    ) {
        let Some(definition) = doc.definitions().get(def) else {
            return;
        };
        ui.label(format!("「{}」の宣言", definition.name));

        // ---- いまの宣言 ----
        for decl in &definition.params {
            ui.horizontal_wrapped(|ui| {
                ui.label(&decl.name);
                ui.weak(decl.ty.name());
                // 既定値は式なので、読める形にして見せる。
                ui.weak(format!("= {}", decl.default));
                if let Some((lo, hi)) = decl.range {
                    ui.weak(format!("[{lo} 〜 {hi}]"));
                }
                if ui
                    .button("削除")
                    .on_hover_text("この宣言を消す（束縛で使っていると断られます）")
                    .clicked()
                {
                    let rest: Vec<ParamDecl> = definition
                        .params
                        .iter()
                        .filter(|p| p.name != decl.name)
                        .cloned()
                        .collect();
                    commands.push(Box::new(SetDefinitionParams::new("PARAM", def, rest)));
                }
            });
        }
        if definition.params.is_empty() {
            ui.weak("（まだありません）");
        }

        // ---- 束縛の一覧（読み取り専用）----
        //
        // 「どの座標が何で動いているか」が見えないと、式を直しようがない。
        if !definition.bindings.is_empty() {
            ui.add_space(4.0);
            ui.weak("束縛");
            for b in &definition.bindings {
                let kind = definition
                    .entities
                    .get(b.entity)
                    .map_or("?", |e| e.geom.type_name());
                ui.weak(format!(
                    "\u{3000}{}[{}] の {} ← {}",
                    kind,
                    b.entity,
                    b.slot.label(),
                    b.expr
                ));
            }
        }

        // ---- 新しく宣言する ----
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("追加");
            ui.add(
                egui::TextEdit::singleline(&mut self.draft.name)
                    .hint_text("パラメータ名")
                    .desired_width(100.0),
            );
            egui::ComboBox::from_id_salt("param_draft_type")
                // 狭いパネルで ▼ が切れないよう、短い選択肢に見合う幅にする。
                .width(70.0)
                .selected_text(match self.draft.ty {
                    DraftType::Number => "数値",
                    DraftType::Bool => "真偽",
                    DraftType::Choice => "選択",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.draft.ty, DraftType::Number, "数値");
                    ui.selectable_value(&mut self.draft.ty, DraftType::Bool, "真偽");
                    ui.selectable_value(&mut self.draft.ty, DraftType::Choice, "選択");
                });

            match self.draft.ty {
                DraftType::Number => {
                    let before = self.draft.number;
                    let mut v = before;
                    let response = ui.add(
                        egui::DragValue::new(&mut v)
                            .speed(DRAG_SPEED)
                            .custom_parser(typed_value)
                            .update_while_editing(false),
                    );
                    self.is_held |= response.is_pointer_button_down_on();
                    if response.drag_started() {
                        self.draft.pulled_from = Some(before);
                    }
                    // `Esc` でやめたら、打つ前の値のまま。`lost_focus` は次のフレームも真で、そのとき `DragValue` は
                    // 打ちかけの文字をもう一度読む。
                    let is_leaving = response.lost_focus();
                    let is_escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    self.draft.is_given_up = is_leaving && (is_escape || self.draft.is_given_up);
                    if !self.draft.is_given_up {
                        self.draft.number = v;
                    }
                    // ほかの値の欄と同じに、引いている途中の `Esc` で引く前に戻す。
                    if !response.dragged() {
                        let from = self.draft.pulled_from.take();
                        if response.drag_stopped() && is_drag_canceled(ui) {
                            self.draft.number = from.unwrap_or(before);
                        }
                    }
                }
                DraftType::Bool => {
                    ui.checkbox(&mut self.draft.boolean, "");
                }
                DraftType::Choice => {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.draft.options)
                            .hint_text("引違い|開き")
                            .desired_width(120.0),
                    );
                }
            }

            let ready = !self.draft.name.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("宣言")).clicked() {
                if let Some(decl) = self.draft.build() {
                    let mut params = definition.params.clone();
                    match params.iter().position(|p| p.name == decl.name) {
                        Some(i) => params[i] = decl,
                        None => params.push(decl),
                    }
                    commands.push(Box::new(SetDefinitionParams::new("PARAM", def, params)));
                    self.draft = ParamDraft::default();
                }
            }
        });
    }

    /// 型に応じた入力欄。値が決まったら新しい値を返す。
    ///
    /// **文字を打たせない。** 数値はドラッグ、真偽はチェック、選択は一覧。
    #[allow(clippy::too_many_arguments)]
    fn value_widget(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        targets: &[EntityId],
        decl: &ParamDecl,
        value: &Value,
        commands: &mut Vec<Box<dyn Command>>,
    ) -> Option<Value> {
        match (&decl.ty, value) {
            (ParamType::Number, Value::Number(n)) => {
                let typing = self.typing.as_ref().filter(|t| t.param == decl.name);
                let pulling = self.pulling.as_ref().filter(|p| p.param == decl.name);
                let fresh = pulling.filter(|p| p.revision.is_none_or(|r| r == doc.revision()));
                let pulled = fresh.and_then(|p| p.value).unwrap_or(*n);
                let shown = typing.map_or(pulled, |t| t.shown);
                let mut v = shown;
                // このフレームで打った文字を読んだ結果。
                let read = Cell::new(None);
                let typed_value = |text: &str| {
                    let value = read_typed(text);
                    read.set(Some(value.clone()));
                    value.ok()
                };
                let response = match decl.range {
                    // 範囲があるならスライダ。端が見えるので操作しやすい。
                    Some((lo, hi)) => ui.add(
                        egui::Slider::new(&mut v, lo..=hi)
                            .clamping(egui::SliderClamping::Always)
                            .custom_parser(typed_value),
                    ),
                    None => ui.add(
                        egui::DragValue::new(&mut v)
                            .speed(DRAG_SPEED)
                            .custom_parser(typed_value),
                    ),
                };
                let is_mine = |t: &TypedValue| t.field == response.id;
                let read = read.take();
                // 欄かつまみを引いている。引いてもフォーカスは動かないので、打ちかけの値があれば先に決める。
                let is_pulled = response.dragged() && read.is_none() && v != shown;
                let is_typed = self.typing.is_some();
                if let Some(field) = self.typed_field().filter(|_| is_pulled) {
                    if self.typing.as_ref().is_some_and(is_mine) {
                        // 同じ値を引いて決め直した。
                        self.typing = None;
                    } else {
                        commands.extend(self.finish_value(doc));
                    }
                    ui.memory_mut(|m| m.surrender_focus(field));
                }
                // `Response::has_focus` は、ウィンドウを切り替えただけで偽になる。
                let has_focus = ui.memory(|m| m.has_focus(response.id));
                if has_focus && !self.typing.as_ref().is_some_and(is_mine) {
                    // 別の欄を打っている途中で、この欄を押した。
                    commands.extend(self.finish_value(doc));
                    // ほかの欄の理由は、まだ読んでいないので残す。
                    self.note.take_if(|n| n.param == decl.name);
                    self.typing = Some(TypedValue {
                        field: response.id,
                        targets: targets.to_vec(),
                        param: decl.name.clone(),
                        read: None,
                        shown,
                    });
                }
                self.is_held |= response.is_pointer_button_down_on();
                self.follow_typing(ui, &response, read, (shown, v));
                if self.typing.is_some() {
                    return None;
                }
                if response.dragged() || response.drag_stopped() {
                    let moved = (v != shown).then_some(v);
                    let revision = (!is_typed).then(|| doc.revision());
                    let command =
                        self.follow_pull(ui, doc, &response, (targets, decl), moved, revision);
                    commands.extend(command);
                    return None;
                }
                // `lost_focus` のフレームでは、`DragValue` が打ちかけの文字をもう一度読む（`Esc` の後も）ので、
                // 値を取らない。
                let is_moved = !response.lost_focus();
                (is_moved && response.changed() && v != *n).then_some(Value::Number(v))
            }
            (ParamType::Bool, Value::Bool(b)) => {
                let mut v = *b;
                ui.checkbox(&mut v, "").changed().then_some(Value::Bool(v))
            }
            (ParamType::Choice(options), Value::Choice(c)) => {
                let mut picked = c.clone();
                let mut changed = false;
                egui::ComboBox::from_id_salt(("param", &decl.name))
                    .selected_text(c.as_str())
                    .show_ui(ui, |ui| {
                        for o in options {
                            if ui.selectable_label(picked == *o, o.as_str()).clicked() {
                                picked = o.clone();
                                changed = true;
                            }
                        }
                    });
                changed.then_some(Value::Choice(picked))
            }
            // 型と値がずれている。コマンド層が防いでいるので通常は起きない。
            _ => {
                ui.weak(format!("（{} として扱えません）", value.type_name()));
                None
            }
        }
    }
}

impl ComponentPanel {
    /// 引いている間を追い、離したら値を入れるコマンドを返す。`Esc` でやめたら、値はそのまま。
    ///
    /// `moved` … このフレームで動いた後の値。`revision` … 引き始めたときの図面の版（[`PulledValue`]）。
    fn follow_pull(
        &mut self,
        ui: &egui::Ui,
        doc: &Document,
        response: &egui::Response,
        (targets, decl): (&[EntityId], &ParamDecl),
        moved: Option<f64>,
        revision: Option<u64>,
    ) -> Option<Box<dyn Command>> {
        let is_known = self.pulling.as_ref().is_some_and(|p| p.param == decl.name);
        if !is_known && response.dragged() {
            self.note.take_if(|n| n.param == decl.name);
            self.pulling = Some(PulledValue {
                targets: targets.to_vec(),
                param: decl.name.clone(),
                value: None,
                revision,
            });
        }
        let pulling = self.pulling.as_mut().filter(|p| p.param == decl.name)?;
        pulling.value = moved.or(pulling.value);
        if response.dragged() {
            return None;
        }
        let pulled = self.pulling.take()?;
        let value = pulled.value?;
        if is_drag_canceled(ui) {
            return None;
        }
        let now = doc.revision();
        if pulled.revision.is_some_and(|r| r != now) {
            self.note = Some(ValueNote {
                targets: pulled.targets,
                param: pulled.param,
                text: STALE_NOTE.to_owned(),
                revision: now,
            });
            return None;
        }
        enter_value(doc, &pulled.targets, &pulled.param, value)
    }

    /// 前のフレームで、値を引いている途中だったか。欄を押しただけで、まだ動かしていないときも。
    ///
    /// 毎フレーム 1 回呼ぶ。読むと下ろすので、閉じる・たたむ・図面の入れ替えで欄を描かなくなれば、偽になる。
    pub fn take_held(&mut self) -> bool {
        std::mem::take(&mut self.is_held)
    }

    /// 引いて変えた、まだ入れていない値があるか。スライダーは、押しただけで引き始めになるので、値で見る。
    #[must_use]
    pub fn has_pulled(&self) -> bool {
        let draft = &self.draft;
        self.pulling.as_ref().is_some_and(|p| p.value.is_some())
            || draft.pulled_from.is_some_and(|from| from != draft.number)
    }

    /// 引いている値を捨てる（途中の「元に戻す」、たたむ・閉じる）。離しても入らない。
    pub fn drop_pull(&mut self) {
        self.pulling = None;
        if let Some(from) = self.draft.pulled_from.take() {
            self.draft.number = from;
        }
    }

    /// 引いている間の形。図面の配置の代わりに描く（図面はまだ変えていない）。
    #[must_use]
    pub fn pulled(&self, doc: &Document) -> Vec<(EntityId, Instance)> {
        let is_fresh = |p: &&PulledValue| p.revision.is_none_or(|r| r == doc.revision());
        let Some(pulling) = self.pulling.as_ref().filter(is_fresh) else {
            return Vec::new();
        };
        let Some(value) = pulling.value else {
            return Vec::new();
        };
        let posed = |id: &EntityId| {
            let Geometry::Instance(inst) = &doc.entities().get(*id)?.geom else {
                return None;
            };
            let mut inst = inst.clone();
            let name = pulling.param.clone();
            inst.overrides.insert(name, Value::Number(value));
            Some((*id, inst))
        };
        pulling.targets.iter().filter_map(posed).collect()
    }

    /// 打っている間と取り消しを追う。確定は、欄を離れたときに [`Self::finish_value`] がする。
    ///
    /// `read` … このフレームで打った文字を読んだ結果。`(shown, v)` … 欄の、このフレームの前と後の値。
    fn follow_typing(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        read: Option<Result<f64, String>>,
        (shown, v): (f64, f64),
    ) {
        let Some(typing) = self.typing.as_mut().filter(|t| t.field == response.id) else {
            return;
        };
        let has_focus = ui.memory(|m| m.has_focus(response.id));
        if !has_focus && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.typing = None;
        } else if let Some(read) = read {
            // 範囲に収めた後の値を取る。
            typing.read = Some(read.map(|_| v));
        } else if v != shown {
            // 矢印キー。
            typing.read = Some(Ok(v));
        }
        if let Some(typing) = &mut self.typing {
            typing.shown = v;
        }
    }

    /// 打ちかけの値を確定する。変わらなければ `None`、読めなければ値はそのままで理由を残す。
    #[must_use]
    pub fn finish_value(&mut self, doc: &Document) -> Option<Box<dyn Command>> {
        let typing = self.typing.take()?;
        match typing.read? {
            Ok(v) => enter_value(doc, &typing.targets, &typing.param, v),
            Err(text) => {
                self.refused = Some(text.clone());
                self.note = Some(ValueNote {
                    targets: typing.targets,
                    param: typing.param,
                    text,
                    revision: doc.revision(),
                });
                None
            }
        }
    }

    /// 打ちかけの値がある欄。
    #[must_use]
    pub fn typed_field(&self) -> Option<egui::Id> {
        self.typing.as_ref().map(|t| t.field)
    }

    /// 打った値が入らなかった理由を、1 回だけ返す。履歴に残す（欄の下の理由は、値が変わると消える）。
    pub fn take_refused(&mut self) -> Option<String> {
        self.refused.take()
    }

    /// たたむ。引いている値を捨てる。
    pub fn put_away(&mut self) {
        self.drop_pull();
    }
}

/// 数値の欄に打たれた数値か式の値（ADR-0073）。束縛にはせず、計算した値だけを入れる。
fn typed_value(text: &str) -> Option<f64> {
    read_typed(text).ok()
}

/// [`typed_value`] と同じ。読めなければ理由。桁を空白で区切った `1 000` は、空白を除いて読む。
fn read_typed(text: &str) -> Result<f64, String> {
    let read = read_value(text).or_else(|why| {
        let joined: String = text.split_whitespace().collect();
        read_value(&joined).map_err(|_| why)
    });
    read.map(|(v, _)| v)
}

impl ParamDraft {
    /// 下書きから宣言を作る。名前が空、または選択肢が足りなければ `None`。
    fn build(&self) -> Option<ParamDecl> {
        let name = self.draft_name()?;
        match self.ty {
            DraftType::Number => Some(ParamDecl::number(name, self.number)),
            DraftType::Bool => Some(ParamDecl::boolean(name, self.boolean)),
            DraftType::Choice => {
                let options: Vec<String> = self
                    .options
                    .split('|')
                    .map(|o| o.trim().to_owned())
                    .filter(|o| !o.is_empty())
                    .collect();
                // 候補が 1 つしかない選択肢は意味が無い。
                (options.len() >= 2).then(|| ParamDecl::choice(name, options))?
            }
        }
    }

    fn draft_name(&self) -> Option<String> {
        let name = self.name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }
}

/// パラメータを宣言する対象の定義。
///
/// **パネル専用の選択状態を増やさない。** 次の順で決める。
///
/// 1. インプレース編集中ならその定義
/// 2. インスタンスを選んでいればその定義（全部同じ定義のときだけ）
/// 3. どちらでもなければ無し
fn target_definition(
    doc: &Document,
    selection: &Selection,
    editing: Option<&EditSession>,
) -> Option<DefinitionId> {
    if let Some(session) = editing {
        return Some(session.definition());
    }
    let mut found: Option<DefinitionId> = None;
    for id in selected_instances(doc, selection) {
        let def = match &doc.entities().get(id)?.geom {
            Geometry::Instance(i) => i.definition,
            _ => continue,
        };
        match found {
            // 別々の定義が混ざっていたら決められない。
            Some(seen) if seen != def => return None,
            _ => found = Some(def),
        }
    }
    found
}

/// `targets` のうち、`param` が `value` でないものだけを `value` にするコマンド。どれも同じなら `None`。
fn enter_value(
    doc: &Document,
    targets: &[EntityId],
    param: &str,
    value: f64,
) -> Option<Box<dyn Command>> {
    let value = Value::Number(value);
    let differs =
        |id: &EntityId| current_value(doc, *id, param).is_some_and(|current| current != value);
    let targets: Vec<EntityId> = targets.iter().copied().filter(differs).collect();
    set_values(&targets, param, Some(&value))
}

/// `targets` の `param` を `value` にする（`None` なら既定値へ戻す）コマンド。いくつ選んでいても、取り消しは 1 回。
fn set_values(
    targets: &[EntityId],
    param: &str,
    value: Option<&Value>,
) -> Option<Box<dyn Command>> {
    let one = |id: &EntityId| -> Box<dyn Command> {
        Box::new(match value {
            Some(v) => SetInstanceOverride::set("PSET", *id, param, v.clone()),
            None => SetInstanceOverride::reset("PSET", *id, param),
        })
    };
    let mut commands: Vec<_> = targets.iter().map(one).collect();
    if commands.len() < 2 {
        return commands.pop();
    }
    Some(Box::new(MacroCommand::new("PSET", commands)))
}

/// 配置 `id` の `param` の、いまの値。
fn current_value(doc: &Document, id: EntityId, param: &str) -> Option<Value> {
    let Geometry::Instance(inst) = &doc.entities().get(id)?.geom else {
        return None;
    };
    let def = doc.definitions().get(inst.definition)?;
    def.param_env(&inst.overrides).get(param).cloned()
}

/// 選択されているインスタンスの ID。
fn selected_instances(doc: &Document, selection: &Selection) -> Vec<EntityId> {
    selection
        .iter()
        .filter(|id| {
            doc.entities()
                .get(*id)
                .is_some_and(|e| matches!(e.geom, Geometry::Instance(_)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{DefineComponent, InsertInstance, SetBinding, SetDefinitionParams};
    use cad_core::component::{Binding, ParamDecl, Placement, Slot};
    use cad_core::expr::parse;
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, LayerId};

    /// パラメータ 3 種を持つ定義と、その配置 1 つ。
    fn doc_with_params() -> (Document, EntityId) {
        let mut doc = Document::new();
        doc.apply(Box::new(DefineComponent::new(
            "COMPONENT",
            "窓",
            Point2::ORIGIN,
            vec![Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0))),
                LayerId::ZERO,
            )],
        )))
        .expect("定義");
        let def = doc.definitions().by_name("窓").expect("あるはず");

        let params = vec![
            ParamDecl::number("幅", 900.0).with_range(300.0, 3000.0),
            ParamDecl::boolean("両開き", false),
            ParamDecl::choice("種別", vec!["引違い".to_owned(), "開き".to_owned()])
                .expect("候補あり"),
        ];
        doc.apply(Box::new(SetDefinitionParams::new("PARAM", def, params)))
            .expect("宣言");
        doc.apply(Box::new(SetBinding::new(
            "BIND",
            def,
            Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
        )))
        .expect("束縛");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::ORIGIN),
            LayerId::ZERO,
        )))
        .expect("配置");

        let id = doc.entities().ids().next().expect("あるはず");
        (doc, id)
    }

    /// パネルを 1 フレーム描画し、返ってきたコマンドと依頼を得る。
    fn run_panel(
        panel: &mut ComponentPanel,
        doc: &Document,
        selection: &Selection,
    ) -> (Vec<Box<dyn Command>>, Option<PanelRequest>) {
        // egui 0.36 のパネルは `&Context` ではなく `&mut Ui` を取るので、
        // テストでは `Ui` を直接作る（`docs/PROGRESS.md` の既知の落とし穴）。
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("component_panel_test"),
            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 800.0),
            )),
        );
        let out = panel.show(&mut ui, doc, selection, None);
        let mut finished = ctx.end_pass();
        // `TexturesDelta` は未適用のまま drop すると panic する。
        finished.textures_delta.clear();
        out
    }

    #[test]
    fn a_closed_panel_does_nothing() {
        let (doc, _) = doc_with_params();
        let mut panel = ComponentPanel::new();
        assert!(!panel.is_open());

        let (commands, request) = run_panel(&mut panel, &doc, &Selection::new());
        assert!(commands.is_empty());
        assert!(request.is_none());
    }

    #[test]
    fn toggle_opens_and_closes() {
        let mut panel = ComponentPanel::new();
        panel.toggle();
        assert!(panel.is_open());
        panel.toggle();
        assert!(!panel.is_open());
    }

    /// **開いていれば描画できること（panic しないこと）。**
    ///
    /// 選択の有無・型の違うパラメータをすべて通す。
    #[test]
    fn the_panel_renders_in_every_state() {
        let (doc, inst) = doc_with_params();
        let mut panel = ComponentPanel::new();
        panel.toggle();

        // 選択なし。
        let (c, r) = run_panel(&mut panel, &doc, &Selection::new());
        assert!(c.is_empty() && r.is_none());

        // インスタンスを 1 つ選択（パラメータ 3 種が並ぶ）。
        let mut one = Selection::new();
        one.insert(inst);
        let (c, r) = run_panel(&mut panel, &doc, &one);
        assert!(c.is_empty(), "触っていなければコマンドは出ない");
        assert!(r.is_none());
    }

    /// 定義が無い図面でも描画できること。
    #[test]
    fn an_empty_document_renders() {
        let doc = Document::new();
        let mut panel = ComponentPanel::new();
        panel.toggle();
        let (c, r) = run_panel(&mut panel, &doc, &Selection::new());
        assert!(c.is_empty() && r.is_none());
    }

    /// インスタンス以外を選んでいてもパラメータ欄が壊れないこと。
    #[test]
    fn selecting_a_plain_entity_shows_nothing_to_edit() {
        let (mut doc, _) = doc_with_params();
        doc.apply(Box::new(cad_core::command::AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 1.0))),
                LayerId::ZERO,
            ),
        )))
        .expect("追加");
        let plain = doc.entities().ids().last().expect("あるはず");

        let mut sel = Selection::new();
        sel.insert(plain);
        let mut panel = ComponentPanel::new();
        panel.toggle();
        let (c, _) = run_panel(&mut panel, &doc, &sel);
        assert!(c.is_empty());
    }

    /// **選択されているインスタンスだけを拾うこと。**
    #[test]
    fn only_instances_are_treated_as_targets() {
        let (mut doc, inst) = doc_with_params();
        doc.apply(Box::new(cad_core::command::AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 1.0))),
                LayerId::ZERO,
            ),
        )))
        .expect("追加");
        let plain = doc.entities().ids().last().expect("あるはず");

        let mut sel = Selection::new();
        sel.insert(inst);
        sel.insert(plain);
        assert_eq!(
            selected_instances(&doc, &sel),
            vec![inst],
            "線分は対象にしない"
        );
    }

    /// **同じ定義なら複数選択でもまとめて編集できること。**
    #[test]
    fn multiple_instances_of_the_same_definition_are_editable() {
        let (mut doc, first) = doc_with_params();
        let def = doc.definitions().by_name("窓").expect("あるはず");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::new(50.0, 0.0)),
            LayerId::ZERO,
        )))
        .expect("2 つ目");
        let second = doc.entities().ids().last().expect("あるはず");

        let mut sel = Selection::new();
        sel.insert(first);
        sel.insert(second);
        assert_eq!(selected_instances(&doc, &sel).len(), 2);

        let mut panel = ComponentPanel::new();
        panel.toggle();
        // 触っていなければコマンドは出ないが、描画は通ること。
        let (c, _) = run_panel(&mut panel, &doc, &sel);
        assert!(c.is_empty());
    }

    /// **別々の定義が混ざっていたら編集させないこと。**
    ///
    /// どちらのパラメータを出すか決められない。
    #[test]
    fn instances_of_different_definitions_are_not_editable() {
        let (mut doc, first) = doc_with_params();
        doc.apply(Box::new(DefineComponent::new(
            "COMPONENT",
            "扉",
            Point2::ORIGIN,
            vec![Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(2.0, 0.0))),
                LayerId::ZERO,
            )],
        )))
        .expect("2 つ目の定義");
        let other = doc.definitions().by_name("扉").expect("あるはず");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            other,
            Placement::at(Point2::new(90.0, 0.0)),
            LayerId::ZERO,
        )))
        .expect("配置");
        let second = doc.entities().ids().last().expect("あるはず");

        let mut sel = Selection::new();
        sel.insert(first);
        sel.insert(second);
        assert!(
            target_definition(&doc, &sel, None).is_none(),
            "定義が混ざっていたら決められない"
        );
    }

    /// **宣言の対象は「編集中 → 選択中」の順で決まること。**
    #[test]
    fn the_target_definition_comes_from_the_selection() {
        let (doc, inst) = doc_with_params();
        let def = doc.definitions().by_name("窓").expect("あるはず");

        assert!(target_definition(&doc, &Selection::new(), None).is_none());
        let mut sel = Selection::new();
        sel.insert(inst);
        assert_eq!(target_definition(&doc, &sel, None), Some(def));
    }

    /// 下書きから宣言が作れること。
    #[test]
    fn a_draft_builds_a_declaration() {
        let mut draft = ParamDraft {
            name: "幅".to_owned(),
            ty: DraftType::Number,
            number: 900.0,
            ..ParamDraft::default()
        };
        let decl = draft.build().expect("作れる");
        assert_eq!(decl.name, "幅");
        assert_eq!(decl.ty, cad_core::expr::ParamType::Number);

        draft.ty = DraftType::Bool;
        assert_eq!(
            draft.build().expect("作れる").ty,
            cad_core::expr::ParamType::Bool
        );

        draft.ty = DraftType::Choice;
        draft.options = "引違い|開き".to_owned();
        let decl = draft.build().expect("作れる");
        assert_eq!(
            decl.ty,
            cad_core::expr::ParamType::Choice(vec!["引違い".to_owned(), "開き".to_owned()])
        );
    }

    /// **名前が空、または選択肢が 1 つ以下なら作らないこと。**
    #[test]
    fn an_incomplete_draft_builds_nothing() {
        let empty = ParamDraft::default();
        assert!(empty.build().is_none(), "名前が空");

        let one_option = ParamDraft {
            name: "種別".to_owned(),
            ty: DraftType::Choice,
            options: "引違い".to_owned(),
            ..ParamDraft::default()
        };
        assert!(
            one_option.build().is_none(),
            "候補が 1 つでは選択にならない"
        );

        let blank = ParamDraft {
            name: "  ".to_owned(),
            ..ParamDraft::default()
        };
        assert!(blank.build().is_none(), "空白だけの名前");
    }
}
