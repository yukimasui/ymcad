//! `F1`（`HELP`）で出す、コマンドとキーの一覧。Issue #134、ADR-0072。
//!
//! 中身は、コマンドの表（`tools::COMMANDS`）・説明（`cmdline::command_help`）・キーの表（`shortcuts`）から作る。
//! 一覧を別に書かないので、コマンドやキーを足せば、ここにも出る。言い換え（[`words`]）だけは手で足す。
//!
//! # キーの持ち主（ADR-0035）
//!
//! 図面に重ねて出し、作図は止めない。検索の欄にフォーカスがある間、キーは欄のもので、コマンドラインにも図面にも
//! 届かない。図面を押すと、窓を出したまま、キーはコマンドラインに戻る。どちらでも `Esc` は窓だけを閉じる。
//!
//! `Enter`・`Esc`・`↑`・`↓` は [`HelpWindow::begin_frame`] で先に取り、**効かせるのは欄を描いた後**（同じ
//! フレームに届いた文字を取りこぼさない）。日本語の変換中と、変換を決めたフレームのキーは使わない
//! （[`Ime`]、ADR-0002）。変換中に窓の行や図面を押すと、変換が打ち切られ、残りの知らせはコマンドラインの番に
//! 届く。コマンドラインに未確定の字が入らないよう、ここで捨てる（[`HelpWindow::drop_leftover_ime`]）。

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::cmdline::command_help;
use crate::name_filter::fold;
use crate::ribbon::layout::place_of;
use crate::shortcuts;
use crate::text_editor::{keep_focus_on_clicks, take_keys, HeldKey, Ime, Then};
use crate::tools::{self, CommandSpec};

mod words;

const ID: &str = "help_window";
/// 窓の大きさの上限と、作図領域の端から空ける幅 [px]。
const MAX_SIZE: egui::Vec2 = egui::vec2(660.0, 560.0);
const MARGIN: f32 = 8.0;
/// 名前の列の幅と、列の間 [px]。
const NAME_WIDTH: f32 = 130.0;
const COLUMN_GAP: f32 = 12.0;
/// 行の上下の余白 [px]。
const ROW_PAD: f32 = 4.0;
/// 変換中に欄を離れた後、残りの知らせを捨て続ける時間 [秒]。
const LEFTOVER_IME_SECONDS: f64 = 0.5;

/// 開いている間の状態。
#[derive(Debug, Default)]
pub struct HelpWindow {
    is_open: bool,
    /// 開いた回数。開くたびに欄を新しくする（前に打った文字が `Ctrl+Z` で戻らないように）。
    opened: u32,
    query: String,
    /// 選んでいるコマンドの行。
    selected: Option<usize>,
    then: Then,
    /// 選ぶ行を動かす数。
    steps: i32,
    held: HeldKey,
    /// 欄にフォーカスを置いておくか。窓の外を押すまで。
    wants_focus: bool,
    /// 前のフレームで、欄にフォーカスがあったか。
    is_typing: bool,
    is_composing: bool,
    /// 選んだ行を、見える所まで送るか。
    reveal: bool,
    /// 送る先のまとまり。
    jump: Option<Section>,
    rect: Option<egui::Rect>,
    /// いま出している一覧。ボタンを押している間は、打った文字が変わっても作り直さない（押した行が動いて、
    /// 離したときに別のコマンドが始まる）。
    listing: Option<Listing>,
    /// 行かボタンを押して閉じた時刻と場所。
    closed_by_click: Option<(f64, egui::Pos2)>,
    /// 変換中に欄を離れた。
    leftover_ime: Option<LeftoverIme>,
}

/// 変換中に欄を離れた後に届く、残りの知らせの捨て方。
#[derive(Clone, Copy, Debug)]
struct LeftoverIme {
    until: f64,
    /// 変換を終える知らせが届いたか。その後に始まった変換は、コマンドラインのもの。
    has_ended: bool,
}

/// 窓で選んだもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chosen {
    Command(&'static str),
    /// 切り替えのキー（`shortcuts::SWITCHES`）。
    Switch(KeyboardShortcut),
}

/// 窓の中のまとまり。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Commands,
    Keys,
}

