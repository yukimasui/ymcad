//! 何かを失うかもしれない操作の前に出す、確認の窓。
//!
//! どの確認でも同じ約束で動く。読まずに Enter を押しても、何も失わない。
//!
//! - Enter は、いつも何も失わない選択肢（[`Answer::Safe`]）。フォーカスの枠もそこから動かない
//! - 何かを失う選択肢（[`Answer::Lossy`]）は、クリックでしか選べない
//! - Esc はキャンセル。背景のクリックでは閉じない

/// 選ばれたもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// 何も失わない選択肢。
    Safe,
    /// 何かを失う選択肢。
    Lossy,
    /// やめる。
    Cancel,
}

/// 確認の窓。
#[derive(Clone, Debug)]
pub struct Confirm {
    /// 題。違う題の窓は、別の窓として扱う。
    pub title: String,
    pub lines: Vec<String>,
    /// `lines` の下に、警告の色で出す。
    pub warning: Option<String>,
    /// [`Answer::Safe`] のボタン。
    pub safe: &'static str,
    /// [`Answer::Lossy`] のボタン。
    pub lossy: &'static str,
}

impl Confirm {
    /// 窓を描く。選ばれたら返す（もう描かなくてよい）。
    pub fn show(&self, ctx: &egui::Context) -> Option<Answer> {
        // Enter / Space はボタンを描く前に奪う。egui のボタンはフォーカスがあると Enter / Space で
        // 押されるので、Tab を 1 回押した後の Enter が、何かを失うほうを選んでしまう。
        // キーリピートは「押した」ことにしない（`NEW` + Enter の長押しが、出てきた窓の答えに
        // なってしまう）。消費はするので、ボタンにも届かない。
        let enter = ctx.input_mut(|i| {
            let pressed = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            });
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
            pressed
        });
        let mut answer = enter.then_some(Answer::Safe);
        egui::Modal::new(egui::Id::new(("confirm", &self.title)))
            // 裏のコマンドラインの文字が目に入りにくいよう、既定（alpha 100）より少し暗くする。
            .backdrop_color(egui::Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(480.0); // 題が折り返さない幅
                ui.heading(&self.title);
                ui.add_space(6.0);
                for line in &self.lines {
                    ui.label(line);
                }
                if let Some(warning) = &self.warning {
                    ui.add_space(6.0);
                    ui.colored_label(ui.visuals().warn_fg_color, warning);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let safe = ui.button(format!("{} (Enter)", self.safe));
                    keep_focus(ui, safe.id);
                    let lossy = ui.button(self.lossy);
                    let cancel = ui.button("キャンセル (Esc)");
                    let clicked = [
                        (safe, Answer::Safe),
                        (lossy, Answer::Lossy),
                        (cancel, Answer::Cancel),
                    ]
                    .into_iter()
                    .find_map(|(button, answer)| button.clicked().then_some(answer));
                    answer = answer.or(clicked);
                });
            });
        // `should_close()` は背景のクリックでも真になる。誤クリックで閉じたくないので、Esc だけを
        // 自分で見る（Issue #24）。
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            answer = answer.or(Some(Answer::Cancel));
        }
        answer
    }
}

/// フォーカスの枠を `button` に置き、そこから動かさない。
///
/// Enter はいつも同じ選択肢なので、枠がほかのボタンへ動くと、枠と Enter の結果が食い違う。
/// Tab は egui がフレームの最初に処理するため、消費では間に合わない。`TextEdit` と同じ
/// フォーカスロックで、Tab・矢印を egui のフォーカス移動に使わせない。
fn keep_focus(ui: &egui::Ui, button: egui::Id) {
    ui.memory_mut(|m| {
        if !m.has_focus(button) {
            m.request_focus(button);
        }
        m.set_focus_lock_filter(
            button,
            egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: false,
            },
        );
    });
}
