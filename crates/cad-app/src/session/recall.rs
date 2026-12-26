//! 図形を選んでいる間の `P`（前回の選択）と `L`（最後に作った図形）（Issue #119、ADR-0083）。

use cad_core::{Document, Entity, EntityId};

use super::Session;
use crate::cmdline::{coord, prompt};
use crate::properties::{kind_of, Kind};
use crate::selection;

/// コマンドの途中で見る範囲を変える手。
const ZOOM_MIDWAY: &str = "途中で寄るにはホイール、全体は中ボタンのダブルクリック";

impl Session {
    /// いまの選択を「前回の選択」として覚える。空なら、前のものを残す。
    ///
    /// 呼ぶのは、コマンドが選択を使うときと、利用者が選択を外すとき。後から足す手は無いので、いちばん新しい
    /// ものだけを持つ。
    pub(super) fn remember_selection(&mut self) {
        if !self.selection.is_empty() {
            self.previous = self.selection.clone();
        }
    }

    /// 選択を外す。`P` で呼び戻せる。
    pub(super) fn drop_selection(&mut self) {
        self.remember_selection();
        self.selection.clear();
        self.forget_windows();
    }

    /// 選択待ちの間に打たれた `P` / `L` なら、選択に足して `true`。全角でもよい。
    pub(super) fn handle_recall_word(&mut self, text: &str, doc: &Document) -> bool {
        match coord::normalize_ascii(text).trim().to_uppercase().as_str() {
            "P" | "PREVIOUS" => self.recall_previous(doc),
            "L" | "LAST" => self.recall_last(doc),
            _ => return false,
        }
        true
    }

    /// 選んだまま始めたコマンドの最初の段階で `P` と打たれたら、もう選んであることを知らせて `true`。
    ///
    /// 使った図形は選ばれたまま残るので、`MOVE` のすぐ後の `COPY` は、選ぶ段階を飛ばして始まる。
    /// `COPY` → `P` と続けて打つ人に「不明なオプション」と言わない。
    pub(super) fn note_already_selected(&mut self, text: &str) -> bool {
        let is_p = coord::normalize_ascii(text)
            .trim()
            .eq_ignore_ascii_case("P");
        let just_began = self.steps.is_empty()
            && self.tool.as_ref().is_some_and(|t| t.wants_selection())
            && !self.wants_raw_text();
        if !is_p || !just_began || prompt::parse(&self.prompt()).has_option("P") {
            return false;
        }
        let count = self.selection.len();
        self.cmdline
            .info(format!("もう {count} 個のオブジェクトを選んであります"));
        true
    }

    /// コマンドの途中で `Z` / `'Z` / `ZOOM` と打たれたら、途中でも使える寄り方を添えて断り、`true`。
    ///
    /// `Z` を自分のオプションに使う段階では、そちらに任せる。
    pub(super) fn refuse_zoom_midway(&mut self, text: &str) -> bool {
        let word = coord::normalize_ascii(text).trim().to_uppercase();
        let is_zoom = matches!(word.trim_start_matches('\''), "Z" | "ZOOM");
        let is_ours = self
            .tool
            .as_ref()
            .is_some_and(|t| t.frames_view() || t.keeps_words_as_typed());
        if !is_zoom || is_ours || prompt::parse(&self.prompt()).has_option("Z") {
            return false;
        }
        self.cmdline
            .error(format!("不明なオプションです: {word}。{ZOOM_MIDWAY}"));
        true
    }

    fn recall_previous(&mut self, doc: &Document) {
        if self.previous.is_empty() {
            self.cmdline.info("前回の選択はありません");
            return;
        }
        let ids = self.previous.to_vec();
        let usable: Vec<EntityId> = ids
            .iter()
            .copied()
            .filter(|id| self.can_recall(*id, doc))
            .collect();
        let lost = ids.len() - usable.len();
        let note = if lost == 0 {
            String::new()
        } else {
            format!("（消えたか、非表示・ロック中の {lost} 個は除く）")
        };
        self.cmdline.info(if usable.is_empty() {
            format!("前回の選択: 選べるオブジェクトがありません{note}")
        } else {
            format!("前回の選択: {} 個のオブジェクトを選択{note}", usable.len())
        });
        self.add_recalled(usable, doc);
    }

