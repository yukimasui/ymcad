//! 文字を打つ入力欄（`TEXT`・`TEXTEDIT`、Issue #10、ADR-0058）。
//!
//! 打っている文字は [`TextEntry`]（ツールの中）で、ここはその中身を egui の `TextEdit` で書き換える
//! だけ。図面に置くのは `Session` を通す。図面の上の仮の形は作図領域（`app.rs`）が描く。
//!
//! # キーの持ち主（ADR-0035）
//!
//! 開いている間、コマンドラインはモーダルが出ているときと同じく休ませ、図面への操作のキー（F8・
//! `Delete`・`Ctrl+Z` など）も効かせない。`Enter`・`Esc` は、`TextEdit` に渡る前に
//! [`TextEditor::begin_frame`] で取り、**効かせるのは欄を描いた後**（同じフレームに届いた文字を
//! 取りこぼさない）。
//!
//! # 日本語入力
//!
//! 未確定の文字も `TextEdit` は中身へ直に書く（ADR-0002）。変換中は `Enter`・`Esc` を取らず
//! （IME のもの）、外側のクリックでも確定しない。変換を確定した `Enter` は、`Commit` と同じフレームに
//! 届いても使わない。変換を終えた後も空の `Preedit` を送り続ける環境があるので、中身のある知らせだけを
//! IME のものと数える（[`Ime`]）。変換中にフォーカスを失うと未確定の文字の行き先が無くなるので、開いている間は
//! 「外側のクリックでフォーカスを外す」egui の動きを止める。欄の場所も変換中は動かさない
//! （IME の候補の窓が跳ねる）。

use cad_core::geom::tolerance::wrap_signed;
use cad_core::geom::Point2;
use cad_core::text::TextAlign;
use cad_core::{Document, Text};
use egui::text::{CCursor, CCursorRange};
use egui::{Key, Modifiers};

use crate::properties::fmt_compact;
use crate::properties_edit::{display_deg, parse_number, read_value};
use crate::session::Session;
use crate::tools::text::{TextEntry, ALIGNS};
use crate::tools::Immediate;
use crate::viewport::Viewport;

/// 欄の幅 [px]。
const WIDTH: f32 = 330.0;
/// 打つ欄の高さの上限 [px]。超えたら中でスクロールする。
pub const MAX_FIELD_HEIGHT: f32 = 150.0;
/// 文字の枠と欄の間 [px]。
const GAP: f32 = 12.0;
/// 角度のドラッグの速さ [度/px]。
const ANGLE_STEP: f64 = 0.5;
/// 高さと折り返しの幅のドラッグの速さ（値に対する割合）。
const LENGTH_STEP: f64 = 0.01;
/// 揃えの 1 マスの大きさ [px]。
const CELL: f32 = 13.0;
/// 図面でよく使う、キーボードから打ちにくい文字。
const SYMBOLS: [&str; 12] = ["φ", "°", "±", "×", "㎡", "㎜", "□", "①", "②", "③", "④", "⑤"];
/// 欄の下に出すキーの案内。
pub const KEYS: &str = "Enter 確定 · Shift+Enter 改行 · Esc 取り消し";

/// 直している文字の中身が空のとき、[`KEYS`] の代わりに出す案内。
const KEPT_IF_BLANK: &str = "空なら元のまま（消すのは Delete）";
/// 画面でこれより低い文字 [px] は、読めないと注意する。
const MIN_READABLE_PX: f64 = 4.0;

/// このフレームで、欄を描いた後にすること。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Then {
    #[default]
    KeepTyping,
    Confirm,
    Discard,
}

/// 数値の欄で変えられる値。`Esc` で戻すために控える。
type Values = (f64, f64, Option<f64>);

