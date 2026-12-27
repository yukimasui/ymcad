//! コマンドの途中の「1 手戻る」（Issue #116、ADR-0052）。
//!
//! ツールが 1 手を受け取るたびに、`Session` が**渡す前の状態の控え**（[`Step`]）を積む。戻すときは
//! 控えを取り出し、ツール・選択待ちかどうか・選択・交差窓の記録をその時点へ戻して、その手で図面へ
//! 適用したぶんだけ `Document::undo` する。
//!
//! **ツールごとに「戻す」を書かない。** 書き忘れたコマンドだけ戻れない、という抜けが出るため。
//! ツールに要るのは `#[derive(Clone)]` だけで、忘れるとコンパイルが通らない（`tools::ToolClone`）。
//!
//! # 取り消してよいのは、このコマンドが適用したものだけ
//!
//! パネルの操作はコマンドを中断せずに図面を変える（ADR-0037 / ADR-0039）ので、コマンドの途中の Undo の
//! 履歴には、このコマンドのものでない変更が挟まりうる。控えに「この手の前と後の
//! [`Document::revision`]」を残しておき、**戻す時点の版番号が「後」と違えば図面には触らず**、
//! 理由を案内する。
//!
//! `undo` も版番号を進めるので、戻したら 1 つ前の控えの「後」を新しい版番号に付け替える。
//! 付け替えるのは**1 つ前の手とこの手の間に何も挟まっていなかったときだけ**。いつも付け替えると、
//! 「線 A → パネルの変更 → 線 B」から 2 手戻ったときに、線 A の代わりにパネルの変更を取り消してしまう。
//!
//! 現在レイヤの切り替えは版番号だけを進め、Undo の履歴には残らない。間に挟まった変更ではないので、同じく
//! 付け替える（[`Session::follow_revision`]）。

use cad_core::geom::{Aabb, Point2};
use cad_core::Document;

use super::aim::Aim;
use super::Session;
use crate::cmdline::prompt;
use crate::selection::Selection;
use crate::tools::Tool;

/// コマンドを、何も描かずに終えたときの案内（`Esc`・はじめの段階での空の `Enter`）。
pub(crate) const CANCELLED: &str = "*取り消し*";

/// 間に別の変更が挟まっていて、図面を戻せないときの案内。
pub(crate) const STEP_BACK_BLOCKED: &str = "途中で図面が変わったので、これより前へは戻れません\
     （Esc でコマンドを終えれば、Ctrl+Z で図面の変更を新しい順に取り消せます）";

/// 図面の Undo の履歴が残っていなくて戻せないときの案内（履歴には件数の上限がある）。
pub(crate) const STEP_BACK_FORGOTTEN: &str =
    "これより前は取り消しの記録が残っていないので、戻れません";

/// コマンドの途中でやり直しを頼まれたときの案内。
pub(crate) const REDO_UNAVAILABLE: &str = "コマンドの途中ではやり直せません";

const STEPPED_BACK: &str = "1 つ戻しました";

/// 1 手ぶんの控え。**その手をツールへ渡す前**の状態。
#[derive(Debug)]
pub(super) struct Step {
    /// ツール。
    tool: Box<dyn Tool>,
    /// 選択待ち（「オブジェクトを選択」）だったか。
    awaiting_selection: bool,
    /// 選択。写しは中身を共有するので軽い（[`Selection`]）。
    selection: Selection,
    /// 交差窓の記録。選択が空になると捨てられる（`Session::forget_stale_windows`）ので、数だけでは戻せない。
    crossing_rects: Vec<Aabb>,
    crossed: Selection,
    /// 最後に決めた点。取り消した点を、次のコマンドの `@` の基点に残さない。
    latest_point: Option<Point2>,
    /// その手で図面へコマンドを適用したか（1 手で適用するのは多くても 1 つ）。
    applied: bool,
    /// その手の前の図面の版番号。
    before: u64,
    /// その手の後の図面の版番号。後の手を戻したときに付け替える（モジュールの説明）。
    after: u64,
    /// 枠のドラッグで、押した所を 1 つ目の角にした手か。離した所と合わせて 1 手に数える。
    starts_box: bool,
}

