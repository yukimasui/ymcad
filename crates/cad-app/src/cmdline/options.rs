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
/// 1 手戻る選択肢のキー（ADR-0052）。
const UNDO: &str = "U";

/// 押したときにすること。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// この字を打って `Enter`。
    Key(String),
    /// `Enter`。
    Enter,
}

/// 押した選択肢。続けて押したときに、別の選択肢を押さないようにする。
#[derive(Debug)]
pub(super) struct Pressed {
    act: Act,
    /// 並びの何番目か。
    slot: usize,
    rect: egui::Rect,
    /// 押したときのプロンプト。
    prompt: String,
    /// 押して替わった先のプロンプト。
    next: Option<String>,
    /// ボタンの字をキーだけにしていたら、そのときの行の幅。
    short_in: Option<f32>,
}

/// 押した所に来るもの。
enum Place {
    /// この番号の選択肢を、押したボタンの全体に重ねる。
    Same(usize),
    /// 何も置かない。
    Avoid,
}

impl Pressed {
    /// 押した所に何を置くか。もう気にしなくてよければ `None`。
    ///
    /// 同じ選択肢が残っていれば、それ。無ければ、同じ番目のもの（PLINE の「円弧」と「線分」のように、
    /// もう一度押すと元に戻る組が多い）。`Enter` は、描きかけや値を決めてしまうので置かない。
    fn place(&mut self, choices: &[Choice], prompt: &str) -> Option<Place> {
        if let Some(i) = choices.iter().position(|c| c.act == self.act) {
            return Some(Place::Same(i));
        }
        if self.prompt == prompt || self.next.as_ref().is_some_and(|next| next != prompt) {
            return None;
        }
        let is_new = self.next.is_none();
        self.next = Some(prompt.to_owned());
        let twin = choices
            .get(self.slot)
            .filter(|c| is_new && c.act != Act::Enter && !c.is_undo());
        let Some(twin) = twin else {
            return Some(Place::Avoid);
        };
        self.act = twin.act.clone();
        Some(Place::Same(self.slot))
    }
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

impl Choice {
    /// 1 手戻る選択肢か。
    fn is_undo(&self) -> bool {
        self.act == Act::Key(UNDO.to_owned())
    }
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
    /// 書ききれない選択肢（`Tool::option_hints`）と、いま押せるか、`Enter` が図面の上でだけ効くかを伝える。
    /// 描く前に毎フレーム呼ぶ。
    pub fn set_choices(
        &mut self,
        more: &'static [(&'static str, &'static str)],
        pressable: bool,
        enter_on_canvas: bool,
    ) {
        self.more_choices = more;
        self.choices_pressable = pressable;
        self.enter_on_canvas = enter_on_canvas;
    }