/// 入力欄の状態。打っている文字は持たない。
#[derive(Debug, Default)]
pub struct TextEditor {
    /// いま開いている欄の番号（[`Session::entries_opened`]）。変わったら、別の文字を打ち始めた。
    opened: u64,
    then: Then,
    held: HeldKey,
    /// 前のフレームに描いた場所。閉じている間は `None`。
    rect: Option<egui::Rect>,
    /// 文字の枠のどちら側に出しているか。
    side: Side,
    /// 数値の欄を打っているか。
    in_values: bool,
    /// 数値の欄で日本語の変換中か。文字の側の「変換中」とは別（混ぜると、フォーカスが文字の欄へ移る）。
    values_composing: bool,
    /// 数値の欄を打ち始める前の値。
    values: Option<Values>,
    /// 数値を元に戻し続ける残りのフレーム数。`DragValue` は `Esc` の次のフレームで打ちかけを値にする
    /// （ADR-0041）。
    reverting: u8,
    /// 変換中に、利用者がほかの入力欄へ移った。フォーカスを取り返さない。
    left: bool,
}

/// 欄を出す側。いま打っている行を隠さない。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Side {
    #[default]
    Below,
    Above,
    Right,
    Left,
}

/// 欄を閉じたキー。離すまで、押しっぱなしの繰り返しを捨てる（コマンドの終了やもう一度の実行に
/// なってしまう）。
#[derive(Clone, Copy, Debug, Default)]
pub struct HeldKey(Option<Key>);

impl HeldKey {
    /// 欄を閉じたキーを覚える。
    pub fn hold(&mut self, then: Then) {
        self.0 = match then {
            Then::KeepTyping => return,
            Then::Confirm => Some(Key::Enter),
            Then::Discard => Some(Key::Escape),
        };
    }

    /// 覚えたキーの繰り返しを捨てる。フレームの最初に、ほかの誰もキーを見ていないうちに呼ぶ。
    pub fn ignore_repeats(&mut self, ctx: &egui::Context) {
        let Some(held) = self.0 else {
            return;
        };
        let is_down = ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(e, egui::Event::Key { key, pressed: true, repeat: true, .. } if *key == held)
            });
            i.key_down(held)
        });
        if !is_down {
            self.0 = None;
        }
    }
}

impl TextEditor {
    /// 欄の場所。
    #[cfg(test)]
    #[must_use]
    pub fn rect(&self) -> Option<egui::Rect> {
        self.rect
    }

    /// 打つ欄の ID。
    #[must_use]
    pub fn field_id(&self) -> egui::Id {
        // 開くたびに変える。同じだと、`Ctrl+Z` で前に打った文字が出てくる。
        egui::Id::new(("text_editor_field", self.opened))
    }

    /// フレームの最初（ほかの誰もキーを見ていないうち）に呼ぶ。キーを取り、変換中かを決める。
    ///
    /// `canvas` … 作図領域。そこより外（リボン・パネルなど）を押したら、押したものが働く前に確定する。
    /// `undo_buttons` … 元に戻す・やり直すのボタン。欄の中で効かせるので、押しても確定しない。
    pub fn begin_frame(
        &mut self,
        ctx: &egui::Context,
        session: &mut Session,
        doc: &mut Document,
        canvas: egui::Rect,
        undo_buttons: egui::Rect,
        modal: bool,
    ) {
        self.then = Then::KeepTyping;
        self.held.ignore_repeats(ctx);
        keep_focus_on_clicks(ctx, session.text_entry().is_some());
        if session.entries_opened() != self.opened {
            *self = Self {
                opened: session.entries_opened(),
                held: self.held,
                ..Self::default()
            };
        }
        let Some(entry) = session.text_entry_mut() else {
            self.rect = None;
            return;
        };
        if modal {
            return;
        }
        let was_composing = if self.in_values {
            self.values_composing
        } else {
            entry.is_composing()
        };
        let ime = ctx.input_mut(|i| {
            i.events.iter_mut().for_each(clean);
            Ime::read(&i.events, was_composing)
        });
        self.values_composing = self.in_values && ime.is_composing;
        if self.in_values {
            if ime.has_keys {
                // 変換を決めた `Enter` で数値の欄を閉じない。次の `Enter` が、文字の確定になってしまう。
                ctx.input_mut(|i| {
                    i.events.retain(|e| {
                        !matches!(
                            e,
                            egui::Event::Key {
                                key: Key::Enter,
                                pressed: true,
                                ..
                            }
                        )
                    });
                });
            } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.reverting = 3;
            }
        } else if !self.left {
            entry.set_composing(ime.is_composing);
            if !ime.has_keys {
                self.then = take_keys(ctx);
            }
        }

