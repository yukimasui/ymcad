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

use cad_core::command::{SetDefinitionParams, SetInstanceOverride};
use cad_core::component::{DefinitionId, ParamDecl};
use cad_core::expr::{ParamType, Value};
use cad_core::{Command, Document, EntityId, Geometry};

use crate::editing::EditSession;
use crate::properties_edit::read_value;
use crate::selection::Selection;
use crate::tools::component::insert_refusal;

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
    /// パラメータの値の欄に打って、入らなかった理由。
    note: Option<ValueNote>,
}

/// 値の欄に打った文字が入らなかった理由。
#[derive(Debug)]
struct ValueNote {
    instance: EntityId,
    param: String,
    text: String,
    /// 欄を離れたときの図面の版。打っている途中は `None` で、まだ出さない。
    shown_at: Option<u64>,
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

    /// 開閉を切り替える。
    pub fn toggle(&mut self) {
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
        if !self.open {
            return (commands, request);
        }

        Self::show_definitions(ui, doc, editing, &mut request);
        ui.separator();
        self.show_parameters(ui, doc, selection, &mut commands);

        // 宣言は「いま対象になっている定義」に対して行う。
        // パネル専用の選択状態を増やさずに済む。
        if let Some(def) = target_definition(doc, selection, editing) {
            ui.separator();
            self.show_declarations(ui, doc, def, &mut commands);
        }

        (commands, request)
    }

    /// 定義の一覧。**名前を打たずに配置できる**ようにする。
    ///
    /// 編集中のコンポーネントの中に置けないものは押せなくし、理由をホバーで出す。
    fn show_definitions(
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

        for (id, def) in doc.definitions().iter() {
            ui.horizontal(|ui| {
                let refusal = insert_refusal(doc.definitions(), editing, id);
                let place = ui.add_enabled(refusal.is_none(), egui::Button::new("配置"));
                if place.clicked() {
                    *request = Some(PanelRequest::Insert(id));
                }
                if let Some(reason) = refusal {
                    place.on_disabled_hover_text(reason);
                }
                ui.label(&def.name);
                ui.weak(format!(
                    "（要素 {} / パラメータ {}）",
                    def.entities.len(),
                    def.params.len()
                ));
            });
        }
    }

    /// 選択中のインスタンスのパラメータ。
    fn show_parameters(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        selection: &Selection,
        commands: &mut Vec<Box<dyn Command>>,
    ) {
        ui.label("パラメータ");

        let targets = selected_instances(doc, selection);
        // 別のものを選んだ、値が変わった（Undo など）なら、前の理由は古い。
        let revision = doc.revision();
        self.note.take_if(|n| {
            targets.first() != Some(&n.instance) || n.shown_at.is_some_and(|at| at != revision)
        });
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
            self.show_param_row(ui, &targets, decl, current, overridden, revision, commands);
            let note = self.note.as_ref();
            if let Some(note) = note.filter(|n| n.param == decl.name && n.shown_at.is_some()) {
                ui.colored_label(ui.visuals().error_fg_color, &note.text);
            }
        }
    }

    /// パラメータ 1 行。
    #[allow(clippy::too_many_arguments)]
    fn show_param_row(
        &mut self,
        ui: &mut egui::Ui,
        targets: &[EntityId],
        decl: &ParamDecl,
        current: Option<Value>,
        overridden: bool,
        revision: u64,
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

            if let Some(new_value) = self.value_widget(ui, targets[0], decl, &value, revision) {
                // 選択中のすべてへ流す。1 つだけならこれまでと同じ。
                for target in targets {
                    commands.push(Box::new(SetInstanceOverride::set(
                        "PSET",
                        *target,
                        decl.name.clone(),
                        new_value.clone(),
                    )));
                }
            }

            // 上書きしているときだけ戻せる。
            if overridden
                && ui
                    .button("戻す")
                    .on_hover_text("定義の既定値へ戻す")
                    .clicked()
            {
                for target in targets {
                    commands.push(Box::new(SetInstanceOverride::reset(
                        "PSET",
                        *target,
                        decl.name.clone(),
                    )));
                }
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
                    ui.add(
                        egui::DragValue::new(&mut self.draft.number)
                            .speed(DRAG_SPEED)
                            .custom_parser(typed_value),
                    );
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

    /// 型に応じた入力欄。値が変わったら新しい値を返す。
    ///
    /// **文字を打たせない。** 数値はドラッグ、真偽はチェック、選択は一覧。
    fn value_widget(
        &mut self,
        ui: &mut egui::Ui,
        instance: EntityId,
        decl: &ParamDecl,
        value: &Value,
        revision: u64,
    ) -> Option<Value> {
        match (&decl.ty, value) {
            (ParamType::Number, Value::Number(n)) => {
                let mut v = *n;
                // このフレームで打った文字を読んだ結果。読めなければ理由。
                let read = Cell::new(None);
                let typed_value = |text: &str| {
                    let value = read_typed(text);
                    read.set(Some(value.as_ref().err().cloned()));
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
                self.note_unread_value(ui, &response, instance, decl, read.take(), revision);
                // `changed()` はドラッグ中も真になる。コマンドは 1 手ずつ積まれるが、
                // Undo で 1 段ずつ戻るのは「動かした量が戻る」ので自然。
                (response.changed() && v != *n).then_some(Value::Number(v))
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
    /// 値の欄に打った文字が読めなかった理由を覚え、欄を離れたら出す。
    ///
    /// `read` はこのフレームで読んだ結果（読んでいなければ `None`、読めたら `Some(None)`）。
    /// フォーカスが外れた後にも `DragValue` が打ちかけの文字を読み直すので、打っている間だけ覚える。
    fn note_unread_value(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        instance: EntityId,
        decl: &ParamDecl,
        read: Option<Option<String>>,
        revision: u64,
    ) {
        if response.gained_focus() || response.dragged() {
            self.note = None;
        }
        if response.has_focus() || response.lost_focus() {
            match read {
                Some(Some(text)) if response.has_focus() => {
                    self.note = Some(ValueNote {
                        instance,
                        param: decl.name.clone(),
                        text,
                        shown_at: None,
                    });
                }
                Some(None) => self.note = None,
                _ => {}
            }
        }
        if response.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.note = None;
            } else if let Some(note) = self.note.as_mut().filter(|n| n.param == decl.name) {
                note.shown_at = Some(revision);
            }
        }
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