impl Step {
    /// 文字を打っている途中の控えか。
    pub(super) fn is_typing(&self) -> bool {
        self.tool.text_entry().is_some()
    }

    /// 打っていた文字の高さ。
    pub(super) fn typed_height(&self) -> Option<f64> {
        self.tool.text_entry().map(|e| e.text.height)
    }

    /// 控えていたツール。
    pub(super) fn into_tool(self) -> Box<dyn Tool> {
        self.tool
    }

    /// ツールの段階が、利用者から見て `now` へ進んだか（プロンプト・直前の点・覚えている図形）。
    fn is_followed_by(&self, now: &dyn Tool) -> bool {
        self.tool.prompt() != now.prompt()
            || self.tool.last_point() != now.last_point()
            || self.tool.held_entities() != now.held_entities()
    }
}

impl Session {
    /// いまの状態の控え。実行中のツールが無ければ `None`。
    pub(super) fn checkpoint(&self, doc: &Document) -> Option<Step> {
        let tool = self.tool.as_ref()?;
        Some(Step {
            tool: tool.clone_box(),
            awaiting_selection: self.awaiting_selection,
            selection: self.selection.clone(),
            crossing_rects: self.crossing_rects.clone(),
            crossed: self.crossed.clone(),
            latest_point: self.latest_point,
            applied: false,
            before: doc.revision(),
            after: doc.revision(),
            starts_box: false,
        })
    }

    /// Undo の履歴に残らない操作で、版番号だけが `before` から進んだ。直前の手（`Esc` で捨てた文字も）の
    /// 後の図面のままなら、そのことが分かるようにする。
    pub(super) fn follow_revision(&mut self, before: u64, doc: &Document) {
        let paused = self.paused.as_mut().map(|p| &mut p.steps);
        for steps in [&mut self.steps, &mut self.discarded]
            .into_iter()
            .chain(paused)
        {
            if let Some(last) = steps.last_mut().filter(|s| s.after == before) {
                last.after = doc.revision();
            }
        }
    }

    /// 直前の手を、枠のドラッグの始まりにする。
    pub(super) fn mark_box_start(&mut self) {
        if let Some(step) = self.steps.last_mut() {
            step.starts_box = true;
        }
    }

    /// 受け取った 1 手の控えを積む。`applied` … その手で図面へコマンドを適用したか。
    pub(super) fn record_step(&mut self, step: Step, applied: bool, doc: &Document) {
        self.steps.push(Step {
            applied,
            after: doc.revision(),
            ..step
        });
    }

    /// 文字の入力欄を開いた手の控えを取り出す（打っている間の手があれば、それも捨てる）。
    pub(super) fn take_opening(&mut self) -> Option<Step> {
        while let Some(step) = self.steps.pop() {
            if !step.is_typing() {
                let started = self.steps.pop_if(|s| s.starts_box);
                return Some(started.unwrap_or(step));
            }
        }
        None
    }

    /// 打った文字を置いた手の控え。**入力欄を開いた手と合わせて 1 手にする。** 別々に数えると、置いた
    /// 文字を取り消したつもりの `Ctrl+Z` で入力欄が開き、続けて押しても入力欄の中の取り消しになる。
    pub(super) fn record_typed(&mut self, typing: Step, doc: &Document) {
        let before = typing.before;
        let step = self.take_opening().unwrap_or(typing);
        self.record_step(Step { before, ..step }, true, doc);
    }

    /// 図面へ適用しようとして断られた手の控え。**ツールの段階が進んだときだけ**積む。
    ///
    /// 交点の無い線をクリックした TRIM のように何も変わらなかった手を数えると、「1 つ戻しました」と
    /// 出るのに何も戻らない。断られて前の段階へ戻るツールなら、数えて、指し直せるようにする。
    pub(super) fn record_refused_step(&mut self, step: Step, now: &dyn Tool, doc: &Document) {
        if step.is_followed_by(now) {
            self.record_step(step, false, doc);
        }
    }

