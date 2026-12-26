//! 図面への操作として奪うキー（`Ctrl+A` 全選択・`Ctrl+Z` 元に戻す・`Ctrl+Y` やり直す・`Delete` 消す・
//! `Ctrl+C` コピー・`Ctrl+X` 切り取り）。
//!
//! どのキーも同じ規則で奪う（ADR-0035 / ADR-0044 / ADR-0052）。
//!
//! - キーの持ち主がコマンドラインで、変換中でなく、モーダルも出ていないときだけ
//!   （パネルの入力欄・IME・モーダルのキーは奪わない）
//! - **入力欄が空のときだけ。** 打ちかけの文字があれば奪わず、入力欄（`TextEdit`）が
//!   文字の全選択・取り消し・削除として受け取る。同じフレームで先に文字が届いていれば、
//!   その後のキーも入力欄のもの
//! - 修飾キーは厳密に比べる（`Ctrl+Alt+Z` では何もしない）
//! - どのキーかは `shortcuts` の表から決める
//!
//! 押した順に積んで [`DrawingKeys::next`] で 1 つずつ渡す（押し続けの繰り返しと、1 フレームに
//! 続けて届いたキーを取りこぼさない）。実行してよい段階かは `Session::handle_drawing_key` が決める。
//!
//! # 押し続け（キーリピート）は、押し始めを受け取ったときだけ続ける
//!
//! 打ちかけの文字を `Delete` を押し続けて消すと、文字が無くなった次の繰り返しから入力欄が空になる。
//! 繰り返しをそのまま受け取ると、選んである図形まで消えてしまう。`Ctrl+Z` も同じ。
//! なので、入力欄が受け取った押し始めの続きは、離して押し直すまで図面へは渡さない。

use std::collections::VecDeque;

use crate::shortcuts;

/// 図面への操作のキー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingKey {
    /// 全選択（`Ctrl+A`）。
    SelectAll,
    /// 元に戻す・1 手戻る（`Ctrl+Z`）。
    Undo,
    /// やり直す（`Ctrl+Y` / `Ctrl+Shift+Z`）。
    Redo,
    /// 選んだ図形を消す（`Delete`）。
    Erase,
    /// 選んだ図形をコピーする（`Ctrl+C`）。
    Copy,
    /// 基点を指してコピーする（`Ctrl+Shift+C`）。
    CopyBase,
    /// 選んだ図形を切り取る（`Ctrl+X`）。
    Cut,
    /// クリップボードの図形を貼る。`Ctrl+V` は文字列ごと届くので、ここではなく `app/clipboard.rs` が
    /// 受け取る。これはメニューの項目のため。
    Paste,
}

impl DrawingKey {
    /// 押したキーから決めるもの。コピーと切り取りは、egui がキーの代わりに専用のイベントで知らせる。
    const ALL: [Self; 4] = [Self::SelectAll, Self::Undo, Self::Redo, Self::Erase];

    /// 同じことをするコマンド。キーはこの名前で `shortcuts` の表から引く。
    #[must_use]
    pub fn command(self) -> &'static str {
        match self {
            Self::SelectAll => "SELECTALL",
            Self::Undo => "UNDO",
            Self::Redo => "REDO",
            Self::Erase => "ERASE",
            Self::Copy => "COPYCLIP",
            Self::CopyBase => "COPYBASE",
            Self::Cut => "CUTCLIP",
            Self::Paste => "PASTECLIP",
        }
    }

    /// `modifiers` + `key` が図面への操作のキーなら、それ。
    ///
    /// egui の `consume_key` は `Modifiers::matches_logically` で比べるので、余分な Shift・Alt が
    /// 付いていても一致する（Ctrl+Shift+A も Ctrl+A になる）。こちらは `matches_exact` で比べる。
    /// Ctrl と Command の違いは `matches_exact` が吸収する（Linux の Ctrl は `ctrl` と `command` の
    /// 両方が立つ）。
    fn from_press(key: egui::Key, modifiers: egui::Modifiers) -> Option<Self> {
        Self::ALL.into_iter().find(|k| {
            shortcuts::of(k.command())
                .iter()
                .any(|s| s.logical_key == key && modifiers.matches_exact(s.modifiers))
        })
    }
}

/// 奪ったキーの列。
#[derive(Debug, Default)]
pub(super) struct DrawingKeys {
    /// このフレームで奪ったキー（押した順）と、押し続けの繰り返しか。
    queue: VecDeque<(DrawingKey, bool)>,
    /// 押し始めを図面への操作として受け取り、まだ離していないキー。
    held: Option<egui::Key>,
    /// 切り取りのキーを押したままか。切り取りは `Event::Cut` で届き、押し続けの繰り返しかは分からない。
    cut_held: bool,
    /// [`Self::next`] で最後に渡したのが、押し続けの繰り返しか。
    is_repeat: bool,
}