        let pressed_at = ctx.input(|i| {
            let pressed = i.pointer.button_pressed(egui::PointerButton::Primary)
                || i.pointer.button_pressed(egui::PointerButton::Secondary);
            i.pointer.interact_pos().filter(|_| pressed)
        });
        let is_outside = |pos: egui::Pos2| {
            !canvas.contains(pos)
                && !self.rect.is_some_and(|r| r.contains(pos))
                && !undo_buttons.contains(pos)
        };
        // 置けない形なら、押したものが断る（`Session::refuse_unplaceable`）。理由は欄に出ている。
        let can_place = session.text_entry().is_some_and(|e| e.problem().is_none());
        if can_place && pressed_at.is_some_and(is_outside) {
            session.finish_typing(doc);
        }
    }

    /// 欄を描き、確定・取り消しを効かせる。作図領域とコマンドラインを描いた後に呼ぶ。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        session: &mut Session,
        doc: &mut Document,
        viewport: &Viewport,
        modal: bool,
    ) {
        if session.text_entry().is_some() && session.entries_opened() != self.opened {
            // このフレームのクリックやコマンドで開いた。
            *self = Self {
                opened: session.entries_opened(),
                held: self.held,
                ..Self::default()
            };
        }
        let undo = session.take_undo_in_field();
        let Some(entry) = session.text_entry_mut() else {
            self.rect = None;
            return;
        };
        if let Some(undo) = undo {
            self.press_undo(ctx, undo);
        }
        let before = entry.text.clone();
        self.draw(ctx, entry, viewport, modal);
        entry.settle();
        if entry.text != before {
            // 仮の形は、もう描き終えた作図領域にある。
            ctx.request_repaint();
        }
        let then = std::mem::take(&mut self.then);
        match then {
            Then::KeepTyping => return,
            Then::Confirm => session.finish_typing(doc),
            Then::Discard => session.discard_typing(doc),
        }
        self.held.hold(then);
        ctx.request_repaint();
    }

    /// ボタンの元に戻す・やり直すを、打つ欄へ `Ctrl+Z`・`Ctrl+Y` として渡す。
    fn press_undo(&mut self, ctx: &egui::Context, undo: Immediate) {
        let key = match undo {
            Immediate::Redo => Key::Y,
            _ => Key::Z,
        };
        ctx.memory_mut(|m| m.request_focus(self.field_id()));
        ctx.input_mut(|i| {
            i.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL | Modifiers::COMMAND,
            });
        });
    }

    fn draw(
        &mut self,
        ctx: &egui::Context,
        entry: &mut TextEntry,
        viewport: &Viewport,
        modal: bool,
    ) {
        let canvas = viewport.rect();
        let is_composing = entry.is_composing();
        let place = match self.rect {
            Some(rect) if is_composing => rect.min,
            last => self.place(entry.frame(), viewport, last.map(|r| r.size())),
        };
        let id = egui::Id::new("text_editor");
        let area = || {
            egui::Area::new(id)
                .order(egui::Order::Foreground)
                .fixed_pos(place)
                .constrain_to(canvas)
                .fade_in(false)
        };
        // 初めて出す `Area` は、大きさを測るために 1 フレーム見えない。空で済ませておく。
        if egui::AreaState::load(ctx, id).is_none() {
            area().show(ctx, |_| {});
        }
        let field = self.field_id();
        let shown = area().show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(WIDTH.min(canvas.width() - 2.0 * GAP));
                ui.spacing_mut().item_spacing.y = 5.0;
                let tools_work = !modal && !is_composing;
                let tools = ui.add_enabled_ui(tools_work, |ui| {
                    let changeable = !entry.is_bound;
                    // 揃えの 9 マスは 2 行ぶんの高さがあるので、数値と記号の右に置く。
                    ui.horizontal_top(|ui| {
                        let left = ui.available_width() - 3.0 * CELL - GAP;
                        ui.vertical(|ui| {
                            ui.set_width(left);
                            self.in_values = ui
                                .add_enabled_ui(changeable, |ui| values(ui, &mut entry.text))
                                .inner;
                            if let Some(symbol) = symbol_buttons(ui) {
                                insert(ui.ctx(), field, &mut entry.text.content, symbol);
                            }
                        });
                        ui.add_enabled_ui(changeable, |ui| {
                            if let Some(align) = align_grid(ui, Some(entry.text.align)) {
                                entry.pick_align(align);
                            }
                        });
                    });
                });
                if tools.response.contains_pointer() && entry.is_bound {
                    tools
                        .response
                        .on_hover_text("コンポーネントの式で決まる値があるので、中身だけ直せます");
                }
                egui::ScrollArea::vertical()
                    .max_height(MAX_FIELD_HEIGHT)
                    .show(ui, |ui| {
                        multiline(&mut entry.text.content, field)
                            .hint_text("文字を入力")
                            .interactive(!modal)
                            .show(ui);
                    });
                // 理由が出入りしても高さが変わらないように、案内と同じ行に出す。
                if let Some(why) = entry.problem() {
                    ui.colored_label(ui.visuals().error_fg_color, why);
                } else if entry.target().is_some() && entry.is_blank() && !is_composing {
                    ui.weak(egui::RichText::new(KEPT_IF_BLANK).small());
                } else if let Some(warning) = size_warning(entry, viewport) {
                    let warning = egui::RichText::new(warning).small();
                    ui.colored_label(ui.visuals().warn_fg_color, warning);
                } else if let Some(name) = entry.command_lookalike() {
                    let note = format!("Enter で文字になります（{name} は Esc → Enter の後で）");
                    let note = egui::RichText::new(note).small();
                    ui.colored_label(ui.visuals().warn_fg_color, note);
                } else {
                    ui.weak(egui::RichText::new(KEYS).small());
                }
            });
        });
        self.rect = Some(shown.response.rect);
        self.follow_focus(ctx, entry, field, modal);
        self.keep_values(&mut entry.text);
    }

    /// 欄の左上。文字の枠のすぐ下、入らなければ上、右、左の順。
    fn place(
        &mut self,
        frame: [Point2; 4],
        viewport: &Viewport,
        last_size: Option<egui::Vec2>,
    ) -> egui::Pos2 {
        let canvas = viewport.rect();
        let size = last_size.unwrap_or(egui::vec2(WIDTH + GAP, 160.0));
        let on_screen = frame.map(|p| viewport.model_to_screen(p));
        let frame = egui::Rect::from_points(&on_screen);
        if !frame.is_finite() {
            return canvas.min;
        }
        let gap = egui::Vec2::splat(GAP);
        let corner = |side| match side {
            Side::Below => egui::pos2(frame.left(), frame.bottom() + gap.y),
            Side::Above => egui::pos2(frame.left(), frame.top() - gap.y - size.y),
            Side::Right => egui::pos2(frame.right() + gap.x, frame.top()),
            Side::Left => egui::pos2(frame.left() - gap.x - size.x, frame.top()),
        };
        let fits = |side: &Side| {
            let at = corner(*side);
            match side {
                Side::Below => at.y + size.y <= canvas.bottom(),
                Side::Above => at.y >= canvas.top(),
                Side::Right => at.x + size.x <= canvas.right(),
                Side::Left => at.x >= canvas.left(),
            }
        };
        // 行が増えるたびに跳ねないように、いまの側に入る間はそのままにする。
        if !fits(&self.side) {
            let sides = [Side::Below, Side::Above, Side::Right, Side::Left];
            match sides.into_iter().find(fits) {
                Some(side) => self.side = side,
                // 画面いっぱいの文字。行は下へ増えるので、上の端に寄せる。
                None => return canvas.min,
            }
        }
        corner(self.side)
    }

    /// キーを、打つ欄か数値の欄に届ける。
    fn follow_focus(
        &mut self,
        ctx: &egui::Context,
        entry: &mut TextEntry,
        field: egui::Id,
        modal: bool,
    ) {
        if modal {
            self.in_values = false;
            return;
        }
        let focused = ctx.memory(|m| m.focused());
        if focused == Some(field) {
            self.left = false;
        } else if entry.is_composing() && focused.is_some() {
            // 変換中に、パネルの入力欄をクリックした。続きも取り消しももう届かない。打った文字が消えない
            // ように、見えているとおりに残す。
            entry.adopt_preedit();
            self.left = true;
        } else if !self.in_values && (!self.left || focused.is_none()) {
            // 変換中に移った先の欄を離れたら、続きが打てるように取り返す。
            self.left = false;
            ctx.memory_mut(|m| m.request_focus(field));
        }
    }

    /// 数値の欄の `Esc` で、打ち始める前の値へ戻す。
    fn keep_values(&mut self, text: &mut Text) {
        if self.reverting > 0 {
            self.reverting -= 1;
            if let Some((height, rotation, wrap)) = self.values {
                (text.height, text.rotation, text.wrap_width) = (height, rotation, wrap);
            }
        } else if !self.in_values {
            self.values = Some((text.height, text.rotation, text.wrap_width));
        }
    }
}

