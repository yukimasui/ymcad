//! 印刷と書き出しの窓。左に紙の見本、右に設定。`Ctrl+P` と `EXPORT` で違うのは、題と、選べる出力先と、覚えている設定。
//!
//! 確認の窓（[`crate::confirm`]）と違って、Enter は「出す」。前と同じ設定なら Ctrl+P → Enter で済む。
//! 既定の出し先が PDF なので、読まずに Enter を押しても紙は減らず、名前を決めるところで止まれる。
//!
//! ただし、紙に入らないままプリンタへ出すのだけは、クリックでしか始めない。切れた紙は取り返しがつかない。
//!
//! Enter は、どの欄を打っている途中でも効く（日本語の変換中は除く）。Tab でほかのボタンや一覧へ移ったときだけは、そのボタンを
//! 押す（枠と結果を食い違わせない）。Esc は、一覧が開いていれば一覧を、そうでなければ窓を閉じる。

use std::sync::mpsc;

use cad_core::geom::Aabb;
use cad_core::pdf::{
    suggest, Fitting, Ink, Paper, PlaceError, Placed, Ratio, Sheet, Zoom, PAPERS, RATIOS,
};
use cad_core::Document;

use super::cups::{Cups, Printers, Unusable};
use super::preview::{self, Picture};
use super::{
    factor_label, paper_label, png, read_ratio, FileKind, PaperChoice, PrintSettings, Purpose,
    Range, Target, Turn,
};
use crate::cmdline::calc;
use crate::layer_panel::focus_with_all_selected;
use crate::text_editor::Ime;

/// 設定の列の幅 [px]。
const SIDE_WIDTH: f32 = 330.0;
/// 見本の大きさの上限と下限 [px]。
const PREVIEW_MAX: egui::Vec2 = egui::vec2(640.0, 470.0);
const PREVIEW_MIN: egui::Vec2 = egui::vec2(180.0, 180.0);
/// 窓のまわりと、題・案内・ボタンの行に要る大きさ [px]。
const AROUND: egui::Vec2 = egui::vec2(80.0, 190.0);
/// 1 度に出せる部数。
const MAX_COPIES: u32 = 999;

/// 押されたもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// 出す。
    Go,
    /// 図面の上で範囲を選ぶ。
    PickArea,
    /// 閉じる。
    Cancel,
}

/// 数を打つ欄の中身。
#[derive(Debug)]
struct Texts {
    copies: String,
    width: String,
    height: String,
    long_side: String,
    ratio: String,
    margin: String,
    line_width: String,
    dpi: String,
}

/// プリンタを探した結果。
#[derive(Debug)]
enum Search {
    NotYet,
    Running(mpsc::Receiver<Result<Printers, Unusable>>),
    Done(Result<Printers, Unusable>),
}

/// 紙の上の絵を決めるもの。これが変わらなければ、紙を作り直さない。
#[derive(Clone, Debug, PartialEq)]
struct Look {
    /// 範囲を選ぶ間に、図面を変えられる（元に戻す・レイヤを隠すなど）。
    revision: u64,
    area: Aabb,
    settings: PrintSettings,
}

/// 作った紙。
#[derive(Debug)]
struct Made {
    look: Look,
    sheet: Result<Sheet, PlaceError>,
    /// 紙に合わせたときの倍率。
    fit: Option<f64>,
    picture: Option<Picture>,
}

/// 印刷の窓。
#[derive(Debug)]
pub struct PrintWindow {
    purpose: Purpose,
    settings: PrintSettings,
    /// 任意の大きさの用紙。ほかの用紙を選んでも、打った大きさを残す。
    custom: Paper,
    /// 尺度を打つ欄を出しているか。
    types_ratio: bool,
    copies: u32,
    texts: Texts,
    /// 作図領域。窓を開いたときと、範囲を選んで戻ったときのもの。
    view: Aabb,
    can_pick: bool,
    printers: Search,
    made: Option<Made>,
    /// まだ 1 度も描いていない。
    is_new: bool,
    /// 前のフレームで、「出す」でないボタンや一覧にフォーカスがあったか。
    other_focused: bool,
    /// 欄で日本語を変換中か。
    is_composing: bool,
    /// プリンタを確かめ終えたら出す。そのときの設定から変わったら、やめる。
    waiting: Option<(PrintSettings, u32)>,
    /// 最後に描いたフレーム。
    shown_at: u64,
    /// 紙に入らないので、Enter では出さなかった。そのときの設定の間だけ目立たせる。
    refused: Option<PrintSettings>,
}

