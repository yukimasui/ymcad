//! 起動したときに出す、保存せずに終わった図面を開き直す窓。
//!
//! 画面の言葉は「自動保存」にする。「控え」は写しのことだと伝わりにくく、「自動保存」なら
//! ほかのソフトで見慣れている。
//!
//! **失う操作だけを押しにくくする。** 「捨てる」は同じ場所でもう一度聞き、そのときの既定は
//! 「捨てない」。Esc と ✕ では何も消えない。

use std::path::{Path, PathBuf};

use cad_core::Document;

use super::clock;
use super::launch::Id;
use super::store::{modified, Component, Leftover, Place};

/// 窓で決まったこと。
#[derive(Debug)]
pub enum Choice {
    /// 自動保存から図面を開いた。
    Opened(Box<Reopened>),
    /// 何も開かずに閉じた。
    Closed {
        /// 待たせていた、これから開くファイル（起動の引数）。
        then: Option<PathBuf>,
    },
}

/// 自動保存から開いた図面。
#[derive(Debug)]
pub struct Reopened {
    pub doc: Document,
    /// 履歴へ出す案内。
    pub message: String,
    /// 引き継ぎ終えたら消してよい自動保存。
    pub inherited: Option<Id>,
}

/// キー操作の相手（次のフレームでフォーカスを置くボタン）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    /// 最初の「開く」。無ければ「あとで」。
    First,
    /// この行の「捨てない」。
    Keep(Id),
    /// この行の「捨てる」。
    Discard(Id),
}

/// 窓の 1 行（図面 1 つ）。
#[derive(Debug)]
struct Row {
    id: Id,
    /// 元のファイル。無ければ、まだ保存したことの無い図面。
    source: Option<PathBuf>,
    name: String,
    /// 図形の数。図面を読めなければ、その理由。
    entities: Result<usize, String>,
    /// 自動保存した時刻（「今日 14:32」）。
    when: String,
    /// 開く前に知っておくこと。
    warnings: Vec<&'static str>,
    component: Option<Component>,
    /// 書いた ymcad が終わったと言い切れるか。
    ended: bool,
    /// もう無い。または、捨てられなかった理由。
    problem: Option<String>,
    gone: bool,
}

impl Row {
    fn new(leftover: Leftover, when: String) -> Self {
        let Leftover {
            id,
            info,
            entities,
            ended,
            ..
        } = leftover;
        let mut warnings = Vec::new();
        match &info {
            None => warnings
                .push("元のファイルがどれだったか分かりません（開くと、名前の無い図面になります）"),
            Some(info) => {
                if let Some(source) = &info.source {
                    match modified(source) {
                        None => warnings.push("元のファイルが見つかりません"),
                        now if now != info.source_modified => {
                            warnings.push("元のファイルは、この自動保存のあとで変更されています")
                        }
                        _ => {}
                    }
                }
                if !ended {
                    warnings.push(
                        "別のパソコンで自動保存されたものです。そちらで開いたままかもしれません",
                    );
                }
            }
        }
        let (source, component) = info.map_or((None, None), |i| (i.source, i.component));
        Self {
            id,
            name: source.as_deref().and_then(Path::file_name).map_or_else(
                || "名称未設定".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            source,
            entities,
            when,
            warnings,
            component,
            ended,
            problem: None,
            gone: false,
        }
    }

    /// 開いた後、履歴へ出す案内。
    fn opened_message(&self) -> String {
        let place = self
            .source
            .as_ref()
            .map_or_else(|| self.name.clone(), |s| s.display().to_string());
        let mut message = format!(
            "自動保存から開きました: {place}（{} の内容）\n  まだ保存していません（保存: Ctrl+S）",
            self.when
        );
        for warning in &self.warnings {
            message.push_str("\n  注意: ");
            message.push_str(warning);
        }
        match &self.component {
            Some(Component::Finished(name)) => message.push_str(&format!(
                "\n  編集中だったコンポーネント「{name}」は、編集を終えた状態で開きました"
            )),
            Some(Component::Loose(name)) => message.push_str(&format!(
                "\n  注意: 編集中だったコンポーネント「{name}」の中身は、ばらの図形のままです\
                 （コンポーネントは編集する前の内容です）"
            )),
            None => {}
        }
        message
    }
}

/// 押されたボタン。番号は行の添字。
#[derive(Clone, Copy, Debug)]
enum Press {
    Open(usize),
    /// 1 回目の「捨てる」。
    AskDiscard(usize),
    /// 確かめた後の「捨てる」。
    Discard(usize),
    Keep(usize),
    Later,
}

/// 保存せずに終わった図面を開き直す窓。
#[derive(Debug)]
pub struct Recovery {
    place: Place,
    rows: Vec<Row>,
    /// 捨てるか確かめている行。
    asking: Option<Id>,
    focus: Option<Focus>,
    /// 閉じたら開くファイル（起動の引数）。
    then: Option<PathBuf>,
}

impl Recovery {
    /// `found` を並べた窓。1 つも無ければ `None`。
    #[must_use]
    pub fn new(place: Place, found: Vec<Leftover>) -> Option<Self> {
        Self::at(place, found, clock::now(), clock::local_offset)
    }

