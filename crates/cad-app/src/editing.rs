//! コンポーネント定義のインプレース編集セッション。
//!
//! # どこまでが「編集中の要素」か
//!
//! 編集に入ると定義の中身が実エンティティとして図面へ置かれる。
//! そのあとユーザーは既存のツールで自由に編集するので、
//! **どの要素が定義に戻るのか**を追い続ける必要がある。
//!
//! 追い方は 2 つの規則だけ。
//!
//! 1. **入ったときに置かれた要素**（消されたものは除く）
//! 2. **入ったあとに作られた要素**
//!
//! 2 が判定できるのは、`EntityStore` が
//! **スロット番号を文書の生存期間中に再利用しない**（単調増加）ため
//! （`entity/store.rs` のモジュールドキュメント）。
//! 入った時点の最大スロット番号を覚えておけば、それより大きいものは
//! すべて「あとから作られた」と分かる。追跡用の印を付ける必要がない。
//!
//! **編集中に描いたものはすべて定義に入る。** AutoCAD の `BEDIT` と同じで、
//! 「編集中の図面」に描いているのだから当然という考え方。
//!
//! # 束縛を保つ
//!
//! 束縛は「中身への添字」で座標を指すので、編集で順序が変わると指す先がずれる。
//! 入ったときに「置いた要素 → 元の定義での添字」を記録しておき、
//! 出るときにそれを渡す（`ExitDefinitionEdit`）。
//! **定義の形は変えずに、編集セッションの間だけ対応を持つ。**
//!
//! # 入口のインスタンス
//!
//! 編集に入ると、入口のインスタンスは図面から外れる。編集は定義を変えるものなので、
//! 終えたら**元の ID・持ち物（パラメータの上書き・レイヤ・色・グループ）のまま**戻す。

use std::fmt;

use cad_core::command::{EnterDefinitionEdit, ExitDefinitionEdit};
use cad_core::component::{would_create_cycle, Binding, DefinitionId, Placement};
use cad_core::dimension::Dimension;
use cad_core::{CadError, Document, Entity, EntityId, Geometry};

use crate::session::dimension_notes::{self, Notes};

mod to_save;

pub use to_save::{Edited, ToSave};

/// 編集に入るコマンドの名前。図面の履歴に残り、取り消したときに見分けるのに使う。
pub const ENTER_COMMAND: &str = "EDITCOMP";
/// 編集を終えるコマンドの名前。
pub const EXIT_COMMAND: &str = "ENDCOMP";

/// 編集セッション。
#[derive(Debug, Clone)]
pub struct EditSession {
    /// 入口になったインスタンスの ID と、入る前の中身。編集の間は図面に無い。
    entrance: (EntityId, Entity),
    /// 編集している定義（`entrance` から取ったもの）。
    definition: DefinitionId,
    /// 入口になったインスタンスの配置（`entrance` から取ったもの）。定義座標へ戻すのに使う。
    placement: Placement,
    /// 入ったときに置かれた要素と、その元の定義での添字。
    ///
    /// **並びは定義の中身の順**。置いた順なので、`EntityId` の昇順でもある。
    entered: Vec<EntityId>,
    /// 入った時点で使われていた最大のスロット番号。
    ///
    /// これより大きい番号の要素は「あとから作られた」と判定できる
    /// （スロット番号は再利用されない）。
    watermark: u32,
    /// 入る前にあった寸法。入口の配置が値を上書きしているときだけ持つ（`ExitDefinitionEdit::with_dimensions`）。
    dimensions: Vec<(EntityId, Dimension)>,
    /// 終えて形の変わった配置に、測っている寸法が付いてくるか（`settings.conf` の `dimensions_follow`）。
    pub follows: bool,
}

