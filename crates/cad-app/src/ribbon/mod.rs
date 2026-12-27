//! リボン（画面上端のタブつきアイコンバー）。Issue #26、ADR-0037。
//!
//! - 1 段目にタブ、その直後（区切り線の右）にどのタブでも押せるクイックアクセス
//!   （UNDO / REDO / SAVE）
//! - 2 段目にグループ（枠とグループ名）ごとのアイコンボタン
//! - **ボタンを押すことはコマンド名を打つのと同じ扱い。** このモジュールは押された
//!   コマンド名を返すだけで、始めるのは呼び出し側（`Session::start_command_from_ui`）
//! - 幅が足りないときは横スクロール（マウスホイールの縦回転でも横に動く）。送れる側の端を
//!   背景色へ消すぼかしと「›」で示し、その帯を押すと表示幅の 3/4 だけ送る。はみ出している間は
//!   左右両方に帯を置き（送れない側は薄い山形で、押しても何もしない）、並びの両端に余白を足す
//! - 似たコマンドと、コマンドの始め方の種類は、ボタンの右下の ▾（ボタンの右クリックでも）のメニューに
//!   入れる（`layout::MENUS`、ADR-0091）
//! - 実行中のコマンドのボタンは選択色で強調する。そのコマンドが別のタブにあれば、
//!   そのタブの名前の下に選択色の下線を引く
//!
//! ボタンはキーボードのフォーカスを取らない。`Sense::CLICK`（`FOCUSABLE` を含まない）で
//! 作るので、Tab 移動でも止まらない（`Sense::click()` は `FOCUSABLE` を含む）。押した後も
//! キー入力はそのままコマンドラインへ流れる（ADR-0035 の `owns_keys` を壊さない）。
//!
//! 幅が足りないときは、まず使う回数の少ないグループ（`GroupSpec::stacks`）を小さなボタンにして
//! 積む。よく使うボタンの大きさは変えない（Issue #46・#121）。
//!
//! 選択中のタブなどの状態はここ（`cad-app` 側）に持ち、`Document` には入れない。

pub mod icons;
pub mod layer_box;
pub mod layout;

use std::path::{Path, PathBuf};

use cad_core::Document;

use crate::shortcuts;
use crate::status_toggle;
use crate::tools::{self, CommandSpec};
use layer_box::{LayerPress, Target};
use layout::{GroupSpec, MenuItem, MenuSpec, QUICK_ACCESS, TABS};

/// アイコンの一辺 [px]。Issue #46 で 22 から倍にした（クイックアクセスは変えない）。
const ICON_PX: f32 = 44.0;
/// クイックアクセス（タブの行）のアイコンの一辺 [px]。タブの見出しの高さに収める。
const QUICK_ICON_PX: f32 = 16.0;
/// ボタンの内側の余白 [px]。
const BUTTON_PAD: f32 = 2.0;
/// ボタンの最小幅 [px]。アイコンと余白でちょうど。1px でも足すと、幅 1280px でホームが収まらなくなる。
const BUTTON_MIN_WIDTH: f32 = ICON_PX + BUTTON_PAD * 2.0;
/// ボタンどうし・グループどうしのすき間 [px]。
const BUTTON_GAP: f32 = 1.0;
const GROUP_GAP: f32 = 4.0;
/// 小さなボタンを積む数と、アイコンと名前のすき間 [px]。
const STACK: usize = 3;
const STACK_LABEL_GAP: f32 = 3.0;
/// ボタンの下に出すコマンド名の文字の大きさ [pt]。
const LABEL_SIZE: f32 = 10.5;
/// グループ名の文字の大きさ [pt]。
const GROUP_TITLE_SIZE: f32 = 11.0;
/// メニューを開く ▾ の、名前の右に取る幅と、押せる大きさ [px]。
///
/// 押せる所はアイコンの右下の角まで広げる。名前の行だけでは低くて、押し損なう。
const MENU_MARK_WIDTH: f32 = 10.0;
const MENU_BUTTON_SIZE: egui::Vec2 = egui::vec2(16.0, 20.0);
/// メニューの行の大きさ [px]。
const MENU_ROW: egui::Vec2 = egui::vec2(190.0, 26.0);
/// ボタンの角の丸み [px]。
const CORNER: u8 = 3;
/// 実行中のコマンドがあるタブに引く下線の太さ [px] と、見出しの左右から詰める幅 [px]。
const TAB_MARK_THICKNESS: f32 = 2.0;
const TAB_MARK_INSET: f32 = 4.0;
/// 横に送れる端のぼかしの幅 [px] と段数。この帯全体が「送る」ボタンになる。
pub(crate) const FADE_WIDTH: f32 = 28.0;
const FADE_STEPS: u16 = 14;
/// 「›」「‹」を押したときに送る量（表示幅に対する割合）。少し重ねて、どこまで見ていたかを残す。
const PAGE_FRACTION: f32 = 0.75;

/// スクロール領域の ID。
const SCROLL_ID: &str = "ribbon_scroll";

/// 最近使ったファイルを開くボタンの幅 [px]。
const RECENT_BUTTON_WIDTH: f32 = 18.0;
/// 一覧の文字の最大の幅 [px] と、画面の幅から残す余白 [px]（狭い画面でも末尾が外へ出ないように）。
const RECENT_MAX_WIDTH: f32 = 460.0;
const RECENT_SCREEN_MARGIN: f32 = 60.0;
/// ファイル名と置き場所の文字の大きさ [pt]。
const RECENT_NAME_SIZE: f32 = 15.0;
const RECENT_FOLDER_SIZE: f32 = 11.0;
/// 「開く」の横の ▾ の名前（ツールチップと読み上げ）。
pub const RECENT_LABEL: &str = "最近使ったファイル";