    /// `now` に開いた窓。`offset` はこのパソコンの時差（[`clock::describe`]）。
    fn at(
        place: Place,
        found: Vec<Leftover>,
        now: u64,
        offset: impl Fn(u64) -> Option<i64>,
    ) -> Option<Self> {
        let rows: Vec<Row> = found
            .into_iter()
            .map(|leftover| {
                let when = clock::describe(leftover.saved_at, now, &offset);
                Row::new(leftover, when)
            })
            .collect();
        (!rows.is_empty()).then_some(Self {
            place,
            rows,
            asking: None,
            focus: Some(Focus::First),
            then: None,
        })
    }

    /// 窓を閉じたら `path` を開く。
    pub fn open_later(&mut self, path: PathBuf) {
        self.then = Some(path);
    }

    /// 窓を描く。決まったら結果を返す（もう描かなくてよい）。
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Choice> {
        let mut press = self.draw(ctx);
        // 背景のクリックでは閉じない（未保存の確認と同じ）。
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            let asking = self.rows.iter().position(|row| Some(row.id) == self.asking);
            press = Some(asking.map_or(Press::Later, Press::Keep));
        }
        let choice = self.apply(press?)?;
        // 同じキーを、続けて動くコマンドラインに渡さない。
        ctx.input_mut(|i| {
            for key in [egui::Key::Enter, egui::Key::Space] {
                i.consume_key(egui::Modifiers::NONE, key);
            }
        });
        Some(choice)
    }