    /// 最後に作った、選べる図形。ID は作った順に増えるので、図面にあるうちのいちばん後ろ。作ったのを
    /// 取り消せば、その前のものになる。クリックと同じく、グループの一員ならグループ全体。
    fn recall_last(&mut self, doc: &Document) {
        let last = selection::selectable_ids(doc)
            .filter(|id| self.can_recall(*id, doc))
            .last();
        let Some(last) = last else {
            self.cmdline
                .info("最後の図形: 選べるオブジェクトがありません");
            return;
        };
        let members = selection::expand_to_group(doc, last);
        self.cmdline.info(format!(
            "最後の図形: {} 個のオブジェクトを選択",
            members.len()
        ));
        self.add_recalled(members, doc);
    }

    /// 選択を、種類が `kind` の図形だけにする（プロパティパネルの「円だけ」）。コマンドの途中では何もしない。
    pub fn keep_only(&mut self, kind: Kind, doc: &Document) {
        if self.tool.is_some() {
            return;
        }
        let is_kind = |e: &Entity| kind_of(&e.geom) == kind;
        for id in self.selection.to_vec() {
            if !doc.entities().get(id).is_some_and(is_kind) {
                self.selection.remove(id);
                self.crossed.remove(id);
            }
        }
        let (name, count) = (kind.label(), self.selection.len());
        self.cmdline
            .info(format!("{name}だけを残しました（{count} 個）"));
    }

    /// 選べる図形か。コンポーネントの編集中は、全選択と同じく、編集している中身だけ（ADR-0079）。
    fn can_recall(&self, id: EntityId, doc: &Document) -> bool {
        selection::is_editable(doc, id) && self.editing.as_ref().is_none_or(|e| e.contains(id))
    }

    fn add_recalled(&mut self, ids: Vec<EntityId>, doc: &Document) {
        self.forget_stale_windows();
        let before = self.checkpoint(doc);
        for id in ids {
            self.select_whole(id);
        }
        self.record_selecting(before, false, doc);
    }
}

#[cfg(test)]
mod tests {
    use cad_core::command::{DeleteEntities, SetLayerProperties};
    use cad_core::geom::Point2;
    use cad_core::LayerId;

    use super::super::select_all_tests::{add_line, click, enter, feed, infos, locked_and_hidden};
    use super::*;
    use crate::cmdline::Submission;

    fn esc(s: &mut Session, doc: &mut Document) {
        s.handle_submission(Submission::Cancel, doc);
    }

    fn selected(s: &Session) -> Vec<EntityId> {
        s.selection.to_vec()
    }

    /// MOVE のあと、COPY → `P` で同じ図形を選べる。選択待ちのままで、Enter で進む。
    #[test]
    fn copy_can_take_what_move_used() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        let a = add_line(&mut doc, LayerId::ZERO, 0.0);
        let b = add_line(&mut doc, LayerId::ZERO, 5.0);
        add_line(&mut doc, LayerId::ZERO, 10.0);
        feed(&mut s, &mut doc, "MOVE");
        click(&mut s, &mut doc, 5.0, 0.0);
        click(&mut s, &mut doc, 5.0, 5.0);
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");

        // 使った図形は選ばれたままなので、すぐ続けるなら `P` も要らない。打っても断らない。
        feed(&mut s, &mut doc, "COPY");
        feed(&mut s, &mut doc, "P");
        let last = infos(&s).pop();
        assert_eq!(
            last.as_deref(),
            Some("もう 2 個のオブジェクトを選んであります")
        );
        assert_eq!(s.active_command(), Some("COPY"));
        let is_error = |l: &crate::cmdline::HistoryLine| l.kind == crate::cmdline::LineKind::Error;
        assert_eq!(s.cmdline.history().filter(|l| is_error(l)).count(), 0);

        esc(&mut s, &mut doc);
        assert!(s.selection.is_empty(), "前提: 外した");