/// リボンで押されたもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// コマンドのボタン。
    Command(&'static str),
    /// メニューの、コマンドの始め方。`key` は続けて打つ字で、空なら `Enter`。
    Way {
        command: &'static str,
        key: &'static str,
    },
    /// 最近使ったファイルの 1 件。
    Open(PathBuf),
    /// レイヤの切り替え。
    Layer(LayerPress),
}

/// リボンの UI 状態。
#[derive(Debug, Default)]
pub struct Ribbon {
    /// 開いているタブ（`layout::TABS` の添字）。起動時はホーム（0）。
    tab: usize,
    /// 「›」「‹」で押された送り先（次のフレームでスクロール領域へ渡す）。
    scroll_to: Option<f32>,
    /// ボタンの並びが表示幅からはみ出しているか（前のフレームで測ったもの）。
    ///
    /// はみ出している間は、並びの両端に帯の幅だけ余白を足し、左右両方に帯を置く。
    /// 余白を足す前の幅で判定するので、余白のせいで判定が振動することはない。
    overflowing: bool,
    /// 元に戻す・やり直すのボタンの範囲。
    undo_buttons: Option<egui::Rect>,
    /// 直前に描いた結果（テスト用）。
    #[cfg(test)]
    probe: Probe,
}

/// 直前のフレームに描いたもの（テストで見た目の代わりに状態を検査するため）。
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub struct Probe {
    /// 描いたタブ（見出し・矩形・実行中のコマンドの印を付けたか）。
    pub tabs: Vec<(&'static str, egui::Rect, bool)>,
    /// 描いたボタン（コマンド名・矩形・強調したか・クイックアクセスか）。
    pub buttons: Vec<DrawnButton>,
    /// ▾ の付いたボタンの名前と、▾ の押せる範囲。
    pub menus: Vec<(&'static str, egui::Rect)>,
    /// ボタンの並びが見えている範囲（スクロール領域の表示範囲）。
    pub viewport: Option<egui::Rect>,
    /// 左・右へ送れることを示したか。
    pub overflow: (bool, bool),
    /// 「‹」「›」の帯（クリックを受け取る範囲）。はみ出していなければ `None`。
    /// 送れない側も帯は置く（[`Probe::overflow`] がその側の送れるかどうか）。
    pub hints: [Option<egui::Rect>; 2],
    /// 横スクロールの位置 [px]。
    pub offset: f32,
    /// リボン全体の矩形。
    pub rect: Option<egui::Rect>,
}

/// 描いたボタン 1 つ（テスト用）。
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct DrawnButton {
    pub name: &'static str,
    pub rect: egui::Rect,
    pub highlighted: bool,
    pub quick: bool,
}

/// 「?」の幅 [px]。
const HELP_WIDTH: f32 = 24.0;

/// タブの行の右端の「?」。フォーカスは取らない。
fn show_help_button(ui: &mut egui::Ui) -> bool {
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.with_layout(layout, |ui| {
        let key = shortcuts::label(&shortcuts::HELP);
        let button = egui::Button::new(egui::RichText::new("?").strong())
            .min_size(egui::vec2(HELP_WIDTH, 0.0))
            .sense(egui::Sense::CLICK);
        ui.add(button)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("コマンドとキーの一覧  {key}"))
            .clicked()
    })
    .inner
}

impl Ribbon {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 開いているタブの見出し（テスト用）。
    #[cfg(test)]
    #[must_use]
    pub fn tab_title(&self) -> &'static str {
        TABS[self.tab].title
    }

    /// 直前に描いた結果（テスト用）。
    #[cfg(test)]
    pub fn probe(&self) -> &Probe {
        &self.probe
    }

    /// 前のフレームに描いた、元に戻す・やり直すのボタンの範囲。
    #[must_use]
    pub fn undo_buttons(&self) -> egui::Rect {
        self.undo_buttons.unwrap_or(egui::Rect::NOTHING)
    }

    /// リボンを描く。押されたものを返す。
    ///
    /// `active` … 実行中のコマンド名（`Session::active_command`）。そのボタンを強調する。
    ///
    /// `recent` … 「開く」の横の ▾ に出すファイル（新しい順）。
    /// `layers` … レイヤの欄に出すものと、レイヤを絞っているか。
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        active: Option<&str>,
        recent: &[PathBuf],
        layers: (&Document, Target, bool),
    ) -> Option<Press> {
        #[cfg(test)]
        {
            self.probe = Probe::default();
        }
        // アイコン（SVG）を表示する画像ローダー。入っていれば何もしないので毎回呼んでよい。
        // 起動時（main.rs）ではなくここで入れるのは、テスト用のハーネスを含め、
        // リボンを描くどの経路でも入れ忘れないようにするため。
        egui_extras::install_image_loaders(ui.ctx());
        #[cfg(test)]
        let top = ui.min_rect().min;

        let mut pressed = None;
        self.undo_buttons = None;
        ui.horizontal(|ui| {
            self.show_tabs(ui, active);
            // クイックアクセスはタブの直後に区切り線を挟んで置く。右端だと 1280px で
            // タブから約 950px 離れ、視線の外になっていた（PR #32 の操作レビュー）。
            ui.separator();
            ui.spacing_mut().item_spacing.x = 1.0;
            for &name in QUICK_ACCESS {
                if self.show_quick_button(ui, name, active == Some(name)) {
                    pressed = Some(Press::Command(name));
                }
            }
            let gap = if status_toggle::is_narrow(ui) {
                0.0
            } else {
                6.0
            };
            ui.add_space(gap);
            ui.separator();
            ui.add_space(gap);
            if let Some(press) = layer_box::show(ui, layers.0, layers.1, layers.2, HELP_WIDTH) {
                pressed = Some(Press::Layer(press));
            }
            if show_help_button(ui) {
                pressed = Some(Press::Command("HELP"));
            }
        });

        let groups = TABS[self.tab].groups;
        // 並びが収まらなければ、小さくしてよいグループを積んで詰める。
        let stacked = groups_width(ui, groups, false) > ui.available_width();
        // 横スクロールしかない領域なので、普通のホイール（縦回転）でも横に動かす。
        // egui の既定では Shift を押しながらでないと横に動かず、横ホイールの無いマウスで
        // 右端のボタンに届かない。このパネルの `Ui` だけに効く。
        ui.style_mut().always_scroll_the_only_direction = true;
        let mut area = egui::ScrollArea::horizontal()
            .id_salt(SCROLL_ID)
            .auto_shrink([false, true]);
        if let Some(x) = self.scroll_to.take() {
            area = area.horizontal_scroll_offset(x);
        }
        let padded = self.overflowing;
        let mut natural_width = 0.0;
        let output = area.show(ui, |ui| {
            ui.horizontal(|ui| {
                // はみ出している間は、両端に帯より広い余白を足す。端まで送ったとき、
                // 端のボタンが帯の下に隠れず押せるように。
                if padded {
                    ui.add_space(FADE_WIDTH);
                }
                let row = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GROUP_GAP;
                    for group in groups {
                        if let Some(press) = self.show_group(ui, group, stacked, active, recent) {
                            pressed = Some(press);
                        }
                    }
                });
                natural_width = row.response.rect.width();
                if padded {
                    ui.add_space(FADE_WIDTH);
                }
            });
        });
        let offset = output.state.offset.x;
        let visible = output.inner_rect;
        let max_offset = (output.content_size.x - visible.width()).max(0.0);
        let overflowing = natural_width > visible.width() + 0.5;
        if overflowing != self.overflowing {
            self.overflowing = overflowing;
            ui.ctx().request_repaint();
        }
        let overflow = overflow_sides(offset, output.content_size.x, visible.width());
        // はみ出している間は、送れない側も含めて**左右両方に帯を常に置く**。
        // 送れる側だけに置くと、端に着いた瞬間にその側の帯が消え、同じ位置に端のボタンが
        // 現れるので、続けて押した 1 回がボタンに当たっていた（PR #32 の 3 回目の操作レビュー。
        // 「›」の連打で LAYER が開閉し、「‹」で実行中の POLYLINE が中断された）。
        // 送れない側の帯は山形を薄くし、クリックは受け取るが何もしない。
        for (side, (enabled, dir)) in [(overflow.0, -1.0_f32), (overflow.1, 1.0_f32)]
            .into_iter()
            .enumerate()
        {
            if !(padded && overflowing) {
                continue;
            }
            let rect = hint_rect(visible, dir);
            // ボタンより後に登録するので、帯の上のクリックはこちらが取る（下のボタンへ届かない）。
            // 当初は絵だけで、「›」を押すと下に隠れたボタン（幅 800px では LAYER）が押されていた
            // （PR #32 の操作レビュー）。
            let response = ui.interact(
                rect,
                ui.id().with((SCROLL_ID, "hint", side)),
                egui::Sense::CLICK,
            );
            let response = match (enabled, dir > 0.0) {
                (true, true) => response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("右へ送る"),
                (true, false) => response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("左へ送る"),
                (false, true) => response.on_hover_text("右端です"),
                (false, false) => response.on_hover_text("左端です"),
            };
            paint_overflow_hint(ui, rect, dir, enabled, response.hovered());
            if enabled && response.clicked() {
                let step = dir * visible.width() * PAGE_FRACTION;
                self.scroll_to = Some((offset + step).clamp(0.0, max_offset));
                ui.ctx().request_repaint();
            }
            #[cfg(test)]
            {
                self.probe.hints[side] = Some(rect);
            }
        }
        #[cfg(test)]
        {
            self.probe.viewport = Some(visible);
            self.probe.offset = offset;
            self.probe.overflow = overflow;
            self.probe.rect = Some(egui::Rect::from_min_max(top, ui.min_rect().max));
        }
        pressed
    }

    /// 1 段目のタブ。実行中のコマンドが別のタブにあれば、その見出しの名前の下に
    /// 選択色の下線を引く。
    ///
    /// 当初はタブとタブの間に点を出していたが、区切り文字に見え、どちらのタブの印か
    /// 分かりにくかった（隣の「表示・ファイル」にも「・」がある。PR #32 の操作レビュー）。
    fn show_tabs(&mut self, ui: &mut egui::Ui, active: Option<&str>) {
        let marked = active.and_then(layout::tab_of).filter(|&t| t != self.tab);
        for (i, tab) in TABS.iter().enumerate() {
            let response = ui.selectable_label(self.tab == i, tab.title);
            let mark = marked == Some(i);
            if mark {
                let r = response.rect;
                ui.painter().hline(
                    (r.left() + TAB_MARK_INSET)..=(r.right() - TAB_MARK_INSET),
                    r.bottom() - TAB_MARK_THICKNESS / 2.0,
                    egui::Stroke::new(TAB_MARK_THICKNESS, ui.visuals().selection.stroke.color),
                );
            }
            #[cfg(test)]
            self.probe.tabs.push((tab.title, response.rect, mark));
            let response = if mark {
                response.on_hover_text("このタブのコマンドを実行中")
            } else {
                response
            };
            if response.clicked() {
                self.tab = i;
            }
        }
    }

    /// グループ 1 つ（枠・ボタンの並び・グループ名）。押されたものを返す。
    fn show_group(
        &mut self,
        ui: &mut egui::Ui,
        group: &GroupSpec,
        stacked: bool,
        active: Option<&str>,
        recent: &[PathBuf],
    ) -> Option<Press> {
        let mut pressed = None;
        group_frame(ui).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(BUTTON_GAP, 0.0);
            ui.vertical(|ui| {
                let row = ui.horizontal(|ui| {
                    if stacked && group.stacks {
                        pressed = self.show_stacks(ui, group, active);
                        return;
                    }
                    for &name in group.commands {
                        let press = self.show_button(ui, name, active);
                        pressed = press.or(pressed.take());
                        if name == "OPEN" {
                            if let Some(path) = show_recent_button(ui, recent) {
                                pressed = Some(Press::Open(path));
                            }
                        }
                    }
                });
                group_title(ui, group.title, row.response.rect.width());
            });
        });
        pressed
    }

    /// 小さなボタンを、上から [`STACK`] 個ずつ積む。押されたものを返す。
    fn show_stacks(
        &mut self,
        ui: &mut egui::Ui,
        group: &GroupSpec,
        active: Option<&str>,
    ) -> Option<Press> {
        let mut pressed = None;
        for names in group.commands.chunks(STACK) {
            let width = stack_width(ui, names);
            ui.vertical(|ui| {
                ui.set_min_height(button_height(ui));
                for &name in names {
                    let press = self.show_small_button(ui, name, width, active);
                    pressed = press.or(pressed.take());
                }
            });
        }
        pressed
    }

    /// 積んで並べる小さなボタン 1 つ（アイコンの右に名前）。押されたものを返す。
    fn show_small_button(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        width: f32,
        active: Option<&str>,
    ) -> Option<Press> {
        let highlighted = active == Some(name);
        // 小数の高さを積んだ誤差で、グループの高さが変わらないようにする。
        let height = (button_height(ui) / 3.0).floor();
        let (rect, response) = allocate_button(ui, name, egui::vec2(width, height));
        let label_width = label_galley(ui, name).size().x;
        if ui.is_rect_visible(rect) {
            let color = paint_button_background(ui, rect, &response, highlighted);
            let icon = egui::Rect::from_center_size(
                egui::pos2(
                    rect.left() + BUTTON_PAD + QUICK_ICON_PX / 2.0,
                    rect.center().y,
                ),
                egui::Vec2::splat(QUICK_ICON_PX),
            );
            icons::paint(ui, name, icon, color);
            let galley = label_galley(ui, name);
            let at = egui::pos2(
                icon.right() + STACK_LABEL_GAP,
                rect.center().y - galley.size().y / 2.0,
            );
            ui.painter().galley(at, galley, color);
        }
        let mark = rect.left()
            + BUTTON_PAD
            + QUICK_ICON_PX
            + STACK_LABEL_GAP
            + label_width
            + MENU_MARK_WIDTH / 2.0;
        #[cfg(test)]
        self.probe.buttons.push(DrawnButton {
            name,
            rect,
            highlighted,
            quick: false,
        });
        self.finish_button(ui, name, response, mark, active)
    }

    /// ボタン 1 つ（アイコンと名前）。押されたものを返す。
    fn show_button(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        active: Option<&str>,
    ) -> Option<Press> {
        let highlighted = active == Some(name);
        let galley = label_galley(ui, name);
        let size = egui::vec2(button_width(ui, name), button_height(ui));
        let (rect, response) = allocate_button(ui, name, size);
        let label_width = galley.size().x;
        let text_left = rect.center().x - (label_width + mark_width(name)) / 2.0;
        let mark = text_left + label_width + MENU_MARK_WIDTH / 2.0;

        if ui.is_rect_visible(rect) {
            let color = paint_button_background(ui, rect, &response, highlighted);
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.top() + BUTTON_PAD + ICON_PX / 2.0),
                egui::vec2(ICON_PX, ICON_PX),
            );
            icons::paint(ui, name, icon_rect, color);
            let text_pos = egui::pos2(text_left, icon_rect.bottom());
            ui.painter().galley(text_pos, galley, color);
        }

        #[cfg(test)]
        self.probe.buttons.push(DrawnButton {
            name,
            rect,
            highlighted,
            quick: false,
        });
        self.finish_button(ui, name, response, mark, active)
    }

    /// 描いたボタンに説明とメニューを付け、押されたものを返す。`mark` … 名前のすぐ右の、▾ のまん中の x。
    fn finish_button(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        response: egui::Response,
        mark: f32,
        active: Option<&str>,
    ) -> Option<Press> {
        let Some(menu) = layout::menu_of(name) else {
            return with_tooltip(response, name)
                .clicked()
                .then_some(Press::Command(name));
        };
        // ボタンの後に登録するので、▾ の上のクリックはこちらが取る。
        let corner = response.rect.right_bottom();
        let left = (mark - MENU_MARK_WIDTH / 2.0).min(corner.x - MENU_BUTTON_SIZE.x);
        let rect =
            egui::Rect::from_min_max(egui::pos2(left, corner.y - MENU_BUTTON_SIZE.y), corner);
        let arrow = ui.interact(rect, response.id.with("menu"), egui::Sense::CLICK);
        arrow.widget_info(|| {
            let label = menu_label(name);
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        let popup = egui::Popup::default_response_id(&arrow);
        let was_open = egui::Popup::is_id_open(ui.ctx(), popup);
        if ui.is_rect_visible(rect) {
            // メニューの中のコマンドを実行している間は、▾ に色を付ける。
            let runs_inside = active.is_some_and(|a| menu.commands().any(|c| c == a));
            let is_lit = runs_inside || was_open || arrow.hovered();
            let color = if is_lit {
                // 名前の字に掛からないように、▾ の幅だけを塗る。
                let mark = rect.with_min_x(mark - MENU_MARK_WIDTH / 2.0);
                paint_button_background(ui, mark, &arrow, runs_inside || was_open)
            } else if active == Some(name) {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().text_color()
            };
            let height = label_galley(ui, name).size().y;
            let at = egui::pos2(mark, corner.y - height / 2.0 - 1.0);
            menu_triangle(ui.painter(), at, color);
        }
        #[cfg(test)]
        self.probe.menus.push((name, rect));
        if response.secondary_clicked() {
            egui::Popup::open_id(ui.ctx(), popup);
        }
        // 開いている間は、説明をメニューに重ねない。
        //
        // egui の説明は、一度出ると、ボタンの範囲を出るまで残る。▾ はボタンの中にあるので、▾ の上では
        // ボタンの説明のほうを止める。
        let (response, arrow) = if was_open {
            (response, arrow)
        } else if arrow.contains_pointer() {
            (response, arrow.on_hover_text(menu_tooltip(menu)))
        } else {
            (with_tooltip(response, name), arrow)
        };
        let picked = show_menu(&arrow, menu);
        // Esc はメニューを閉じるだけにする（後で処理するコマンドラインが、実行中のコマンドを中断しない）。
        if was_open {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
        picked.or_else(|| response.clicked().then_some(Press::Command(name)))
    }

    /// クイックアクセスのボタン（アイコンだけ。名前はツールチップ）。押されたら `true`。
    fn show_quick_button(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        highlighted: bool,
    ) -> bool {
        let size = egui::vec2(QUICK_ICON_PX + 2.0 * BUTTON_PAD + 2.0, QUICK_ICON_PX + 2.0);
        let (rect, response) = allocate_button(ui, name, size);
        if matches!(name, "UNDO" | "REDO") {
            self.undo_buttons = Some(self.undo_buttons().union(rect));
        }
        if ui.is_rect_visible(rect) {
            let color = paint_button_background(ui, rect, &response, highlighted);
            let icon_rect = egui::Rect::from_center_size(
                rect.center(),
                egui::vec2(QUICK_ICON_PX, QUICK_ICON_PX),
            );
            icons::paint(ui, name, icon_rect, color);
        }
        #[cfg(test)]
        self.probe.buttons.push(DrawnButton {
            name,
            rect,
            highlighted,
            quick: true,
        });
        with_tooltip(response, name).clicked()
    }
}

/// グループの枠。
fn group_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(CORNER)
        .inner_margin(egui::Margin::symmetric(3, 1))
}

/// ボタンの名前。
fn label_galley(ui: &egui::Ui, name: &str) -> std::sync::Arc<egui::Galley> {
    let font = egui::FontId::proportional(LABEL_SIZE);
    ui.painter()
        .layout_no_wrap(name.to_owned(), font, egui::Color32::PLACEHOLDER)
}

/// ふつうのボタンの大きさ [px]。
fn button_width(ui: &egui::Ui, name: &str) -> f32 {
    let label = label_galley(ui, name).size().x + mark_width(name);
    (label + BUTTON_PAD * 2.0).max(BUTTON_MIN_WIDTH)
}

/// 名前の右の ▾ の幅 [px]。メニューが無ければ 0。
fn mark_width(name: &str) -> f32 {
    layout::menu_of(name).map_or(0.0, |_| MENU_MARK_WIDTH)
}

/// メニューの中身を 1 行にしたもの。
fn menu_contents(menu: &MenuSpec) -> String {
    let items = menu.items.iter().map(|item| match item {
        MenuItem::Command { name, label } => format!("{label}（{name}）"),
        MenuItem::Way { label, .. } => (*label).to_owned(),
    });
    items.collect::<Vec<_>>().join(" / ")
}

/// ▾ の説明。
fn menu_tooltip(menu: &MenuSpec) -> String {
    format!("{}\nボタンの右クリックでも開く", menu_contents(menu))
}

/// ▾ の名前（読み上げとテスト）。
#[must_use]
pub fn menu_label(name: &str) -> String {
    format!("{name} のメニュー")
}

/// 開いているメニューを描き、選ばれたものを返す。
fn show_menu(arrow: &egui::Response, menu: &'static MenuSpec) -> Option<Press> {
    let mut picked = None;
    egui::Popup::menu(arrow).show(|ui| {
        for item in menu.items {
            let (label, typed, icon, press) = match *item {
                MenuItem::Command { name, label } => {
                    (label, name, Some(name), Press::Command(name))
                }
                MenuItem::Way {
                    command,
                    label,
                    key,
                } => {
                    let typed = if key.is_empty() { "Enter" } else { key };
                    (label, typed, None, Press::Way { command, key })
                }
            };
            // 別のコマンドの字を、ボタンのコマンドの字と取り違えないように。
            let shown = match &press {
                Press::Way { command, .. } if *command != menu.button => {
                    format!("{command} → {typed}")
                }
                _ => typed.to_owned(),
            };
            let row = show_menu_row(ui, icon, label, &shown);
            let row = match &press {
                Press::Command(name) => with_tooltip(row, name),
                Press::Way { command, .. } => {
                    row.on_hover_text(format!("打つ: {command} → {typed}"))
                }
                _ => row,
            };
            if row.clicked() {
                picked = Some(press);
            }
        }
    });
    picked
}

/// メニューの 1 行。左にアイコン（コマンドの行だけ）と名前、右に打つ字。
fn show_menu_row(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    label: &str,
    typed: &str,
) -> egui::Response {
    let icon_id = egui::Id::new("ribbon_menu_icon");
    let atoms = (
        egui::Atom::custom(icon_id, egui::Vec2::splat(QUICK_ICON_PX)),
        label,
    );
    let button = egui::Button::new(atoms)
        .shortcut_text(typed)
        .sense(egui::Sense::CLICK)
        .min_size(MENU_ROW);
    let row = button.atom_ui(ui);
    if let Some((name, rect)) = icon.zip(row.rect(icon_id)) {
        icons::paint(ui, name, rect, ui.visuals().text_color());
    }
    row.response
}

fn button_height(ui: &egui::Ui) -> f32 {
    BUTTON_PAD + ICON_PX + label_galley(ui, "X").size().y + BUTTON_PAD
}

/// 小さなボタンを積んだ 1 列の幅 [px]。
fn stack_width(ui: &egui::Ui, names: &[&str]) -> f32 {
    let widest = names
        .iter()
        .map(|name| label_galley(ui, name).size().x + mark_width(name))
        .fold(0.0, f32::max);
    BUTTON_PAD * 2.0 + QUICK_ICON_PX + STACK_LABEL_GAP + widest
}

/// グループの並び全体の幅 [px]。`stacked` … 積んでよいグループを積むか。
fn groups_width(ui: &egui::Ui, groups: &[GroupSpec], stacked: bool) -> f32 {
    let row = |widths: Vec<f32>, gap: f32| {
        let gaps = widths.iter().skip(1).map(|_| gap).sum::<f32>();
        widths.iter().sum::<f32>() + gaps
    };
    let frame = group_frame(ui).total_margin().sum().x;
    let widths = groups.iter().map(|group| {
        let buttons = if stacked && group.stacks {
            let stacks = group.commands.chunks(STACK);
            stacks.map(|names| stack_width(ui, names)).collect()
        } else {
            let mut widths: Vec<f32> = group
                .commands
                .iter()
                .map(|name| button_width(ui, name))
                .collect();
            if group.commands.contains(&"OPEN") {
                widths.push(RECENT_BUTTON_WIDTH);
            }
            widths
        };
        row(buttons, BUTTON_GAP).max(title_galley(ui, group.title).size().x) + frame
    });
    row(widths.collect(), GROUP_GAP)
}

/// ボタンの名前の右に描く、小さな下向きの三角。
fn menu_triangle(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let points = [(-3.5, -1.5), (3.5, -1.5), (0.0, 2.5)];
    painter.add(egui::Shape::convex_polygon(
        points.map(|(x, y)| center + egui::vec2(x, y)).to_vec(),
        color,
        egui::Stroke::NONE,
    ));
}

/// 下向きの三角。▾ はフォントに無いことがあるので描く。
fn ribbon_triangle(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let points = [(-5.0, -2.5), (5.0, -2.5), (0.0, 3.5)];
    painter.add(egui::Shape::convex_polygon(
        points.map(|(x, y)| center + egui::vec2(x, y)).to_vec(),
        color,
        egui::Stroke::NONE,
    ));
}

/// 「開く」の横の ▾。押すと最近使ったファイルの一覧が出る。選ばれたパスを返す。
fn show_recent_button(ui: &mut egui::Ui, recent: &[PathBuf]) -> Option<PathBuf> {
    let size = egui::vec2(RECENT_BUTTON_WIDTH, BUTTON_PAD * 2.0 + ICON_PX + LABEL_SIZE);
    let (rect, response) = allocate_button(ui, RECENT_LABEL, size);
    let popup = egui::Popup::default_response_id(&response);
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup);
    if ui.is_rect_visible(rect) {
        let color = paint_button_background(ui, rect, &response, was_open);
        ribbon_triangle(ui.painter(), rect.center(), color);
    }
    let response = if was_open {
        response
    } else {
        response.on_hover_text(RECENT_LABEL)
    };
    let mut picked = None;
    egui::Popup::menu(&response).show(|ui| {
        if recent.is_empty() {
            ui.label("最近使ったファイルはありません");
        }
        for path in recent {
            let button =
                egui::Button::new(recent_entry(ui, path)).wrap_mode(egui::TextWrapMode::Extend);
            let full = path.display().to_string();
            if ui.add(button).on_hover_text(full).clicked() {
                picked = Some(path.clone());
            }
        }
    });
    // Esc は一覧を閉じるだけにする（後で処理するコマンドラインが、実行中のコマンドを中断しない）。
    if was_open {
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
    picked
}

/// 一覧の 1 件: ファイル名を大きく、置き場所を小さく。収まらなければ省略する。
///
/// 名前は拡張子を残して真ん中を、置き場所は前を省く（パスは後ろのほうが手がかりになる）。
fn recent_entry(ui: &egui::Ui, path: &Path) -> egui::text::LayoutJob {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let folder = path.parent().map(Path::to_string_lossy).unwrap_or_default();
    let screen = ui.ctx().content_rect().width();
    let width = (screen - RECENT_SCREEN_MARGIN).min(RECENT_MAX_WIDTH);
    let measure = |text: &str, size: f32| {
        let font = egui::FontId::proportional(size);
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (&*name, ""),
    };
    let name = elide(stem, extension, true, |t| {
        measure(t, RECENT_NAME_SIZE) <= width
    });
    let folder = elide(&folder, "", false, |t| {
        measure(t, RECENT_FOLDER_SIZE) <= width
    });
    let mut job = egui::text::LayoutJob::default();
    let mut append = |text: &str, size: f32, color: egui::Color32| {
        let format = egui::TextFormat::simple(egui::FontId::proportional(size), color);
        job.append(text, 0.0, format);
    };
    append(&name, RECENT_NAME_SIZE, ui.visuals().strong_text_color());
    append("\n", RECENT_FOLDER_SIZE, ui.visuals().weak_text_color());
    append(&folder, RECENT_FOLDER_SIZE, ui.visuals().weak_text_color());
    job
}

/// `text` + `suffix` が収まらなければ、`text` の中を「…」にして収める。
///
/// `keep_head` なら真ん中を省き（前後を残す）、そうでなければ前を省く。
fn elide(text: &str, suffix: &str, keep_head: bool, fits: impl Fn(&str) -> bool) -> String {
    let full = format!("{text}{suffix}");
    if fits(&full) {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let candidate = |kept: usize| {
        let head = if keep_head { kept.div_ceil(2) } else { 0 };
        let head_text: String = chars[..head].iter().collect();
        let tail: String = chars[chars.len() - (kept - head)..].iter().collect();
        format!("{head_text}…{tail}{suffix}")
    };
    let kept = (0..chars.len()).rev().find(|&k| fits(&candidate(k)));
    candidate(kept.unwrap_or(0))
}

/// ボタンの場所を取る。クリックだけを受け、フォーカスは取らない（`Sense::CLICK`）。
/// 読み上げやテストのため、コマンド名をボタンの名前として登録する。
fn allocate_button(
    ui: &mut egui::Ui,
    name: &'static str,
    size: egui::Vec2,
) -> (egui::Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    (rect, response)
}

/// ボタンの地（強調・押下・ホバー）を塗り、アイコンと名前に使う色を返す。
///
/// アイコンと名前は同じ色。白一色の SVG をこの色で着色する（ADR-0037）。
fn paint_button_background(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    highlighted: bool,
) -> egui::Color32 {
    let visuals = ui.visuals();
    let fill = if highlighted {
        Some(visuals.selection.bg_fill)
    } else if response.is_pointer_button_down_on() {
        Some(visuals.widgets.active.weak_bg_fill)
    } else if response.hovered() {
        Some(visuals.widgets.hovered.weak_bg_fill)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, CORNER, fill);
    }
    if highlighted {
        visuals.selection.stroke.color
    } else {
        visuals.text_color()
    }
}

/// ツールチップを付ける（2 行。[`tooltip_lines`]）。メニューのあるボタンは、その中身も 1 行で。
fn with_tooltip(response: egui::Response, name: &str) -> egui::Response {
    let Some(spec) = tools::lookup(name) else {
        return response;
    };
    let (what, typed) = tooltip_lines(spec);
    response.on_hover_ui(|ui| {
        ui.label(what);
        ui.label(egui::RichText::new(typed).weak());
        if let Some(menu) = layout::menu_of(name) {
            ui.label(format!("右下の三角か右クリック: {}", menu_contents(menu)));
        }
    })
}

/// グループ名。
fn title_galley(ui: &egui::Ui, title: &str) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(GROUP_TITLE_SIZE),
        ui.visuals().text_color(),
    )
}