impl DrawingKeys {
    /// このフレームのキーを調べ、奪うものを `i.events` から取り除いて積む。毎フレーム呼ぶ。
    ///
    /// `accept` … 奪ってよいか（モジュールの説明の規則）。偽でも、押し始めと離したことは追う。
    /// `text_selected` … 画面の文字を選んでいるか。選んでいれば、コピーはその文字のもの。
    pub(super) fn collect(&mut self, i: &mut egui::InputState, accept: bool, text_selected: bool) {
        self.queue.clear();
        let copy = if i.modifiers.shift {
            DrawingKey::CopyBase
        } else {
            DrawingKey::Copy
        };
        let mut accept = accept;
        i.events.retain(|event| match event {
            e if brings_text(e) => {
                accept = false;
                true
            }
            egui::Event::Copy | egui::Event::Cut if accept && !text_selected => {
                let is_cut = matches!(event, egui::Event::Cut);
                let key = if is_cut { DrawingKey::Cut } else { copy };
                self.queue.push_back((key, is_cut && self.cut_held));
                self.cut_held |= is_cut;
                false
            }
            egui::Event::WindowFocused(false) => {
                // 離したことが届かない。
                self.cut_held = false;
                true
            }
            egui::Event::Key {
                key,
                pressed: false,
                ..
            } => {
                if self.held == Some(*key) {
                    self.held = None;
                }
                if matches!(key, egui::Key::X | egui::Key::Cut | egui::Key::Delete) {
                    self.cut_held = false;
                }
                true
            }
            egui::Event::Key {
                key,
                modifiers,
                repeat,
                ..
            } => {
                let taken = DrawingKey::from_press(*key, *modifiers).filter(|_| accept);
                if !repeat {
                    self.held = taken.map(|_| *key);
                }
                if let Some(k) = taken {
                    if self.held == Some(*key) {
                        self.queue.push_back((k, *repeat));
                    }
                }
                taken.is_none()
            }
            _ => true,
        });
    }

    /// 次に実行するキー。
    pub(super) fn next(&mut self) -> Option<DrawingKey> {
        while let Some((key, repeat)) = self.queue.pop_front() {
            if !repeat || self.held.is_some() || key == DrawingKey::Cut {
                self.is_repeat = repeat;
                return Some(key);
            }
        }
        None
    }

    /// 最後に渡したキーが、押し続けの繰り返しか。
    pub(super) fn is_repeat(&self) -> bool {
        self.is_repeat
    }

    /// 押し続けの残りを捨てる。押し直すまで繰り返さない。
    pub(super) fn stop_repeat(&mut self) {
        self.held = None;
    }
}

