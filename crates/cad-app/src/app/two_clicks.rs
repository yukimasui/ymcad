//! 2 回のクリックで囲む（Issue #143、ADR-0094）と、囲みをやめる `Esc`。始める・使うは `Session`。

use super::{window_between, CadApp, DRAG_THRESHOLD_PX};
use crate::selection::WindowMode;

impl CadApp {
    /// 選択の段階のクリック。`starts_window` が偽なら、何も無い所でも囲みを始めない。
    pub(super) fn pick_or_corner(
        &mut self,
        pos: egui::Pos2,
        shift: bool,
        pick_tolerance: f64,
        starts_window: bool,
    ) {
        self.place_point(pos, shift, pick_tolerance);
        if !starts_window {
            self.session.drop_window_start();
        }
    }

    /// 囲みの途中なら、1 つ目の角からカーソルまでの矩形。カーソルが作図領域の外にあっても続ける。
    pub(super) fn window_to_cursor(&self, ui: &egui::Ui) -> Option<(egui::Rect, WindowMode)> {
        let start = self.session.window_start()?;
        let to = ui.input(|i| i.pointer.latest_pos())?;
        Some(window_between(self.viewport.model_to_screen(start.at), to))
    }

    /// 引いている途中や囲みの途中の `Esc` は、それだけをやめる。選択もコマンドも残るので、すぐやり直せる。
    pub(super) fn drop_drag_on_escape(&mut self, ctx: &egui::Context) {
        let is_tracing = self.trace.as_ref().is_some_and(|t| t.is_moving);
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let dragged = self.rect_drag.zip(pointer);
        let is_dragging = dragged.is_some_and(|(d, to)| d.window(to, DRAG_THRESHOLD_PX).is_some());
        // 打ちかけの文字と、上に開いた窓（`F1`・`F2`）のほうが先。囲みは次の `Esc` でやめる。
        let cmdline = &self.session.cmdline;
        let is_covered =
            self.help.is_open() || cmdline.is_full_history_open() || cmdline.has_input();
        let has_start = self.session.window_start().is_some() && !is_covered;
        if (is_tracing || is_dragging || has_start)
            && !self.session.is_composing()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            // ボタンをまだ押していれば、離しても、クリックにしない。
            self.ignore_release |= ctx.input(|i| i.pointer.primary_down());
            self.trace = None;
            self.rect_drag = None;
            self.session.drop_window_start();
        }
    }
}

/// 囲みの 1 つ目の角の印。カーソルを動かす前にも、始まったことが見えるように。
pub(super) fn draw_start(painter: &egui::Painter, at: egui::Pos2) {
    let mark = egui::Rect::from_center_size(at, egui::Vec2::splat(7.0));
    painter.rect_filled(
        mark,
        0.0,
        painter.ctx().global_style().visuals.strong_text_color(),
    );
}