/// 打つ欄を開いている間だけ、クリックでフォーカスが外れないようにする（パン・道具のボタンの後も
/// 続けて打てる。変換が途切れない）。
pub fn keep_focus_on_clicks(ctx: &egui::Context, typing: bool) {
    use egui::SurrenderFocusOn;
    let want = if typing {
        SurrenderFocusOn::Never
    } else {
        SurrenderFocusOn::default()
    };
    if ctx.options(|o| o.input_options.surrender_focus_on) != want {
        ctx.options_mut(|o| o.input_options.surrender_focus_on = want);
    }
}

/// 文字の中身を打つ欄。`Shift+Enter` で改行する（`Enter` は [`take_keys`] で先に取る）。
pub fn multiline(content: &mut String, id: egui::Id) -> egui::TextEdit<'_> {
    egui::TextEdit::multiline(content)
        .id(id)
        .desired_rows(1)
        .desired_width(f32::INFINITY)
        .return_key(egui::KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
        .event_filter(egui::EventFilter {
            // `Esc` は IME の取り消しのこともある。フォーカスは外さない。
            escape: true,
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
        })
}

/// 図形にできない文字を除く。`TextEdit` は、貼り付けた文字列のタブや制御文字をそのまま入れる。
pub fn clean(event: &mut egui::Event) {
    let (egui::Event::Paste(text)
    | egui::Event::Text(text)
    | egui::Event::Ime(egui::ImeEvent::Commit(text))) = event
    else {
        return;
    };
    if text.chars().any(|c| c.is_control() && c != '\n') {
        *text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', " ")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect();
    }
}