impl EditSession {
    /// `instance` の定義の編集に入る。インスタンスを図面から外し、中身を置く。
    ///
    /// # Errors
    ///
    /// `instance` がコンポーネントのインスタンスでない場合。図面は変わらない。
    pub fn enter(doc: &mut Document, instance: EntityId) -> cad_core::Result<Self> {
        let entity = doc.entities().get(instance).cloned();
        let entity = entity.ok_or(CadError::EntityNotFound)?;
        let Geometry::Instance(inst) = &entity.geom else {
            return Err(CadError::NotEditable("コンポーネントの配置ではありません"));
        };
        let (definition, placement) = (inst.definition, inst.placement);
        let mut dimensions = Vec::new();
        if !inst.overrides.is_empty() {
            dimensions.extend(doc.entities().iter().filter_map(|(id, e)| match &e.geom {
                Geometry::Dimension(d) => Some((id, (**d).clone())),
                _ => None,
            }));
        }

        // `ids` はスロット番号の昇順なので、これより後ろが置かれた要素になる。
        let newest = doc.entities().ids().last().unwrap_or(instance).index();
        doc.apply(Box::new(EnterDefinitionEdit::new(ENTER_COMMAND, instance)))?;
        let placed = doc.entities().ids().filter(|id| id.index() > newest);
        let entered: Vec<EntityId> = placed.collect();
        Ok(Self {
            entrance: (instance, entity),
            definition,
            placement,
            watermark: entered.last().map_or(newest, |id| id.index()),
            entered,
            dimensions,
            follows: true,
        })
    }

    /// 編集を終える。置いてある中身を定義へ書き戻し、入口のインスタンスを元のまま図面に戻す。
    ///
    /// `ENDCOMP` も、編集中の保存（[`ToSave`]）も、これで終える。
    ///
    /// # Errors
    ///
    /// 終えられない理由。図面は変わらないので、編集を続けられる。
    pub fn finish(&self, doc: &mut Document) -> Result<Notes, Unfinished> {
        let (members, origins) = self.members(doc);
        if members.is_empty() {
            return Err(Unfinished::Empty);
        }
        let entrance = self.entrance.clone();
        let exit = ExitDefinitionEdit::new(EXIT_COMMAND, entrance, members, origins);
        let exit = exit.with_dimensions(self.dimensions.clone());
        dimension_notes::apply(doc, Box::new(exit), self.follows).map_err(Unfinished::Refused)
    }

    /// 編集に入ってから図面が何も変わっていなければ、入る前に戻して `true`（ADR-0079）。
    ///
    /// [`Self::finish`] で終えると、中身が同じでも 1 手の変更として残り、見ただけの図面が未保存になる。
    pub fn leave_untouched(&self, doc: &mut Document) -> bool {
        doc.history().undo_name() == Some(ENTER_COMMAND) && matches!(doc.undo(), Ok(Some(_)))
    }

    /// 終えた後、入口のインスタンスが別のレイヤに戻っていたら、その案内。
    ///
    /// 図面に無い間は、レイヤを消しても入口のインスタンスは数に入らない。消えていたら
    /// `ExitDefinitionEdit` が現在レイヤに戻す。黙って変えない。
    #[must_use]
    pub fn moved_to_another_layer(&self, doc: &Document) -> Option<String> {
        let (id, before) = &self.entrance;
        let back = doc.entities().get(*id)?;
        let layer = doc.layers().get(back.layer)?;
        (back.layer != before.layer).then(|| {
            format!(
                "「{}」は、元のレイヤが削除されているので、現在レイヤ「{}」に戻しました",
                self.component(doc),
                layer.name
            )
        })
    }

    /// 入口になったインスタンス。編集の間は図面に無い。
    #[must_use]
    pub fn entrance(&self) -> EntityId {
        self.entrance.0
    }