/// 入力欄に文字を入れるイベントか。
///
/// 空の `Preedit` は数えない。GNOME の Wayland で fcitx5 を使うと、変換を終えた後もフォーカスを
/// 外すまで届き続けることがあり（egui-winit の注記）、数えるとその間 `Ctrl+Z` などが効かなくなる。
fn brings_text(event: &egui::Event) -> bool {
    use egui::{Event, ImeEvent};

    match event {
        Event::Text(text) | Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) => {
            !text.is_empty()
        }
        Event::Paste(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers};

    const CTRL: Modifiers = Modifiers::CTRL.plus(Modifiers::COMMAND);

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn repeat(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers,
        }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// 1 フレームぶんの入力。
    fn input(events: Vec<Event>) -> egui::InputState {
        let mut i = egui::InputState::default();
        i.events = events;
        i
    }

    /// 1 フレームぶんを渡し、受け取ったキーと、残ったイベントの数を返す。
    fn feed(k: &mut DrawingKeys, accept: bool, events: Vec<Event>) -> (Vec<DrawingKey>, usize) {
        let mut i = input(events);
        k.collect(&mut i, accept, false);
        let taken = std::iter::from_fn(|| k.next()).collect();
        (taken, i.events.len())
    }

    #[test]
    fn each_key_maps_to_its_operation() {
        let shift = CTRL.plus(Modifiers::SHIFT);
        for (key, modifiers, want) in [
            (Key::A, CTRL, DrawingKey::SelectAll),
            (Key::Z, CTRL, DrawingKey::Undo),
            (Key::Y, CTRL, DrawingKey::Redo),
            (Key::Z, shift, DrawingKey::Redo),
            (Key::Delete, Modifiers::NONE, DrawingKey::Erase),
        ] {
            let mut k = DrawingKeys::default();
            assert_eq!(
                feed(&mut k, true, vec![press(key, modifiers)]),
                (vec![want], 0),
                "{key:?} は奪う"
            );
        }
    }

    /// 余分な修飾キー・修飾キーの無い文字キーは奪わず、イベントも残す。
    #[test]
    fn other_modifiers_are_left_alone() {
        let alt = CTRL.plus(Modifiers::ALT);
        for (key, modifiers) in [
            (Key::A, CTRL.plus(Modifiers::SHIFT)),
            (Key::Z, alt),
            (Key::Y, CTRL.plus(Modifiers::SHIFT)),
            (Key::Z, Modifiers::NONE),
            (Key::Delete, Modifiers::SHIFT),
            (Key::Delete, CTRL),
        ] {
            let mut k = DrawingKeys::default();
            assert_eq!(
                feed(&mut k, true, vec![press(key, modifiers)]),
                (vec![], 1),
                "{modifiers:?} {key:?}"
            );
        }
    }

    /// 1 フレームに届いた順のまま受け取り、ほかのキー（Enter）は残す。
    #[test]
    fn several_keys_in_a_frame_keep_their_order() {
        let mut k = DrawingKeys::default();
        let (taken, left) = feed(
            &mut k,
            true,
            vec![
                press(Key::Z, CTRL),
                repeat(Key::Z, CTRL),
                release(Key::Z),
                press(Key::Enter, Modifiers::NONE),
                press(Key::Y, CTRL),
            ],
        );
        assert_eq!(
            taken,
            vec![DrawingKey::Undo, DrawingKey::Undo, DrawingKey::Redo]
        );
        assert_eq!(left, 2, "離したことと Enter は残る");
    }

    /// 同じフレームで先に文字・貼り付け・変換が届いていれば、その後のキーは入力欄のもの。
    #[test]
    fn keys_after_text_in_the_same_frame_belong_to_the_input() {
        for text in [
            Event::Text("5".to_owned()),
            Event::Paste("5".to_owned()),
            Event::Ime(egui::ImeEvent::Commit("線".to_owned())),
        ] {
            let mut k = DrawingKeys::default();
            let (taken, left) = feed(
                &mut k,
                true,
                vec![press(Key::Z, CTRL), text.clone(), press(Key::Z, CTRL)],
            );
            assert_eq!(taken, vec![DrawingKey::Undo], "{text:?}");
            assert_eq!(left, 2, "{text:?}");
        }
    }

    /// 変換を終えた後に届き続ける空の `Preedit` は、文字として数えない（GNOME + Wayland + fcitx5）。
    #[test]
    fn an_empty_preedit_does_not_take_the_keys_away() {
        let preedit = |text: &str| {
            Event::Ime(egui::ImeEvent::Preedit {
                text: text.to_owned(),
                active_range_chars: None,
            })
        };
        let mut k = DrawingKeys::default();
        let (taken, left) = feed(&mut k, true, vec![preedit(""), press(Key::Z, CTRL)]);
        assert_eq!((taken, left), (vec![DrawingKey::Undo], 1));

        let mut k = DrawingKeys::default();
        let (taken, left) = feed(&mut k, true, vec![preedit("せん"), press(Key::Z, CTRL)]);
        assert_eq!((taken, left), (vec![], 2), "打っている途中は入力欄のもの");
    }

    /// 入力欄が受け取った押し始めの続き（繰り返し）は、入力欄が空になっても図面へは渡さない。
    #[test]
    fn a_repeat_started_in_the_input_never_reaches_the_drawing() {
        for (key, modifiers, op) in [
            (Key::Delete, Modifiers::NONE, DrawingKey::Erase),
            (Key::Z, CTRL, DrawingKey::Undo),
        ] {
            let mut k = DrawingKeys::default();
            let none = Vec::new();
            assert_eq!(feed(&mut k, false, vec![press(key, modifiers)]).0, none);
            assert_eq!(feed(&mut k, false, vec![repeat(key, modifiers)]).0, none);
            assert_eq!(feed(&mut k, true, vec![repeat(key, modifiers)]).0, none);
            assert_eq!(feed(&mut k, true, vec![release(key)]).0, none);
            // 前に図面が受け取ったことがあっても、間の押し始めを入力欄が受け取っていれば同じ。
            assert_eq!(feed(&mut k, true, vec![press(key, modifiers)]).0, vec![op]);
            assert_eq!(feed(&mut k, false, vec![press(key, modifiers)]).0, none);
            assert_eq!(feed(&mut k, true, vec![repeat(key, modifiers)]).0, none);
            // 押し直せば効く。
            assert_eq!(feed(&mut k, true, vec![press(key, modifiers)]).0, vec![op]);
            assert_eq!(feed(&mut k, true, vec![repeat(key, modifiers)]).0, vec![op]);
        }
    }

    /// 止めたら、押し直すまで繰り返さない。同じフレームに届いている繰り返しも捨てる。
    #[test]
    fn stopping_drops_the_rest_of_the_repeat() {
        let mut k = DrawingKeys::default();
        let mut i = input(vec![
            press(Key::Z, CTRL),
            repeat(Key::Z, CTRL),
            repeat(Key::Z, CTRL),
        ]);
        k.collect(&mut i, true, false);
        assert_eq!(k.next(), Some(DrawingKey::Undo));
        k.stop_repeat();
        assert_eq!(k.next(), None);
        assert_eq!(feed(&mut k, true, vec![repeat(Key::Z, CTRL)]).0, vec![]);
        assert_eq!(
            feed(&mut k, true, vec![release(Key::Z), press(Key::Z, CTRL)]).0,
            vec![DrawingKey::Undo]
        );
    }
}