/// 出せるかどうか。
#[derive(Clone, Copy, Debug)]
struct Readiness {
    /// 紙と設定がそろっている。
    is_ready: bool,
    /// プリンタを確かめている途中。
    is_checking: bool,
    /// 紙に入らないまま、プリンタへ出すことになる。
    is_cut: bool,
}

/// 用紙・尺度・範囲・向き・色を、欄の横に並べる 1 行。
fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(label);
    ui.horizontal(add);
    ui.end_row();
}

impl PrintWindow {
    pub fn new(purpose: Purpose, settings: PrintSettings, view: Aabb, can_pick: bool) -> Self {
        let custom = match settings.paper {
            PaperChoice::Custom(paper) => paper,
            PaperChoice::Named(_) | PaperChoice::Fitted => Paper::new(420.0, 297.0),
        };
        let (types_ratio, ratio) = match settings.zoom {
            Zoom::Fixed(ratio) => (!RATIOS.contains(&ratio), ratio.to_string()),
            Zoom::Fit => (false, String::new()),
        };
        Self {
            purpose,
            custom,
            types_ratio,
            copies: 1,
            texts: Texts {
                copies: "1".to_owned(),
                width: custom.width.to_string(),
                height: custom.height.to_string(),
                long_side: settings.long_side.to_string(),
                ratio,
                margin: settings.margin.to_string(),
                line_width: settings.line_width.to_string(),
                dpi: settings.dpi.to_string(),
            },
            settings,
            view,
            can_pick,
            printers: Search::NotYet,
            made: None,
            is_new: true,
            other_focused: false,
            is_composing: false,
            waiting: None,
            shown_at: 0,
            refused: None,
        }
    }

    /// いまの作図領域に合わせる。
    pub fn set_view(&mut self, view: Aabb) {
        self.view = view;
    }

    /// 図面の上で囲んだ範囲を使う。
    pub fn use_area(&mut self) {
        self.settings.range = Range::Window;
    }

    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// いまの設定。
    pub fn settings(&self) -> PrintSettings {
        self.settings.clone()
    }

    pub fn copies(&self) -> u32 {
        self.copies
    }

    /// 出し先。
    pub fn target(&self) -> Target {
        self.settings.target.clone()
    }

    /// 出し先を替える。
    pub fn choose(&mut self, target: Target) {
        self.settings.target = target;
    }

    #[cfg(test)]
    pub fn shown_marks(&self) -> Option<usize> {
        let sheet = self.made.as_ref()?.sheet.as_ref();
        sheet.ok().map(|sheet| sheet.marks.len())
    }

    /// 見本に出していた紙。
    pub fn into_sheet(self) -> Option<Sheet> {
        self.made?.sheet.ok()
    }

