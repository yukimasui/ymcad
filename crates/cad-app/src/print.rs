//! 印刷と、PDF への保存（Issue #128、ADR-0066）。
//!
//! - [`window`] … 紙の見本と設定の窓。見本と、出てくる紙は、同じ [`Sheet`] から作る
//! - [`cups`] … プリンタへ送る（`lp`）
//! - [`PrintDesk`] … 窓・範囲を選ぶ間・裏で動いている仕事の持ち主。[`crate::file_ops::FileOps`] が持ち、
//!   窓が出ている間は、ほかの確認の窓と同じくアプリ全体を休ませる（`FileOps::is_modal`）
//!
//! 紙に置く計算と PDF の字は `cad_core::pdf`。ここは、選んでもらうことと、書く・送ることだけを持つ。

pub mod cups;
mod preview;
pub mod remember;
mod window;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cad_core::geom::Aabb;
use cad_core::pdf::{self, Ink, Paper, Pen, Ratio, Sheet, Zoom, PAPERS};
use cad_core::Document;

pub use cups::Cups;
use cups::Ticket;
use window::{Press, PrintWindow};

use crate::cmdline::calc;
use crate::notice::Notice;
use crate::storage;

/// 用紙。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaperChoice {
    /// [`PAPERS`] の何番目か。
    Named(usize),
    /// 大きさを打ったもの。
    Custom(Paper),
}

impl PaperChoice {
    /// 大きさ。
    #[must_use]
    pub fn size(self) -> Paper {
        match self {
            Self::Named(i) => PAPERS[i].1,
            Self::Custom(paper) => paper,
        }
    }

    /// 画面に出す名前。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Named(i) => PAPERS[i].0,
            Self::Custom(_) => "任意の大きさ",
        }
    }
}

/// 紙の向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// 図面が大きく入る向き。
    Auto,
    Portrait,
    Landscape,
}

/// 印刷する範囲。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// 見えている図形の全部。
    All,
    /// 窓を開いたときの作図領域。
    View,
    /// 図面の上で囲んだ所。図面ごとに違うので、次の起動までは覚えない。
    Window,
}

/// どこへ出すか。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Pdf,
    Printer(String),
}

/// 覚える設定。部数は入れない（覚えると、次に 1 枚だけ欲しいときも同じ数が出る）。
#[derive(Clone, Debug, PartialEq)]
pub struct PrintSettings {
    pub target: Target,
    pub paper: PaperChoice,
    pub turn: Turn,
    pub range: Range,
    pub zoom: Zoom,
    /// 余白 \[mm\]。
    pub margin: f64,
    /// 紙の真ん中に置くか。
    pub centered: bool,
    /// 線の太さ \[mm\]。
    pub line_width: f64,
    pub ink: Ink,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            // 試しに Enter を押しても、紙が減らないほう。
            target: Target::Pdf,
            paper: PaperChoice::Named(1),
            turn: Turn::Auto,
            range: Range::All,
            zoom: Zoom::Fit,
            margin: 10.0,
            centered: true,
            line_width: 0.18,
            ink: Ink::Black,
        }
    }
}

impl PrintSettings {
    /// 使える余白 \[mm\]。
    pub const MARGINS: std::ops::RangeInclusive<f64> = 0.0..=1000.0;
    /// 使える線の太さ \[mm\]。
    pub const LINE_WIDTHS: std::ops::RangeInclusive<f64> = 0.01..=5.0;

    fn pen(&self) -> Pen {
        Pen {
            width: self.line_width,
            ink: self.ink,
        }
    }
}

/// 尺度を読む。`1:50`・`50`（1:50 のこと）・`2:1`。全角でもよい。
#[must_use]
pub fn read_ratio(text: &str) -> Option<Ratio> {
    let text = calc::normalize(text);
    let (paper, drawing) = text.split_once([':', '/']).unwrap_or(("1", &text));
    let number = |text: &str| calc::number(text.trim()).filter(|v| v.is_finite() && *v > 0.0);
    let ratio = Ratio::new(number(paper)?, number(drawing)?);
    (ratio.factor().is_finite() && ratio.factor() > 0.0).then_some(ratio)
}

