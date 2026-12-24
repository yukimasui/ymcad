//! でたらめな操作の列でも、コンポーネントの編集が図面と食い違わず、図面を壊さないこと（Issue #131）。
//!
//! - 編集中かどうか（[`EditSession`]）は図面の外にあり、図面の履歴とは別の列（[`EditHistory`]）で追っている。
//!   ここではその列を見ずに、1 手ごとの図面と編集の状態をテストの側で控える。取り消し・やり直しで
//!   その手へ戻ったら、どの道を通って来ても、両方が控えと同じであることを見る
//! - 編集中のコンポーネント自身は、INSERT のほかにも、複写・分解・部品化などで中に入り込む。どの道でも、
//!   保存して開けない図面（自分を含む定義）ができないことを見る（ADR-0067）
//!
//! コマンドを直に適用する列は `cad-core/tests/redo_keeps_ids.rs`。ここは画面と同じ入口だけを使う。

use std::collections::BTreeMap;

use super::*;
use crate::tools::component::{insert_refusal, InsertTool};
use cad_core::command::{AddLayer, DeleteLayer, MoveEntitiesToLayer, SetCurrentLayer};
use cad_core::component::{resolve_entities, Definition, DefinitionId, Placement};
use cad_core::native::{read::read_with_warnings, write::write_to_bytes};
use cad_core::{AciColor, LayerId};

/// 操作の列の本数（種の数）と、1 本の手数。
const SEEDS: u64 = 400;
const STEPS: usize = 60;

/// xorshift64。種が同じなら同じ列になる。
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from((self.0 >> 32) % n as u64).expect("n より小さい")
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())].clone())
    }
}

/// ある手の直後の、図面と編集の状態。
#[derive(Debug, Clone, PartialEq)]
struct Moment {
    entities: Vec<(EntityId, Entity)>,
    definitions: Vec<(DefinitionId, Definition)>,
    editing: Option<Edit>,
}

/// 編集の状態。`members` と `origins` は、いま終えたら定義に入る図形と、元の番号。
#[derive(Debug, Clone, PartialEq)]
struct Edit {
    definition: DefinitionId,
    placement: Placement,
    members: Vec<EntityId>,
    origins: Vec<Option<usize>>,
}