    /// 窓を描く。押されたら返す。`area` は、図面の上で囲んだ範囲。`is_making_image` は、前の PNG を作っている途中か。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        area: Option<Aabb>,
        cups: &Cups,
        is_making_image: bool,
    ) -> Option<Press> {
        if self.purpose == Purpose::Print {
            self.search_printers(ctx, cups);
        }
        // 一覧が開いている間の Enter と Esc は、一覧のもの。
        let list_open = egui::Popup::is_any_open(ctx);
        // 押したあとに窓を触った、終わりの確認などで間が空いた、なら出すつもりが変わったとみなす。
        let frame = ctx.cumulative_frame_nr();
        // 終わった印刷を知らせるフレームでは描かないので、1 フレームの抜けは数えない。
        let was_hidden = frame > self.shown_at + 2;
        if list_open || was_hidden || ctx.input(|i| i.pointer.any_pressed()) {
            self.waiting = None;
        }
        self.shown_at = frame;
        let ime = ctx.input(|i| Ime::read(&i.events, self.is_composing));
        // 変換を決める Enter で紙が出たり、取り消す Esc で窓が閉じたりしないように、その間のキーは捨てる。
        if ime.has_keys {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        let enter = !list_open && !self.other_focused && take_enter(ctx);
        let mut press = None;
        egui::Modal::new(egui::Id::new("print"))
            .backdrop_color(egui::Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                let screen = ui.ctx().content_rect().size();
                let room = (screen - AROUND - egui::vec2(SIDE_WIDTH, 0.0))
                    .min(PREVIEW_MAX)
                    .max(PREVIEW_MIN);
                ui.set_width(room.x + SIDE_WIDTH + 16.0);
                ui.heading(match self.purpose {
                    Purpose::Print => "印刷",
                    Purpose::Export => "書き出し",
                });
                ui.add_space(6.0);
                self.other_focused = false;
                let mut problem = None;
                // 先に設定を描く。変えたことが、同じフレームの見本に出る。
                let (left, side) = {
                    let all = ui.available_rect_before_wrap();
                    let left = egui::Rect::from_min_size(all.min, room);
                    let at = egui::pos2(left.right() + 16.0, all.top());
                    (
                        left,
                        egui::Rect::from_min_size(at, egui::vec2(SIDE_WIDTH, room.y)),
                    )
                };
                let used = ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(room.y)
                        .show(ui, |ui| {
                            self.settings_area(ui, area.is_some(), &mut problem, &mut press)
                        });
                });
                let used = used.response.rect;
                self.make(doc, area);
                self.preview_area(ui, left);
                let bottom = left.bottom().max(used.bottom());
                ui.advance_cursor_after_rect(egui::Rect::from_min_max(
                    left.min,
                    egui::pos2(left.left(), bottom),
                ));
                ui.add_space(8.0);
                let ready = self.status(ui, problem, is_making_image);
                ui.add_space(8.0);
                self.buttons(ui, ready, enter, &mut press);
            });
        self.is_new = false;
        // 変換の途中で欄を離れると、終わりの知らせが来ないことがある。
        self.is_composing = ime.is_composing && ctx.text_edit_focused();
        if !list_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            press = Some(Press::Cancel);
        }
        press
    }

    /// プリンタを、裏で探す。
    fn search_printers(&mut self, ctx: &egui::Context, cups: &Cups) {
        match &self.printers {
            Search::NotYet => {
                let (tx, rx) = mpsc::channel();
                let (cups, ctx) = (cups.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(cups.printers());
                    ctx.request_repaint();
                });
                self.printers = Search::Running(rx);
            }
            Search::Running(rx) => {
                let found = match rx.try_recv() {
                    Ok(found) => found,
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => Err(Unusable {
                        what: "プリンタを調べられません（PDF は使えます）",
                        how: "印刷の窓を開き直してください".to_owned(),
                    }),
                };
                self.printers = Search::Done(found);
            }
            Search::Done(_) => {}
        }
    }

    /// 前のプリンタが、もう無い・使えないときの理由。
    fn printer_problem(&self) -> Option<String> {
        let Target::Printer(name) = &self.settings.target else {
            return None;
        };
        match &self.printers {
            Search::Done(Ok(found)) if found.names.contains(name) => None,
            Search::Done(Ok(_)) => Some(format!(
                "プリンタ「{name}」が見つかりません。出力先を選び直してください"
            )),
            Search::Done(Err(why)) => Some(format!("「{name}」には出せません。{}", why.what)),
            Search::NotYet | Search::Running(_) => None,
        }
    }

    /// 図に合わせた紙は、プリンタに入っていない。
    fn paper_problem(&self) -> Option<String> {
        let is_printer = matches!(self.settings.target, Target::Printer(_));
        let is_fitted = self.settings.paper == PaperChoice::Fitted;
        (is_printer && is_fitted).then(|| {
            "「図に合わせる」はファイルだけです。プリンタに入れる用紙を選んでください".to_owned()
        })
    }

    /// 出し先のプリンタが使えるかを、確かめている途中か。
    fn is_checking(&self) -> bool {
        matches!(self.settings.target, Target::Printer(_))
            && matches!(self.printers, Search::NotYet | Search::Running(_))
    }

    fn settings_area(
        &mut self,
        ui: &mut egui::Ui,
        has_area: bool,
        problem: &mut Option<String>,
        press: &mut Option<Press>,
    ) {
        ui.spacing_mut().interact_size.y = 24.0;
        egui::Grid::new("print_settings")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                row(ui, "出力先", |ui| self.target_box(ui));
                if let Target::File(kind) = self.settings.target {
                    self.picture_rows(ui, kind, problem);
                }
                if matches!(self.settings.target, Target::Printer(_)) {
                    row(ui, "部数", |ui| {
                        let mut copies = f64::from(self.copies);
                        let range = 1.0..=f64::from(MAX_COPIES);
                        let whole = |v: f64| v.fract().abs().to_bits() == 0;
                        number(
                            ui,
                            ("部数", "部"),
                            &mut self.texts.copies,
                            &mut copies,
                            range,
                            problem,
                        );
                        match (1..=MAX_COPIES).find(|n| f64::from(*n) >= copies) {
                            Some(n) if whole(copies) => self.copies = n,
                            _ => *problem = Some("部数は整数にしてください".to_owned()),
                        }
                    });
                }
                row(ui, "用紙", |ui| self.paper_box(ui));
                if matches!(self.settings.paper, PaperChoice::Custom(_)) {
                    row(ui, "", |ui| {
                        let (texts, custom) = (&mut self.texts, &mut self.custom);
                        let side = Paper::SIDE;
                        number(
                            ui,
                            ("横", "mm"),
                            &mut texts.width,
                            &mut custom.width,
                            side,
                            problem,
                        );
                        ui.label("×");
                        let side = Paper::SIDE;
                        let height = &mut custom.height;
                        number(ui, ("縦", "mm"), &mut texts.height, height, side, problem);
                        ui.label("mm");
                        self.settings.paper = PaperChoice::Custom(*custom);
                    });
                }
                let is_fitted = self.settings.paper == PaperChoice::Fitted;
                if is_fitted && self.settings.zoom == Zoom::Fit && !self.types_ratio {
                    row(ui, "大きさ", |ui| {
                        let (text, side) =
                            (&mut self.texts.long_side, &mut self.settings.long_side);
                        number(ui, ("大きさ", "mm"), text, side, Paper::SIDE, problem);
                        ui.label("mm（長いほうの辺）");
                    });
                }
                if !is_fitted {
                    row(ui, "向き", |ui| {
                        let turn = &mut self.settings.turn;
                        let turns = [
                            ("自動", Turn::Auto),
                            ("縦", Turn::Portrait),
                            ("横", Turn::Landscape),
                        ];
                        self.other_focused |= choices(ui, turn, turns);
                    });
                }
                row(ui, "範囲", |ui| {
                    let range = &mut self.settings.range;
                    let ranges = [("全体", Range::All), ("今の表示", Range::View)];
                    self.other_focused |= choices(ui, range, ranges);
                    // 1 度囲んだ所へは、囲み直さずに戻れる。
                    let label = if has_area {
                        self.other_focused |= choices(ui, range, [("窓", Range::Window)]);
                        "選び直す…"
                    } else {
                        "窓で選ぶ…"
                    };
                    let pick = ui
                        .add_enabled(self.can_pick, egui::Button::selectable(false, label))
                        .on_hover_text("紙に出す所を、図面の上で囲む")
                        .on_disabled_hover_text(match self.purpose {
                            Purpose::Print => {
                                "コマンドの途中では選べません（終えてから、もう一度 Ctrl+P）"
                            }
                            Purpose::Export => {
                                "コマンドの途中では選べません（終えてから、もう一度 EXPORT）"
                            }
                        });
                    self.other_focused |= pick.has_focus();
                    if pick.clicked() {
                        self.waiting = None;
                        *press = Some(Press::PickArea);
                    }
                });
                row(ui, "尺度", |ui| self.ratio_box(ui, problem));
                row(ui, "線の太さ", |ui| {
                    let range = PrintSettings::LINE_WIDTHS;
                    let (text, value) = (&mut self.texts.line_width, &mut self.settings.line_width);
                    number(ui, ("線の太さ", "mm"), text, value, range, problem);
                    ui.label("mm");
                });
                row(ui, "色", |ui| {
                    let inks = [
                        ("黒", Ink::Black),
                        ("灰色", Ink::Gray),
                        ("色のまま", Ink::Color),
                    ];
                    self.other_focused |= choices(ui, &mut self.settings.ink, inks);
                });
                row(ui, "余白", |ui| {
                    let range = PrintSettings::MARGINS;
                    let (text, value) = (&mut self.texts.margin, &mut self.settings.margin);
                    number(ui, ("余白", "mm"), text, value, range, problem);
                    ui.label("mm");
                    if !is_fitted {
                        let center = ui.checkbox(&mut self.settings.centered, "紙の真ん中に置く");
                        self.other_focused |= center.has_focus();
                    }
                });
            });
    }

    /// PNG の解像度と、SVG・PNG の背景。
    fn picture_rows(&mut self, ui: &mut egui::Ui, kind: FileKind, problem: &mut Option<String>) {
        if kind == FileKind::Png {
            row(ui, "解像度", |ui| {
                let (text, dpi) = (&mut self.texts.dpi, &mut self.settings.dpi);
                let range = PrintSettings::RESOLUTIONS;
                number(ui, ("解像度", "dpi"), text, dpi, range, problem);
                ui.label("dpi");
                for (label, value) in [("150", 150.0), ("300", 300.0), ("600", 600.0)] {
                    let is_on = text == label;
                    let button = ui
                        .selectable_label(is_on, label)
                        .on_hover_text("大きいほど細かく、ファイルも大きくなる");
                    self.other_focused |= button.has_focus();
                    if button.clicked() {
                        *dpi = value;
                        label.clone_into(text);
                    }
                }
            });
        }
        if kind != FileKind::Pdf {
            row(ui, "背景", |ui| {
                let backgrounds = [("白", false), ("透明", true)];
                self.other_focused |= choices(ui, &mut self.settings.clear, backgrounds);
            });
        }
    }

    fn target_box(&mut self, ui: &mut egui::Ui) {
        let target = &mut self.settings.target;
        let text = match target {
            Target::File(kind) => format!("{} に保存", kind.name()),
            Target::Printer(name) => name.clone(),
        };
        let shown = egui::ComboBox::from_id_salt("print_target")
            .width(210.0)
            .truncate()
            .selected_text(text)
            .show_ui(ui, |ui| {
                for kind in FileKind::ALL {
                    let label = format!("{} に保存", kind.name());
                    ui.selectable_value(target, Target::File(kind), label);
                }
                let Search::Done(Ok(found)) = &self.printers else {
                    return;
                };
                for name in &found.names {
                    let label = if found.default.as_ref() == Some(name) {
                        format!("{name}（既定のプリンタ）")
                    } else {
                        name.clone()
                    };
                    ui.selectable_value(target, Target::Printer(name.clone()), label);
                }
            });
        self.other_focused |= shown.response.has_focus();
    }

    /// 出力先の欄の下に、プリンタを選べない理由を小さく出す。
    fn printer_note(&self) -> Option<&str> {
        match &self.printers {
            _ if self.purpose == Purpose::Export => None,
            Search::NotYet | Search::Running(_) => Some("プリンタを探しています…"),
            Search::Done(Err(why)) => Some(why.what),
            Search::Done(Ok(_)) => None,
        }
    }

    /// プリンタを使えないときの直し方。
    fn printer_help(&self) -> Option<&str> {
        match &self.printers {
            Search::Done(Err(why)) => Some(&why.how),
            _ => None,
        }
    }

    fn paper_box(&mut self, ui: &mut egui::Ui) {
        let label = |choice: PaperChoice| match choice {
            PaperChoice::Named(i) => {
                let size = PAPERS[i].1;
                format!("{}（{}×{}）", choice.name(), size.width, size.height)
            }
            PaperChoice::Custom(_) | PaperChoice::Fitted => choice.name().to_owned(),
        };
        let is_printer = matches!(self.settings.target, Target::Printer(_));
        let paper = &mut self.settings.paper;
        let shown = egui::ComboBox::from_id_salt("print_paper")
            .width(210.0)
            .height(300.0)
            .selected_text(label(*paper))
            .show_ui(ui, |ui| {
                let fitted = PaperChoice::Fitted;
                let item = egui::Button::selectable(*paper == fitted, label(fitted));
                let item = ui
                    .add_enabled(!is_printer, item)
                    .on_hover_text("図の大きさに余白だけを足した紙。資料に貼る絵に")
                    .on_disabled_hover_text("プリンタに入れる用紙ではないので、ファイルだけです");
                if item.clicked() {
                    *paper = fitted;
                }
                for i in 0..PAPERS.len() {
                    let choice = PaperChoice::Named(i);
                    ui.selectable_value(paper, choice, label(choice));
                }
                let choice = PaperChoice::Custom(self.custom);
                ui.selectable_value(paper, choice, label(choice));
            });
        self.other_focused |= shown.response.has_focus();
    }

    fn ratio_box(&mut self, ui: &mut egui::Ui, problem: &mut Option<String>) {
        const OTHER: &str = "打って決める";
        let fit = match self.settings.paper {
            PaperChoice::Fitted => "大きさに合わせる",
            PaperChoice::Named(_) | PaperChoice::Custom(_) => "紙に合わせる",
        };
        let zoom = &mut self.settings.zoom;
        let text = match zoom {
            _ if self.types_ratio => OTHER.to_owned(),
            Zoom::Fit => fit.to_owned(),
            Zoom::Fixed(ratio) => ratio.to_string(),
        };
        let mut start_typing = false;
        let shown = egui::ComboBox::from_id_salt("print_scale")
            .width(130.0)
            .height(420.0)
            .selected_text(text)
            .show_ui(ui, |ui| {
                let mut item = |choice: Zoom, label: &str| {
                    let is_on = !self.types_ratio && *zoom == choice;
                    if ui.selectable_label(is_on, label).clicked() {
                        *zoom = choice;
                        self.types_ratio = false;
                    }
                };
                item(Zoom::Fit, fit);
                for ratio in RATIOS {
                    item(Zoom::Fixed(ratio), &ratio.to_string());
                }
                if ui.selectable_label(self.types_ratio, OTHER).clicked() {
                    self.types_ratio = true;
                    if self.texts.ratio.is_empty() {
                        self.texts.ratio = "1:100".to_owned();
                    }
                    start_typing = true;
                }
            });
        self.other_focused |= shown.response.has_focus();
        if self.types_ratio {
            let ratio = read_ratio(&self.texts.ratio);
            field(ui, "尺度", &mut self.texts.ratio, ratio.is_some());
            if start_typing {
                focus_with_all_selected(ui, field_id("尺度"), &self.texts.ratio);
            }
            match read_ratio(&self.texts.ratio) {
                Some(ratio) => *zoom = Zoom::Fixed(ratio),
                None => {
                    *problem = Some("尺度は 1:75 のように打ってください".to_owned());
                }
            }
        }
    }

    /// 設定が変わっていれば、紙を作り直す。
    fn make(&mut self, doc: &Document, area: Option<Aabb>) {
        let range = match self.settings.range {
            Range::View => self.view,
            Range::Window => area.unwrap_or_else(|| doc.shown_bbox()),
            Range::All => doc.shown_bbox(),
        };
        let look = Look {
            revision: doc.revision(),
            area: range,
            settings: PrintSettings {
                // 出し先と画像の細かさは、紙の上の絵を変えない。
                target: Target::File(FileKind::Pdf),
                dpi: 0.0,
                clear: false,
                ..self.settings.clone()
            },
        };
        if self.made.as_ref().is_some_and(|made| made.look == look) {
            return;
        }
        let s = &self.settings;
        let paper = self.paper(range);
        let place = |zoom| match paper {
            Some(paper) => Placed::new(range, paper, s.margin, zoom, s.centered),
            None => Placed::around(range, zoom, s.long_side, s.margin, s.line_width),
        };
        let only_area = s.range != Range::All;
        let sheet = place(s.zoom).map(|placed| Sheet::new(doc, placed, s.pen(), only_area));
        self.made = Some(Made {
            look,
            sheet,
            fit: place(Zoom::Fit).ok().map(|placed| placed.factor),
            picture: None,
        });
    }

    /// 向きを決めた用紙。図に合わせるなら `None`。
    fn paper(&self, area: Aabb) -> Option<Paper> {
        let paper = self.settings.paper.size()?;
        Some(match self.settings.turn {
            Turn::Auto => paper.turned_for(area),
            Turn::Portrait => paper.portrait(),
            Turn::Landscape => paper.landscape(),
        })
    }

    fn preview_area(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, egui::Color32::from_gray(0x55));
        let Some(made) = &mut self.made else {
            return;
        };
        let paper = match &made.sheet {
            Ok(sheet) => sheet.placed.paper,
            Err(PlaceError::Paper) => return,
            Err(_) => match (self.settings.paper.size(), self.settings.turn) {
                (None, _) => return,
                (Some(paper), Turn::Portrait) => paper.portrait(),
                (Some(paper), _) => paper.landscape(),
            },
        };
        let over = made
            .sheet
            .as_ref()
            .ok()
            .filter(|sheet| sheet.placed.fitting == Fitting::OverPaper);
        let area = over.map(|sheet| sheet.placed.area_on_paper());
        let view = preview::view(rect.shrink(8.0), paper, area);
        let is_clear = self.settings.clear
            && matches!(self.settings.target, Target::File(kind) if kind != FileKind::Pdf);
        preview::paint_paper(&painter, &view, paper, self.settings.margin, is_clear);
        if let Ok(sheet) = &made.sheet {
            preview::paint_marks(&painter, &view, sheet, &mut made.picture);
            if sheet.placed.fitting == Fitting::OverPaper {
                preview::paint_overflow(&painter, &view, sheet);
            }
        }
    }

    /// 紙の大きさと尺度、直したほうがよいこと。
    ///
    /// 行の数を変えない。変わると、ボタンの場所が動く。
    fn status(
        &mut self,
        ui: &mut egui::Ui,
        problem: Option<String>,
        is_making_image: bool,
    ) -> Readiness {
        let (warn, error) = (ui.visuals().warn_fg_color, ui.visuals().error_fg_color);
        let problem = problem.or_else(|| self.printer_problem());
        let problem = problem.or_else(|| self.paper_problem());
        let mut advice: Option<(egui::Color32, String)> = None;
        let mut offer = None;
        let mut summary = String::new();
        let mut ready = problem.is_none();
        let mut is_cut = false;
        let mut stands_out = false;
        if let Some(made) = &self.made {
            let round = made.fit.and_then(suggest);
            match &made.sheet {
                Err(why) => {
                    ready = false;
                    let text = match why {
                        PlaceError::Empty => {
                            "見えている図形がありません（作図線は、大きさに数えません）".to_owned()
                        }
                        PlaceError::Paper if self.settings.paper == PaperChoice::Fitted => {
                            let most = Paper::SIDE.end();
                            format!("この尺度では {most}mm を超えます。尺度を小さくしてください")
                        }
                        _ => why.to_string(),
                    };
                    advice = Some((error, text));
                }
                Ok(sheet) => {
                    let label = paper_label(self.settings.paper, sheet.placed.paper);
                    summary = format!("{label}・{}", factor_label(sheet.placed.factor));
                    match sheet.placed.fitting {
                        Fitting::OverPaper => {
                            offer = round;
                            let next = round.map_or_else(String::new, |round| {
                                format!("（{label}で {round} なら入ります）")
                            });
                            is_cut = matches!(self.settings.target, Target::Printer(_));
                            stands_out = self.refused.as_ref() == Some(&self.settings);
                            let text = if stands_out {
                                format!("まだ印刷していません。紙に入りません{next}")
                            } else {
                                format!("紙に入りません{next}")
                            };
                            advice = Some((error, text));
                        }
                        Fitting::OverMargin => {
                            offer = round;
                            let text = "余白にかかっています（プリンタによっては端が欠けます）";
                            advice = Some((warn, text.to_owned()));
                        }
                        Fitting::Inside if self.settings.zoom == Zoom::Fit => {
                            // もう切りがよければ、勧めない。
                            let is_round =
                                |r: &Ratio| factor_label(sheet.placed.factor) == r.to_string();
                            offer = round.filter(|r| !is_round(r));
                        }
                        Fitting::Inside => {}
                    }
                    if self.settings.target == Target::File(FileKind::Png) {
                        match png::size(sheet.placed.paper, self.settings.dpi) {
                            Ok((w, h)) => summary = format!("{summary}・{w}×{h} 画素"),
                            Err(why) => {
                                ready = false;
                                offer = None;
                                advice = Some((error, why));
                            }
                        }
                    }
                    if sheet.marks.is_empty() {
                        ready = false;
                        advice = Some((error, "この範囲には何もありません".to_owned()));
                    }
                }
            }
        }
        if ready && is_making_image && self.settings.target == Target::File(FileKind::Png) {
            ready = false;
            let text = "前の PNG を作っています。終わると保存できます";
            advice = Some((warn, text.to_owned()));
        }
        if let Some(problem) = problem {
            advice = Some((error, problem));
            stands_out = false;
        }
        let is_checking = self.is_checking();
        // 直し方は、プリンタのことを言っている間だけ添える。
        let about_printer = advice.is_none() || self.printer_problem().is_some();
        let help = self.printer_help().filter(|_| about_printer);
        let help = help.map(str::to_owned);
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.label(summary);
            if let Some(ratio) = offer {
                let button = ui
                    .button(format!("{ratio} にする"))
                    .on_hover_text("この大きさに入る、いちばん大きい切りのよい尺度");
                self.other_focused |= button.has_focus();
                if button.clicked() {
                    self.settings.zoom = Zoom::Fixed(ratio);
                    self.types_ratio = !RATIOS.contains(&ratio);
                    self.texts.ratio = ratio.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.set_min_height(20.0);
            let text = if let Some((color, text)) = advice {
                let text = egui::RichText::new(text);
                if stands_out {
                    text.strong()
                        .color(egui::Color32::WHITE)
                        .background_color(egui::Color32::from_rgb(0xa8, 0x1c, 0x1c))
                } else {
                    text.color(color)
                }
            } else if self.waiting.is_some() {
                egui::RichText::new("プリンタを確かめています… 済んだら印刷します")
            } else if let Some(note) = self.printer_note() {
                egui::RichText::new(note).weak()
            } else {
                return;
            };
            // 長い文で窓を広げない。切れた文は、マウスを乗せると全部読める。
            let label = ui.add(egui::Label::new(text).truncate());
            if let Some(help) = help {
                label.on_hover_text(help);
            }
        });
        Readiness {
            is_ready: ready,
            is_checking,
            is_cut,
        }
    }

    fn buttons(
        &mut self,
        ui: &mut egui::Ui,
        ready: Readiness,
        enter: bool,
        press: &mut Option<Press>,
    ) {
        let go = match self.settings.target {
            Target::File(kind) => format!("{} に保存… (Enter)", kind.name()),
            Target::Printer(_) => {
                let print = match self.copies {
                    1 => "印刷する".to_owned(),
                    n => format!("{n} 部を印刷する"),
                };
                if ready.is_cut {
                    format!("はみ出したまま{print}")
                } else {
                    format!("{print} (Enter)")
                }
            }
        };
        let asked = (self.settings.clone(), self.copies);
        if self.waiting.as_ref().is_some_and(|w| *w != asked) || !ready.is_ready {
            self.waiting = None;
        }
        ui.horizontal(|ui| {
            let go = ui.add_enabled(ready.is_ready, egui::Button::new(go));
            if self.is_new {
                go.request_focus();
            }
            // フォーカスのあるボタンは Space でも押せる。はみ出すときは、マウスのクリックだけを数える。
            let clicked = if ready.is_cut {
                go.clicked_by(egui::PointerButton::Primary)
            } else {
                go.clicked()
            };
            if enter && ready.is_ready && ready.is_cut {
                self.refused = Some(self.settings.clone());
                ui.ctx().request_repaint();
            }
            if clicked || (enter && ready.is_ready && !ready.is_cut) {
                self.waiting = Some(asked);
                ui.ctx().request_repaint();
            }
            if self.waiting.is_some() && !ready.is_checking {
                self.waiting = None;
                *press = Some(Press::Go);
            }
            let cancel = ui.button("閉じる (Esc)");
            self.other_focused |= cancel.has_focus();
            if cancel.clicked() {
                *press = Some(Press::Cancel);
            }
        });
    }
}