/// グループ名をボタンの並びの下に中央寄せで描く。幅は並びと文字の広いほう。
///
/// 色はボタン下の名前と同じ文字色。弱い文字色ではコントラストが低く読みにくかった
/// （PR #32 の操作レビュー。9.5pt でコントラスト比 約 2.7:1）。
fn group_title(ui: &mut egui::Ui, title: &str, row_width: f32) {
    let galley = title_galley(ui, title);
    let size = egui::vec2(row_width.max(galley.size().x), galley.size().y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top());
    ui.painter().galley(pos, galley, egui::Color32::PLACEHOLDER);
}

/// 横スクロールで (左, 右) にまだ送れるか。端から 0.5px 未満は送れないとみなす
/// （スクロール位置の丸めで、端に着いても印が残らないように）。
#[must_use]
fn overflow_sides(offset: f32, content: f32, visible: f32) -> (bool, bool) {
    let max = (content - visible).max(0.0);
    (offset > 0.5, offset < max - 0.5)
}

/// 「›」（`dir` が正）または「‹」の帯。表示範囲の端から `FADE_WIDTH` の幅。
fn hint_rect(visible: egui::Rect, dir: f32) -> egui::Rect {
    let x = if dir > 0.0 {
        (visible.right() - FADE_WIDTH)..=visible.right()
    } else {
        visible.left()..=(visible.left() + FADE_WIDTH)
    };
    egui::Rect::from_x_y_ranges(x, visible.y_range())
}