/// 操作 1 種類。`(名前, 出やすさ, 手順)`。断られることも、材料が足りず何も起きないこともある。
type Op = (&'static str, usize, fn(&mut Walk));

const OPS: &[Op] = &[
    ("LINE", 6, |w| {
        let (a, b) = (w.point(), w.point());
        w.feed(&["L", &a, &b]);
        w.enter();
    }),
    ("COMPONENT", 6, |w| {
        let (at, name) = (w.point(), format!("部品{}", w.names.len()));
        w.on_selection(&["B", &at, &name]);
    }),
    ("INSERT", 6, |w| {
        if let Some((_, name)) = w.component() {
            let at = w.point();
            w.feed(&["I", &name, &at]);
            w.enter();
            w.enter();
        }
    }),
    // パネルの「配置」。押せるときだけ押す。
    ("配置", 4, |w| {
        let Some((def, _)) = w.component() else {
            return;
        };
        let defs = w.doc.definitions();
        if insert_refusal(defs, w.session.editing(), def).is_none() {
            let tool = Box::new(InsertTool::for_definition(def));
            w.session.start_tool_directly(tool, &mut w.doc);
            let at = w.point();
            w.feed(&[&at]);
            w.enter();
            w.enter();
        }
    }),
    ("EDITCOMP", 14, Walk::edit),
    ("ENDCOMP", 14, |w| w.feed(&["BC"])),
    ("REDEFINE", 6, |w| {
        if let Some((def, name)) = w.component() {
            let at = w.point();
            w.on_selection(&["RD", &at, &name]);
            let edited = w.session.editing().map(EditSession::definition);
            if edited == Some(def) && !w.session.selection.is_empty() {
                // 断って、別の名前を待つ。
                assert_eq!(w.session.active_command(), Some("REDEFINE"));
                w.count("編集中のコンポーネントの REDEFINE を断った");
            }
        }
    }),
    ("ERASE", 1, |w| w.on_selection(&["E"])),
    ("EXPLODE", 4, |w| w.on_selection(&["X"])),
    ("MOVE", 2, |w| {
        let (a, b) = (w.point(), w.point());
        w.on_selection(&["M", &a, &b]);
    }),
    // ここから下の 4 つは、元を残して複製を作る。
    ("COPY", 3, |w| {
        let (a, b) = (w.point(), w.point());
        w.on_selection(&["CO", &a, &b]);
    }),
    ("ROTATE の複写", 2, |w| {
        let at = w.point();
        w.on_selection(&["RO", &at, "C", "30"]);
    }),
    ("SCALE の複写", 2, |w| {
        let at = w.point();
        w.on_selection(&["SC", &at, "C", "0.5"]);
    }),
    ("MIRROR", 2, |w| {
        let (a, b) = (w.point(), w.point());
        w.on_selection(&["MI", &a, &b, "N"]);
    }),
    ("GROUP", 2, |w| {
        let name = format!("組{}", w.names.len());
        w.on_selection(&["G", &name]);
    }),
    // レイヤパネル。コマンドラインを通らない。
    ("レイヤの追加", 3, |w| {
        let name = format!("レイヤ{}", w.names.len());
        w.panel(Box::new(AddLayer::new(name, AciColor::RED)));
    }),
    ("現在レイヤ", 4, |w| {
        let layer = w.layer();
        w.panel(Box::new(SetCurrentLayer::new(layer)));
    }),
    ("レイヤへ移す", 2, |w| {
        let layer = w.layer();
        if w.select() {
            let ids = w.session.selection.to_vec();
            w.panel(Box::new(MoveEntitiesToLayer::new(ids, layer)));
        }
    }),
    ("レイヤの削除", 5, |w| {
        let layer = w.layer();
        w.panel(Box::new(DeleteLayer::new(layer)));
    }),
];

struct Walk {
    seed: u64,
    rng: Rng,
    session: Session,
    doc: Document,
    /// `moments[k]` は図面の履歴が `k` 手のとき。`moments[0]` は何もしていない図面。
    moments: Vec<Moment>,
    /// `names[k]` は `k + 1` 手目のコマンドの名前。
    names: Vec<&'static str>,
    /// いま何手目にいるか。
    at: usize,
    /// 起きたことの回数。
    seen: BTreeMap<&'static str, usize>,
}

impl Walk {
    fn new(seed: u64) -> Self {
        let mut walk = Self {
            seed,
            rng: Rng(seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            session: Session::new(),
            doc: Document::new(),
            moments: Vec::new(),
            names: Vec::new(),
            at: 0,
            seen: BTreeMap::new(),
        };
        walk.moments.push(walk.now());
        walk
    }

    // ---- 材料と操作 ----

    /// 座標の入力。重なって別の図形を拾いにくいよう、広く散らす。
    fn point(&mut self) -> String {
        format!("{},{}", self.rng.below(200) * 5, self.rng.below(200) * 5)
    }

    fn component(&mut self) -> Option<(DefinitionId, String)> {
        let defs = self.doc.definitions().iter();
        let all: Vec<_> = defs.map(|(id, d)| (id, d.name.clone())).collect();
        self.rng.pick(&all)
    }

    /// レイヤを 1 つ。レイヤ 0 は消せないので、ほかに無いときだけ。
    fn layer(&mut self) -> LayerId {
        let ids = self.doc.layers().iter().map(|(id, _)| id);
        let others: Vec<LayerId> = ids.filter(|id| *id != LayerId::ZERO).collect();
        self.rng.pick(&others).unwrap_or(LayerId::ZERO)
    }

    fn feed(&mut self, texts: &[&str]) {
        for text in texts {
            let text = Submission::Text((*text).to_owned());
            self.session.handle_submission(text, &mut self.doc);
        }
    }

    fn enter(&mut self) {
        let doc = &mut self.doc;
        self.session.handle_submission(Submission::Empty, doc);
    }

    fn panel(&mut self, cmd: Box<dyn cad_core::Command>) {
        self.session.apply_external(cmd, &mut self.doc);
    }

    /// 選べる図形を 1〜3 個選ぶ。1 つも無ければ `false`。
    fn select(&mut self) -> bool {
        let ids: Vec<EntityId> = selection::selectable_ids(&self.doc).collect();
        self.session.selection.clear();
        for _ in 0..=self.rng.below(3) {
            if let Some(id) = self.rng.pick(&ids) {
                self.session.selection.insert(id);
            }
        }
        !ids.is_empty()
    }

    fn on_selection(&mut self, texts: &[&str]) {
        if self.select() {
            self.feed(texts);
        }
    }

    /// どれかのインスタンスの線の上をクリックして、編集に入る。
    fn edit(&mut self) {
        let doc = &self.doc;
        let first_line = |e: &Entity| match &e.geom {
            Geometry::Instance(i) => {
                let parts = resolve_entities(i, doc.definitions());
                parts.into_iter().find_map(|e| match e.geom {
                    Geometry::Line(l) => Some(l.midpoint()),
                    _ => None,
                })
            }
            _ => None,
        };
        let entities = doc.entities().iter();
        let on_instances: Vec<Point2> = entities.filter_map(|(_, e)| first_line(e)).collect();
        if let Some(at) = self.rng.pick(&on_instances) {
            self.feed(&["BE"]);
            if self.session.editing().is_some() {
                assert!(!self.session.has_active_tool(), "始まらない");
                return self.count("編集の中の EDITCOMP を断った");
            }
            let (doc, any) = (&mut self.doc, &mut selection::ScanAll);
            self.session.handle_click(at, false, 0.5, doc, any);
        }
    }

    // ---- 1 手 ----

    fn step(&mut self) {
        match self.rng.below(100) {
            0 => self.new_drawing(),
            1..=14 => self.undo(),
            15..=26 => self.redo(),
            _ => self.operate(),
        }
    }

    fn operate(&mut self) {
        let mut at = self
            .rng
            .below(OPS.iter().map(|(_, weight, _)| weight).sum());
        let op = OPS.iter().find(|(_, weight, _)| {
            let here = at < *weight;
            at = at.wrapping_sub(*weight);
            here
        });
        let (what, _, run) = op.expect("重みの和より小さい");
        let depth = self.doc.history().len();
        run(self);
        let doc = &mut self.doc;
        self.session.handle_submission(Submission::Cancel, doc);

        let applied = self.doc.history().len() - depth;
        if applied == 0 {
            // 断られたか、材料が無かった。図面も編集の状態も変わらない。
            return self.check(&format!("{what}（何も起きない）"));
        }
        assert_eq!(applied, 1, "種 {}: {what} は 1 手", self.seed);
        self.count(what);
        self.moments.truncate(self.at + 1);
        self.names.truncate(self.at);
        self.at += 1;
        let name = self.doc.history().undo_name().expect("適用した");
        self.names.push(name);
        self.moments.push(self.now());
        self.check(what);
        self.assert_sound(what);
    }

    fn undo(&mut self) {
        self.feed(&["U"]);
        if self.at == 0 {
            return self.check("これ以上取り消せない");
        }
        self.at -= 1;
        match self.names[self.at] {
            editing::ENTER_COMMAND => self.count("EDITCOMP の取り消し"),
            editing::EXIT_COMMAND => self.count("ENDCOMP の取り消し"),
            _ => {}
        }
        self.check("取り消し");
    }

    fn redo(&mut self) {
        self.feed(&["REDO"]);
        if self.at == self.names.len() {
            return self.check("やり直せるものが無い");
        }
        match self.names[self.at] {
            editing::ENTER_COMMAND => self.count("EDITCOMP のやり直し"),
            editing::EXIT_COMMAND => self.count("ENDCOMP のやり直し"),
            _ => {}
        }
        self.at += 1;
        self.check("やり直し");
    }

    /// NEW。前の図面の編集は残らない。
    fn new_drawing(&mut self) {
        self.doc = Document::new();
        self.session.document_replaced();
        (self.at, self.moments, self.names) = (0, vec![self.now()], Vec::new());
        assert!(self.moments[0].editing.is_none(), "種 {}", self.seed);
        self.count("NEW");
    }

    fn count(&mut self, what: &'static str) {
        *self.seen.entry(what).or_default() += 1;
    }

    // ---- 確かめること ----

    fn now(&self) -> Moment {
        let editing = self.session.editing().map(|e| {
            let (members, origins) = e.members(&self.doc);
            Edit {
                definition: e.definition(),
                placement: e.placement(),
                members,
                origins,
            }
        });
        let (entities, definitions) = (self.doc.entities(), self.doc.definitions());
        Moment {
            entities: entities.iter().map(|(id, e)| (id, e.clone())).collect(),
            definitions: definitions.iter().map(|(id, d)| (id, d.clone())).collect(),
            editing,
        }
    }

    /// いまの図面と編集の状態が、この手の控えと同じで、たがいに合っていること。
    fn check(&self, what: &str) {
        let when = format!("種 {}、{} 手目: {what}", self.seed, self.at);
        let now = self.now();
        assert_eq!(now, self.moments[self.at], "{when}");

        // 編集中なのは、最後の出入りが「入る」のとき。
        let crossing = |n: &&&str| matches!(**n, editing::ENTER_COMMAND | editing::EXIT_COMMAND);
        let last = self.names[..self.at].iter().rev().find(crossing);
        let inside = last == Some(&editing::ENTER_COMMAND);
        assert_eq!(now.editing.is_some(), inside, "{when}");
        if let Some(edit) = now.editing {
            let defs = self.doc.definitions();
            assert!(defs.get(edit.definition).is_some(), "{when}: 編集中の定義");
        }
    }

    /// 保存したファイルが、直すところ無しで開けること。自分を含む定義は、開くときに直されて警告になる。
    ///
    /// 図形のレイヤは別に見る。無いレイヤはレイヤ 0 として書かれるので、開けるだけでは分からない。
    fn assert_sound(&self, what: &str) {
        let when = format!("種 {}、{} 手目: {what}", self.seed, self.at);
        let opened = read_with_warnings(&write_to_bytes(&self.doc));
        let warnings = opened.map(|(_, warnings)| warnings);
        assert_eq!(warnings, Ok(Vec::new()), "{when}");
        let drawn = self.doc.entities().iter().map(|(_, e)| e);
        let inside = self.doc.definitions().iter().flat_map(|(_, d)| &d.entities);
        let on_a_layer = |e: &Entity| self.doc.layers().get(e.layer).is_some();
        assert!(drawn.chain(inside).all(on_a_layer), "{when}");
    }
}

#[test]
fn editing_always_matches_the_drawing_and_never_breaks_it() {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for seed in 0..SEEDS {
        let mut walk = Walk::new(seed);
        for _ in 0..STEPS {
            walk.step();
        }
        while walk.at > 0 {
            walk.undo();
        }
        while walk.at < walk.names.len() {
            walk.redo();
        }
        for (what, count) in walk.seen {
            *seen.entry(what).or_default() += count;
        }
    }
    // 起きなかったことは確かめていない。
    println!("{seen:?}");
    let moments = [
        "EDITCOMP の取り消し",
        "ENDCOMP の取り消し",
        "EDITCOMP のやり直し",
        "ENDCOMP のやり直し",
        "NEW",
        "編集の中の EDITCOMP を断った",
        "編集中のコンポーネントの REDEFINE を断った",
    ];
    for what in OPS.iter().map(|(what, ..)| *what).chain(moments) {
        let count = seen.get(what).copied().unwrap_or(0);
        assert!(count >= 20, "「{what}」が {count} 回しか起きていない");
    }
}