/// 「A3 横」。
fn paper_label(choice: PaperChoice, paper: Paper) -> String {
    let turn = if paper.height > paper.width {
        "縦"
    } else {
        "横"
    };
    match choice {
        PaperChoice::Named(_) => format!("{} {turn}", choice.name()),
        PaperChoice::Custom(_) => format!("{}×{}mm", paper.width, paper.height),
    }
}

/// 尺度の言い方。切りの悪いものは、3 桁ほどに丸めて「約」を付ける。
fn factor_label(factor: f64) -> String {
    let short = |v: f64| {
        let digits = if v < 10.0 {
            2
        } else if v < 100.0 {
            1
        } else {
            0
        };
        let text = format!("{v:.digits$}");
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    let (text, back) = if factor < 1.0 {
        let text = short(1.0 / factor);
        let back = text.parse::<f64>().map(|v| 1.0 / v);
        (format!("1:{text}"), back)
    } else {
        let text = short(factor);
        let back = text.parse::<f64>();
        (format!("{text}:1"), back)
    };
    let is_exact = back.is_ok_and(|b| cad_core::geom::tolerance::eq_len(b / factor, 1.0));
    if is_exact {
        text
    } else {
        format!("約 {text}")
    }
}

/// 窓で決まったこと。
#[derive(Debug)]
pub enum Decision {
    /// 図面の上で範囲を選んでもらう。
    PickArea,
    /// PDF の名前を決めてもらう。
    NamePdf,
    /// プリンタへ送り始めた。知らせる文。
    Started(Notice),
}

/// 裏で動いている仕事。
#[derive(Debug)]
struct Job {
    done: mpsc::Receiver<Result<Notice, String>>,
    /// 終わらなかったときに言う名前。
    what: &'static str,
}

/// 印刷の持ち主。
#[derive(Debug, Default)]
pub struct PrintDesk {
    settings: PrintSettings,
    window: Option<PrintWindow>,
    /// 図面の上で囲んだ範囲。
    area: Option<Aabb>,
    /// 範囲を選んでもらっている間（窓は引っ込んでいる）。
    picking: bool,
    cups: Cups,
    jobs: Vec<Job>,
}

impl PrintDesk {
    /// 覚えている設定。
    #[must_use]
    pub fn settings(&self) -> PrintSettings {
        self.settings.clone()
    }

    pub fn set_settings(&mut self, settings: PrintSettings) {
        self.settings = settings;
    }

    /// プリンタへ送る仕組みを差し替える。
    #[cfg(test)]
    pub fn set_cups(&mut self, cups: Cups) {
        self.cups = cups;
    }

    /// 図面の上で囲んだことにする。
    #[cfg(test)]
    pub fn remember_area(&mut self, area: Aabb) {
        self.area = Some(area);
    }

    /// 見本に出ている線と塗りの数。
    #[cfg(test)]
    pub fn shown_marks(&self) -> Option<usize> {
        self.window.as_ref()?.shown_marks()
    }

    /// 前の設定で窓を開く。`view` はいまの作図領域、`can_pick` は、図面の上で範囲を選べるか。
    ///
    /// # Errors
    ///
    /// 印刷するものが無いとき。
    pub fn open(&mut self, doc: &Document, view: Aabb, can_pick: bool) -> Result<(), String> {
        if doc.entities().iter().next().is_none() {
            return Err(
                "印刷する図形がありません。描くか、図面を開いてから印刷してください".into(),
            );
        }
        let mut settings = self.settings.clone();
        if settings.range == Range::Window && self.area.is_none() {
            settings.range = Range::All;
        }
        self.picking = false;
        self.window = Some(PrintWindow::new(settings, view, can_pick));
        Ok(())
    }

    /// 窓が出ているか（範囲を選んでいる間は、引っ込んでいるので `false`）。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.window.is_some() && !self.picking
    }

    /// 図面の上で範囲を選んでもらっている間か。
    #[must_use]
    pub fn is_picking(&self) -> bool {
        self.picking
    }

    /// 範囲を選び終えた（`None` はやめた）。窓を戻す。`view` はいまの作図領域（選ぶ間に動かせる）。
    pub fn picked(&mut self, area: Option<Aabb>, view: Aabb) {
        self.picking = false;
        let Some(window) = &mut self.window else {
            return;
        };
        window.set_view(view);
        if area.is_some() {
            self.area = area;
            window.use_area();
        }
    }

    /// 窓を閉じる。
    pub fn close(&mut self) {
        self.window = None;
        self.picking = false;
    }

    /// 図面が入れ替わった。前の図面で囲んだ範囲は使えない。
    pub fn drawing_replaced(&mut self) {
        self.close();
        self.area = None;
    }

    /// 窓を描く。決まったら返す。PDF の名前を決めている間も、窓は残っている（やめたら戻る）。
    pub fn show(&mut self, ctx: &egui::Context, doc: &Document) -> Option<Decision> {
        let window = self.window.as_mut().filter(|_| !self.picking)?;
        match window.show(ctx, doc, self.area, &self.cups)? {
            Press::Cancel => {
                self.close();
                None
            }
            Press::PickArea => {
                self.picking = true;
                Some(Decision::PickArea)
            }
            Press::Go => match window.target() {
                Target::Pdf => Some(Decision::NamePdf),
                Target::Printer(printer) => {
                    let notice = Notice::new(format!("プリンタ「{printer}」へ送っています…"));
                    self.print(ctx, printer, doc);
                    Some(Decision::Started(notice))
                }
            },
        }
    }

    /// 窓を閉じて、紙と、その言い方を取り出す。使った設定を覚える。
    fn take_sheet(&mut self) -> Option<(Sheet, String, u32)> {
        let window = self.window.take()?;
        let (settings, copies) = (window.settings(), window.copies());
        let sheet = window.into_sheet()?;
        let label = format!(
            "{}・{}",
            paper_label(settings.paper, sheet.placed.paper),
            factor_label(sheet.placed.factor)
        );
        self.settings = settings;
        Some((sheet, label, copies))
    }

    fn print(&mut self, ctx: &egui::Context, printer: String, doc: &Document) {
        let Some((sheet, label, copies)) = self.take_sheet() else {
            return;
        };
        let title = title_of(doc);
        let ticket = Ticket {
            printer,
            paper: sheet.placed.paper,
            copies,
            title: title.clone(),
        };
        let cups = self.cups.clone();
        self.start(ctx, "印刷", move || {
            cups.print(&ticket, &pdf::write(&sheet, &title))
                .map_err(|why| format!("「{}」で印刷できませんでした: {why}", ticket.printer))?;
            Ok(Notice::new(format!(
                "プリンタ「{}」へ送りました（{label}・{copies} 部）",
                ticket.printer
            )))
        });
    }

    /// 窓で決めたとおりの PDF を `path` に書き始める。
    pub fn save_pdf(&mut self, ctx: &egui::Context, path: PathBuf, doc: &Document) {
        let Some((sheet, label, _)) = self.take_sheet() else {
            return;
        };
        let title = title_of(doc);
        self.start(ctx, "PDF の保存", move || {
            storage::write_atomic(&path, &pdf::write(&sheet, &title))
                .map_err(|e| format!("PDF を保存できませんでした: {}: {e}", path.display()))?;
            Ok(Notice::new(format!(
                "PDF に保存しました: {}（{label}）",
                path.display()
            )))
        });
    }

    /// `work` を別のスレッドで始める。結果は [`Self::finished`]。
    fn start(
        &mut self,
        ctx: &egui::Context,
        what: &'static str,
        work: impl FnOnce() -> Result<Notice, String> + Send + 'static,
    ) {
        let (tx, done) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // 受け手がもういなければ、届かなくてよい。
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.jobs.push(Job { done, what });
    }

    /// 終わった仕事の結果を 1 つ取り出す。
    pub fn finished(&mut self) -> Option<Result<Notice, String>> {
        let mut results = self.jobs.iter().map(|job| match job.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(format!("{}が途中で止まりました", job.what)))
            }
        });
        let (index, result) = results
            .by_ref()
            .enumerate()
            .find_map(|(i, r)| Some((i, r?)))?;
        drop(results);
        self.jobs.remove(index);
        Some(result)
    }

    /// 残っている仕事が終わるのを待つ（アプリが終わるとき）。書きかけの PDF や、送りかけの印刷を
    /// 途中で切らない。返すのは、失敗した理由。
    pub fn wait(&mut self) -> Vec<String> {
        /// 返事をしないプリンタサーバのために、終わるのを止め続けない。
        const PATIENCE: Duration = Duration::from_secs(10);
        self.wait_within(PATIENCE)
    }

    /// 全部の仕事を合わせて `patience` まで待つ。
    fn wait_within(&mut self, patience: Duration) -> Vec<String> {
        let deadline = Instant::now() + patience;
        let results = self.jobs.drain(..).map(|job| {
            let rest = deadline.saturating_duration_since(Instant::now());
            let why = match job.done.recv_timeout(rest) {
                Ok(result) => return result.err(),
                Err(_) => "が終わりませんでした",
            };
            Some(format!("{}{why}", job.what))
        });
        results.flatten().collect()
    }
}

