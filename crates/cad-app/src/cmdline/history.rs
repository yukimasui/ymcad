//! 画面下の履歴と、そこに収まらない知らせの札（Issue #121、ADR-0059）。
//!
//! 履歴の高さは行数で決まり、行が増えても変わらない。境目をドラッグすると行数が変わる。
//! 新しい知らせが履歴の行数に収まらないときだけ、作図領域に重ねた札で全部を見せる。

use std::ops::RangeInclusive;

use egui::emath::GuiRounding as _;

use super::copy_number::{answer_line, Copied};
use super::{CommandLine, HistoryLine, LineKind, ERROR_COLOR};
use crate::shortcuts;

/// 履歴の行数の既定。
pub const DEFAULT_ROWS: u16 = 3;
/// 選べる行数。
pub const ROWS: RangeInclusive<u16> = 1..=30;

/// 行と行のすき間 [px]。
pub(super) const LINE_GAP: f32 = 3.0;
/// 境目のつまみの高さ [px]。
const HANDLE_HEIGHT: f32 = 4.0;
/// つまみの上下で、掴める余白 [px]。
const HANDLE_MARGIN: f32 = 3.0;
/// 札と作図領域の端のすき間 [px]。
pub(super) const NOTICE_MARGIN: f32 = 8.0;
/// 札に使ってよい、作図領域の高さの割合。
const NOTICE_MAX_PART: f32 = 0.5;
/// 上に続きがあるときの印（「↑ あと N 行 F2」）のために、右に空ける幅 [px]。
const MORE_WIDTH: f32 = 116.0;
const NOTICE_ID: &str = "ymcad_long_notice";
/// 札の下に添える、閉じ方。
pub const NOTICE_HOW_TO_CLOSE: &str =
    "クリックするかキーを押すと閉じます。あとからは、画面下の履歴で読めます";
/// 札に入り切らないときに、[`NOTICE_HOW_TO_CLOSE`] の前に添える。
pub const NOTICE_GOES_ON: &str = "↓ 続きがあります（ホイールで動きます）。";

/// 境目を押したときの様子。
#[derive(Clone, Copy, Debug)]
struct EdgeDrag {
    /// 押した高さ [px]。
    from: f32,
    /// 見えていた行数。
    shown: u16,
    /// 覚えていた行数。低いウィンドウでは、見えていた行数より多い。
    rows: u16,
}

/// 履歴の見せ方。
#[derive(Debug)]
pub(super) struct HistoryView {
    /// 見せたい行数。ウィンドウが低いときは、これより少なく見せる。
    rows: u16,
    /// 境目をドラッグしている間の、押したときの様子。
    drag: Option<EdgeDrag>,
    /// 利用者の最後の操作より後に足した行の数。
    fresh: usize,
    /// 足した行をまだ描いていない。
    added: bool,
    /// 札の番号。操作のたびに替えて、新しい札を頭から見せる。
    notice_no: u64,
    /// `fresh` の行が、履歴の高さに収まらない。
    overflows: bool,
    /// 答えの行から写した数。
    pub(super) copied: Option<Copied>,
    /// 直近に描いた、履歴の矩形と行の間隔（テスト用）。
    #[cfg(test)]
    drawn: Option<(egui::Rect, f32)>,
    /// 直近に描いた札の矩形（テスト用）。
    #[cfg(test)]
    notice: Option<egui::Rect>,
}

impl Default for HistoryView {
    fn default() -> Self {
        Self {
            rows: DEFAULT_ROWS,
            drag: None,
            fresh: 0,
            added: false,
            notice_no: 0,
            overflows: false,
            copied: None,
            #[cfg(test)]
            drawn: None,
            #[cfg(test)]
            notice: None,
        }
    }
}

impl HistoryView {
    pub(super) fn line_added(&mut self) {
        self.fresh += 1;
        self.added = true;
    }

    /// 最後の操作より後に足した行が、1 行減った。
    pub(super) fn fresh_line_removed(&mut self) {
        self.fresh = self.fresh.saturating_sub(1);
    }

    pub(super) fn fresh(&self) -> usize {
        self.fresh
    }
}