    fn draw(&mut self, ctx: &egui::Context) -> Option<Press> {
        let mut press = None;
        let mut focus = self.focus.take();
        egui::Modal::new(egui::Id::new("autosave_recovery"))
            .backdrop_color(egui::Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(560.0); // 捨てるかを確かめる 1 行が折り返さない幅
                ui.heading("保存せずに終わった図面があります");
                ui.add_space(6.0);
                ui.label("自動保存した内容を開いて、続きを作図できます。");
                ui.label("元のファイルは、保存するまで変わりません。");
                if self.rows.len() > 1 {
                    ui.label(
                        "開けるのは 1 つずつです。残りは、次に ymcad を起動したときにまた出ます。",
                    );
                }
                egui::ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.5)
                    .show(ui, |ui| {
                        for (index, row) in self.rows.iter().enumerate() {
                            ui.separator();
                            let asking = self.asking == Some(row.id);
                            // 確かめる前と後の「捨てる」を別のボタンにする。
                            ui.push_id((row.id.to_string(), asking), |ui| {
                                let pressed = show_row(ui, index, row, asking, &mut focus);
                                press = pressed.or(press);
                            });
                        }
                    });
                ui.separator();
                let later = ui
                    .button("あとで (Esc)")
                    .on_hover_text("何も捨てずに閉じます。次に ymcad を起動したときにまた出ます");
                if focus.take().is_some() {
                    later.request_focus();
                }
                if later.clicked() {
                    press = Some(Press::Later);
                }
            });
        press
    }

    /// 押されたボタンの仕事をする。窓を閉じるなら結果を返す。
    fn apply(&mut self, press: Press) -> Option<Choice> {
        match press {
            Press::Later => {
                return Some(Choice::Closed {
                    then: self.then.take(),
                });
            }
            Press::Open(index) => return self.open(index),
            Press::AskDiscard(index) => {
                let id = self.rows[index].id;
                self.asking = Some(id);
                self.focus = Some(Focus::Keep(id));
            }
            Press::Keep(index) => {
                self.asking = None;
                self.focus = Some(Focus::Discard(self.rows[index].id));
            }
            Press::Discard(index) => {
                self.asking = None;
                self.focus = Some(Focus::First);
                match self.place.remove(self.rows[index].id) {
                    Ok(()) => drop(self.rows.remove(index)),
                    Err(e) => {
                        self.rows[index].problem = Some(format!("捨てられませんでした: {e}"));
                    }
                }
                if self.rows.is_empty() {
                    return self.apply(Press::Later);
                }
            }
        }
        None
    }

    /// `index` 行目を開く。開けなければ、その行に理由を出して窓を残す。
    fn open(&mut self, index: usize) -> Option<Choice> {
        self.focus = Some(Focus::First);
        let row = &mut self.rows[index];
        // 窓を出している間に、ほかの ymcad が開いたり捨てたりしているかもしれないので、読み直す。
        let mut doc = match self.place.open(row.id) {
            Some(Ok(doc)) => doc,
            Some(Err(reason)) => {
                row.entities = Err(reason);
                return None;
            }
            None => {
                row.gone = true;
                row.problem =
                    Some("もうありません（ほかの ymcad で開いたか、捨てられています）".to_owned());
                return None;
            }
        };
        doc.mark_unsaved(row.source.clone());
        let mut message = row.opened_message();
        if let Some(then) = self.then.take() {
            // 同じファイルを開き直そうとしていたなら、それが開いたことになる。
            if row.source.as_ref() != Some(&then) {
                message.push_str(&format!(
                    "\n  指定されたファイルは開いていません: {}",
                    then.display()
                ));
            }
        }
        Some(Choice::Opened(Box::new(Reopened {
            doc,
            message,
            // まだ動いているかもしれない ymcad のものは、写すだけにして消さない。
            inherited: row.ended.then_some(row.id),
        })))
    }
}

/// 1 行を描く。`focus` は、置く相手がこの行にあれば取り出す。
fn show_row(
    ui: &mut egui::Ui,
    index: usize,
    row: &Row,
    asking: bool,
    focus: &mut Option<Focus>,
) -> Option<Press> {
    let mut press = None;
    let mut button = |ui: &mut egui::Ui, text: &str, on: Press, focuses: &[Focus]| {
        let button = ui.button(text);
        if focus.is_some_and(|f| focuses.contains(&f)) {
            *focus = None;
            button.request_focus();
        }
        if button.clicked() {
            press = Some(on);
        }
    };

    // 長い名前・場所は末尾を省く（ホバーで全部出る）。
    ui.add(egui::Label::new(egui::RichText::new(&row.name).strong()).truncate());
    if let Some(dir) = row.source.as_deref().and_then(Path::parent) {
        ui.add(egui::Label::new(egui::RichText::new(dir.to_string_lossy()).weak()).truncate());
    }
    match &row.entities {
        Ok(count) => {
            ui.label(format!("自動保存: {} ・ 図形 {count} 個", row.when));
        }
        Err(reason) => {
            ui.label(format!("自動保存: {}", row.when));
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("読めませんでした: {reason}"),
            );
        }
    }
    for warning in &row.warnings {
        ui.colored_label(ui.visuals().warn_fg_color, *warning);
    }
    if let Some(problem) = &row.problem {
        ui.colored_label(ui.visuals().error_fg_color, problem);
    }
    if row.gone {
        return None;
    }
    ui.horizontal(|ui| {
        if asking {
            // 押したばかりの「捨てる」の場所には文が来る。続けて押しても捨てない。
            ui.label(if row.source.is_some() {
                "捨てると元に戻せません（元のファイルは残ります）。"
            } else {
                "捨てると元に戻せません（ほかには保存されていません）。"
            });
            button(ui, "捨てない", Press::Keep(index), &[Focus::Keep(row.id)]);
            button(ui, "捨てる", Press::Discard(index), &[]);
        } else {
            if row.entities.is_ok() {
                button(ui, "開く", Press::Open(index), &[Focus::First]);
            }
            button(
                ui,
                "捨てる",
                Press::AskDiscard(index),
                &[Focus::Discard(row.id)],
            );
        }
    });
    press
}
