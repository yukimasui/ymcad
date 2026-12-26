//! 図形のコピー・切り取り・貼り付け（Issue #125、ADR-0064）。
//!
//! システムのクリップボードに触れるのはアプリの側（`app/clipboard.rs`）。ここは、置く文字列を渡し、
//! 届いた文字列を受け取るだけ。

use cad_core::command::DeleteEntities;
use cad_core::geom::{Aabb, Point2, Vec2};
use cad_core::{Document, EntityId};

use super::{bounds_of, Session};
use crate::clipboard::{self, Clip};
use crate::cmdline::keys::DrawingKey;
use crate::selection;
use crate::tools::paste::{put, PasteTool};
use crate::tools::StepOutcome;
use crate::unseen;

const NOTHING_TO_COPY: &str = "コピーする図形を選んでください";
const NOTHING_TO_CUT: &str = "切り取る図形を選んでください";
const CUT_UNAVAILABLE: &str = "切り取り: コマンドの途中では使えません（Enter か Esc で終えてから）";

const OFF_SCREEN: &str = "貼り付けた図形は、画面の外にあります（Z → O で見えます）";

/// 貼る場所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// カーソルに付けて、位置を聞く（`PASTECLIP`）。
    Cursor,
    /// コピーしたときと同じ座標（`PASTEORIG`）。
    Original,
}

/// クリップボードとのやりとりのうち、アプリがまだ受け取っていない分。
#[derive(Debug, Default)]
pub(super) struct Exchange {
    copied: Option<String>,
    wanted: Option<Place>,
}

impl Session {
    /// クリップボードへ置く文字列を取り出す。
    pub fn take_copied(&mut self) -> Option<String> {
        self.exchange.copied.take()
    }

    /// コマンドやメニューから頼まれた貼り付けを取り出す。中身はアプリがシステムに聞く。
    pub fn take_paste_request(&mut self) -> Option<Place> {
        self.exchange.wanted.take()
    }

    pub(super) fn request_paste(&mut self, place: Place) {
        self.exchange.wanted = Some(place);
    }

    /// 選んだ図形をコピーする。`base` を省くと、図形ぜんたいの左下が基点になる。
    /// 実行中のコマンドと選択は変えない。
    pub(super) fn copy_selection(&mut self, base: Option<Point2>, doc: &Document) {
        if self.selection.is_empty() {
            self.info_once(NOTHING_TO_COPY);
            return;
        }
        if self.put_on_clipboard(base, doc) {
            let count = self.selection.len();
            self.cmdline
                .info(format!("{count} 個のオブジェクトをコピーしました"));
        }
    }

    /// 選んだ図形をコピーして消す。コピーできなければ消さない。
    pub(super) fn cut_selection(&mut self, doc: &mut Document) {
        if self.tool.is_some() {
            self.info_once(CUT_UNAVAILABLE);
            return;
        }
        if self.selection.is_empty() {
            self.info_once(NOTHING_TO_CUT);
            return;
        }
        if !self.put_on_clipboard(None, doc) {
            return;
        }
        let targets = self.selection.to_vec();
        let kept = selection::kept_note(doc, &self.selection);
        let note = format!("{} 個のオブジェクトを切り取りました{kept}", targets.len());
        let delete = DeleteEntities::new("CUTCLIP", targets);
        self.apply_and_tell(Box::new(delete), "CUTCLIP", Some(note), doc);
    }

    /// 打ちかけの文字があって、`key`（コピーか切り取り）が図形に効かなかったことを言う。黙っていると、次の
    /// 貼り付けで前にコピーした図形が出る。
    pub fn explain_half_typed(&mut self, key: DrawingKey) {
        if self.selection.is_empty() {
            return;
        }
        let what = if key == DrawingKey::Cut {
            "切り取って"
        } else {
            "コピーして"
        };
        self.info_once(&format!("打ちかけの文字があるので、図形は{what}いません"));
    }

    /// 選んだ図形（いま貼ったもの）がぜんぶ `visible` の外なら、見る方法を言う。
    pub fn tell_if_off_screen(&mut self, visible: Aabb, doc: &Document) {
        let bounds = bounds_of(doc, &self.selection.to_vec());
        if !bounds.is_empty() && !visible.intersects(&bounds) {
            self.cmdline.info(OFF_SCREEN);
        }
    }

    fn put_on_clipboard(&mut self, base: Option<Point2>, doc: &Document) -> bool {
        self.cmdline.dismiss_error();
        match clipboard::encode(doc, &self.selection.to_vec(), base) {
            Ok(text) => {
                self.exchange.copied = Some(text);
                true
            }
            Err(why) => {
                self.cmdline.error(why);
                false
            }
        }
    }

    /// クリップボードから届いた `text` を貼る。図形でなければ、理由を出すだけで何も変えない。
    pub fn paste(&mut self, text: &str, place: Place, doc: &mut Document) {
        let clip = match clipboard::decode(text) {
            Ok(clip) => clip,
            Err(why) => {
                self.cmdline.error(why);
                return;
            }
        };
        match place {
            Place::Cursor => self.start_tool_directly(Box::new(PasteTool::new(clip)), doc),
            Place::Original => self.paste_in_place(&clip, doc),
        }
    }

    fn paste_in_place(&mut self, clip: &Clip, doc: &mut Document) {
        self.cmdline.dismiss_error();
        match put(clip, "PASTEORIG", Vec2::ZERO, &self.ctx(doc)) {
            StepOutcome::ApplyAndSelect(cmd, note) => {
                self.apply_and_select(cmd, "PASTEORIG", note, doc);
            }
            StepOutcome::Abort(why) => self.cmdline.error(why),
            _ => {}
        }
    }

    /// 図面へ適用し、増えた図形を選ぶ。
    pub(super) fn apply_and_select(
        &mut self,
        cmd: Box<dyn cad_core::Command>,
        name: &'static str,
        note: String,
        doc: &mut Document,
    ) {
        let before = unseen::Before::new(doc, []);
        if !self.apply_and_tell(cmd, name, Some(note), doc) {
            return;
        }
        let created = before.created(doc);
        self.selection.clear();
        self.forget_windows();
        for id in &created {
            if selection::is_editable(doc, *id) {
                self.select_whole(*id);
            }
        }
        let layers = doc.layers();
        let is_locked = |id: &&EntityId| {
            let entity = doc.entities().get(**id);
            entity.is_some_and(|e| layers.get(e.layer).is_some_and(|l| l.locked))
        };
        let locked = created.iter().filter(is_locked).count();
        if locked > 0 {
            self.cmdline.info(format!(
                "ロック中のレイヤの {locked} 個は、選べないので選んでいません"
            ));
        }
    }
}