    /// 選択待ちの 1 手（クリック・矩形・全選択）の控え。選択が変わったときだけ積む。
    ///
    /// `step` は選ぶ前の控えで、待機中の選択（コマンドの途中の手ではない）なら `None`。
    /// `window_added` … 選択が変わらなくても数える（STRETCH の動かす範囲になる交差窓が増えた）。
    pub(super) fn record_selecting(
        &mut self,
        step: Option<Step>,
        window_added: bool,
        doc: &Document,
    ) {
        self.cmdline.dismiss_error();
        let Some(step) = step.filter(|s| s.awaiting_selection) else {
            return;
        };
        if window_added || step.selection.revision() != self.selection.revision() {
            self.record_step(step, false, doc);
        }
    }

    /// 実行中のコマンドに、1 手戻る手があるか。
    #[must_use]
    pub fn can_step_back(&self) -> bool {
        !self.steps.is_empty()
    }

    /// 実行中のコマンドを 1 手戻す（`Ctrl+Z`、`U` / `UNDO`、UNDO のボタン）。
    ///
    /// 戻る手が無ければコマンドを終える。**選択は残す**（コマンドを始める前の状態に戻るということ。
    /// 選んでから MOVE を始めたなら、選んだ状態へ戻る。始めてから選んだぶんは、ここへ来るまでに
    /// 1 手ずつ戻っている）。グリップを掴んでいる間は、`Esc` と同じグリップの取り消し。
    pub(super) fn step_back(&mut self, doc: &mut Document) {
        self.cmdline.dismiss_error();
        if self.aim.step_back() {
            self.cmdline.clear_input();
            self.cmdline.info(STEPPED_BACK);
            return;
        }
        if self.is_gripping() {
            self.cancel();
            return;
        }
        let Some(step) = self.steps.pop() else {
            if self.resume(doc) {
                return;
            }
            self.stop_tool();
            return;
        };

        let in_sync = doc.revision() == step.after;
        if step.applied {
            if let Err(refusal) = undo_own_change(doc, in_sync) {
                self.steps.push(step);
                match refusal {
                    Refusal::Notice(text) => self.info_once(text),
                    Refusal::Failed(why) => self.cmdline.error(why),
                }
                return;
            }
        }
        if in_sync {
            // 間に何も挟まっていなければ、1 つ前の手までの図面に戻っている（モジュールの説明）。
            if let Some(prev) = self.steps.last_mut().filter(|p| p.after == step.before) {
                prev.after = doc.revision();
            }
        }

        self.tool = Some(step.tool);
        self.aim = Aim::default();
        self.awaiting_selection = step.awaiting_selection;
        self.selection.restore(&step.selection);
        self.crossing_rects = step.crossing_rects;
        self.crossed = step.crossed;
        // 固定した長さ・角度と打ちかけの文字（ボタンで戻したときに残っている）は、取り消した手の
        // 次の入力のためのもの。
        self.cmdline.clear_input();
        self.cmdline.reset_dimension();
        self.cmdline.info(STEPPED_BACK);
        self.latest_point = step.latest_point;

        // 控えを取った後に削除・ロック・非表示になった図形は、選択に戻さない。ツールが覚えている
        // 図形がそうなっていたら中断する（ADR-0039）。外れたことは、そのときに案内済み。
        self.retain_choosable(doc);
        self.revalidate(doc, self.selection.len());
        if self.text_entry().is_some() {
            self.entries_opened += 1;
        }
    }

