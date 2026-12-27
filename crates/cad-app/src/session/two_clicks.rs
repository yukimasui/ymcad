//! 2 回のクリックで囲む（Issue #143、ADR-0094）。
//!
//! 何も無い所をクリックすると囲みが始まり、次のクリックがもう一方の角になる。ドラッグの囲みと同じ選び方で、
//! 同じ見え方をする。
//!
//! # うっかり始めても困らないように
//!
//! 何も無い所のクリックは、選択を外すのにも、図形に当て損ねたときにも起きる。
//!
//! - 選択を外したクリックでは始めない。外しただけのつもりの人の、次のクリックを角にしてしまう。
//! - 囲みを使うのは次の左クリックだけ。`Enter`・キーで選ぶ・コマンドを始めるなど、ほかの操作をしたら
//!   囲みは消え、その操作はいつもどおりに効く。
//! - 文字を打っている間は続ける。打ち始めたときや変換中に案内の文が替わると、入力欄が動いて、変換の候補の窓が
//!   跳ねる（ADR-0002・0053）。
//! - グリップの上で押したら、囲みをやめて掴む。
//! - 何も入らない囲みの 2 回目が図形の上なら、ふつうのクリックとしてその図形を選ぶ。

use cad_core::geom::{Aabb, Point2};
use cad_core::Document;

use super::{ClickTarget, Session};
use crate::app::DRAG_THRESHOLD_PX;
use crate::selection::{self, Picker, WindowMode};

/// もう一方の角を待っている間のプロンプト。
pub(crate) const CORNER_PROMPT: &str = "もう一方の角をクリック (Esc で囲むのをやめる):";

/// 囲みの 1 つ目の角。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowStart {
    /// 角。拡大やパンをしても、図面の同じ所にある。
    pub at: Point2,
    /// 1 回目のクリックで `Shift` を押していたか（選択から外す囲み）。
    pub(super) takes_away: bool,
    /// 始めたときの状態。変わったら、ほかの操作をしたということ。
    since: Since,
    drawing: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Since {
    selection: u64,
    awaiting: bool,
    has_tool: bool,
    steps: usize,
}

impl Session {
    fn since(&self) -> Since {
        Since {
            selection: self.selection.revision(),
            awaiting: self.awaiting_selection,
            has_tool: self.tool.is_some(),
            steps: self.steps.len(),
        }
    }

    /// 囲みの途中なら、1 つ目の角。
    #[must_use]
    pub fn window_start(&self) -> Option<WindowStart> {
        self.window_start
            .filter(|start| start.since == self.since())
    }

    /// 囲みをやめる。選択もコマンドも変えない。
    pub fn drop_window_start(&mut self) {
        self.window_start = None;
    }

    /// ほかの操作をした囲みを捨てる。残すと、選択が同じ中身に戻ったときに、また現れる。毎フレーム呼ぶ。
    pub fn forget_stale_window_start(&mut self, doc: &Document) {
        self.window_start = self
            .window_start()
            .filter(|start| start.drawing == doc.revision());
    }

    /// 何も無い所をクリックした。囲みを始めるか、選択を外す。
    pub(super) fn nothing_clicked(&mut self, at: Point2, shift: bool, doc: &Document) {
        let is_idle = self.tool.is_none();
        if is_idle && !shift && !self.selection.is_empty() {
            self.drop_selection();
        } else if !self.cmdline.has_input() {
            self.window_start = Some(WindowStart {
                at,
                takes_away: shift,
                since: self.since(),
                drawing: doc.revision(),
            });
        }
    }

    /// 囲みの途中のクリックを、もう一方の角として使う。使わなければ `false`（ふつうのクリックにする）。
    pub(super) fn take_corner(
        &mut self,
        start: WindowStart,
        to: Point2,
        pick_tolerance: f64,
        doc: &mut Document,
        picker: &mut dyn Picker,
    ) -> bool {
        self.drop_window_start();
        let rect = Aabb::new(start.at, to);
        let least = f64::from(DRAG_THRESHOLD_PX) * self.px_len;
        let is_window = rect.width() > least || rect.height() > least;
        let mode = WindowMode::from_drag(start.at.x, to.x);
        let hits = if is_window {
            selection::pick_in_rect(doc, rect, mode)
        } else {
            Vec::new()
        };
        if hits.is_empty() {
            let target = self.click_target(to, pick_tolerance, start.takes_away, doc, picker);
            if matches!(target, ClickTarget::Select(_) | ClickTarget::Entity { .. }) {
                return false;
            }
        }
        if is_window {
            self.window_picked(rect, &hits, mode, start.takes_away, doc);
        }
        true
    }
}