/// 行の間隔 [px]。画面の画素にそろえて、何行並べても端数を出さない。
pub(super) fn line_pitch(ui: &egui::Ui) -> f32 {
    let height = ui.text_style_height(&egui::TextStyle::Monospace) + LINE_GAP;
    height.round_to_pixels(ui.pixels_per_point())
}

/// `height` [px] にいちばん近い行数。
fn nearest_rows(height: f32, pitch: f32) -> u16 {
    let off = |rows: &u16| (f32::from(*rows) * pitch - height).abs();
    ROWS.min_by(|a, b| off(a).total_cmp(&off(b)))
        .unwrap_or(DEFAULT_ROWS)
}

/// `rows` のうち、`room` [px] に入る行数。1 行は必ず見せる。
fn rows_that_fit(rows: u16, room: f32, pitch: f32) -> u16 {
    (1..=rows)
        .rev()
        .find(|n| f32::from(*n) * pitch <= room)
        .unwrap_or(1)
}

pub(super) fn line_text(ui: &egui::Ui, line: &HistoryLine, pitch: f32) -> egui::RichText {
    let color = match line.kind {
        LineKind::Input | LineKind::Answer => ui.visuals().text_color(),
        LineKind::Info => ui.visuals().weak_text_color(),
        LineKind::Warning => ui.visuals().warn_fg_color,
        LineKind::Error => ERROR_COLOR,
    };
    // 1 つの知らせの中の改行も、知らせどうしの間も、同じ間隔にする。
    egui::RichText::new(&line.text)
        .monospace()
        .line_height(Some(pitch))
        .color(color)
}

/// 利用者の操作か。マウスを動かすだけ・ホイール・中ボタンのパン・修飾キーだけ・離すのは数えない
/// （図を見ながら読める）。
fn is_action(event: &egui::Event) -> bool {
    use egui::Key;
    match event {
        egui::Event::Key { key, pressed, .. } => {
            let modifier = matches!(
                key,
                Key::ShiftLeft
                    | Key::ShiftRight
                    | Key::ControlLeft
                    | Key::ControlRight
                    | Key::AltLeft
                    | Key::AltRight
                    | Key::SuperLeft
                    | Key::SuperRight
            );
            *pressed && !modifier
        }
        egui::Event::PointerButton {
            button, pressed, ..
        } => *pressed && *button != egui::PointerButton::Middle,
        egui::Event::Text(_) => true,
        // 変換が終わった後も、空の `Preedit` を送り続ける日本語入力がある（#10）。
        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. } | egui::ImeEvent::Commit(text)) => {
            !text.is_empty()
        }
        _ => false,
    }
}

impl CommandLine {
    /// 履歴の行数を決める（設定を反映するとき）。
    pub fn set_history_rows(&mut self, rows: u16) {
        self.view.rows = rows.clamp(*ROWS.start(), *ROWS.end());
    }

    /// 履歴の行数。
    #[must_use]
    pub fn history_rows(&self) -> u16 {
        self.view.rows
    }

    /// ここまでの行を、札に出す知らせに数えない。
    pub fn notices_read(&mut self) {
        self.view.fresh = 0;
        self.view.notice_no += 1;
    }

    /// 利用者が何か操作したら、それまでの知らせは読んだことにする（札を閉じる）。
    ///
    /// フレームのいちばん初めに呼ぶ。ファイルの操作やリボンの処理より後だと、このフレームの操作で
    /// 出た知らせまで読んだことになる。
    pub fn note_user_action(&mut self, ctx: &egui::Context) {
        let acted =
            ctx.input(|i| i.events.iter().any(is_action) || !i.raw.dropped_files.is_empty());
        if acted {
            self.notices_read();
        }
    }

