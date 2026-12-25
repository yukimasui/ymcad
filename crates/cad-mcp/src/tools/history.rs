//! 履歴の道具: `undo` / `redo`。
//!
//! `Document::undo` / `redo` をそのまま呼ぶ（設計原則 4。図面を変える経路を増やさない）。
//! MCP の道具が図面を変えるときは 1 回の呼び出しで `apply` 1 回にするので、
//! `steps: 1` が「直前の道具の呼び出し 1 回ぶん」に当たる（1b 以降の約束）。

use serde_json::json;

use super::{Args, Tool, ToolResult};
use crate::limits::MAX_HISTORY_STEPS;
use crate::server::Server;

pub(super) const UNDO: Tool = Tool {
    name: "undo",
    title: "取り消し",
    description: "直前の操作を steps 回取り消す（既定 1）。取り消せる操作が尽きたらそこで止まる（エラーにはしない）。\
現在レイヤの切り替え（update_layer の make_current）は操作に数えず、戻らない。\
取り消した操作の名前の一覧を返す。ファイルには何も書かない。図面を開き直した直後は履歴が空。",
    schema: || (steps_schema("取り消す回数"), &[]),
    read_only: false,
    destructive: false,
    idempotent: false,
    run: undo,
};

pub(super) const REDO: Tool = Tool {
    name: "redo",
    title: "やり直し",
    description: "取り消した操作を steps 回やり直す（既定 1）。やり直せる操作が尽きたらそこで止まる（エラーにはしない）。\
作り直された図形の ID は前と同じ。取り消した後に別の操作をすると、やり直しの履歴は消える。",
    schema: || (steps_schema("やり直す回数"), &[]),
    read_only: false,
    destructive: false,
    idempotent: false,
    run: redo,
};

fn steps_schema(what: &str) -> serde_json::Value {
    json!({
        "steps": {
            "type": "integer", "minimum": 1, "maximum": MAX_HISTORY_STEPS,
            "description": format!("{what}（既定 1）"),
        },
    })
}

#[derive(Clone, Copy)]
enum Direction {
    Undo,
    Redo,
}

fn undo(s: &mut Server, a: &Args) -> ToolResult {
    step(s, a, Direction::Undo)
}

fn redo(s: &mut Server, a: &Args) -> ToolResult {
    step(s, a, Direction::Redo)
}

