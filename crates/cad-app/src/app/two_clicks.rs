//! 2 回のクリックで囲む（Issue #143、ADR-0094）と、囲みをやめる `Esc`。始める・使うは `Session`。

use super::{window_between, CadApp, RectDrag, DRAG_THRESHOLD_PX};
use crate::cmdline::{LineKind, Submission};
use crate::selection::WindowMode;
use crate::session::ClickTarget;

impl CadApp {
    /// 選択の段階で押した。囲みの途中でも、グリップの上なら、引いて掴めるように囲みをやめる。
    pub(super) fn press_to_select(&mut self, drag: RectDrag, pick_tolerance: f64) {
        if self.is_window_over_grip(drag.from, drag.shift, pick_tolerance) {
            self.session.drop_window_start();
        }
        self.rect_drag = Some(drag);
    }

    /// 囲みの途中で、`pos` がグリップの上か。
    fn is_window_over_grip(&mut self, pos: egui::Pos2, shift: bool, pick_tolerance: f64) -> bool {
        if self.session.window_start().is_none() || !self.session.grips_enabled(&self.doc) {
            return false;
        }
        let at = self.viewport.screen_to_model(pos);
        let picker = self.hover.picker();
        let target = self
            .session
            .click_target(at, pick_tolerance, shift, &self.doc, picker);
        matches!(target, ClickTarget::Grip(_))
    }

    /// 選択の段階のクリック。`drag` で押して `to` で離した。`starts_window` が偽なら、何も無い所でも囲みを
    /// 始めない。
    ///
    /// 囲みの角は、見えている所（離した所）で決める。図形を選ぶのは押した所。
    pub(super) fn pick_or_corner(
        &mut self,
        drag: RectDrag,
        to: egui::Pos2,
        pick_tolerance: f64,
        starts_window: bool,
    ) {
        let [corner, pressed] = [to, drag.from].map(|p| self.viewport.screen_to_model(p));
        let is_idle = !self.session.has_active_tool();
        let is_corner = self.session.take_corner(
            corner,
            pressed,
            drag.shift,
            pick_tolerance,
            &mut self.doc,
            self.hover.picker(),
        );
        if is_corner {
            self.idle_click = is_idle;
        } else {
            self.place_point(drag.from, drag.shift, pick_tolerance);
        }
        if !starts_window {
            self.session.drop_window_start();
        }
    }

    /// 囲みの途中なら、1 つ目の角からカーソルまでの矩形。カーソルが作図領域の外にあっても続ける。
    /// グリップの上では、押せば掴むので出さない。
    pub(super) fn window_to_cursor(&mut self, ui: &egui::Ui) -> Option<(egui::Rect, WindowMode)> {
        let start = self.session.window_start()?;
        let (to, shift) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.shift));
        let to = to?;
        let pick_tolerance = self.viewport.px_to_model_len(super::PICK_RADIUS_PX);
        if self.is_window_over_grip(to, shift, pick_tolerance) {
            return None;
        }
        Some(window_between(self.viewport.model_to_screen(start.at), to))
    }

    /// ドラッグの囲みが見えているか。
    fn is_dragging_window(&self, ctx: &egui::Context) -> bool {
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let dragged = self.rect_drag.zip(pointer);
        dragged.is_some_and(|(d, to)| d.window(to, DRAG_THRESHOLD_PX).is_some())
    }

    /// ドラッグの囲みが見えている間の `Ctrl+Z` は、`Esc` と同じく囲みだけをやめる。やめたら `true`。
    pub(super) fn drop_dragged_window(&mut self, ctx: &egui::Context) -> bool {
        let is_dragging = self.is_dragging_window(ctx);
        if is_dragging {
            self.ignore_release |= ctx.input(|i| i.pointer.primary_down());
            self.rect_drag = None;
        }
        is_dragging
    }

    /// パネルの値を引いている途中の「元に戻す」は、`Esc` と同じく引くのだけをやめる。やめたら `true`。
    ///
    /// 押しただけで、まだ値が変わっていなければ、いつもどおり図面を戻す。ボタンをいま押しているかでは見ない。
    /// 離した知らせが同じフレームに届いても、値を入れるのはこの後。
    pub(super) fn drop_pulled_value(&mut self, ctx: &egui::Context) -> bool {
        let is_pulling = self.is_value_held
            && (self.component_panel.has_pulled() || self.properties_panel.has_pulled());
        if is_pulling {
            // 打った `U` は、パネルを描いた後に来ることがある。egui の知らせを待たせず、ここで捨てる。
            ctx.stop_dragging();
            self.component_panel.drop_pull();
            self.properties_panel.drop_pull();
            ctx.request_repaint();
        }
        is_pulling
    }

    /// 打って確定したものを実行する。値を引いている途中の `U` は、引くのだけをやめる。
    pub(super) fn apply_typed(&mut self, ctx: &egui::Context, submission: Submission) {
        if let Submission::Text(text) = &submission {
            if self.session.is_undo_word(text) && self.drop_pulled_value(ctx) {
                let line = format!("> {text}");
                self.session.cmdline.push_line(LineKind::Input, line);
                return;
            }
        }
        self.apply_submission(submission);
    }

    /// 引いている途中や囲みの途中の `Esc` は、それだけをやめる。選択もコマンドも残るので、すぐやり直せる。
    /// パネルの値を引いている途中も同じ。
    pub(super) fn drop_drag_on_escape(&mut self, ctx: &egui::Context) {
        let is_tracing = self.trace.as_ref().is_some_and(|t| t.is_moving);
        let is_dragging = self.is_dragging_window(ctx);
        // 打ちかけの文字と、上に開いた窓（`F1`・`F2`）のほうが先。囲みは次の `Esc` でやめる。
        let cmdline = &self.session.cmdline;
        let is_covered =
            self.help.is_open() || cmdline.is_full_history_open() || cmdline.has_input();
        let has_start = self.session.window_start().is_some() && !is_covered;
        // 値を元に戻すのは、それぞれのパネル。ここでは、選択を外すのに `Esc` を使わせないだけ。
        // 欄に打っている途中（ボタンを押していても）なら、`Esc` は打ちかけの値を取り消すのに使う。
        self.is_value_held = self.component_panel.take_held() | self.properties_panel.take_held();
        let is_pulling =
            self.is_value_held && cmdline.owns_keys() && ctx.input(|i| i.pointer.primary_down());
        if (is_tracing || is_dragging || has_start || is_pulling)
            && !self.session.is_composing()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            // ボタンをまだ押していれば、離しても、クリックにしない。
            self.ignore_release |= !is_pulling && ctx.input(|i| i.pointer.primary_down());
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
