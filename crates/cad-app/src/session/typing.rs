//! 文字を打っている間（`TEXT`・`TEXTEDIT`、ADR-0058）と、ダブルクリックでの編集。
//!
//! 打っている文字はツールが持つ（[`crate::tools::text::TextEntry`]）。入力欄（`text_editor.rs`）は
//! ここを通して中身を書き換え、打ち終えたこと・捨てることを伝える。

use cad_core::dimension::TextPlace;
use cad_core::geom::Point2;
use cad_core::{Document, Geometry};

use super::aim::Aim;
use super::Session;
use crate::selection::Picker;
use crate::tools::component::EditComponentTool;
use crate::tools::dimension::edit::{shown_template, DimTextTool};
use crate::tools::text::{first_height, TextEditTool, TextEntry};
use crate::tools::{Immediate, StepInput, Tool, ToolSettings};

/// 打った文字を `Esc` で捨てたときの案内。
const DISCARDED: &str = "打った文字を捨てました（Ctrl+Z で戻せます）";

/// 打っている途中で保存したときの案内。
const PLACED_TO_SAVE: &str = "打っていた文字を確定してから保存します";

impl Session {
    /// 打っている途中の文字。
    #[must_use]
    pub fn text_entry(&self) -> Option<&TextEntry> {
        self.tool.as_ref()?.text_entry()
    }

    /// 打っている途中の文字（入力欄が書き換える）。
    pub fn text_entry_mut(&mut self) -> Option<&mut TextEntry> {
        self.tool.as_mut()?.text_entry_mut()
    }

    /// 入力欄を開いた回数。変わっていれば、前のフレームとは別の文字を打っている
    /// （外のクリックでは、同じフレームで前の文字を確定して次を始める）。
    #[must_use]
    pub fn entries_opened(&self) -> u64 {
        self.entries_opened
    }

