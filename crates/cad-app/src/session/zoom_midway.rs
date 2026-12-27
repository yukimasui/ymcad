//! コマンドの途中で見る範囲を変える `'Z`（Issue #155、ADR-0083 の決定 5）。
//!
//! ツールは 1 つしか動かせないので、途中のツールを、その段階の状態ごと脇へ置いて ZOOM を動かし、終わったら
//! 戻す。図面と選択は、ZOOM が変えないので置いていく。

use cad_core::geom::{Point2, Vec2};
use cad_core::{Document, Geometry};

use super::aim::Aim;
use super::steps::Step;
use super::Session;
use crate::cmdline::{coord, prompt, DimensionInput};
use crate::command_label::display_name;
use crate::tools::view::ZoomTool;
use crate::tools::{Tool, ToolCtx};

/// コマンドの途中で `Z` と打たれたときに知らせる、途中での寄り方。
const HOW: &str = "途中で寄るには 'Z かホイール、全体は中ボタンのダブルクリック";

/// 脇へ置いたコマンド。
pub(super) struct Paused {
    tool: Box<dyn Tool>,
    awaiting_selection: bool,
    pub(super) steps: Vec<Step>,
    aim: Aim,
    way: Option<String>,
    /// 固定した長さ・角度。
    dimension: DimensionInput,
    /// 置いたときのカーソル。描きかけの形は、このままの姿で見せておく。
    cursor: Option<Point2>,
    /// 置いたときに選んでいた数。戻すまでにパネルで消した図形を数える。
    selected: usize,
}

impl Paused {
    pub(super) fn tool(&self) -> &dyn Tool {
        self.tool.as_ref()
    }

    /// 描きかけの形が、選択中の図形を平行移動しただけのものなら、その量（[`Session::moves_selection_by`]）。
    pub(super) fn moves_selection_by(&self) -> Option<Vec2> {
        let cursor = self.cursor.filter(|_| !self.awaiting_selection)?;
        self.tool.moves_selection_by(cursor)
    }

    /// 描きかけの形。どこへ寄るかの目当てになるので、窓を引いている間も消さない。
    pub(super) fn preview(&self, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let Some(cursor) = self.cursor.filter(|_| !self.awaiting_selection) else {
            return Vec::new();
        };
        // 打っている数は、倍率。
        let ctx = ToolCtx {
            typed: None,
            cursor: self.cursor,
            ..*ctx
        };
        self.tool.preview(cursor, &ctx)
    }
}

/// `'Z` の `'` を外した言葉。`'` が無ければ `None`。日本語入力が `’` にしたものも読む。
fn transparent(word: &str) -> Option<&str> {
    word.strip_prefix(['\'', '’'])
}

fn is_zoom(word: &str) -> bool {
    matches!(word, "Z" | "ZOOM")
}

fn upper(text: &str) -> String {
    coord::normalize_ascii(text).trim().to_uppercase()
}

/// 何も実行していないときの `'Z` は、`Z` と同じ。
pub(super) fn as_command(text: &str) -> Option<&'static str> {
    transparent(&upper(text))
        .filter(|w| is_zoom(w))
        .map(|_| "Z")
}

impl Session {
    /// コマンドの途中で `'Z` と打たれたら ZOOM を挟み、`Z` やほかの `'` つきのコマンドなら断って、`true`。
    ///
    /// `Z` を自分のオプションに使う段階では、そちらに任せる。
    pub(super) fn handle_zoom_word(&mut self, text: &str) -> bool {
        let word = upper(text);
        let is_ours = self
            .tool
            .as_ref()
            .is_some_and(|t| t.frames_view() || t.keeps_words_as_typed());
        if is_ours && !self.awaiting_selection {
            return false;
        }
        match transparent(&word) {
            Some(name) if is_zoom(name) => self.zoom_midway(),
            Some(name) => self.cmdline.error(format!(
                "'{name} は、コマンドの途中では使えません。途中で使えるのは 'Z（見る範囲を変える）だけです"
            )),
            None if is_zoom(&word) && !prompt::parse(&self.prompt()).has_option("Z") => {
                self.cmdline
                    .error(format!("不明なオプションです: {word}。{HOW}"));
            }
            None => return false,
        }
        true
    }

    /// `'` つきなら [`Self::handle_zoom_word`]。名前や式を打つ段階と、何も実行していないときは `false`。
    pub(super) fn handle_transparent(&mut self, text: &str) -> bool {
        let is_open = self.tool.is_some() && !self.wants_raw_text();
        is_open && transparent(&upper(text)).is_some() && self.handle_zoom_word(text)
    }

    fn zoom_midway(&mut self) {
        let Some(tool) = self.tool.replace(Box::new(ZoomTool::default())) else {
            return;
        };
        self.cmdline.dismiss_error();
        self.paused = Some(Paused {
            tool,
            awaiting_selection: std::mem::take(&mut self.awaiting_selection),
            steps: std::mem::take(&mut self.steps),
            aim: std::mem::take(&mut self.aim),
            way: self.way.take(),
            dimension: self.cmdline.hold_dimension(),
            cursor: self.cursor,
            selected: self.selection.len(),
        });
    }

    /// 挟んだ ZOOM をやめて、脇へ置いたコマンドをそのまま戻す。挟んでいなければ `None`。
    pub(super) fn put_back_paused(&mut self) -> Option<usize> {
        let paused = self.paused.take()?;
        self.end_tool();
        self.tool = Some(paused.tool);
        self.awaiting_selection = paused.awaiting_selection;
        self.steps = paused.steps;
        self.aim = paused.aim;
        self.way = paused.way;
        self.cmdline.restore_dimension(paused.dimension);
        Some(paused.selected)
    }

    /// 挟んだ ZOOM が終わった。続きに戻り、その間に図面が変わっていれば、続けられるかを確かめる。
    /// 挟んでいなければ `false`。
    pub(super) fn resume(&mut self, doc: &Document) -> bool {
        let Some(selected) = self.put_back_paused() else {
            return false;
        };
        self.cmdline.clear_input();
        if let Some(tool) = &self.tool {
            let name = display_name(tool.name());
            self.cmdline.info(format!("{name} の続きに戻りました"));
        }
        self.revalidate(doc, selected);
        true
    }
}