    /// 編集しているコンポーネントの名前。
    #[must_use]
    pub fn component<'d>(&self, doc: &'d Document) -> &'d str {
        let definition = doc.definitions().get(self.definition);
        definition.map_or("", |d| d.name.as_str())
    }

    /// 編集している定義。
    #[must_use]
    pub fn definition(&self) -> DefinitionId {
        self.definition
    }

    /// 入口になったインスタンスの配置。
    #[must_use]
    pub fn placement(&self) -> Placement {
        self.placement
    }

    /// いま定義に入る要素と、それぞれの「元の定義での添字」。
    ///
    /// - 入ったときの要素は、**消されていなければ**元の添字つきで入る
    /// - あとから作られた要素は添字なし（`None`）で入る
    /// - 並びは「元の要素 → 新しい要素」の順。元の並びは保たれる
    #[must_use]
    pub fn members(&self, doc: &Document) -> (Vec<EntityId>, Vec<Option<usize>>) {
        let mut members = Vec::new();
        let mut origins = Vec::new();

        // 1. 入ったときの要素のうち、まだ生きているもの。
        for (index, id) in self.entered.iter().enumerate() {
            if doc.entities().contains(*id) {
                members.push(*id);
                origins.push(Some(index));
            }
        }

        // 2. あとから作られたもの。スロット番号が水位より大きいかで判定する。
        for id in doc.entities().ids() {
            if id.index() > self.watermark {
                members.push(id);
                origins.push(None);
            }
        }

        (members, origins)
    }

    /// 中に入っているせいで編集を終えられない配置（編集しているコンポーネント自身と、それを含むもの）。
    #[must_use]
    pub fn cyclic_parts(&self, doc: &Document) -> Vec<EntityId> {
        let defs = doc.definitions();
        let is_cyclic = |id: &EntityId| {
            let geom = doc.entities().get(*id).map(|e| &e.geom);
            matches!(geom, Some(Geometry::Instance(i))
                if would_create_cycle(self.definition, i.definition, defs))
        };
        let (mut members, _) = self.members(doc);
        members.retain(is_cyclic);
        members
    }

    /// この要素が編集中の集合に入っているか。
    ///
    /// 描画で「編集外を淡くする」のに使う。
    #[must_use]
    pub fn contains(&self, id: EntityId) -> bool {
        id.index() > self.watermark || self.entered.binary_search(&id).is_ok()
    }

    /// 入ったときに置かれた要素なら、その元の定義での添字（束縛の `entity` と同じ番号）。
    /// あとから作られた要素や、編集の外の図形は `None`。
    #[must_use]
    pub fn original_index(&self, id: EntityId) -> Option<usize> {
        self.entered.iter().position(|e| *e == id)
    }

    /// この図形を指す、定義の束縛（式）。あとから描いた図形・編集の外の図形は空。
    ///
    /// プロパティパネルは、束縛で決まる項目を表示だけにする（Issue #31 段階 3、
    /// `properties_bind.rs`）。束縛の付いた座標をパネルで変えても、`ENDCOMP` で書き戻した後は
    /// 式の値で上書きされ、変えた値が黙って消えるため。
    #[must_use]
    pub fn bindings<'d>(&self, doc: &'d Document, id: EntityId) -> Vec<&'d Binding> {
        let Some(index) = self.original_index(id) else {
            return Vec::new();
        };
        doc.definitions()
            .get(self.definition)
            .map(|d| d.bindings.iter().filter(|b| b.entity == index).collect())
            .unwrap_or_default()
    }

    /// この図形を指す束縛が 1 つでもあるか。
    ///
    /// グリップ編集（Issue #30）は、束縛の付いた中身にグリップを出さない（項目ごとではなく
    /// 図形ごとに判定する。束縛の付いた形を動かしても `ENDCOMP` で式の値に戻るため）。
    #[must_use]
    pub fn is_bound(&self, doc: &Document, id: EntityId) -> bool {
        !self.bindings(doc, id).is_empty()
    }
}

/// 編集を終えられない理由。`Display` は、何がいけないか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfinished {
    /// 中身がすべて消されている。空の定義は使い道が無いので作らない。
    Empty,
    /// 図面が断った。
    Refused(CadError),
}

impl Unfinished {
    /// どう直すか。「〜して」の形で、後ろに [`EXIT_COMMAND`] が続く。
    ///
    /// 編集の中だから言えることなので、`REDEFINE` や MCP でも出る [`CadError`] の文には書かない。
    #[must_use]
    pub fn fix(&self) -> String {
        match self {
            Self::Empty => "U で戻すか、1 つ以上描いて".to_owned(),
            // 外に置いてあるものを遠くへ複写しただけでも、編集している中身に入る。心当たりが
            // 無いことがあるので、何を探せばよいかまで書く。
            Self::Refused(CadError::DefinitionCycle { inner, .. }) => {
                format!("編集中に置いた（複写した）「{inner}」を消すか、U で戻して")
            }
            Self::Refused(_) => "直して".to_owned(),
        }
    }

    /// 終えないまま保存したファイルを開き直すと、どうなるか。
    fn once_reopened(&self) -> &'static str {
        match self {
            Self::Empty => "配置が無くなります",
            Self::Refused(_) => "配置が外れて、中身はばらの図形になります",
        }
    }
}