/// Enter を奪う。押しっぱなしの続き（Ctrl+P の前の Enter など）は数えない。
fn take_enter(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| {
        let pressed = i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        });
        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        pressed
    })
}

/// 横に並べて 1 つ選ぶ。どれかにフォーカスがあれば `true`。
fn choices<T: PartialEq + Copy, const N: usize>(
    ui: &mut egui::Ui,
    value: &mut T,
    choices: [(&str, T); N],
) -> bool {
    let mut focused = false;
    for (label, choice) in choices {
        focused |= ui.selectable_value(value, choice, label).has_focus();
    }
    focused
}

fn field_id(name: &str) -> egui::Id {
    egui::Id::new(("print_field", name))
}

/// 文字を打つ欄。読めない間は赤くする。入ったときは中身を全部選び、打てば置き換わる。
fn field(ui: &mut egui::Ui, name: &str, text: &mut String, is_ok: bool) {
    let mut edit = egui::TextEdit::singleline(text)
        .id(field_id(name))
        // Esc は窓が見る。変換を取り消す Esc で、欄から出てしまわない。
        .event_filter(egui::EventFilter {
            horizontal_arrows: true,
            escape: true,
            ..Default::default()
        })
        .desired_width(56.0);
    if !is_ok {
        edit = edit.text_color(ui.visuals().error_fg_color);
    }
    let response = ui.add(edit);
    if response.gained_focus() {
        focus_with_all_selected(ui, field_id(name), text);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
}

/// `text` の数。後ろに `unit`（`mm` など）が付いていてもよい。
fn read_number(text: &str, unit: &str) -> Option<f64> {
    let text = calc::normalize(text).to_lowercase();
    let text = text.trim();
    calc::number(text.strip_suffix(unit).unwrap_or(text))
}

/// 数を打つ欄。計算（`420/2`）も全角も受ける。使える数の間だけ `value` を変える。
fn number(
    ui: &mut egui::Ui,
    (name, unit): (&str, &str),
    text: &mut String,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    problem: &mut Option<String>,
) {
    let read = |text: &str| read_number(text, unit).filter(|v| range.contains(v));
    let is_ok = read(text).is_some();
    field(ui, name, text, is_ok);
    match read(text) {
        Some(v) => *value = v,
        None => {
            *problem = Some(format!(
                "{name}は {}〜{} の数にしてください",
                range.start(),
                range.end()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_may_be_typed_too() {
        for text in ["0.5", "0.5mm", " 0.5 mm ", "０．５ｍｍ", "0.5MM", "1/2mm"] {
            assert_eq!(read_number(text, "mm"), Some(0.5), "{text}");
        }
        assert_eq!(read_number("2部", "部"), Some(2.0));
        for text in ["mm", "", "0.5cm", "2部"] {
            assert_eq!(read_number(text, "mm"), None, "{text}");
        }
    }
}