/// 帯に、背景色へ消えるぼかしと「›」（「‹」）を描く。乗せているときは地を明るくする。
///
/// スクロールバーは egui の既定でマウスを乗せたときしか出ず、切れ目がグループの境目に
/// 重なると送れることに気づけなかった（PR #32 の操作レビュー）。
fn paint_overflow_hint(ui: &egui::Ui, band: egui::Rect, dir: f32, enabled: bool, hovered: bool) {
    let painter = ui.painter();
    let bg = ui.visuals().panel_fill;
    // 送れない側は山形を薄くする（帯はクリックを受け取るが何もしない）。
    let ink = if enabled {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.5)
    };
    let strip = FADE_WIDTH / f32::from(FADE_STEPS);
    let edge = if dir > 0.0 { band.right() } else { band.left() };
    // 端に近いほど濃い。f32::from(u16) で回して `as f32` を避ける。
    for k in 0..FADE_STEPS {
        let t = f32::from(k + 1) / f32::from(FADE_STEPS);
        let outer = edge - dir * (FADE_WIDTH - strip * f32::from(k + 1));
        let inner = outer - dir * strip;
        let rect = egui::Rect::from_x_y_ranges(outer.min(inner)..=outer.max(inner), band.y_range());
        painter.rect_filled(rect, 0.0, bg.gamma_multiply(t));
    }
    if enabled && hovered {
        let knob = egui::Rect::from_x_y_ranges(
            if dir > 0.0 {
                (edge - 14.0)..=edge
            } else {
                edge..=(edge + 14.0)
            },
            band.y_range(),
        );
        painter.rect_filled(knob, CORNER, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    // 山形（›）。字形ではなく線で描く（フォントに依らない）。
    let cx = edge - dir * 7.0;
    let cy = band.center().y;
    let (w, h) = (3.5, 6.0);
    painter.line(
        vec![
            egui::pos2(cx - dir * w, cy - h),
            egui::pos2(cx + dir * w, cy),
            egui::pos2(cx - dir * w, cy + h),
        ],
        egui::Stroke::new(2.0, ink),
    );
}

/// ツールチップの 2 行。1 行目「TRIM — 説明」、2 行目「打つ: TR / TRIM」。
/// キーボードのショートカットがあれば、2 行目の後ろに「· キー: Ctrl+Z」と添える（Issue #116）。
///
/// 打てる名前は短い順（エイリアス → 正式名）。括弧を重ねた 1 行
/// （`TRIM（TR）切り取り（…）`）は、どこまでが名前か分かりにくかった（PR #32 の操作レビュー）。
#[must_use]
pub fn tooltip_lines(spec: &CommandSpec) -> (String, String) {
    let mut typed: Vec<&str> = spec.aliases.to_vec();
    typed.sort_by_key(|a| a.len());
    typed.push(spec.name);
    let mut how = format!("打つ: {}", typed.join(" / "));
    if let Some(keys) = shortcuts::command_label(spec.name) {
        how.push_str(" · キー: ");
        how.push_str(&keys);
    }
    (format!("{} — {}", spec.name, spec.summary), how)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{CommandKind, COMMANDS};

    /// 収まらない名前は真ん中を省いて拡張子を残し、置き場所は前を省く。
    #[test]
    fn long_names_are_elided_in_the_middle_and_folders_at_the_front() {
        let fits = |t: &str| t.chars().count() <= 9;
        assert_eq!(elide("short", ".ymc", true, fits), "short.ymc");
        assert_eq!(elide("abcdefghij", ".ymc", true, fits), "ab…ij.ymc");
        assert_eq!(elide("/a/b/c/d/e/f", "", false, fits), "…/c/d/e/f");
    }

    /// ツールの `name()` がコマンド表の正式名と一致すること。
    /// 一致しないと、実行中のボタンの強調（`Session::active_command` との比較）が外れる。
    #[test]
    fn tool_names_match_the_command_table() {
        for spec in COMMANDS {
            if let CommandKind::Tool(make) = spec.kind {
                assert_eq!(make().name(), spec.name);
            }
        }
    }

    #[test]
    fn tooltip_shows_name_summary_and_what_to_type() {
        let lines = |name| tooltip_lines(tools::lookup(name).unwrap());
        assert_eq!(
            lines("TRIM"),
            (
                "TRIM — 切り取る（他の全図形が境界）".to_owned(),
                "打つ: TR / TRIM".to_owned()
            )
        );
        assert_eq!(
            lines("RECTANGLE").1,
            "打つ: REC / RECTANG / RECTANGLE",
            "短い順"
        );
        assert_eq!(
            lines("COMPONENT").1,
            "打つ: B / BLOCK / COMPONENT",
            "キーが無ければ書かない"
        );
        assert_eq!(lines("UNDO").1, "打つ: U / UNDO · キー: Ctrl+Z");
        assert_eq!(
            lines("REDO").1,
            "打つ: REDO · キー: Ctrl+Y / Ctrl+Shift+Z",
            "エイリアスが無くても同じ形。キーが 2 つあれば両方"
        );
    }

    #[test]
    fn overflow_is_shown_only_on_the_sides_that_can_scroll() {
        assert_eq!(
            overflow_sides(0.0, 500.0, 800.0),
            (false, false),
            "収まっている"
        );
        assert_eq!(
            overflow_sides(0.0, 900.0, 800.0),
            (false, true),
            "右へ送れる"
        );
        assert_eq!(overflow_sides(50.0, 900.0, 800.0), (true, true), "途中");
        assert_eq!(
            overflow_sides(100.0, 900.0, 800.0),
            (true, false),
            "右端まで送った"
        );
        assert_eq!(
            overflow_sides(99.8, 900.0, 800.0),
            (true, false),
            "丸めの誤差は端とみなす"
        );
    }
}
