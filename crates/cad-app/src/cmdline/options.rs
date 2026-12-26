//! 画面下のプロンプトの選択肢を、押せるようにする（Issue #159、ADR-0091）。
//!
//! `[閉じる(C)/元に戻す(U)] <Enter で終了>` のような選択肢を、括弧の代わりにボタンで並べる。押すと、
//! その字を打って `Enter` を押したのと同じ（[`crate::session::Session::press_choice`]）。
//!
//! カーソルのそばの案内は、カーソルに付いて動くので押しに行けない。そばで選ぶのは、作図領域の
//! `Shift`+右クリックのメニュー（`context_menu.rs`）で、同じ一覧（[`choices`]）から作る。

use super::prompt::{self, Prompt};
use super::{CommandLine, NOTE_COLOR};

/// ボタンの左右の余白 [px]。
const PAD: f32 = 6.0;
/// ボタンとボタンの間 [px]。
const GAP: f32 = 4.0;
/// 指示の文を縮めるときの、いちばん狭い幅 [px]。
const MIN_HEAD: f32 = 60.0;
/// 動的入力がオフのとき、入力欄に残す幅 [px]。
const MIN_INPUT: f32 = 130.0;
/// 文字を打っているか、値を固定しているときの、`Enter` の意味。
const CONFIRM: &str = "Enter で確定";

/// 押したときにすること。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// この字を打って `Enter`。
    Key(String),
    /// `Enter`。
    Enter,
}

/// 選択肢 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// ボタンの字（`閉じる(C)`・`Enter で終了`）。
    pub text: String,
    /// 名前（`閉じる`）。キーの字だけのもの（`[X / Y]`）では、その字。
    pub name: String,
    pub act: Act,
}

/// いまの段階の選択肢。プロンプトに出る順で、`Enter` は最後。
///
/// `more` … プロンプトに書ききれないもの（`Tool::option_hints`）
#[must_use]
pub fn choices(prompt_text: &str, more: &[(&str, &str)]) -> Vec<Choice> {
    from_prompt(&prompt::parse(prompt_text), more)
}

fn from_prompt(p: &Prompt, more: &[(&str, &str)]) -> Vec<Choice> {
    let key = |key: &str, text: String, name: &str| Choice {
        text,
        name: [name, key][usize::from(name.is_empty())].to_owned(),
        act: Act::Key(key.to_owned()),
    };
    let written = p.options.iter().filter(|o| !o.key.is_empty());
    let mut all: Vec<Choice> = written
        .map(|o| key(&o.key, o.as_written(), &o.label))
        .collect();
    all.extend(
        more.iter()
            .map(|(k, name)| key(k, format!("{name}({k})"), name)),
    );
    let mut enter = Vec::new();
    for k in &p.keys {
        // 書いてあるとおり、数字や英字の前だけ空ける（`Enter で 10 のまま`）。
        let gap = ["", " "][usize::from(k.meaning.starts_with(|c: char| c.is_ascii()))];
        let does = format!("で{gap}{}", k.meaning);
        // `(空の Enter・Esc で取り消し)` も、`Enter` で同じことができる。
        if k.key.contains("Enter") {
            enter.push(Choice {
                text: format!("Enter {does}"),
                name: k.meaning.clone(),
                act: Act::Enter,
            });
        } else if !k.key.contains("Esc") {
            all.push(key(&k.key, format!("{} {does}", k.key), &k.meaning));
        }
    }
    if let Some(default) = &p.default {
        let named = p.options.iter().find(|o| o.key == *default);
        let name = named.map_or(default, |o| &o.label);
        enter.push(Choice {
            text: format!("Enter で「{name}」"),
            name: name.clone(),
            act: Act::Enter,
        });
    }
    all.extend(enter);
    all
}

/// 指示の文。選択肢を除き、添え書き（`（複写 2 個）`）は残す。
fn head_of(p: &Prompt) -> String {
    let notes: String = p.notes.iter().map(|n| format!("（{n}）")).collect();
    format!("{}{notes}:", p.head)
}

/// 字の幅 [px]。
fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE);
    galley.size().x
}