    /// プロンプトの 1 行を描き、押された選択肢を返す。後ろに何も続けて描かないなら `is_alone`。
    ///
    /// 選択肢は必ず全部見せる。幅が足りなければ、まず指示の文を縮め（カーソルのそばにも出ている）、
    /// それでも足りなければボタンの字をキーだけにする。
    ///
    /// **続けて押しても、同じ所に別の選択肢が来ないように並べる。** 「元に戻す」は、いつも行の先頭に置く。
    /// 無くなった後のそこには、指示の文が来る。ほかは、指示の文の幅を変えて合わせる（[`Pressed::place`]）。
    pub(super) fn show_prompt(
        &mut self,
        ui: &mut egui::Ui,
        prompt_text: &str,
        is_alone: bool,
    ) -> Option<Act> {
        #[cfg(test)]
        self.drawn_choices.clear();
        let read = prompt::parse(prompt_text);
        let mut choices = from_prompt(&read, self.more_choices);
        // 押しても断られる `Enter` は、書いておくだけにする。
        let enter = choices.iter().position(|c| c.act == Act::Enter);
        let note = enter.filter(|_| self.enter_on_canvas).map(|i| {
            let does = choices.remove(i).text;
            format!("図面の上の {does}")
        });
        if choices.is_empty() {
            self.pressed_choice = None;
            ui.monospace(prompt_text);
            return None;
        }
        if let Some(i) = choices.iter().position(Choice::is_undo) {
            choices[..=i].rotate_right(1);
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
        let mut room = ui.available_width()
            - if is_alone {
                0.0
            } else {
                self.after_choices(ui)
            };
        let total = |texts: &[(String, f32)]| texts.iter().map(|(_, w)| w + GAP).sum::<f32>();
        // 「元に戻す」の無くなった所には、指示の文だけが来る。
        let has_undo = choices[0].is_undo();
        let min_head = if has_undo {
            MIN_HEAD
        } else {
            text_width(ui, "元に戻す(U)") + 2.0 * PAD + GAP
        };
        let placed = self.pressed_choice.take().and_then(|mut pressed| {
            let place = pressed.place(&choices, prompt_text)?;
            Some((place, pressed))
        });
        // 押して値の字が短くなっても、キーだけのボタンを元の字に戻さない。戻すと、並びが全部動く。
        let was_short = placed.as_ref().and_then(|(_, pressed)| pressed.short_in);
        let is_short =
            total(&texts) + min_head > room || was_short.is_some_and(|before| room <= before);
        let short_in = is_short.then_some(room);
        if is_short {
            for (c, text) in choices.iter().zip(&mut texts) {
                let key = match &c.act {
                    Act::Key(key) => key,
                    Act::Enter => "Enter",
                };
                *text = (key.to_owned(), text_width(ui, key) + 2.0 * PAD);
            }
        }
        // 書いておくだけのものは、選択肢を縮めるほどではない。同じことはカーソルのそばにも出ている。
        let note = note.map(|note| (text_width(ui, &note) + GAP, note));
        let note = note.filter(|(width, _)| total(&texts) + min_head + width <= room);
        room -= note.as_ref().map_or(0.0, |(width, _)| *width);
        let left = ui.cursor().left();
        // 押した所に置くための、指示の文の幅。
        let kept_head = placed.map(|(place, pressed)| {
            let rect = pressed.rect;
            self.pressed_choice = Some(pressed);
            let first = usize::from(has_undo);
            let head_left = left + total(&texts[..first]);
            match place {
                Place::Same(i) => {
                    texts[i].1 = texts[i].1.max(rect.width());
                    rect.left() - head_left - total(&texts[first..i])
                }
                Place::Avoid => {
                    let (after, others) = (rect.right() + GAP - head_left, total(&texts[first..]));
                    let before = rect.left() - head_left - others;
                    let fits_after = after + total(&texts) <= room;
                    [before, after][usize::from(fits_after || before < min_head)]
                }
            }
        });
        // 2 行目からは、打ち方の例。1 行目だけを縮める。
        let rest = prompt_text.split_once('\n').map_or("", |(_, rest)| rest);
        let head_room = (room - total(&texts)).max(min_head);
        let head_width = kept_head.map(|w| w.clamp(min_head, head_room));
        let line = |text: String| egui::RichText::new(text).monospace();
        let head = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let shown = ui.scope(|ui| {
                ui.set_max_width(head_width.unwrap_or(head_room) - GAP);
                if rest.is_empty() {
                    ui.add(egui::Label::new(line(head_of(&read))).truncate());
                } else {
                    ui.label(line(format!("{}\n{rest}", head_of(&read))));
                }
            });
            let blank = head_width.unwrap_or(min_head) - GAP - shown.response.rect.width();
            if blank > 0.0 {
                ui.add_space(blank);
            }
        };
        let mut head = Some(head);
        if !has_undo {
            if let Some(head) = head.take() {
                head(ui);
            }
        }
        ui.spacing_mut().item_spacing.x = GAP;
        let mut pressed = None;
        for (slot, (c, (text, width))) in choices.into_iter().zip(texts).enumerate() {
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
            let button = button.on_hover_text(same);
            #[cfg(test)]
            self.drawn_choices.push((c.clone(), button.rect));
            if button.clicked() {
                // `Enter` は、段階ごとに意味が違う。場所を取っておくほど続けて押すものでもない。
                let stays = c.act != Act::Enter && !c.is_undo();
                self.pressed_choice = stays.then(|| Pressed {
                    act: c.act.clone(),
                    slot,
                    rect: button.rect,
                    prompt: prompt_text.to_owned(),
                    next: None,
                    short_in,
                });
                pressed = Some(c.act);
            }
            if let Some(head) = head.take() {
                head(ui);
            }
        }
        if let Some((_, note)) = note {
            ui.weak(note);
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