/// キーの一覧の 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeyRow {
    keys: String,
    what: &'static str,
    /// 押したらすること。
    starts: Option<Chosen>,
}

/// 窓に出すもの。
#[derive(Debug, Default)]
struct Listing {
    /// 探した言葉。
    query: String,
    commands: Vec<&'static CommandSpec>,
    keys: Vec<KeyRow>,
}

/// `word` での合い方。小さいほど先に出す。合わなければ `None`。
///
/// 名前や別名をちょうど打ったものを先頭にするのは、コマンドラインの候補と同じ（`P` は PAN）。
fn rank(spec: &CommandSpec, word: &str) -> Option<u8> {
    let name = fold(spec.name);
    let aliases: Vec<String> = spec.aliases.iter().map(|a| fold(a)).collect();
    let others = fold(words::of(spec.name));
    let others: Vec<&str> = others.split_whitespace().collect();
    if name == word || aliases.iter().any(|a| a == word) {
        return Some(0);
    }
    if name.starts_with(word) {
        return Some(1);
    }
    if name.contains(word) || aliases.iter().any(|a| a.contains(word)) {
        return Some(2);
    }
    if others.contains(&word) {
        return Some(3);
    }
    if others.iter().any(|o| o.contains(word)) {
        return Some(4);
    }
    // 「四角形」から「四角」、「角を丸める」から「丸める」。1 文字では、関係の無いものまで合う。
    if others
        .iter()
        .any(|o| o.chars().nth(1).is_some() && word.contains(o))
    {
        return Some(5);
    }
    let texts = [
        Some(spec.summary.to_owned()),
        command_help::description(spec.name).map(str::to_owned),
        shortcuts::command_label(spec.name),
    ];
    let found = texts.into_iter().flatten().any(|t| fold(&t).contains(word));
    found.then_some(6)
}