/// このフレームの IME の様子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ime {
    /// このフレームの知らせの後で、変換中か。
    pub is_composing: bool,
    /// このフレームの `Enter`・`Esc` は IME のものか。
    pub has_keys: bool,
}

impl Ime {
    /// `was_composing` … 前のフレームで変換中だったか。
    ///
    /// 変換中でないときの空の `Preedit` は数えない。GNOME の Wayland で fcitx5 を使うと、変換を終えた後も
    /// 届き続けることがあり（`cmdline/keys.rs`）、数えるとその間 `Enter` も `Esc` も効かなくなる。
    pub fn read(events: &[egui::Event], was_composing: bool) -> Self {
        let mut ime = Self {
            is_composing: was_composing,
            has_keys: was_composing,
        };
        for event in events {
            let egui::Event::Ime(event) = event else {
                continue;
            };
            let (text, is_composing) = match event {
                // 変換中の空の Preedit は、変換の取り消し。
                egui::ImeEvent::Preedit { text, .. } => (text, !text.is_empty()),
                egui::ImeEvent::Commit(text) => (text, false),
                _ => continue,
            };
            ime.is_composing = is_composing;
            ime.has_keys |= !text.is_empty();
        }
        ime
    }
}

/// 打つ欄の `Enter`・`Esc`・`Tab` を取る。`Shift+Enter`（改行）は残す。
pub fn take_keys(ctx: &egui::Context) -> Then {
    let mut then = Then::KeepTyping;
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            match key {
                Key::Enter if !modifiers.shift => {
                    // 欄を開いた `Enter` の押しっぱなしで、そのまま確定しない。
                    if !repeat {
                        then = Then::Confirm;
                    }
                    false
                }
                Key::Escape => {
                    if !repeat {
                        then = Then::Discard;
                    }
                    false
                }
                Key::Tab => false,
                _ => true,
            }
        });
    });
    then
}

