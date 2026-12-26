//! クリップボードの図形を貼るツールと、基点を指してコピーするツール（Issue #125、ADR-0064）。

use std::rc::Rc;

use cad_core::geom::{Point2, Vec2};
use cad_core::Geometry;

use super::{StepInput, StepOutcome, Tool, ToolCtx};
use crate::clipboard::Clip;

/// 置く位置を 1 回聞いて貼る。中身が要るので、名前だけでは作れない（`Session::paste`）。
#[derive(Clone, Debug)]
pub struct PasteTool {
    clip: Rc<Clip>,
}

impl PasteTool {
    #[must_use]
    pub fn new(clip: Clip) -> Self {
        Self {
            clip: Rc::new(clip),
        }
    }
}

impl Tool for PasteTool {
    fn name(&self) -> &'static str {
        "PASTECLIP"
    }

    fn prompt(&self) -> String {
        "貼り付ける位置を指定:".to_owned()
    }

    fn refusal(&self, ctx: &ToolCtx<'_>) -> Option<String> {
        self.clip
            .refusal(ctx.doc, ctx.editing.map(|e| e.definition()))
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Point(p) => put(&self.clip, self.name(), p - self.clip.base(), ctx),
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            _ => StepOutcome::Reject("貼り付ける位置を、点で指定してください".to_owned()),
        }
    }

    fn preview(&self, cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        self.clip.ghost(cursor - self.clip.base())
    }
}

/// `delta` だけずらして貼る。名前の変わるコンポーネントがあれば、それも知らせる。
pub fn put(clip: &Clip, name: &'static str, delta: Vec2, ctx: &ToolCtx<'_>) -> StepOutcome {
    let editing = ctx.editing.map(|e| e.definition());
    if let Some(why) = clip.refusal(ctx.doc, editing) {
        return StepOutcome::Abort(why);
    }
    let cmd = match clip.command(name, delta, editing) {
        Ok(cmd) => cmd,
        Err(why) => return StepOutcome::Abort(why),
    };
    let mut note = format!("{} 個のオブジェクトを貼り付けました", clip.len());
    if name == "PASTECLIP" {
        note.push_str("（Enter でもう一度）");
    }
    let renames = cmd.renames(ctx.doc).unwrap_or_default();
    if let [(_, first), rest @ ..] = &renames[..] {
        let others = match rest.len() {
            0 => String::new(),
            n => format!("など {} 個", n + 1),
        };
        note.push_str(&format!(
            "\n同じ名前で中身の違うコンポーネントがあるので、「{first}」{others}として入れました"
        ));
    }
    let changes = cmd.layer_changes(ctx.doc);
    if let [(first, _), rest @ ..] = &changes[..] {
        let others = match rest.len() {
            0 => String::new(),
            n => format!("など {} 枚", n + 1),
        };
        let color = changes
            .iter()
            .any(|(ours, theirs)| ours.color != theirs.color);
        let linetype = changes
            .iter()
            .any(|(ours, theirs)| ours.linetype != theirs.linetype);
        let what = match (color, linetype) {
            (true, true) => "色と線種",
            (true, false) => "色",
            _ => "線種",
        };
        note.push_str(&format!(
            "\nレイヤ「{}」{others}は、この図面の{what}になります",
            first.name
        ));
    }
    StepOutcome::ApplyAndSelect(Box::new(cmd), note)
}

/// 選んだ図形を、指した基点つきでコピーする。
#[derive(Clone, Debug, Default)]
pub struct CopyBaseTool;

impl Tool for CopyBaseTool {
    fn name(&self) -> &'static str {
        "COPYBASE"
    }

    fn prompt(&self) -> String {
        "コピーの基点を指定:".to_owned()
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn step(&mut self, input: StepInput, _ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::SelectionReady => StepOutcome::Continue,
            StepInput::Point(base) => StepOutcome::Copy { base },
            StepInput::Word(w) => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            _ => StepOutcome::Reject("コピーの基点を、点で指定してください".to_owned()),
        }
    }
}
