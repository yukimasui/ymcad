//! でたらめな操作の列でも、コンポーネントの編集が図面と食い違わず、図面を壊さないこと（Issue #131）。
//!
//! - 編集中かどうか（[`EditSession`]）は図面の外にあり、図面の履歴とは別の列（[`EditHistory`]）で追っている。
//!   ここではその列を見ずに、1 手ごとの図面と編集の状態をテストの側で控える。取り消し・やり直しで
//!   その手へ戻ったら、どの道を通って来ても、両方が控えと同じであることを見る
//! - 編集中のコンポーネント自身は、INSERT のほかにも、複写・分解・部品化などで中に入り込む。どの道でも、
//!   保存して開けない図面（自分を含む定義）ができないことを見る（ADR-0067）
//! - 編集を終えて変わるのは定義だけで、入口のインスタンスは入る前の ID・持ち物のまま戻ることと、編集中に
//!   保存した中身が `ENDCOMP` の後に保存した中身と同じであることを見る
//!
//! コマンドを直に適用する列は `cad-core/tests/redo_keeps_ids.rs`。ここは画面と同じ入口だけを使う。

use std::collections::BTreeMap;

use super::*;
use crate::editing::ToSave;
use crate::tools::component::{insert_refusal, InsertTool};
use cad_core::command::{
    AddLayer, DeleteLayer, MoveEntitiesToLayer, SetDefinitionParams, SetInstanceOverride,
};
use cad_core::component::{resolve_entities, Definition, DefinitionId, ParamDecl, Placement};
use cad_core::expr::Value;
use cad_core::native::{read::read_with_warnings, write::write_to_bytes};
use cad_core::{AciColor, LayerId};

/// 操作の列の本数（種の数）と、1 本の手数。
const SEEDS: u64 = 1000;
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

/// `ENDCOMP` の直前の控え。
struct Ending {
    /// 入口だったインスタンスの ID と、入る前の中身。
    entrance: (EntityId, Entity),
    /// 図面に置かれている中身。
    members: Vec<EntityId>,
    /// 直前に保存していたら、ファイルに書いた中身。
    saved: Vec<u8>,
    /// それがばらの図形のままか。
    loose: bool,
    /// 編集に入ってから、図面が何も変わっていないか。
    untouched: bool,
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
    ("UNGROUP", 8, |w| w.on_selection(&["UNG"])),
    // コンポーネントパネル。宣言は「幅」だけか、無し。
    ("パラメータの宣言", 5, |w| {
        if let Some((def, _)) = w.component() {
            let mut params = vec![ParamDecl::number("幅", 5.0)];
            params.truncate(w.rng.below(4));
            w.panel(Box::new(SetDefinitionParams::new("PARAM", def, params)));
        }
    }),
    ("上書き", 8, |w| {
        let entities = w.doc.entities().iter();
        let instances = entities.filter(|(_, e)| matches!(e.geom, Geometry::Instance(_)));
        let instances: Vec<EntityId> = instances.map(|(id, _)| id).collect();
        if let Some(id) = w.rng.pick(&instances) {
            let value = Value::Number(7.0);
            w.panel(Box::new(SetInstanceOverride::set("PSET", id, "幅", value)));
        }
    }),
    // レイヤパネル。コマンドラインを通らない。
    ("レイヤの追加", 3, |w| {
        let name = format!("レイヤ{}", w.names.len());
        w.panel(Box::new(AddLayer::new(name, AciColor::RED)));
    }),
    ("現在レイヤ", 4, |w| {
        let all: Vec<LayerId> = w.doc.layers().iter().map(|(id, _)| id).collect();
        let layer = w.rng.pick(&all).expect("レイヤ 0 がある");
        w.session.set_current_layer(layer, &mut w.doc);
        // 1 手にならないので、ここで数える。
        w.count("現在レイヤ");
    }),
    ("レイヤへ移す", 2, |w| {
        let layer = w.layer();
        if w.select() {
            let ids = w.session.selection.to_vec();
            w.panel(Box::new(MoveEntitiesToLayer::new(ids, layer)));
        }
    }),
    ("レイヤの削除", 10, |w| {
        let layer = w.layer();
        w.panel(Box::new(DeleteLayer::new(layer)));
    }),
];