/// `query` に合うもの。空なら全部。空白で区切った言葉は、全部に合うものだけ。
fn search(typed: &str) -> Listing {
    let query = fold(typed);
    let query: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(u8, &'static CommandSpec)> = tools::COMMANDS
        .iter()
        .filter_map(|spec| {
            let ranks: Option<Vec<u8>> = query.iter().map(|word| rank(spec, word)).collect();
            Some((ranks?.into_iter().max().unwrap_or(0), spec))
        })
        .collect();
    // 同じ順位なら、表の並びのまま。
    hits.sort_by_key(|(rank, _)| *rank);

    let basics = shortcuts::BASICS.iter().map(|(keys, what)| KeyRow {
        keys: (*keys).to_owned(),
        what,
        starts: None,
    });
    let switches = shortcuts::SWITCHES.iter().map(|(key, what)| KeyRow {
        keys: shortcuts::label(key),
        what,
        starts: Some(Chosen::Switch(*key)),
    });
    let mut keys: Vec<KeyRow> = basics.chain(switches).collect();
    if query.is_empty() {
        keys.extend(tools::COMMANDS.iter().filter_map(|spec| {
            Some(KeyRow {
                keys: shortcuts::command_label(spec.name)?,
                what: spec.summary,
                starts: Some(Chosen::Command(spec.name)),
            })
        }));
    } else {
        // コマンドのキーは、上のコマンドの行に出ている。
        keys.retain(|row| {
            let text = fold(&format!("{} {}", row.keys, row.what));
            query.iter().all(|word| text.contains(word))
        });
    }
    Listing {
        query: typed.to_owned(),
        commands: hits.into_iter().map(|(_, spec)| spec).collect(),
        keys,
    }
}

impl HelpWindow {
    /// 開く。もう開いていれば、欄を空にして打ち直せるようにする。
    pub fn open(&mut self, ctx: &egui::Context) {
        *self = Self {
            is_open: true,
            opened: self.opened.wrapping_add(1),
            wants_focus: true,
            held: self.held,
            leftover_ime: self.leftover_ime,
            ..Self::default()
        };
        // このフレームに続けて届いた文字を、コマンドラインに渡さない。
        ctx.memory_mut(|m| m.request_focus(self.field_id()));
        ctx.move_to_top(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new(ID),
        ));
    }

    /// `F1`。
    pub fn toggle(&mut self, ctx: &egui::Context) {
        if self.is_open {
            self.close(ctx);
        } else {
            self.open(ctx);
        }
    }

    /// 開いているか。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// 閉じる。閉じていれば何もしない。
    pub fn close(&mut self, ctx: &egui::Context) {
        if !self.is_open {
            return;
        }
        self.leave_field(ctx);
        self.is_open = false;
        self.rect = None;
        self.listing = None;
    }

    /// 欄を離れる。変換中なら、残りの知らせを捨て始める。
    fn leave_field(&mut self, ctx: &egui::Context) {
        if self.is_composing {
            self.leftover_ime = Some(LeftoverIme {
                until: ctx.input(|i| i.time) + LEFTOVER_IME_SECONDS,
                has_ended: false,
            });
        }
        self.is_typing = false;
        self.is_composing = false;
        ctx.memory_mut(|m| m.surrender_focus(self.field_id()));
    }

    /// 変換中に欄を離れた後、打ち切られた変換の残りを、コマンドラインに渡さない。
    fn drop_leftover_ime(&mut self, ctx: &egui::Context) {
        let Some(mut leftover) = self.leftover_ime.take() else {
            return;
        };
        let is_over = ctx.input_mut(|i| {
            if i.time > leftover.until {
                return true;
            }
            let mut is_over = false;
            i.events.retain(|e| {
                let egui::Event::Ime(ime) = e else {
                    return true;
                };
                let goes_on =
                    matches!(ime, egui::ImeEvent::Preedit { text, .. } if !text.is_empty());
                is_over |= goes_on && leftover.has_ended;
                leftover.has_ended |= !goes_on;
                is_over
            });
            is_over
        });
        if !is_over {
            self.leftover_ime = Some(leftover);
        }
    }

    /// いま押したボタンが、行を押して閉じたクリックの続き（ダブルクリックの 2 回目）か。
    /// 真なら、下の図面の操作に使わない。
    pub fn takes_press(&mut self, ctx: &egui::Context) -> bool {
        let Some((closed_at, closed_pos)) = self.closed_by_click.take() else {
            return false;
        };
        let (delay, dist) = ctx.options(|o| {
            let input = &o.input_options;
            (input.max_double_click_delay, input.max_click_dist)
        });
        let (now, pos) = ctx.input(|i| (i.time, i.pointer.interact_pos()));
        let pos = pos.filter(|p| p.distance(closed_pos) <= dist && now - closed_at <= delay);
        // 3 回続けて押しても、図面に落とさない。
        self.closed_by_click = pos.map(|p| (now, p));
        pos.is_some()
    }

    /// いま描いている窓の矩形（テスト用）。
    #[cfg(test)]
    pub fn rect(&self) -> Option<egui::Rect> {
        self.rect
    }

    /// 欄に打った文字（テスト用）。
    #[cfg(test)]
    pub fn query(&self) -> &str {
        &self.query
    }

    fn field_id(&self) -> egui::Id {
        egui::Id::new((ID, "query", self.opened))
    }

    /// コマンドラインの `begin_frame` より先に呼び、キーを取る。
    ///
    /// `rests` … モーダルか文字の入力欄が出ていて、キーがそちらのものか。
    /// `cmdline_has_keys` … キーの持ち主がコマンドラインで、変換中でもないか。
    pub fn begin_frame(&mut self, ctx: &egui::Context, rests: bool, cmdline_has_keys: bool) {
        self.then = Then::KeepTyping;
        self.steps = 0;
        self.held.ignore_repeats(ctx);
        self.drop_leftover_ime(ctx);
        if !self.is_open || rests {
            return;
        }
        let pressed_at =
            ctx.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.any_pressed()));
        if let Some(at) = pressed_at {
            self.wants_focus = self.rect.is_some_and(|r| r.contains(at));
            if self.is_typing && !self.wants_focus {
                self.leave_field(ctx);
                self.drop_leftover_ime(ctx);
            }
        }
        if !self.is_typing {
            self.is_composing = false;
            let closes =
                cmdline_has_keys && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if closes {
                self.then = Then::Discard;
            }
            return;
        }
        // 行やボタンを押しても、変換が途切れない。
        keep_focus_on_clicks(ctx, true);
        let ime = ctx.input(|i| Ime::read(&i.events, self.is_composing));
        self.is_composing = ime.is_composing;
        if !ime.has_keys {
            self.then = take_keys(ctx);
            let count =
                |i: &mut egui::InputState, key| i.count_and_consume_key(Modifiers::NONE, key);
            let (down, up) = ctx.input_mut(|i| (count(i, Key::ArrowDown), count(i, Key::ArrowUp)));
            self.steps = i32::try_from(down).unwrap_or(0) - i32::try_from(up).unwrap_or(0);
        }
        // 1 行の欄は、`Enter` でフォーカスを手放す。変換を決めた `Enter` も、欄には渡さない。
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter | Key::Escape | Key::Tab,
                        pressed: true,
                        ..
                    }
                )
            });
        });
    }

    /// 開いていれば、`canvas` に重ねて描く。行を選んだら、窓を閉じて、選んだものを返す。
    ///
    /// `active` … 実行中のコマンド。`rests` … [`Self::begin_frame`] と同じ。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: egui::Rect,
        active: Option<&str>,
        rests: bool,
    ) -> Option<Chosen> {
        if !self.is_open {
            return None;
        }
        let then = std::mem::take(&mut self.then);
        if then == Then::Discard {
            self.held.hold(then);
            self.close(ctx);
            ctx.request_repaint();
            return None;
        }
        let size = MAX_SIZE.min(canvas.size() - egui::Vec2::splat(MARGIN * 2.0));
        // 描いている図面を隠しにくいよう、右に寄せ、高さは中身に合わせる。
        let place = egui::pos2(canvas.right() - MARGIN - size.x, canvas.top() + MARGIN);
        let mut chosen = None;
        let area = egui::Area::new(egui::Id::new(ID))
            .order(egui::Order::Foreground)
            .fixed_pos(place)
            .movable(false)
            .sense(egui::Sense::click())
            .fade_in(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style());
                let inner = size - frame.total_margin().sum();
                frame.show(ui, |ui| {
                    ui.set_width(inner.x);
                    ui.set_max_height(inner.y);
                    ui.add_enabled_ui(!rests, |ui| {
                        chosen = self.contents(ui, active, then == Then::Confirm);
                    });
                });
            });
        self.rect = Some(area.response.rect);
        if chosen.is_some() {
            self.held.hold(then);
            if then != Then::Confirm {
                self.note_click(ctx);
            }
            self.close(ctx);
            ctx.request_repaint();
        }
        chosen
    }

    /// 行かボタンを押して閉じることを覚える。
    fn note_click(&mut self, ctx: &egui::Context) {
        self.closed_by_click = ctx.input(|i| Some((i.time, i.pointer.interact_pos()?)));
    }

    /// 窓の中身。`confirmed` … `Enter` を押したか。
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        active: Option<&str>,
        confirmed: bool,
    ) -> Option<Chosen> {
        let mut closes = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                closes = small_button(ui, "閉じる").clicked();
                for (section, name) in
                    [(Section::Keys, "キー ↓"), (Section::Commands, "コマンド ↑")]
                {
                    if small_button(ui, name).clicked() {
                        self.jump = Some(section);
                    }
                }
                self.field(ui);
            });
        });
        let is_pressing = ui.input(|i| {
            i.pointer.primary_down() || i.pointer.button_released(egui::PointerButton::Primary)
        });
        let shown = self.listing.take();
        let shown = shown.filter(|shown| is_pressing || shown.query == self.query);
        let listing = shown.unwrap_or_else(|| search(&self.query));
        let count = listing.commands.len();
        if self.steps != 0 && count > 0 {
            let last = i32::try_from(count - 1).unwrap_or(i32::MAX);
            // 何も選んでいないときの ↓ は、先頭から。
            let from = self.selected.map_or(-1, |i| i32::try_from(i).unwrap_or(0));
            let to = from.saturating_add(self.steps).clamp(0, last);
            self.selected = usize::try_from(to).ok();
            self.reveal = true;
        }
        ui.add_space(2.0);
        let footer = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt(self.opened)
            .auto_shrink([false, true])
            .max_height((ui.available_height() - footer).max(0.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                clicked = self.rows(ui, &listing, active, is_pressing);
            });
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "↑ ↓ と Enter か、行を押すと始まる · Esc で閉じる · 窓の外は図面の操作",
                )
                .color(ui.visuals().weak_text_color()),
            )
            .selectable(false)
            .truncate(),
        );
        if closes {
            self.note_click(ui.ctx());
            self.close(ui.ctx());
            ui.ctx().request_repaint();
            return None;
        }
        let entered = self.selected.filter(|_| confirmed);
        let entered = entered
            .and_then(|i| listing.commands.get(i))
            .map(|c| Chosen::Command(c.name));
        self.listing = Some(listing);
        entered.or(clicked)
    }

    /// 検索の欄。
    fn field(&mut self, ui: &mut egui::Ui) {
        let id = self.field_id();
        let before = self.query.clone();
        let filter = egui::EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true, // 変換を取り消す `Esc` で、フォーカスを外さない。
        };
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id(id)
                .event_filter(filter)
                .hint_text("探す（例: 丸、寸法、C、F8）")
                .desired_width(f32::INFINITY),
        );
        if self.wants_focus && ui.is_enabled() && !ui.memory(|m| m.has_focus(id)) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        self.is_typing = ui.memory(|m| m.has_focus(id));
        if self.query != before {
            // 何も打っていなければ選ばない。開いてすぐの `Enter` で、先頭のコマンドが始まらない。
            self.selected = (!self.query.trim().is_empty()).then_some(0);
            self.reveal = true;
        }
    }

    /// 一覧。押されたコマンドを返す。
    fn rows(
        &mut self,
        ui: &mut egui::Ui,
        listing: &Listing,
        active: Option<&str>,
        is_pressing: bool,
    ) -> Option<Chosen> {
        let jump = self.jump.take();
        // 押している間は送らない。押した行が、離す前に動く。
        let reveal = !is_pressing && std::mem::take(&mut self.reveal);
        let mut clicked = None;
        let active = active.and_then(tools::lookup);
        if let Some(spec) = active.filter(|_| listing.query.trim().is_empty()) {
            heading(ui, "いま使っているコマンド");
            command_row(ui, spec, false, false);
        }
        if listing.commands.is_empty() && listing.keys.is_empty() {
            ui.add_space(ROW_PAD);
            ui.label("見つかりません。別の言い方か、短い言葉で探してください");
            return None;
        }
        if !listing.commands.is_empty() {
            let title = heading(ui, "コマンド");
            if jump == Some(Section::Commands) {
                title.scroll_to_me(Some(egui::Align::TOP));
            }
        }
        for (i, spec) in listing.commands.iter().enumerate() {
            let is_selected = self.selected == Some(i);
            let row = command_row(ui, spec, is_selected, true);
            let row = match place_of(spec.name) {
                Some(place) => row.on_hover_text(format!("リボン: {place}")),
                None => row,
            };
            if is_selected && reveal {
                row.scroll_to_me(None);
            }
            if row.clicked() {
                clicked = Some(Chosen::Command(spec.name));
            }
        }
        if !listing.keys.is_empty() {
            let title = heading(ui, "キー");
            if jump == Some(Section::Keys) {
                title.scroll_to_me(Some(egui::Align::TOP));
            }
        }
        for row in &listing.keys {
            if key_row(ui, row).clicked() {
                clicked = row.starts;
            }
        }
        clicked
    }
}