fn step(s: &mut Server, a: &Args, dir: Direction) -> ToolResult {
    let steps = a.usize_in("steps", 1, 1, MAX_HISTORY_STEPS)?;
    let (verb, key) = match dir {
        Direction::Undo => ("取り消し", "undone"),
        Direction::Redo => ("やり直し", "redone"),
    };
    let mut names = Vec::new();
    for _ in 0..steps {
        let r = match dir {
            Direction::Undo => s.doc.undo(),
            Direction::Redo => s.doc.redo(),
        };
        match r {
            Ok(Some(name)) => names.push(name),
            Ok(None) => break,
            Err(e) => {
                return Err(format!(
                    "{} 回目の{verb}に失敗しました（それまでの {} 回は済んでいます: {}）: {e}",
                    names.len() + 1,
                    names.len(),
                    names.join(", ")
                ))
            }
        }
    }
    let history = s.doc.history();
    Ok(json!({
        "drawing": s.tag().name(),
        key: names,
        "count": names.len(),
        "can_undo": history.can_undo(),
        "can_redo": history.can_redo(),
        "dirty": s.doc.is_dirty(),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{all_ids, err, ok, server};
    use super::super::tests::cad_core_add_line;
    use super::*;
    use crate::test_util::TempDir;
    use cad_core::native::write::write_to_bytes;

    #[test]
    fn undo_and_redo_walk_the_history() {
        let dir = TempDir::new("history-walk");
        let mut s = server(&dir);
        let empty = write_to_bytes(&s.doc);
        cad_core_add_line(&mut s);
        let one = write_to_bytes(&s.doc);
        cad_core_add_line(&mut s);
        let two = write_to_bytes(&s.doc);

        let r = ok(&mut s, "undo", json!({}));
        assert_eq!(r["undone"], json!(["LINE"]));
        assert_eq!(write_to_bytes(&s.doc), one, "1 回ぶん戻る");

        let r = ok(&mut s, "undo", json!({"steps": 5}));
        assert_eq!(r["count"], 1, "尽きたら止まる");
        assert_eq!(r["can_undo"], false);
        assert_eq!(write_to_bytes(&s.doc), empty);

        let r = ok(&mut s, "redo", json!({"steps": 2}));
        assert_eq!(r["redone"], json!(["LINE", "LINE"]));
        assert_eq!(r["can_redo"], false);
        assert_eq!(write_to_bytes(&s.doc), two);

        let r = ok(&mut s, "redo", json!({}));
        assert_eq!(r["count"], 0);
    }

    #[test]
    fn steps_are_bounded() {
        let dir = TempDir::new("history-bounds");
        let mut s = server(&dir);
        err(&mut s, "undo", json!({"steps": 0}));
        err(&mut s, "redo", json!({"steps": MAX_HISTORY_STEPS + 1}));
        err(&mut s, "undo", json!({"steps": "1"}));
    }

    /// 2 回ぶんまとめて取り消し、まとめてやり直す。図面が ID まで元に戻ること。
    fn undo_and_redo_two_calls(s: &mut Server) {
        let (ids, bytes) = (all_ids(s), write_to_bytes(&s.doc));
        let undone = ok(s, "undo", json!({"steps": 2}));
        assert_eq!(undone["count"], 2, "前提: {undone}");
        let redone = ok(s, "redo", json!({"steps": 2}));
        assert_eq!(redone["count"], 2, "{redone}");
        assert_eq!(all_ids(s), ids, "ID が変わらない");
        assert_eq!(write_to_bytes(&s.doc), bytes);
    }

    /// 前の呼び出しが返した図形の ID を後の呼び出しが使っていても、まとめてやり直せて、
    /// その ID のまま引ける（Issue #92、ADR-0051）。
    #[test]
    fn redo_replays_a_move_of_entities_drawn_by_an_earlier_call() {
        let dir = TempDir::new("history-redo-move");
        let mut s = server(&dir);
        let line = json!({"type": "line", "start": [0, 0], "end": [100, 0]});
        let ids = ok(&mut s, "add_entities", json!({ "entities": [line] }))["ids"].clone();
        ok(
            &mut s,
            "move_entities",
            json!({"ids": ids.clone(), "delta": [10, 5]}),
        );

        undo_and_redo_two_calls(&mut s);

        let got = ok(&mut s, "get_entities", json!({ "ids": ids }));
        let start = &got["entities"][0]["geometry"]["start"];
        assert_eq!(*start, json!({"x": 10.0, "y": 5.0}), "動かした後の線");
    }

    /// 描いた図形をコンポーネントに置き換える呼び出し（元の図形を消す）も、まとめてやり直せる。
    #[test]
    fn redo_replays_define_component_from_entities_drawn_by_an_earlier_call() {
        let dir = TempDir::new("history-redo-define");
        let mut s = server(&dir);
        let line = json!({"type": "line", "start": [0, 0], "end": [100, 0]});
        let ids = ok(&mut s, "add_entities", json!({ "entities": [line] }))["ids"].clone();
        let instance = ok(
            &mut s,
            "define_component",
            json!({"name": "窓", "origin": [0, 0], "from_ids": ids}),
        )["instance"]
            .clone();

        undo_and_redo_two_calls(&mut s);

        let got = ok(&mut s, "get_entities", json!({ "ids": [instance] }));
        assert_eq!(got["entities"][0]["geometry"]["component"], "窓");
    }

    /// 作ったレイヤに後の呼び出しが描いていても、やり直した図形はそのレイヤに戻る。
    /// 直す前は、失敗も返さずに `layer` が `null`（存在しないレイヤ）になった。
    #[test]
    fn redo_puts_entities_back_on_the_layer_made_by_an_earlier_call() {
        // 線種つきのレイヤは、別のコマンド（`AddLayerWithLinetype`）が作る。
        for linetype in ["continuous", "center"] {
            let dir = TempDir::new("history-redo-layer");
            let mut s = server(&dir);
            ok(
                &mut s,
                "add_layer",
                json!({"name": "壁", "color": 1, "linetype": linetype}),
            );
            let circle = json!({"type": "circle", "center": [0, 0], "radius": 5});
            let ids = ok(
                &mut s,
                "add_entities",
                json!({"entities": [circle], "layer": "壁"}),
            )["ids"]
                .clone();

            undo_and_redo_two_calls(&mut s);

            let got = ok(&mut s, "get_entities", json!({ "ids": ids }));
            assert_eq!(got["entities"][0]["layer"], "壁", "線種 {linetype}");
        }
    }

    /// 開き直した図面の履歴は空（前の図面の操作を取り消さない）。
    #[test]
    fn history_does_not_cross_drawings() {
        let dir = TempDir::new("history-cross");
        let mut s = server(&dir);
        cad_core_add_line(&mut s);
        ok(&mut s, "save_drawing", json!({"path": "a.ymc"}));
        ok(&mut s, "open_drawing", json!({"path": "a.ymc"}));
        let r = ok(&mut s, "undo", json!({}));
        assert_eq!(r["count"], 0);
        assert_eq!(s.doc.entities().len(), 1);
    }
}