/// 奇数の種の列は、これを順に行ってから始める。持ち物（上書き・レイヤ・グループ）のある配置からの編集は、
/// 何もない図面から始めると、めったに起きない。
const DRESSED: [&str; 11] = [
    "LINE",
    "COMPONENT",
    "パラメータの宣言",
    "上書き",
    "レイヤの追加",
    "レイヤの追加",
    "現在レイヤ",
    "レイヤへ移す",
    "LINE",
    "GROUP",
    "EDITCOMP",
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
        if seed % 2 == 1 {
            for what in DRESSED {
                walk.run(OPS.iter().find(|(name, ..)| *name == what).expect("ある"));
            }
        }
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

    /// 出やすさに従って選んだ操作を行う。
    fn operate(&mut self) {
        let mut at = self
            .rng
            .below(OPS.iter().map(|(_, weight, _)| weight).sum());
        let op = OPS.iter().find(|(_, weight, _)| {
            let here = at < *weight;
            at = at.wrapping_sub(*weight);
            here
        });
        self.run(op.expect("重みの和より小さい"));
    }

    fn run(&mut self, (what, _, run): &Op) {
        let depth = self.doc.history().len();
        let ending = (*what == "ENDCOMP").then(|| self.ending()).flatten();
        run(self);
        let doc = &mut self.doc;
        self.session.handle_submission(Submission::Cancel, doc);

        let now = self.doc.history().len();
        if let Some(ending) = ending {
            if ending.untouched {
                // 変えていない編集は、入ったのを取り消して終わる（ADR-0079）。
                assert_eq!(now + 1, depth, "種 {}", self.seed);
                self.at -= 1;
                self.count("変えていない編集の ENDCOMP");
                return self.check("変えていない編集の ENDCOMP");
            }
            self.check_ending(&ending, now == depth + 1);
        }
        let applied = now - depth;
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

    // ---- 編集の終わり ----

    /// 編集中なら、`ENDCOMP` の直前に控えておくもの。
    fn ending(&self) -> Option<Ending> {
        let edit = self.moments[self.at].editing.clone()?;
        // 入口は、入った手の前後で図面から消えた図形。
        let is_enter = |n: &&'static str| *n == editing::ENTER_COMMAND;
        let entered = self.names[..self.at].iter().rposition(is_enter);
        let entered = entered.expect("編集に入った手がある");
        let (before, after) = (&self.moments[entered], &self.moments[entered + 1]);
        let mut gone = before
            .entities
            .iter()
            .filter(|e| !after.entities.contains(e));
        let entrance = gone.next().cloned().expect("インスタンスが外れた");
        assert!(gone.next().is_none(), "外れるのは入口だけ");

        let saved = ToSave::new(&self.doc, self.session.editing()).finish();
        Some(Ending {
            entrance,
            members: edit.members,
            saved: write_to_bytes(&saved.doc),
            loose: saved.edited.expect("編集中").loose.is_some(),
            untouched: entered + 1 == self.at,
        })
    }

    /// 終えたら、中身の代わりに入口のインスタンスが元のまま戻り、直前に保存していた中身と同じになる。
    /// 終えられなければ、直前に保存していた中身は編集中の図面のまま。
    fn check_ending(&mut self, ending: &Ending, ended: bool) {
        let when = format!("種 {}、{} 手目の ENDCOMP", self.seed, self.at);
        assert_eq!(ending.loose, !ended, "{when}");
        assert_eq!(ending.saved, write_to_bytes(&self.doc), "{when}");
        if !ended {
            return self.count("終えられない編集の保存");
        }

        let (id, before) = &ending.entrance;
        let mut back = before.clone();
        if self.doc.layers().get(back.layer).is_none() {
            back.layer = self.doc.layers().current();
            self.count(if back.layer == LayerId::ZERO {
                "入口がレイヤ 0 に移った"
            } else {
                "入口がレイヤ 0 でない現在レイヤに移った"
            });
        }
        if back
            .group
            .is_some_and(|g| self.doc.groups().get(g).is_none())
        {
            back.group = None;
            self.count("入口のグループが解かれていた");
        }
        let mut expected = self.moments[self.at].entities.clone();
        expected.retain(|(id, _)| !ending.members.contains(id));
        expected.push((*id, back.clone()));
        expected.sort_by_key(|(id, _)| *id);
        assert_eq!(self.now().entities, expected, "{when}");

        let Geometry::Instance(instance) = &back.geom else {
            panic!("{when}: {back:?}");
        };
        for (what, it_does) in [
            ("上書きのある入口が戻った", !instance.overrides.is_empty()),
            ("グループの一員の入口が戻った", back.group.is_some()),
            ("レイヤ 0 でない入口が戻った", back.layer != LayerId::ZERO),
        ] {
            if it_does {
                self.count(what);
            }
        }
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
    /// 編集中は、アプリの保存が書く、編集を終えた形でも確かめる。
    ///
    /// 図形のレイヤは別に見る。無いレイヤはレイヤ 0 として書かれるので、開けるだけでは分からない。
    fn assert_sound(&self, what: &str) {
        let when = format!("種 {}、{} 手目: {what}", self.seed, self.at);
        let saved = ToSave::new(&self.doc, self.session.editing()).finish().doc;
        for doc in [&self.doc, &saved] {
            let opened = read_with_warnings(&write_to_bytes(doc));
            let warnings = opened.map(|(_, warnings)| warnings);
            assert_eq!(warnings, Ok(Vec::new()), "{when}");
            let drawn = doc.entities().iter().map(|(_, e)| e);
            let inside = doc.definitions().iter().flat_map(|(_, d)| &d.entities);
            let on_a_layer = |e: &Entity| doc.layers().get(e.layer).is_some();
            assert!(drawn.chain(inside).all(on_a_layer), "{when}");
        }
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
        "終えられない編集の保存",
        "変えていない編集の ENDCOMP",
        "上書きのある入口が戻った",
        "グループの一員の入口が戻った",
        "レイヤ 0 でない入口が戻った",
        "入口がレイヤ 0 に移った",
        "入口がレイヤ 0 でない現在レイヤに移った",
        "入口のグループが解かれていた",
    ];
    for what in OPS.iter().map(|(what, ..)| *what).chain(moments) {
        let count = seen.get(what).copied().unwrap_or(0);
        assert!(count >= 20, "「{what}」が {count} 回しか起きていない");
    }
}