impl CommandLine {
    /// 書ききれない選択肢（`Tool::option_hints`）と、いま押せるかを伝える。描く前に毎フレーム呼ぶ。
    pub fn set_choices(&mut self, more: &'static [(&'static str, &'static str)], pressable: bool) {
        self.more_choices = more;
        self.choices_pressable = pressable;
    }

    /// プロンプトの 1 行を描き、押された選択肢を返す。後ろに何も続けて描かないなら `is_alone`。
    ///
    /// 選択肢は必ず全部見せる。幅が足りなければ、まず指示の文を縮め（カーソルのそばにも出ている）、
    /// それでも足りなければボタンの字をキーだけにする。
    pub(super) fn show_prompt(
        &self,
        ui: &mut egui::Ui,
        prompt_text: &str,
        is_alone: bool,
    ) -> Option<Act> {
        let read = prompt::parse(prompt_text);
        let choices = from_prompt(&read, self.more_choices);
        if choices.is_empty() {
            ui.monospace(prompt_text);
            return None;
        }
        ui.spacing_mut().button_padding = egui::vec2(PAD, 0.0);
        let shown = |c: &Choice| match &c.act {
            Act::Enter if self.enter_confirms() => CONFIRM.to_owned(),
            _ => c.text.clone(),
        };
        // `Enter` の字が替わっても、ほかの物の場所は変えない。日本語入力の候補の窓が、入力欄に付いて
        // 動く（ADR-0034）。
        let width = |c: &Choice| {
            let confirm = match &c.act {
                Act::Enter => text_width(ui, CONFIRM),
                Act::Key(_) => 0.0,
            };
            text_width(ui, &c.text).max(confirm) + 2.0 * PAD
        };
        let mut texts: Vec<(String, f32)> = choices.iter().map(|c| (shown(c), width(c))).collect();
        let room = ui.available_width()
            - if is_alone {
                0.0
            } else {
                self.after_choices(ui)
            };
        let total = |texts: &[(String, f32)]| texts.iter().map(|(_, w)| w + GAP).sum::<f32>();
        if total(&texts) + MIN_HEAD > room {
            for (c, text) in choices.iter().zip(&mut texts) {
                let key = match &c.act {
                    Act::Key(key) => key,
                    Act::Enter => "Enter",
                };
                *text = (key.to_owned(), text_width(ui, key) + 2.0 * PAD);
            }
        }
        // 2 行目からは、打ち方の例。1 行目だけを縮める。
        let rest = prompt_text.split_once('\n').map_or("", |(_, rest)| rest);
        let head_room = (room - total(&texts)).max(MIN_HEAD);
        ui.scope(|ui| {
            ui.set_max_width(head_room);
            let line = |text: String| egui::RichText::new(text).monospace();
            if rest.is_empty() {
                ui.add(egui::Label::new(line(head_of(&read))).truncate());
            } else {
                ui.label(line(format!("{}\n{rest}", head_of(&read))));
            }
        });
        ui.spacing_mut().item_spacing.x = GAP;
        let mut pressed = None;
        for (c, (text, width)) in choices.into_iter().zip(texts) {
            let size = egui::vec2(width, ui.max_rect().height());
            // フォーカスは、いつもコマンドラインに置いておく（リボンのボタンと同じ。ADR-0037）。
            let button = egui::Button::new(text)
                .wrap_mode(egui::TextWrapMode::Extend)
                .sense(egui::Sense::CLICK)
                .min_size(size);
            let button = ui.add_enabled(self.choices_pressable, button);
            let same = match &c.act {
                Act::Key(key) => format!("{}（{key} を打って Enter と同じ）", c.name),
                Act::Enter => format!("{}（Enter・右クリックと同じ）", c.name),
            };
            if button.on_hover_text(same).clicked() {
                pressed = Some(c.act);
            }
        }
        pressed
    }

    /// 動的入力がオフのとき、選択肢の後ろに要る幅 [px]。
    fn after_choices(&self, ui: &egui::Ui) -> f32 {
        let note = self.note.as_ref().map_or(0.0, |note| {
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let galley = ui.painter().layout_no_wrap(note.clone(), font, NOTE_COLOR);
            galley.size().x + ui.spacing().item_spacing.x
        });
        MIN_INPUT + note
    }
}