/// PDF の題と、印刷の待ち行列に出る名前。
fn title_of(doc: &Document) -> String {
    let stem = doc.path().and_then(Path::file_stem);
    stem.map_or_else(
        || "名称未設定".to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 終わらない仕事がいくつあっても、待つのは決めた長さまで。終わった仕事の失敗は、待たずに分かる。
    #[test]
    fn leaving_waits_once_for_all_the_jobs() {
        let mut desk = PrintDesk::default();
        let mut senders = Vec::new();
        for _ in 0..5 {
            let (tx, done) = mpsc::channel();
            senders.push(tx);
            desk.jobs.push(Job {
                done, what: "印刷"
            });
        }
        senders[4].send(Err("紙が無い".to_owned())).expect("届く");
        let start = Instant::now();
        let said = desk.wait_within(Duration::from_secs(1));
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(said.len(), 5);
        assert_eq!(said[4], "紙が無い");
    }

    #[test]
    fn ratios_are_read_the_ways_people_write_them() {
        let cases = [
            ("1:50", Some(Ratio::new(1.0, 50.0))),
            ("75", Some(Ratio::new(1.0, 75.0))),
            (" 1 / 25 ", Some(Ratio::new(1.0, 25.0))),
            ("2:1", Some(Ratio::new(2.0, 1.0))),
            ("１：２００", Some(Ratio::new(1.0, 200.0))),
            ("", None),
            ("0", None),
            ("1:0", None),
            ("1:-5", None),
            ("1:", None),
            ("原寸", None),
        ];
        for (text, expected) in cases {
            assert_eq!(read_ratio(text), expected, "{text}");
        }
    }

    #[test]
    fn factors_are_told_as_ratios() {
        let cases = [
            (1.0, "1:1"),
            (0.02, "1:50"),
            (0.4, "1:2.5"),
            (2.0, "2:1"),
            (1.0 / 47.314, "約 1:47.3"),
            (1.0 / 1234.5, "約 1:1234"),
            (3.123, "約 3.12:1"),
        ];
        for (factor, expected) in cases {
            assert_eq!(factor_label(factor), expected);
        }
    }
}