        for word in ["P", "p", "Ｐ"] {
            feed(&mut s, &mut doc, "COPY");
            feed(&mut s, &mut doc, word);
            assert_eq!(selected(&s), vec![a, b], "{word}");
            assert_eq!(s.prompt(), super::super::SELECT_PROMPT, "選択待ちのまま");
            enter(&mut s, &mut doc);
            assert!(s.wants_snap(), "基点を聞く");
            esc(&mut s, &mut doc);
        }
    }

    /// `Esc` と空クリックで外した選択も `P` で戻る。空のまま外しても、前のものは消えない。
    #[test]
    fn a_selection_that_was_dropped_comes_back() {
        for by_click in [false, true] {
            let (mut s, mut doc) = (Session::new(), Document::new());
            let a = add_line(&mut doc, LayerId::ZERO, 0.0);
            click(&mut s, &mut doc, 5.0, 0.0);
            for _ in 0..2 {
                if by_click {
                    click(&mut s, &mut doc, 500.0, 500.0);
                } else {
                    esc(&mut s, &mut doc);
                }
            }
            assert!(s.selection.is_empty(), "前提");
            feed(&mut s, &mut doc, "ERASE");
            feed(&mut s, &mut doc, "P");
            assert_eq!(selected(&s), vec![a], "空クリック {by_click}");
        }
    }

    /// 消えた図形・見えない図形は除き、数を知らせる。取り消して戻った図形は、また選べる。
    #[test]
    fn lost_shapes_are_left_out_and_counted() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        let (locked, _) = locked_and_hidden(&mut doc);
        s.apply_external(
            Box::new(SetLayerProperties::new(locked).locked(false)),
            &mut doc,
        );
        let a = add_line(&mut doc, LayerId::ZERO, 0.0);
        let b = add_line(&mut doc, LayerId::ZERO, 5.0);
        let c = add_line(&mut doc, locked, 10.0);
        s.select_all(&doc);
        assert_eq!(selected(&s), vec![a, b, c], "前提");
        esc(&mut s, &mut doc);
        s.apply_external(Box::new(DeleteEntities::new("ERASE", vec![b])), &mut doc);
        s.apply_external(
            Box::new(SetLayerProperties::new(locked).locked(true)),
            &mut doc,
        );
        feed(&mut s, &mut doc, "MOVE");
        feed(&mut s, &mut doc, "P");
        assert_eq!(selected(&s), vec![a]);
        assert_eq!(
            infos(&s).last().map(String::as_str),
            Some("前回の選択: 1 個のオブジェクトを選択（消えたか、非表示・ロック中の 2 個は除く）")
        );
    }

    /// 消した図形は `P` で選べず、取り消して戻れば選べる。
    #[test]
    fn erased_shapes_come_back_only_after_undo() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        let a = add_line(&mut doc, LayerId::ZERO, 0.0);
        click(&mut s, &mut doc, 5.0, 0.0);
        s.erase_selection(&mut doc);
        feed(&mut s, &mut doc, "MOVE");
        feed(&mut s, &mut doc, "P");
        assert!(s.selection.is_empty());
        esc(&mut s, &mut doc);
        feed(&mut s, &mut doc, "U");
        feed(&mut s, &mut doc, "MOVE");
        feed(&mut s, &mut doc, "P");
        assert_eq!(selected(&s), vec![a]);
    }

    /// `L` は最後に作った図形。取り消したら、その前。1 手戻ると外れる。
    #[test]
    fn last_is_the_newest_shape_still_there() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        let a = add_line(&mut doc, LayerId::ZERO, 0.0);
        let b = add_line(&mut doc, LayerId::ZERO, 5.0);
        feed(&mut s, &mut doc, "ERASE");
        feed(&mut s, &mut doc, "L");
        assert_eq!(selected(&s), vec![b]);
        feed(&mut s, &mut doc, "U");
        assert!(s.selection.is_empty(), "1 手戻った");
        esc(&mut s, &mut doc);

        feed(&mut s, &mut doc, "U");
        assert!(!doc.entities().contains(b), "前提: 取り消した");
        feed(&mut s, &mut doc, "ERASE");
        feed(&mut s, &mut doc, "l");
        assert_eq!(selected(&s), vec![a]);
    }

    /// `P` と `L` が効くのは選択待ちの間だけ。名前を打つ段階では名前、点の段階では今までどおり。
    #[test]
    fn the_words_mean_nothing_special_elsewhere() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        add_line(&mut doc, LayerId::ZERO, 0.0);
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "COMPONENT");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "P");
        assert!(doc.definitions().by_name("P").is_some(), "名前になる");
        esc(&mut s, &mut doc);
        feed(&mut s, &mut doc, "L");
        assert_eq!(s.active_command(), Some("LINE"));
        feed(&mut s, &mut doc, "P");
        assert!(s.selection.is_empty());
        assert!(s.last_point().is_none_or(|p| p != Point2::ORIGIN));
    }

    /// コンポーネントの編集に入る前の選択は、編集の中では呼び戻せない（外の図形を消さない。ADR-0079）。
    #[test]
    fn the_selection_from_outside_does_not_follow_into_an_edit() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        add_line(&mut doc, LayerId::ZERO, 0.0);
        click(&mut s, &mut doc, 5.0, 0.0);
        for text in ["B", "0,0", "窓"] {
            feed(&mut s, &mut doc, text);
        }
        esc(&mut s, &mut doc);
        let outside = add_line(&mut doc, LayerId::ZERO, 20.0);
        click(&mut s, &mut doc, 5.0, 20.0);
        esc(&mut s, &mut doc);
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        assert!(s.editing().is_some(), "前提: 編集中");
        feed(&mut s, &mut doc, "ERASE");
        feed(&mut s, &mut doc, "P");
        assert!(s.selection.is_empty());
        feed(&mut s, &mut doc, "L");
        assert_eq!(s.selection.len(), 1);
        assert!(!s.selection.contains(outside));
        esc(&mut s, &mut doc);

        // 編集の間に外の図形を選んで外しても、`P` では選ばれない。
        click(&mut s, &mut doc, 5.0, 20.0);
        assert!(s.selection.contains(outside), "前提: クリックなら選べる");
        esc(&mut s, &mut doc);
        feed(&mut s, &mut doc, "ERASE");
        feed(&mut s, &mut doc, "P");
        assert!(s.selection.is_empty());
    }

    /// コマンドの途中の `Z` は、途中でも使える寄り方を知らせる。コマンドは続く。
    #[test]
    fn zoom_typed_midway_tells_what_works_there() {
        for start in ["LINE", "ERASE"] {
            for word in ["Z", "'Z", "zoom", "Ｚ"] {
                let (mut s, mut doc) = (Session::new(), Document::new());
                add_line(&mut doc, LayerId::ZERO, 0.0);
                feed(&mut s, &mut doc, start);
                feed(&mut s, &mut doc, word);
                let last = s.cmdline.history().last().expect("断り");
                assert!(last.text.contains(ZOOM_MIDWAY), "{word}: {}", last.text);
                assert_eq!(s.active_command(), Some(start), "{word}");
            }
        }
        // 名前を打つ段階では、名前になる。
        let (mut s, mut doc) = (Session::new(), Document::new());
        add_line(&mut doc, LayerId::ZERO, 0.0);
        click(&mut s, &mut doc, 5.0, 0.0);
        for text in ["COMPONENT", "0,0", "Z"] {
            feed(&mut s, &mut doc, text);
        }
        assert!(doc.definitions().by_name("Z").is_some());
    }

    /// 編集を終えると、編集の間の選択は忘れる。
    #[test]
    fn leaving_an_edit_forgets_the_previous_selection() {
        let (mut s, mut doc) = (Session::new(), Document::new());
        add_line(&mut doc, LayerId::ZERO, 0.0);
        click(&mut s, &mut doc, 5.0, 0.0);
        for text in ["B", "0,0", "窓"] {
            feed(&mut s, &mut doc, text);
        }
        esc(&mut s, &mut doc);
        let outside = add_line(&mut doc, LayerId::ZERO, 20.0);
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        click(&mut s, &mut doc, 5.0, 20.0);
        assert!(s.selection.contains(outside), "前提: 編集の間に選んだ");
        esc(&mut s, &mut doc);
        feed(&mut s, &mut doc, "ENDCOMP");
        assert!(s.editing().is_none(), "前提: 編集を終えた");

        feed(&mut s, &mut doc, "MOVE");
        feed(&mut s, &mut doc, "P");
        assert!(s.selection.is_empty());
        let last = infos(&s).pop();
        assert_eq!(last.as_deref(), Some("前回の選択はありません"));
    }
}