/// 新しく置く文字が、画面で読めない大きさなら、その注意。前に決めた高さは、大きさの違う図面でも使う。
fn size_warning(entry: &TextEntry, viewport: &Viewport) -> Option<String> {
    let px = entry.text.height / viewport.px_to_model_len(1.0);
    let how = if px < MIN_READABLE_PX {
        "小さく"
    } else if px > f64::from(viewport.rect().height()) / 2.0 {
        "大きく"
    } else {
        return None;
    };
    let height = fmt_compact(entry.text.height);
    entry
        .target()
        .is_none()
        .then(|| format!("この表示では{how}見えます。上の「高さ」（{height}）で変えられます"))
}

/// 高さ・角度・折り返しの幅。数値の欄を打っているかを返す。
fn values(ui: &mut egui::Ui, text: &mut Text) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().interact_size.x = 46.0;
        let mut typing = false;
        let mut value = |ui: &mut egui::Ui, name: &str, hint: &str, drag: egui::DragValue<'_>| {
            ui.label(name);
            let response = ui.add(drag).on_hover_text(hint);
            typing |= response.has_focus();
            response.changed()
        };

        let mut height = text.height;
        let drag = number(&mut height, |v| v, |v| Some(v).filter(|v| *v > 0.0))
            .speed(text.height * LENGTH_STEP);
        if value(
            ui,
            "高さ",
            "文字の高さ。左右のドラッグでも変えられます",
            drag,
        ) {
            text.height = height;
        }

        let mut rotation = text.rotation;
        let to_rad = |deg: f64| deg.is_finite().then(|| wrap_signed(deg.to_radians()));
        let drag = number(&mut rotation, display_deg, to_rad)
            .speed(ANGLE_STEP)
            .suffix("°");
        if value(ui, "角度", "行の向き。左右のドラッグでも変えられます", drag)
        {
            text.rotation = rotation;
        }

        let mut wrap = text.wrap_width.unwrap_or(0.0);
        let drag = number(&mut wrap, |v| v, |v| Some(v.max(0.0)))
            .speed(text.height * 0.1)
            .custom_formatter(|v, _| {
                if v > 0.0 {
                    fmt_compact(v)
                } else {
                    "なし".to_owned()
                }
            });
        let hint = "折り返しの幅。0 で折り返さない";
        if value(ui, "折返し", hint, drag) {
            text.wrap_width = Some(wrap).filter(|w| *w > 0.0);
        }
        typing
    })
    .inner
}

