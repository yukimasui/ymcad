//! システムのクリップボードとのやりとり（Issue #125、ADR-0064）。
//!
//! 読むのは egui の `Event::Paste` だけ。`Ctrl+V` では egui が送り、コマンドとメニューからは
//! `RequestPaste` で頼む（次のフレームに届く。クリップボードが空なら何も届かない）。

use super::CadApp;
use crate::clipboard::is_clip;
use crate::session::Place;

/// 頼んだ貼り付けが届くのを待つフレーム数。これを過ぎたら、クリップボードは空。
const WAIT_FRAMES: u8 = 3;

const NOT_IN_A_FIELD: &str =
    "図形は文字の欄には貼り付けられません。図面をクリックしてから Ctrl+V で貼り付けてください";

const TYPING_TEXT: &str =
    "文字の入力中は、図形を貼り付けられません。Enter で文字を確定してから Ctrl+V で貼り付けてください";

/// 貼り付けの、届いた文字列と、待っている分。
#[derive(Default)]
pub(super) struct Incoming {
    text: Option<String>,
    /// 頼んだ場所と、あと何フレーム待つか。
    waiting: Option<(Place, u8)>,
}

impl CadApp {
    /// 図形の貼り付けを、入力欄より先に取り出す。何十 MB にもなるので、欄へ入れない。
    ///
    /// イベントは空にして残す（開いているメニューを閉じるなど、貼り付けがあったこと自体は伝える）。
    pub(super) fn take_pasted_shapes(&mut self, ctx: &egui::Context) {
        let is_ours = self.incoming.waiting.is_some();
        self.incoming.text = ctx.input_mut(|i| {
            let mut pasted = i.events.iter_mut().filter_map(|event| match event {
                egui::Event::Paste(text) => Some(text),
                _ => None,
            });
            pasted
                .find(|text| is_ours || is_clip(text))
                .map(std::mem::take)
        });
    }

    /// 取り出した図形を貼る。キーの持ち主が決まった後（`CommandLine::begin_frame` の後）に呼ぶ。
    pub(super) fn paste_arrived(&mut self, ctx: &egui::Context) {
        let waiting = self.incoming.waiting.take();
        let Some(text) = self.incoming.text.take() else {
            match waiting {
                Some((place, frames @ 1..)) => {
                    self.incoming.waiting = Some((place, frames - 1));
                    ctx.request_repaint();
                }
                // 何も届かなかった。図形でない文字と同じに断る。
                Some((place, 0)) => self.session.paste("", place, &mut self.doc),
                None => {}
            }
            return;
        };
        if self.files.is_modal() {
            return;
        }
        let cmdline = &self.session.cmdline;
        if waiting.is_none() && (!cmdline.owns_keys() || cmdline.is_composing()) {
            // 文字の入力中に図面をクリックすると、次の文字の入力が始まる。
            let is_typing = self.session.text_entry().is_some();
            let why = if is_typing {
                TYPING_TEXT
            } else {
                NOT_IN_A_FIELD
            };
            self.session.cmdline.info(why);
            return;
        }
        let place = waiting.map_or(Place::Cursor, |(place, _)| place);
        let revision = self.doc.revision();
        self.session.paste(&text, place, &mut self.doc);
        if place == Place::Original && self.doc.revision() != revision {
            let visible = self.viewport.visible_model_rect();
            self.session.tell_if_off_screen(visible, &self.doc);
        }
        self.drain_session_actions();
    }

    /// このフレームで頼まれたコピーと貼り付けを、システムへ渡す。
    pub(super) fn send_to_clipboard(&mut self, ctx: &egui::Context) {
        if let Some(text) = self.session.take_copied() {
            ctx.copy_text(text);
        }
        if let Some(place) = self.session.take_paste_request() {
            self.incoming.waiting = Some((place, WAIT_FRAMES));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ctx.request_repaint();
        }
    }
}