/// フォーカスを取らないボタン。押した後も、続けて打てる。
fn small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text).sense(egui::Sense::CLICK))
}

/// まとまりの見出し。
fn heading(ui: &mut egui::Ui, title: &str) -> egui::Response {
    ui.add_space(6.0);
    let text = egui::RichText::new(title).strong();
    let response = ui.add(egui::Label::new(text).selectable(false));
    ui.separator();
    response
}

/// 1 行ぶんの場所を取り、地を塗る。`label` は読み上げ用。
fn row_space(
    ui: &mut egui::Ui,
    height: f32,
    is_selected: bool,
    starts: bool,
    label: &str,
) -> (egui::Rect, egui::Response) {
    let sense = if starts {
        egui::Sense::CLICK
    } else {
        egui::Sense::hover()
    };
    let size = egui::vec2(ui.available_width(), height + ROW_PAD * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let visuals = ui.visuals();
    if is_selected {
        let fill = visuals.selection.bg_fill.gamma_multiply(0.5);
        ui.painter().rect_filled(rect, 3.0, fill);
    } else if starts && response.hovered() {
        let fill = visuals.widgets.hovered.weak_bg_fill;
        ui.painter().rect_filled(rect, 3.0, fill);
    }
    let kind = if starts {
        egui::WidgetType::Button
    } else {
        egui::WidgetType::Label
    };
    response.widget_info(|| egui::WidgetInfo::labeled(kind, true, label));
    let response = if starts {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    (rect.shrink2(egui::vec2(6.0, ROW_PAD)), response)
}

/// `at` に 1 行で書く。`width` を超えたら「…」にする。
fn write(ui: &egui::Ui, at: egui::Pos2, width: f32, text: egui::RichText, color: egui::Color32) {
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width.max(0.0),
        egui::TextStyle::Body,
    );
    ui.painter().galley(at, galley, color);
}

/// コマンドの行。左に名前と別名、中に説明と使い方の流れ、右にキー。
fn command_row(
    ui: &mut egui::Ui,
    spec: &CommandSpec,
    is_selected: bool,
    starts: bool,
) -> egui::Response {
    let help = command_help::description(spec.name).unwrap_or(spec.summary);
    let (lead, flow) = help.split_once('\n').unwrap_or((help, ""));
    let line = ui.text_style_height(&egui::TextStyle::Body);
    let label = format!("{}: {lead}", spec.name);
    let (rect, response) = row_space(ui, line * 2.0, is_selected, starts, &label);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let (strong, weak) = (ui.visuals().strong_text_color(), ui.visuals().text_color());
    let text = |t: &str| egui::RichText::new(t);
    let second = egui::vec2(0.0, line);
    let name = text(spec.name).monospace();
    write(ui, rect.min, NAME_WIDTH, name, strong);
    let aliases = text(&spec.alias_text()).monospace().small();
    write(ui, rect.min + second, NAME_WIDTH, aliases, weak);

    let mut right = rect.right();
    if let Some(keys) = shortcuts::command_label(spec.name) {
        let galley = egui::WidgetText::from(text(&keys).monospace()).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        right -= galley.size().x;
        ui.painter()
            .galley(egui::pos2(right, rect.top()), galley, strong);
        right -= COLUMN_GAP;
    }
    let middle = rect.min + egui::vec2(NAME_WIDTH + COLUMN_GAP, 0.0);
    write(ui, middle, right - middle.x, text(lead), strong);
    write(
        ui,
        middle + second,
        rect.right() - middle.x,
        text(flow),
        weak,
    );
    response
}

/// キーの行。
fn key_row(ui: &mut egui::Ui, row: &KeyRow) -> egui::Response {
    let line = ui.text_style_height(&egui::TextStyle::Body);
    let label = format!("{}: {}", row.keys, row.what);
    let (rect, response) = row_space(ui, line, false, row.starts.is_some(), &label);
    if ui.is_rect_visible(rect) {
        let strong = ui.visuals().strong_text_color();
        let keys = egui::RichText::new(&row.keys).monospace();
        // `Ctrl+Y / Ctrl+Shift+Z` が入る幅。
        let width = NAME_WIDTH + 50.0;
        write(ui, rect.min, width, keys, strong);
        let at = rect.min + egui::vec2(width + COLUMN_GAP, 0.0);
        let what = egui::RichText::new(row.what);
        write(ui, at, rect.right() - at.x, what, ui.visuals().text_color());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(query: &str) -> Vec<&'static str> {
        search(query).commands.iter().map(|c| c.name).collect()
    }

    /// コマンドの表・キーの表にあるものが、全部、一覧に出る。
    #[test]
    fn every_command_and_every_key_is_listed() {
        let listing = search("");
        let listed: Vec<&str> = listing.commands.iter().map(|c| c.name).collect();
        let table: Vec<&str> = tools::COMMANDS.iter().map(|c| c.name).collect();
        assert_eq!(listed, table);

        let shown: Vec<&str> = listing
            .keys
            .iter()
            .flat_map(|row| row.keys.split(" / "))
            .collect();
        for key in shortcuts::all() {
            let label = shortcuts::label(&key);
            assert!(shown.contains(&label.as_str()), "{label} が一覧に無い");
        }
    }

    #[test]
    fn other_words_find_the_command() {
        for query in [
            "丸",
            "まる",
            "マル",
            "ﾏﾙ",
            "円",
            "circle",
            "ＣＩＲＣＬＥ",
            "c",
        ] {
            assert_eq!(names(query)[0], "CIRCLE", "{query}");
        }
        for (query, name) in [
            ("四角", "RECTANGLE"),
            ("消す", "ERASE"),
            ("フィレット", "FILLET"),
            ("長さ 測る", "DIST"),
            ("ctrl+z", "UNDO"),
        ] {
            assert!(names(query).contains(&name), "{query}: {:?}", names(query));
        }
        // 言い換えより長い言葉でも合う。
        for (query, name) in [
            ("線を引く", "LINE"),
            ("四角形", "RECTANGLE"),
            ("角を丸める", "FILLET"),
            ("平行線", "OFFSET"),
            ("もどる", "UNDO"),
            ("おわる", "QUIT"),
            ("やりなおし", "REDO"),
            ("全部選ぶ", "SELECTALL"),
            ("結合", "JOIN"),
            ("印刷", "PRINT"),
            ("レイヤを隠す", "LAYOFF"),
        ] {
            assert_eq!(
                names(query).first(),
                Some(&name),
                "{query}: {:?}",
                names(query)
            );
        }
        // やりたいことの言葉。似たコマンドが先でもよいが、上の 3 つに入る。
        for (name, queries) in [
            (
                "ROTATE",
                ["傾き", "まっすぐ", "まっすぐにする", "水平にする", "傾ける"],
            ),
            (
                "ALIGN",
                [
                    "沿わせる",
                    "傾き",
                    "壁に沿わせる",
                    "そろえる",
                    "向きを合わせる",
                ],
            ),
            ("ARRAY", ["等間隔", "並べる", "円形", "繰り返す", "縦横"]),
            ("COPY", ["等間隔", "増やす", "複写", "コピー", "複製"]),
            (
                "MATCHPROP",
                ["見た目", "同じ色", "色を合わせる", "書式", "揃える"],
            ),
            (
                "JOIN",
                [
                    "つなげる",
                    "くっつける",
                    "すき間",
                    "一本にする",
                    "線をつなぐ",
                ],
            ),
            ("BREAK", ["穴", "途中を消す", "切れ目", "分割", "線を切る"]),
            (
                "LENGTHEN",
                ["長くする", "短くする", "縮める", "長さを変える", "ちぢめる"],
            ),
            (
                "POLYGON",
                ["六角形", "三角形", "多角形", "正六角形", "ナット"],
            ),
            ("EXPORT", ["画像", "書き出す", "png", "svg", "画像で保存"]),
            ("LIST", ["調べる", "情報", "合計", "長さを調べる", "面積"]),
        ] {
            for query in queries {
                let found = names(query);
                assert!(
                    found.iter().take(3).any(|n| *n == name),
                    "{query}: {found:?}"
                );
            }
        }
        assert_eq!(names("等間隔")[..2], ["ARRAY", "COPY"]);
        assert!(names("まったく無い言葉").is_empty());
        let keys = search("直交").keys;
        assert!(keys.iter().any(|row| row.keys == "F8"));
    }

    /// 並びは、ちょうどの名前と別名 → 名前の先頭 → 名前の中と別名 → 言い換え → 説明。
    #[test]
    fn closer_matches_come_first() {
        assert_eq!(names("p")[0], "PAN", "別名ちょうど。コマンドラインと同じ");
        for query in ["p", "co", "l", "dim", "円"] {
            let word = fold(query);
            let ranks: Vec<u8> = search(query)
                .commands
                .iter()
                .filter_map(|spec| rank(spec, &word))
                .collect();
            assert!(ranks.is_sorted(), "{query}: {ranks:?}");
        }
    }
}