impl fmt::Display for Unfinished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("中身がすべて消されています"),
            Self::Refused(error) => error.fmt(f),
        }
    }
}

/// 編集に入った・出たの記録。
///
/// 編集の出入り（[`ENTER_COMMAND`] / [`EXIT_COMMAND`]）は図面のコマンドなので取り消せるが、
/// 編集中かどうか（[`EditSession`]）は図面の外にある。一緒に戻さないと、置いた中身がもう無いのに
/// 編集中のままになり、そこで描いて終えると定義が別の図形に置き換わる。
///
/// 図面の履歴と同じ順に積み、取り消し・やり直しのたびに反対側へ移す。図面の履歴が捨てた古い
/// ぶんや、やり直せなくなったぶんは底に残るが、取り出すのは新しいほうからなので食い違わない。
///
/// レイヤを絞る前の控え（`session/layers.rs`）も、同じ理由で同じ形に持つ。
#[derive(Debug)]
pub struct EditHistory<T = EditSession> {
    undo: Vec<Change<T>>,
    redo: Vec<Change<T>>,
}

/// 出入り 1 回ぶん。
#[derive(Debug)]
struct Change<T> {
    before: Option<T>,
    after: Option<T>,
}

impl<T> Default for EditHistory<T> {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl<T: Clone> EditHistory<T> {
    /// 出入りのコマンドを適用した。
    pub fn push(&mut self, before: Option<T>, after: Option<T>) {
        self.undo.push(Change { before, after });
        self.redo.clear();
    }

    /// 出入りのコマンドを 1 つ取り消した。その前の状態を返す（編集中でなければ `None`）。
    pub fn undo(&mut self) -> Option<T> {
        let change = self.undo.pop()?;
        let before = change.before.clone();
        self.redo.push(change);
        before
    }

    /// 出入りのコマンドを 1 つやり直した。その後の状態を返す（編集中でなければ `None`）。
    pub fn redo(&mut self) -> Option<T> {
        let change = self.redo.pop()?;
        let after = change.after.clone();
        self.undo.push(change);
        after
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{AddEntities, DefineComponent, DeleteEntities, InsertInstance};
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, Geometry, LayerId};