    /// 境目のつまみと、履歴を描く。
    ///
    /// `room` … 履歴に使ってよい高さ [px]。
    pub(super) fn show_history(&mut self, ui: &mut egui::Ui, room: f32) {
        let pitch = line_pitch(ui);
        let width = ui.available_width();
        let most = rows_that_fit(*ROWS.end(), room, pitch);
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let (handle, _) =
            ui.allocate_exact_size(egui::vec2(width, HANDLE_HEIGHT), egui::Sense::hover());
        let height = f32::from(self.view.rows.min(most)) * pitch;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            self.history_lines(ui, pitch, height);
        });
        self.history_handle(ui, handle, pitch, most);
        ui.add_space(LINE_GAP);
        ui.spacing_mut().item_spacing.y = gap;
        #[cfg(test)]
        {
            self.view.drawn = Some((rect, pitch));
        }
    }

    fn history_lines(&mut self, ui: &mut egui::Ui, pitch: f32, height: f32) {
        let settled = self.history.len().saturating_sub(self.view.fresh);
        let mut fresh_height = 0.0;
        let added = std::mem::take(&mut self.view.added);
        // 端をぼかさない。3 行しか無いのに、いちばん上の行が読みにくくなる。
        ui.spacing_mut().scroll.fade.strength = 0.0;
        let area = ui.max_rect();
        let scrolled = egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink(false)
            .min_scrolled_height(0.0)
            .max_height(height)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.set_max_width((area.width() - MORE_WIDTH).max(0.0));
                for (i, line) in self.history.iter().enumerate() {
                    let shown = if line.kind == LineKind::Answer {
                        answer_line(ui, (i, line), pitch, true, &mut self.view.copied)
                    } else {
                        ui.label(line_text(ui, line, pitch))
                    };
                    if i >= settled {
                        fresh_height += shown.rect.height();
                    }
                }
                if added {
                    // 前の行を読んでいても、新しい行を見せる。
                    ui.scroll_to_cursor_animation(
                        Some(egui::Align::BOTTOM),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            });
        let above = scrolled.state.offset.y / pitch;
        if above > 0.5 {
            // いちばん上の行の右の、空けてある所に出す。高さは増やさない。
            let row = egui::Rect::from_min_max(
                area.right_top() - egui::vec2(MORE_WIDTH, 0.0),
                area.right_top() + egui::vec2(0.0, pitch),
            );
            let key = shortcuts::label(&shortcuts::FULL_HISTORY);
            let more = format!("↑ あと {:.0} 行  {key}", above.round());
            let more = egui::RichText::new(more).small();
            ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(row)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            )
            .add(egui::Label::new(more).selectable(false));
        }
        // 足して丸めた誤差で、ちょうど収まるものをあふれたことにしない。
        // 履歴を既定より低くした人には、既定の行数を超えるときだけ札を出す（2 行の案内のたびに出さない）。
        let enough = height.max(f32::from(DEFAULT_ROWS) * pitch);
        self.view.overflows = fresh_height > enough + pitch / 2.0;
    }

    /// 境目のつまみ。履歴より後に置いて、重なる余白でもつまみを掴ませる。
    fn history_handle(&mut self, ui: &egui::Ui, handle: egui::Rect, pitch: f32, most: u16) {
        let response = ui
            .interact(
                handle.expand2(egui::vec2(0.0, HANDLE_MARGIN)),
                egui::Id::new("ymcad_history_handle"),
                egui::Sense::drag(),
            )
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
        if let Some(pointer) = response.interact_pointer_pos() {
            if response.drag_started() {
                let from = ui
                    .input(|i| i.pointer.press_origin())
                    .map_or(pointer.y, |p| p.y);
                let rows = self.view.rows;
                let shown = rows.min(most);
                self.view.drag = Some(EdgeDrag { from, shown, rows });
            }
            if let Some(EdgeDrag { from, shown, rows }) = self.view.drag {
                let wanted = f32::from(shown) * pitch + (from - pointer.y);
                let wanted = nearest_rows(wanted, pitch).min(most);
                // 押しただけ・動かして戻しただけなら、覚えている行数のままにする。
                self.view.rows = if wanted == shown { rows } else { wanted };
            }
        }
        if !response.dragged() {
            self.view.drag = None;
        }
        let stroke = if response.dragged() {
            ui.visuals().widgets.active.fg_stroke
        } else if response.hovered() {
            ui.visuals().widgets.hovered.fg_stroke
        } else {
            return;
        };
        ui.painter()
            .hline(handle.x_range(), handle.center().y, stroke);
    }

    /// 履歴に収まらない新しい知らせを、作図領域の下のほうに重ねて全部見せる。
    ///
    /// 入り切らないときは頭から見せる。いちばん大事な知らせ（開いた図面で変わったことなど）が先に来る。
    ///
    /// 作図領域の大きさは変えない。押したクリックは札が受け取り、下の図面には届かない。
    pub fn show_long_notice(&mut self, ctx: &egui::Context, canvas: egui::Rect) {
        #[cfg(test)]
        {
            self.view.notice = None;
        }
        if !self.view.overflows || self.view.fresh == 0 {
            return;
        }
        let settled = self.history.len().saturating_sub(self.view.fresh);
        let inside = canvas.shrink(NOTICE_MARGIN);
        let area = egui::Area::new(egui::Id::new(NOTICE_ID))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(inside.left_bottom())
            .constrain_to(inside)
            .movable(false)
            .sense(egui::Sense::click())
            .fade_in(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style());
                let margin = frame.total_margin().sum();
                frame.show(ui, |ui| {
                    ui.set_max_width((inside.width() - margin.x).max(0.0));
                    let pitch = line_pitch(ui);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // 行が短いときも、札の幅のどこででもホイールが効くようにする。
                    let how = format!("{NOTICE_GOES_ON}{NOTICE_HOW_TO_CLOSE}");
                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                    let how = ui.painter().layout_no_wrap(how, font, egui::Color32::WHITE);
                    let width = how.size().x.min(ui.available_width());
                    let shown = egui::ScrollArea::vertical()
                        .id_salt(self.view.notice_no)
                        .max_height(canvas.height() * NOTICE_MAX_PART)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.set_min_width(width);
                            for line in self.history.iter().skip(settled) {
                                let text = line_text(ui, line, pitch);
                                ui.add(egui::Label::new(text).selectable(false));
                            }
                        });
                    ui.add_space(LINE_GAP);
                    let below = shown.content_size.y - shown.inner_rect.height();
                    let more = if below > shown.state.offset.y + pitch / 2.0 {
                        NOTICE_GOES_ON
                    } else {
                        ""
                    };
                    let how = egui::RichText::new(format!("{more}{NOTICE_HOW_TO_CLOSE}"))
                        .monospace()
                        .color(ui.visuals().text_color());
                    ui.add(egui::Label::new(how).selectable(false));
                });
            });
        #[cfg(test)]
        {
            self.view.notice = Some(area.response.rect);
        }
        #[cfg(not(test))]
        let _ = area;
    }

    /// 直近に描いた履歴の矩形と、行の間隔（テスト用）。
    #[cfg(test)]
    pub fn history_drawn(&self) -> (egui::Rect, f32) {
        self.view.drawn.expect("履歴を描いた")
    }

    /// いま出ている札の矩形（テスト用）。
    #[cfg(test)]
    pub fn notice_rect(&self) -> Option<egui::Rect> {
        self.view.notice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_snaps_to_whole_rows() {
        for (height, rows) in [(0.0, 1), (50.0, 3), (59.0, 3), (61.0, 4), (9999.0, 30)] {
            assert_eq!(nearest_rows(height, 17.0), rows, "{height}");
        }
    }

    /// 低いウィンドウでは少なく見せる。まったく入らなくても 1 行は見せる。
    #[test]
    fn rows_shrink_to_the_room() {
        assert_eq!(rows_that_fit(5, 1000.0, 17.0), 5);
        assert_eq!(rows_that_fit(5, 51.0, 17.0), 3);
        assert_eq!(rows_that_fit(5, -20.0, 17.0), 1);
    }

    /// 取り下げた行のぶん、「新しい行」の数も減る。
    #[test]
    fn fresh_lines_follow_removals() {
        let mut c = CommandLine::new();
        c.warn("前の警告");
        c.view.fresh = 0;
        c.info("新しい案内");
        c.warn("新しい警告");
        c.retract_warning("前の警告");
        assert_eq!(c.view.fresh, 2);
        c.retract_warning("新しい警告");
        assert_eq!(c.view.fresh, 1);
        c.error("同じ");
        c.error("同じ");
        c.merge_repeated_error();
        assert_eq!(c.view.fresh, 2);
    }
}