/// `value` を直す欄。`shown` は欄に出す値、`accept` は打った値から入れる値（断るなら `None`）を作る。
///
/// `DragValue` は、変えずに離れても表示の文字列を読み直す。表示は丸めてあるので、読み直しただけの値は
/// 入れない。断る・直すのもここで行う。外で行うと、欄は値が他所で変わったとみなして打ちかけの文字を
/// 捨てる（`0.05` の `0` や `-30` の `-3` で捨てると、続きが別の値の後ろに付く）。
pub fn number(
    value: &mut f64,
    shown: fn(f64) -> f64,
    accept: fn(f64) -> Option<f64>,
) -> egui::DragValue<'_> {
    let is_reread = move |old: f64, new: f64| {
        parse_number(&fmt_compact(shown(old))).is_ok_and(|v| v.total_cmp(&new).is_eq())
    };
    egui::DragValue::from_get_set(move |new| {
        let new = new.filter(|v| !is_reread(*value, *v));
        if let Some(new) = new.and_then(accept) {
            *value = new;
        }
        shown(*value)
    })
    .custom_formatter(|v, _| fmt_compact(v))
    .custom_parser(|s| read_value(s).ok().map(|(v, _)| v))
}

/// 揃えの 9 マス。塗ってあるマスが、クリックした位置に来る側。押したマスの揃えを返す。
pub fn align_grid(ui: &mut egui::Ui, current: Option<TextAlign>) -> Option<TextAlign> {
    let mut picked = None;
    let (grid, _) = ui.allocate_exact_size(egui::Vec2::splat(3.0 * CELL), egui::Sense::hover());
    for (i, (key, name, align)) in ALIGNS.iter().enumerate() {
        let (row, column) = (i / 3, i % 3);
        let step = |n: usize| [0.0, CELL, 2.0 * CELL][n];
        let min = grid.min + egui::vec2(step(column), step(row));
        let cell = egui::Rect::from_min_size(min, egui::Vec2::splat(CELL));
        let id = ui.id().with(("align", *key));
        let response = ui
            .interact(cell, id, egui::Sense::click())
            .on_hover_text(format!("揃え: {name}"));
        let chosen = current == Some(*align);
        response.widget_info(|| {
            let role = egui::WidgetType::RadioButton;
            egui::WidgetInfo::selected(role, ui.is_enabled(), chosen, format!("揃え {name}"))
        });
        if response.clicked() {
            picked = Some(*align);
        }
        let visuals = ui.style().interact_selectable(&response, chosen);
        let fill = if chosen || response.hovered() {
            visuals.bg_fill
        } else {
            ui.visuals().extreme_bg_color
        };
        let stroke = ui.visuals().widgets.inactive.fg_stroke.color;
        let stroke = egui::Stroke::new(1.0, stroke.gamma_multiply(0.4));
        let painter = ui.painter();
        painter.rect(cell, 0.0, fill, stroke, egui::StrokeKind::Middle);
        if chosen {
            painter.circle_filled(cell.center(), 2.5, visuals.fg_stroke.color);
        }
    }
    picked
}

/// 記号のボタン。押したものを返す。
fn symbol_buttons(ui: &mut egui::Ui) -> Option<&'static str> {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        ui.spacing_mut().button_padding = egui::vec2(3.0, 1.0);
        let mut pressed = None;
        for symbol in SYMBOLS {
            let button = egui::Button::new(symbol).min_size(egui::vec2(20.0, 18.0));
            if ui.add(button).clicked() {
                pressed = Some(symbol);
            }
        }
        pressed
    })
    .inner
}

/// カーソルの所（選んでいれば、選んだ所）に `symbol` を入れる。
fn insert(ctx: &egui::Context, field: egui::Id, content: &mut String, symbol: &str) {
    let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
    let end = content.chars().count();
    let (from, to) = state.cursor.char_range().map_or((end, end), |range| {
        let [a, b] = range.sorted_cursors();
        (a.index.0.min(end), b.index.0.min(end))
    });
    let before: String = content.chars().take(from).collect();
    let after: String = content.chars().skip(to).collect();
    *content = format!("{before}{symbol}{after}");
    let cursor = CCursor::new(from + symbol.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    state.store(ctx, field);
}