    fn line(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x + 1.0, 0.0))),
            LayerId::ZERO,
        )
    }

    /// `contents` の定義「窓」を原点に置き、その編集に入る。
    fn enter_window(doc: &mut Document, contents: Vec<Entity>) -> EditSession {
        let define = DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("窓").expect("あるはず");
        let at = Placement::at(Point2::ORIGIN);
        let insert = InsertInstance::new("INSERT", def, at, LayerId::ZERO);
        doc.apply(Box::new(insert)).expect("配置");
        let instance = doc.entities().ids().last().expect("あるはず");
        EditSession::enter(doc, instance).expect("編集に入る")
    }

    /// 線分 2 本の定義を持ち、その中身が図面に置かれた状態を作る。
    fn doc_in_edit() -> (Document, EditSession) {
        let mut doc = Document::new();
        let session = enter_window(&mut doc, vec![line(0.0), line(5.0)]);
        assert_eq!(session.entered.len(), 2);
        assert_eq!(session.component(&doc), "窓");
        (doc, session)
    }

    #[test]
    fn members_start_as_the_entered_entities() {
        let (doc, session) = doc_in_edit();
        let (members, origins) = session.members(&doc);
        assert_eq!(members.len(), 2);
        assert_eq!(origins, vec![Some(0), Some(1)], "元の添字が付く");
    }

    /// **あとから描いたものが入ること。**
    ///
    /// スロット番号が再利用されないので、印を付けなくても判定できる。
    #[test]
    fn newly_drawn_entities_join_the_set() {
        let (mut doc, session) = doc_in_edit();
        doc.apply(Box::new(AddEntities::one("LINE", line(50.0))))
            .expect("追加");

        let (members, origins) = session.members(&doc);
        assert_eq!(members.len(), 3);
        assert_eq!(
            origins,
            vec![Some(0), Some(1), None],
            "新しいものは添字なし"
        );
    }

    /// **消された要素が外れること。**
    #[test]
    fn deleted_entities_leave_the_set() {
        let (mut doc, session) = doc_in_edit();
        let first = session.entered[0];
        doc.apply(Box::new(DeleteEntities::new("ERASE", vec![first])))
            .expect("削除");

        let (members, origins) = session.members(&doc);
        assert_eq!(members.len(), 1);
        assert_eq!(origins, vec![Some(1)], "残った側の元の添字");
    }

    /// **Undo で戻った要素は再び入ること。**
    ///
    /// 復元は元の ID のまま行われる（世代つきアリーナ）ので、
    /// 判定が自動的に元へ戻る。追跡用の印を持たない利点。
    #[test]
    fn undoing_a_deletion_brings_the_entity_back_into_the_set() {
        let (mut doc, session) = doc_in_edit();
        let first = session.entered[0];
        doc.apply(Box::new(DeleteEntities::new("ERASE", vec![first])))
            .expect("削除");
        assert_eq!(session.members(&doc).0.len(), 1);

        doc.undo().expect("戻す");
        let (members, origins) = session.members(&doc);
        assert_eq!(members.len(), 2, "戻った要素が再び入る");
        assert_eq!(origins, vec![Some(0), Some(1)]);
    }

    #[test]
    fn contains_reports_membership() {
        let (mut doc, session) = doc_in_edit();
        assert!(session.contains(session.entered[0]));

        doc.apply(Box::new(AddEntities::one("LINE", line(50.0))))
            .expect("追加");
        let fresh = doc.entities().ids().last().expect("あるはず");
        assert!(session.contains(fresh), "あとから描いたものも編集中");
    }

    /// 編集の外にある要素は入らないこと。
    #[test]
    fn entities_outside_the_edit_are_not_members() {
        let mut doc = Document::new();
        // 先に外側の図形を描いておく。
        doc.apply(Box::new(AddEntities::one("LINE", line(-100.0))))
            .expect("外側");
        let outside = doc.entities().ids().next().expect("あるはず");

        let session = enter_window(&mut doc, vec![line(0.0)]);
        assert!(!session.contains(outside), "外側の図形は編集中ではない");
        let (members, _) = session.members(&doc);
        assert_eq!(members, session.entered);
    }

    /// 編集に入れないときは、図面も履歴も変わらないこと。
    #[test]
    fn entering_something_else_changes_nothing() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::one("LINE", line(0.0))))
            .expect("線");
        let plain = doc.entities().ids().next().expect("あるはず");
        let revision = doc.revision();
        assert!(EditSession::enter(&mut doc, plain).is_err());
        assert_eq!(doc.revision(), revision);
    }

    /// 束縛の付いた中身だけが束縛を持つ。あとから描いた図形と、編集の外の図形は束縛なし。
    #[test]
    fn bindings_follow_the_definition_bindings() {
        use cad_core::command::SetBinding;
        use cad_core::component::Slot;

        let (mut doc, session) = doc_in_edit();
        let (first, second) = (session.entered[0], session.entered[1]);
        assert!(
            session.bindings(&doc, first).is_empty(),
            "束縛が無ければ表示だけにしない"
        );

        let param = cad_core::component::ParamDecl::number("幅", 1.0);
        doc.apply(Box::new(cad_core::command::SetDefinitionParams::new(
            "PARAM",
            session.definition(),
            vec![param],
        )))
        .expect("宣言");
        doc.apply(Box::new(SetBinding::new(
            "BIND",
            session.definition(),
            Binding::new(1, Slot::LineBx, cad_core::expr::parse("幅").expect("解析")),
        )))
        .expect("束縛");
        assert_eq!(session.original_index(second), Some(1));
        let bound = session.bindings(&doc, second);
        assert_eq!(bound.len(), 1, "添字 1 に束縛がある");
        assert_eq!(bound[0].slot, Slot::LineBx);
        assert!(session.bindings(&doc, first).is_empty(), "添字 0 には無い");

        doc.apply(Box::new(AddEntities::one("LINE", line(50.0))))
            .expect("追加");
        let fresh = doc.entities().ids().last().expect("あるはず");
        assert_eq!(session.original_index(fresh), None);
        assert!(
            session.bindings(&doc, fresh).is_empty(),
            "あとから描いた図形に束縛は無い"
        );
    }
}