    /// 実行中のコマンドだけをやめる。選択と交差窓の記録は残す。
    pub(super) fn stop_tool(&mut self) {
        if let Some(note) = self.tool.as_ref().and_then(|tool| tool.note_on_cancel()) {
            self.cmdline.info(note);
        }
        let answered = self.tool.as_ref().is_some_and(|tool| tool.has_answered());
        if (self.tool.is_some() || self.awaiting_selection) && !answered {
            self.cmdline.info(CANCELLED);
        }
        self.end_tool();
        self.cmdline.clear_input();
        self.cmdline.reset_dimension();
    }

    /// 空の `Enter`（右クリックも同じ）に、ツールが「終わり」と答えた。**描きかけを黙って捨てない**よう、
    /// 終えるかどうかは、ツールごとではなくここで決める（Issue #140）。
    ///
    /// - 描きかけの途中で、プロンプトが `Enter` を案内していなければ、終えずに要るものを頼む
    /// - それ以外（`<Enter で終了>` と、描きかけの無い段階）は終える。1 つも描いていなければそう伝える
    ///
    /// `before` … `Enter` を渡す前の控え。続けるときはここへ戻す（ツールが中身を片付けていてもよい）。
    pub(super) fn finish_by_enter(&mut self, before: Step) {
        let prompt = prompt::parse(&before.tool.prompt_with(&self.settings));
        if self.is_midway(before.tool.as_ref()) && !prompt.offers_enter() {
            self.cmdline.error(prompt.request());
            self.tool = Some(before.tool);
        } else if !self.steps.iter().any(|s| s.applied) && !before.tool.has_answered() {
            self.cmdline.info(CANCELLED);
        }
    }

    /// 描きかけがあるか。ツールの段階が、はじめの段階（図形を選ぶコマンドは、選び終えた所）から進んでいるか。
    ///
    /// 手の数では決めない。半径だけを決めた FILLET や 1 つ仕上げた FILLET は、1 本目を待つはじめの段階に
    /// 戻っていて、捨てるものが無い。
    fn is_midway(&self, now: &dyn Tool) -> bool {
        let mut steps = self.steps.iter().skip_while(|s| s.awaiting_selection);
        steps.next().is_some_and(|first| first.is_followed_by(now))
    }

    /// コマンドが終わった。ツールと、その途中だけの状態を片付ける。
    pub(super) fn end_tool(&mut self) {
        self.tool = None;
        self.aim = Aim::default();
        self.awaiting_selection = false;
        self.is_resting = false;
        self.way = None;
        // 打っている途中の控えが残っているのは、`Esc` で捨てた文字だけ（置けば 1 手にまとめる）。
        if let Some(at) = self.steps.iter().rposition(Step::is_typing) {
            self.steps.truncate(at + 1);
            self.discarded = std::mem::take(&mut self.steps);
        }
        self.steps.clear();
    }

    /// `Esc` で捨てた文字を、欄ごと戻せるか。図面が変わっていれば、`Ctrl+Z` はその変更の取り消し。
    #[must_use]
    pub fn can_restore_discarded(&self, doc: &Document) -> bool {
        let last = self.discarded.last();
        self.tool.is_none() && last.is_some_and(|s| s.after == doc.revision())
    }

    /// `Esc` で捨てた文字を、欄ごと戻す。
    pub(super) fn restore_discarded(&mut self, doc: &mut Document) {
        self.steps = std::mem::take(&mut self.discarded);
        self.step_back(doc);
    }
}

/// 図面を戻せない理由。
enum Refusal {
    /// 案内（利用者の操作の順序によるもの）。
    Notice(&'static str),
    /// `Document::undo` の失敗。
    Failed(String),
}

/// いちばん新しい変更（この手が適用したもの）を取り消す。`in_sync` … 図面がこの手の直後のままか。
fn undo_own_change(doc: &mut Document, in_sync: bool) -> Result<(), Refusal> {
    if !in_sync {
        return Err(Refusal::Notice(STEP_BACK_BLOCKED));
    }
    match doc.undo() {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(Refusal::Notice(STEP_BACK_FORGOTTEN)),
        Err(e) => Err(Refusal::Failed(format!("UNDO: {e}"))),
    }
}