    /// 日本語の変換中か（コマンドラインか、文字の入力欄）。未確定の文字があるので、途中で確定したり
    /// 図面を入れ替えたりしない（ADR-0002）。
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.cmdline.is_composing() || self.text_entry().is_some_and(TextEntry::is_composing)
    }

    /// 画面の 1px に当たる図面の長さを伝える。毎フレーム呼ぶ。
    pub fn set_px_len(&mut self, px_len: f64) {
        self.px_len = px_len;
    }

    /// プロンプトに出す設定。まだ決めていない文字の高さは、いま使われる値にする。
    pub(super) fn shown_settings(&self) -> ToolSettings {
        let mut shown = self.settings;
        shown.text.height.get_or_insert(self.first_text_height());
        shown.dim_text_place = self.dim_text_place;
        shown
    }

    /// 図面が覚えている設定のうち、プロンプトに出すものを写す。プロンプトを読む前に呼ぶ（元に戻したり、
    /// 別の図面を開いたりしても変わる）。
    pub fn follow_drawing(&mut self, doc: &Document) {
        let style = doc.settings().dim_style;
        self.dim_text_place = style.map_or_else(TextPlace::default, |s| s.text_place);
    }

    /// 利用者が高さを決めていないときの、次の文字の高さ。
    pub(super) fn first_text_height(&self) -> f64 {
        self.auto_text_height
            .unwrap_or_else(|| first_height(self.px_len))
    }

    /// 入力欄の中で効かせる、ボタンの元に戻す・やり直す。
    pub fn take_undo_in_field(&mut self) -> Option<Immediate> {
        self.undo_in_field.take()
    }

    /// 打っている文字がこのままでは図面に置けない（長すぎるなど）なら、断って `true`。打った文字が
    /// 消える操作（別のコマンド・新規・開く・終了）と、文字が入らない保存の前に呼ぶ。
    pub fn refuse_unplaceable(&mut self) -> bool {
        let Some(why) = self.text_entry().and_then(TextEntry::problem) else {
            return false;
        };
        let refusal =
            format!("打っている文字を図面に置けません（{why}）。直すか、Esc で捨ててからもう一度");
        self.cmdline.error(refusal);
        self.cmdline.merge_repeated_error();
        true
    }

    /// 打っている文字を確定する（`Enter`・右クリックと同じ）。変換中は確定しない。
    pub fn finish_typing(&mut self, doc: &mut Document) {
        if self.text_entry().is_some_and(|e| !e.is_composing()) {
            self.feed_tool(StepInput::Enter, doc);
        }
    }

    /// 保存の前に、打っている文字を図面に置く。何も打っていなければ、入力欄は開いたままにする。
    pub fn place_typed(&mut self, doc: &mut Document) {
        if self.text_entry().is_some_and(TextEntry::is_worth_keeping) {
            self.finish_typing(doc);
            if self.text_entry().is_none() {
                self.cmdline.info(PLACED_TO_SAVE);
            }
        }
    }

    /// 終了する。変換中の文字も、打ったとおりに残す（[`TextEntry::adopt_preedit`]）。
    pub fn adopt_preedit(&mut self) {
        if let Some(entry) = self.text_entry_mut() {
            entry.adopt_preedit();
        }
    }

    /// 打っている文字を捨てる（`Esc`）。TEXT は次の位置を待ち、捨てた文字は 1 手戻れば取り戻せる。
    pub fn discard_typing(&mut self, doc: &Document) {
        let Some(worth_keeping) = self.text_entry().map(TextEntry::is_worth_keeping) else {
            return;
        };
        let before = self.checkpoint(doc);
        self.cmdline.dismiss_error();
        match before.filter(|_| worth_keeping) {
            Some(before) => self.record_step(before, false, doc),
            None => {
                self.take_opening();
            }
        }
        if !self.tool.as_mut().is_some_and(|tool| tool.close_entry()) {
            self.stop_tool();
        }
        if worth_keeping {
            self.cmdline.info(DISCARDED);
        }
    }

    /// 打っている間に、作図領域の `p` をクリックした。確定し、TEXT ならそこに次の文字を始める。
    pub(super) fn clicked_outside_entry(&mut self, p: Point2, doc: &mut Document) {
        if self.is_composing() {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してからクリックしてください");
            return;
        }
        self.finish_typing(doc);
        // 直し終えた（ツールが終わった）か、置けない形で断られていれば、クリックは使わない。
        if self.tool.is_some() && self.text_entry().is_none() {
            self.feed_tool(StepInput::Point(p), doc);
        }
    }

    /// いま `from` を押して `to` までドラッグすると枠になるなら、その幅。
    #[must_use]
    pub fn box_width(&self, from: Point2, to: Point2, doc: &Document) -> Option<f64> {
        let is_point = self.wants_point() && !self.aim.is_between();
        let tool = self.tool.as_ref().filter(|_| is_point)?;
        tool.box_width(from, to, &self.ctx(doc))
    }

    /// 枠のドラッグが始まった。押した所を 1 つ目の角にする。
    pub fn start_box(&mut self, from: Point2, doc: &Document) {
        let Some(before) = self.checkpoint(doc) else {
            return;
        };
        if let Some(tool) = &mut self.tool {
            tool.start_box(from);
        }
        self.cmdline.dismiss_error();
        self.aim = Aim::default();
        self.record_step(before, false, doc);
        self.mark_box_start();
    }

    /// ダブルクリックした図形の編集を始める。文字と寸法なら打ち直し、コンポーネントの配置なら中身の編集。
    /// 始めたら `true`（そのクリックは、選択や点の指定には使わない）。
    ///
    /// 選んである図形では、1 回目のクリックがグリップを掴んでいることがある。まだ動かしていないので、
    /// 放してから始める。直前のコマンドの繰り返し（空の `Enter`）の対象は変えない。
    pub fn edit_double_clicked(
        &mut self,
        at: Point2,
        pick_tolerance: f64,
        doc: &mut Document,
        picker: &mut dyn Picker,
    ) -> bool {
        if self.tool.is_some() && !self.is_gripping() {
            return false;
        }
        let Some(id) = picker.pick(doc, at, pick_tolerance) else {
            return false;
        };
        let mut first = String::new();
        let tool: Box<dyn Tool> = match doc.entities().get(id).map(|e| &e.geom) {
            Some(Geometry::Text(_)) => Box::new(TextEditTool::default()),
            Some(Geometry::Instance(_)) => Box::new(EditComponentTool),
            Some(Geometry::Dimension(dim)) => {
                shown_template(dim).clone_into(&mut first);
                Box::new(DimTextTool::default())
            }
            _ => return false,
        };
        if self.is_gripping() {
            self.end_tool();
        }
        self.cmdline.clear_input();
        self.cmdline.dismiss_error();
        if let Some(reason) = tool.refusal(&self.ctx(doc)) {
            self.cmdline.error(reason);
            return true;
        }
        self.discarded.clear();
        self.tool = Some(tool);
        self.feed_tool(StepInput::Entity { id, at }, doc);
        self.steps.clear();
        self.cmdline.offer_text(first);
        true
    }
}
