//! `F2` で、履歴を全部見る（Issue #153、ADR-0059 決定 9）。
//!
//! 作図領域に重ねて出す。作図領域の大きさは変えないので図は動かず、境目で決めた行数も変わらない。

use super::copy_number::answer_line;
use super::history::{line_pitch, line_text, LINE_GAP, NOTICE_MARGIN};
use super::{CommandLine, LineKind};
use crate::shortcuts;

const ID: &str = "ymcad_full_history";

/// 全部見る窓の開け閉め。
#[derive(Debug, Default)]
pub(super) struct FullHistory {
    is_open: bool,
    /// 開いた回数。開くたびに、いちばん新しい行から見せる。
    opened: u32,
    /// 直近に描いた矩形（テスト用）。
    #[cfg(test)]
    drawn: Option<egui::Rect>,
}

/// 下に添える、閉じ方。
fn how_to_close() -> String {
    let key = shortcuts::label(&shortcuts::FULL_HISTORY);
    format!("{key} か Esc で閉じます。ホイールで上へ読めます")
}

impl CommandLine {
    /// 全部見る窓を開く・閉じる。
    pub fn toggle_full_history(&mut self) {
        let full = &mut self.full_history;
        full.is_open = !full.is_open;
        full.opened = full.opened.wrapping_add(u32::from(full.is_open));
    }

    /// 全部見る窓が開いているか。
    #[must_use]
    pub fn is_full_history_open(&self) -> bool {
        self.full_history.is_open
    }

    /// 閉じる。
    pub fn close_full_history(&mut self) {
        self.full_history.is_open = false;
    }

    /// 開いている間の `Esc` を、閉じるのに使う。実行中のコマンドは中断しない。
    ///
    /// **`begin_frame` より前に呼ぶ。** 変換中の `Esc` は日本語入力のもの（ADR-0002）。
    pub fn close_full_history_on_escape(&mut self, ctx: &egui::Context) {
        if self.full_history.is_open
            && !self.is_composing()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.close_full_history();
        }
    }

    /// 開いていれば、`canvas` に重ねて描く。描いたか。
    ///
    /// 上のクリックとホイールは、下の図面には届かない。
    pub fn show_full_history(&mut self, ctx: &egui::Context, canvas: egui::Rect) -> bool {
        #[cfg(test)]
        {
            self.full_history.drawn = None;
        }
        if !self.full_history.is_open {
            return false;
        }
        let inside = canvas.shrink(NOTICE_MARGIN);
        let area = egui::Area::new(egui::Id::new(ID))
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
                    let pitch = line_pitch(ui);
                    let size = (inside.size() - margin).max(egui::Vec2::ZERO);
                    ui.set_width(size.x);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical()
                        .id_salt(self.full_history.opened)
                        .stick_to_bottom(true)
                        .auto_shrink([false, true])
                        .max_height((size.y - pitch - LINE_GAP).max(pitch))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (i, line) in self.history.iter().enumerate() {
                                if line.kind == LineKind::Answer {
                                    let copied = &mut self.view.copied;
                                    answer_line(ui, (i, line), pitch, false, copied);
                                    continue;
                                }
                                let text = line_text(ui, line, pitch);
                                ui.add(egui::Label::new(text).selectable(false));
                            }
                        });
                    ui.add_space(LINE_GAP);
                    let how = egui::RichText::new(how_to_close())
                        .monospace()
                        .color(ui.visuals().text_color());
                    ui.add(egui::Label::new(how).selectable(false));
                });
            });
        #[cfg(test)]
        {
            self.full_history.drawn = Some(area.response.rect);
        }
        #[cfg(not(test))]
        let _ = area;
        true
    }

    /// いま出ている、全部見る窓の矩形（テスト用）。
    #[cfg(test)]
    pub fn full_history_rect(&self) -> Option<egui::Rect> {
        self.full_history.drawn
    }
}
