//! 起動したときに出す、保存せずに終わった図面を開き直す窓。
//!
//! 画面の言葉は「自動保存」にする。「控え」は写しのことだと伝わりにくく、「自動保存」なら
//! ほかのソフトで見慣れている。
//!
//! **失う操作だけを押しにくくする。** 「捨てる」は同じ場所でもう一度聞き、そのときの既定は
//! 「捨てない」。Esc と ✕ では何も消えない。

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cad_core::Document;

use super::clock;
use super::launch::Id;
use super::store::{modified, Component, Leftover, Place};
use super::Inherited;

/// 元のファイルを調べるのを待つ上限。
const SOURCE_WAIT: Duration = Duration::from_secs(1);

const CHANGED: &str = "元のファイルには、この自動保存に入っていない変更があります";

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
    pub inherited: Inherited,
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
    /// 元のファイルの更新時刻（`Info::source_modified`）。
    base: Option<String>,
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
    /// `now` は、元のファイルのいまの更新時刻（[`look_up`]）。
    fn new(leftover: Leftover, when: String, now: Option<Option<String>>) -> Self {
        let Leftover {
            id,
            info,
            entities,
            ended,
            ..
        } = leftover;
        let mut warnings = Vec::new();
        if info.is_none() {
            warnings
                .push("元のファイルがどれだったか分かりません（開くと、名前の無い図面になります）");
        } else if !ended {
            // コンテナの作り直しや WSL の再起動でも、同じパソコンのものがこうなる。
            warnings.push(
                "別のパソコンか、再起動する前の環境で自動保存されたもののようです。\
                 別のパソコンなら、そちらで開いたままかもしれません",
            );
        }
        let (source, base, component) = info.map_or((None, None, None), |i| {
            (i.source, i.source_modified, i.component)
        });
        if source.is_some() {
            match now {
                None => warnings
                    .push("元のファイルを確かめられません（つながらない場所にあるようです）"),
                Some(None) => warnings.push("元のファイルが見つかりません"),
                Some(now) if now != base => warnings.push(CHANGED),
                Some(_) => {}
            }
        }
        Self {
            id,
            name: source.as_deref().and_then(Path::file_name).map_or_else(
                || "名称未設定".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            source,
            base,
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
            if *warning == CHANGED {
                message
                    .push_str("。上書きせずに残すには、別の名前で保存してください（Ctrl+Shift+S）");
            }
        }
        if !self.ended {
            message
                .push_str("\n  この自動保存は消さずに残しています。次に起動したときにまた出ます");
        }
        // 言い方は、編集中に保存したときの案内に合わせる（`Edited` の `note` と
        // `warning_after_saving`。何が起きるかは `Unfinished`）。
        match &self.component {
            Some(Component::Finished(name)) => message.push_str(&format!(
                "\n  編集中だった「{name}」は、編集を終えた形で開きました"
            )),
            Some(Component::Loose(name)) => message.push_str(&format!(
                "\n  注意: 「{name}」の編集を終えられないまま自動保存したので、\
                 配置が外れて、中身はばらの図形になっています"
            )),
            Some(Component::Emptied(name)) => message.push_str(&format!(
                "\n  注意: 「{name}」の編集を終えられないまま自動保存したので、\
                 配置が無くなっています（中身がすべて消されていました）"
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
    /// 前のフレームでフォーカスのあった、行のボタン。
    focused: Option<egui::Id>,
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
        let sources = found.iter().map(|l| l.info.as_ref()?.source.clone());
        let sources = look_up(sources, SOURCE_WAIT, modified);
        let rows: Vec<Row> = found
            .into_iter()
            .zip(sources)
            .map(|(leftover, source)| {
                let when = clock::describe(leftover.saved_at, now, &offset);
                Row::new(leftover, when, source)
            })
            .collect();
        (!rows.is_empty()).then_some(Self {
            place,
            rows,
            asking: None,
            focus: Some(Focus::First),
            focused: None,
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
                        let mut focused = None;
                        for (index, row) in self.rows.iter().enumerate() {
                            ui.separator();
                            let asking = self.asking == Some(row.id);
                            // 確かめる前と後の「捨てる」を別のボタンにする。
                            let shown = ui.push_id((row.id.to_string(), asking), |ui| {
                                show_row(ui, index, row, asking, &mut focus)
                            });
                            let (pressed, button) = shown.inner;
                            press = pressed.or(press);
                            focused = button.map(|b| (b, shown.response.rect)).or(focused);
                        }
                        self.reveal_focused(ui, focused);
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

    /// キーで別の行のボタンへ移ったら、その行が見えるように一覧を送る。
    ///
    /// 見えない行のボタンに Enter が効くと、どの図面を開くのか分からない。上にある名前から見せる。
    /// `focused` は、フォーカスのある行のボタン（[`show_row`]）と、その行の範囲。
    fn reveal_focused(&mut self, ui: &egui::Ui, focused: Option<(egui::Response, egui::Rect)>) {
        // `Response::gained_focus` は、矢印キーで移ったときには立たない（egui 0.36）。
        let id = focused.as_ref().map(|(button, _)| button.id);
        if std::mem::replace(&mut self.focused, id) == id {
            return;
        }
        if let Some((button, row)) = focused {
            // 1 行が入りきらないほど低い窓では、押すボタンのほうを見せる。
            let fits = row.height() < ui.clip_rect().height();
            ui.scroll_to_rect(if fits { row } else { button.rect }, None);
        }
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
        let (mut doc, repairs) = match self.place.open(row.id) {
            Some(Ok(drawing)) => drawing,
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
        for repair in repairs {
            message.push_str("\n  警告: ");
            message.push_str(&repair);
        }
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
            inherited: Inherited {
                id: row.ended.then_some(row.id),
                base: row.base.clone(),
            },
        })))
    }
}

/// それぞれのファイルの、いまの更新時刻。`limit` のうちに調べられなかったものは `None`。
///
/// つながらない共有フォルダにあると、調べるだけで何分も返ってこないことがある。起動が止まらない
/// ように、1 つずつ別のスレッドで調べる。
fn look_up(
    paths: impl Iterator<Item = Option<PathBuf>>,
    limit: Duration,
    modified: fn(&Path) -> Option<String>,
) -> Vec<Option<Option<String>>> {
    let (outbox, inbox) = mpsc::channel();
    let mut answers = Vec::new();
    for (index, path) in paths.enumerate() {
        answers.push(None);
        let Some(path) = path else {
            continue;
        };
        let outbox = outbox.clone();
        // スレッドを作れなければ、調べられなかったことになる。
        let _ = std::thread::Builder::new().spawn(move || outbox.send((index, modified(&path))));
    }
    drop(outbox);
    let deadline = Instant::now() + limit;
    while let Ok((index, answer)) =
        inbox.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        answers[index] = Some(answer);
    }
    answers
}

/// 1 行を描く。`focus` は、置く相手がこの行にあれば取り出す。
///
/// 返すのは、押されたボタンの仕事と、この行のボタンにフォーカスがあればそのボタン。
/// 場所からは見分けられない（一覧の外に隠れた行は、「あとで」と同じ場所に重なる）。
fn show_row(
    ui: &mut egui::Ui,
    index: usize,
    row: &Row,
    asking: bool,
    focus: &mut Option<Focus>,
) -> (Option<Press>, Option<egui::Response>) {
    let mut press = None;
    let mut focused = None;
    let mut button = |ui: &mut egui::Ui, text: &str, on: Press, focuses: &[Focus]| {
        let button = ui.button(text);
        if focus.is_some_and(|f| focuses.contains(&f)) {
            *focus = None;
            button.request_focus();
        }
        if button.clicked() {
            press = Some(on);
        }
        if button.has_focus() {
            focused = Some(button);
        }
    };

    // 長い名前・場所も、折り返して全部出す。末尾を省くと、いちばん見分けの付くところが消えるうえ、
    // ホバーで出る全文がボタンを隠す。
    ui.add(egui::Label::new(egui::RichText::new(&row.name).strong()).wrap());
    if let Some(dir) = row.source.as_deref().and_then(Path::parent) {
        ui.add(egui::Label::new(egui::RichText::new(dir.to_string_lossy()).weak()).wrap());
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
        return (None, None);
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
    (press, focused)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 返ってこない場所にあるファイルがあっても待ち続けず、ほかのファイルの結果は使う。
    #[test]
    fn a_source_that_never_answers_does_not_stop_the_start() {
        let modified = |path: &Path| {
            if path.ends_with("hang") {
                std::thread::sleep(Duration::from_secs(30));
            }
            path.ends_with("a").then(|| "1.0".to_owned())
        };
        let paths = [Some("/hang"), None, Some("/a"), Some("/nai")];
        let paths = paths.into_iter().map(|p| p.map(PathBuf::from));
        let start = Instant::now();
        let found = look_up(paths, Duration::from_millis(500), modified);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(
            found,
            [None, None, Some(Some("1.0".to_owned())), Some(None)]
        );
    }
}
