//! エンティティとレイヤを変更できる唯一のハンドル。

mod created;

pub(crate) use created::Created;

use crate::command::component_ops::DefinitionContents;
use crate::component::{Binding, Definition, DefinitionId, DefinitionTable, ParamDecl};
use crate::entity::{Entity, EntityId, EntityStore};
use crate::error::{CadError, Result};
use crate::geom::Point2;
use crate::group::{Group, GroupId, GroupTable};
use crate::integrity;
use crate::layer::{Layer, LayerId, LayerTable};
use crate::settings::DrawingSettings;

/// 構築を封じるためのゼロサイズ型。
///
/// このモジュールの外では **名前を書けない**ので、たとえ他のフィールドが公開されていても
/// 構造体リテラルで [`EditCtx`] を組み立てることはできない。
#[derive(Debug)]
struct Seal;

/// その場で書き換えた図形の控え。図面の中身ではないので、中身を比べるための表示（`Debug`）には出さない。
#[derive(Default)]
struct Rewritten(Vec<EntityId>);

impl std::fmt::Debug for Rewritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rewritten")
    }
}

/// エンティティ・レイヤへの `&mut` を与える唯一の経路。
///
/// # なぜこれが必要か
///
/// 「Undo は後から付ける」を防ぐため、**エンティティを変更する経路をコマンド以外に
/// 作らない**というのが本プロジェクトの中核不変条件。これを規約ではなく
/// **型で強制**しているのがこの構造体。
///
/// 1. [`EntityStore`] / [`LayerTable`] の変更系メソッドはすべて `pub(crate)`。
///    `cad-app` は別クレートなので、Rust のモジュール可視性により
///    **名前を呼ぶことすらできない**（lint ではなくコンパイルエラー）。
/// 2. `EditCtx` のフィールドは private、[`EditCtx::new`] は `pub(crate)`、
///    さらに [`Seal`] を持つため構造体リテラルでも作れない。
/// 3. [`Command`](super::Command) は `&mut Document` ではなく `&mut EditCtx` を受け取る。
///    コマンドから `Document::apply` を再帰的に呼べないので、
///    Undo エントリの入れ子や再入が原理的に起こらない。
///
/// 複合的な編集は `Document` を渡すのではなく
/// [`MacroCommand`](super::MacroCommand) で表現する。
///
/// # 新しく足すメソッドは無い
///
/// 図形・レイヤ・グループ・コンポーネント定義を作る口は、わざとここに置いていない。
/// コマンドが直接足せると、やり直しのたびに新しい ID になり、その ID を指す後のコマンドが
/// やり直せなくなる（Issue #92）。cad-core のコマンドは `Created`（`edit_ctx/created.rs`）を通して作り、
/// 他のクレートのコマンドは [`AddEntities`](super::AddEntities) などを中に持って作る（ADR-0051）。
/// 図面が成り立つための条件（参照先がある・自分を含まない・値が範囲内）も、その口で確かめる（ADR-0067）。
#[derive(Debug)]
pub struct EditCtx<'a> {
    entities: &'a mut EntityStore,
    layers: &'a mut LayerTable,
    groups: &'a mut GroupTable,
    definitions: &'a mut DefinitionTable,
    settings: &'a mut DrawingSettings,
    /// その場で書き換えた図形（[`Self::entity_mut`]）。
    rewritten: Rewritten,
    _seal: Seal,
}

impl<'a> EditCtx<'a> {
    /// [`Document`](crate::Document) だけが呼ぶ。
    pub(crate) fn of_document(
        entities: &'a mut EntityStore,
        layers: &'a mut LayerTable,
        groups: &'a mut GroupTable,
        definitions: &'a mut DefinitionTable,
        settings: &'a mut DrawingSettings,
    ) -> Self {
        Self {
            entities,
            layers,
            groups,
            definitions,
            settings,
            rewritten: Rewritten::default(),
            _seal: Seal,
        }
    }

    /// 図面の設定に触れないコマンドのテスト用。設定は使い捨て。
    #[cfg(test)]
    pub(crate) fn new(
        entities: &'a mut EntityStore,
        layers: &'a mut LayerTable,
        groups: &'a mut GroupTable,
        definitions: &'a mut DefinitionTable,
    ) -> Self {
        let settings = Box::leak(Box::default());
        Self::of_document(entities, layers, groups, definitions, settings)
    }

    // ---- 参照 -------------------------------------------------------------

    /// エンティティの読み取り。
    #[must_use]
    pub fn entities(&self) -> &EntityStore {
        self.entities
    }

    /// レイヤの読み取り。
    #[must_use]
    pub fn layers(&self) -> &LayerTable {
        self.layers
    }

    // ---- 図面の設定 -------------------------------------------------------

    /// 図面の設定を入れ替え、前の設定を返す。
    pub fn replace_settings(&mut self, settings: DrawingSettings) -> DrawingSettings {
        std::mem::replace(self.settings, settings)
    }

    // ---- エンティティの変更 -----------------------------------------------

    /// **元の ID のまま**エンティティを戻す。削除の Undo と、作ったものの Redo で使う。
    ///
    /// 直前まで図面にあったものを戻す口なので、条件（`integrity.rs`）は確かめない。編集の間だけ
    /// 外してあったインスタンスを戻す [`ExitDefinitionEdit`](super::ExitDefinitionEdit) は、
    /// その間に図面が変わっているので、渡す前に確かめる。
    ///
    /// # Errors
    ///
    /// スロットが埋まっている場合 [`CadError::SlotOccupied`]。
    pub fn restore_entity(&mut self, id: EntityId, entity: Entity) -> Result<()> {
        self.entities.restore(id, entity)
    }

    /// エンティティを取り除き、中身を返す。Undo で戻せるよう必ず受け取ること。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::EntityNotFound`]。
    pub fn remove_entity(&mut self, id: EntityId) -> Result<Entity> {
        self.entities.remove(id)
    }

    /// エンティティを変更するための可変参照。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::EntityNotFound`]。
    pub fn entity_mut(&mut self, id: EntityId) -> Result<&mut Entity> {
        self.rewritten.0.push(id);
        self.entities.get_mut(id).ok_or(CadError::EntityNotFound)
    }

    /// その場で書き換えた図形のうち、いまの座標が f64 に収まらないもの。[`Document`](crate::Document) が
    /// コマンドの後に見るので、書き換えるコマンドはそれぞれ確かめなくてよい。
    pub(crate) fn out_of_range(&self) -> Vec<EntityId> {
        let ids = self.rewritten.0.iter().copied();
        ids.filter(|id| !self.is_in_range(*id)).collect()
    }

    /// `id` の座標が f64 に収まっているか。無い図形は、収まっているとみなす。
    pub(crate) fn is_in_range(&self, id: EntityId) -> bool {
        let entity = self.entities.get(id);
        entity.is_none_or(|e| e.geom.is_in_range(self.definitions))
    }

    // ---- レイヤの変更 -----------------------------------------------------

    /// レイヤを変更するための可変参照。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::LayerNotFound`]。
    pub fn layer_mut(&mut self, id: LayerId) -> Result<&mut Layer> {
        self.layers.get_mut(id).ok_or(CadError::LayerNotFound)
    }

    // ---- グループの変更 ---------------------------------------------------

    /// グループの読み取り。
    #[must_use]
    pub fn groups(&self) -> &GroupTable {
        self.groups
    }

    /// グループを取り除く。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::GroupNotFound`]。
    pub fn remove_group(&mut self, id: GroupId) -> Result<Group> {
        self.groups.remove(id)
    }

    /// 取り除いたグループを **元の ID のまま** 戻す。Undo と、作ったものの Redo で使う。
    ///
    /// # Errors
    ///
    /// スロットが埋まっている場合 [`CadError::SlotOccupied`]。
    pub fn restore_group(&mut self, id: GroupId, group: Group) -> Result<()> {
        self.groups.restore(id, group)
    }

    /// グループ名を変更する。古い名前を返す。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::GroupNotFound`]。
    pub fn rename_group(&mut self, id: GroupId, new_name: impl Into<String>) -> Result<String> {
        self.groups
            .rename(id, new_name)
            .ok_or(CadError::GroupNotFound)
    }

    // ---- コンポーネント定義の変更 -----------------------------------------

    /// コンポーネント定義の読み取り。
    #[must_use]
    pub fn definitions(&self) -> &DefinitionTable {
        self.definitions
    }

    /// 定義を取り除く。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::DefinitionNotFound`]。
    pub fn remove_definition(&mut self, id: DefinitionId) -> Result<Definition> {
        self.definitions.remove(id)
    }

    /// 取り除いた定義を **元の ID のまま** 戻す。Undo と、作ったものの Redo で使う。
    ///
    /// # Errors
    ///
    /// スロットが埋まっている場合 [`CadError::SlotOccupied`]。
    pub fn restore_definition(&mut self, id: DefinitionId, def: Definition) -> Result<()> {
        self.definitions.restore(id, def)
    }

    /// 定義の中身と束縛を差し替える。差し替え前の基点・中身・束縛を返す。
    ///
    /// **これが「定義を編集すると全インスタンスが追従する」の実体。**
    /// インスタンス側は定義を ID で参照しているだけなので、ここを変えるだけで済む。
    ///
    /// **中身と束縛は必ず一緒に持ち替える。** 束縛は中身への添字で座標を指すので、
    /// 片方だけ変えると指す先がずれる（`component::binding` のモジュールドキュメント）。
    ///
    /// 中身のグループ所属は外す（[`Definition::entities`]）。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::DefinitionNotFound`]。中身から自分へ戻れる場合
    /// [`CadError::DefinitionCycle`]。中身の参照先が無い・値が範囲外・束縛が合わない場合もエラー
    /// （`integrity.rs`）。どの場合も何も変えていない。
    pub fn replace_definition_contents(
        &mut self,
        id: DefinitionId,
        origin: Point2,
        entities: Vec<Entity>,
        bindings: Vec<Binding>,
    ) -> Result<(Point2, Vec<Entity>, Vec<Binding>)> {
        let entities = without_groups(entities);
        integrity::check_contents(Some(id), &entities, &bindings, self)?;
        self.definitions
            .replace_contents(id, origin, entities, bindings)
    }

    /// [`Self::replace_definition_contents`] を、いくつもの定義にまとめて行う。循環は、最後に 1 回だけ調べる。
    ///
    /// # Errors
    ///
    /// [`Self::replace_definition_contents`] と同じ。1 つでも入れられなければ、どれも変えない。
    pub(crate) fn replace_all_definition_contents(
        &mut self,
        changes: Vec<DefinitionContents>,
    ) -> Result<Vec<DefinitionContents>> {
        // 1 つだけなら、図面の定義を全部見るより、その参照先だけをたどるほうが軽い。
        let is_single = changes.len() == 1;
        let mut previous = Vec::with_capacity(changes.len());
        let mut replaced = Ok(());
        for change in changes {
            let entities = without_groups(change.entities);
            let checked = is_single.then_some(change.target);
            replaced = integrity::check_contents(checked, &entities, &change.bindings, self)
                .and_then(|()| {
                    let (id, origin) = (change.target, change.origin);
                    self.definitions
                        .replace_contents(id, origin, entities, change.bindings)
                })
                .map(|(origin, entities, bindings)| {
                    previous.push(DefinitionContents {
                        target: change.target,
                        origin,
                        entities,
                        bindings,
                    });
                });
            if replaced.is_err() {
                break;
            }
        }
        if replaced.is_ok() && !is_single {
            replaced = integrity::check_no_cycles(self.definitions());
        }
        if let Err(why) = replaced {
            while let Some(old) = previous.pop() {
                let contents = (old.origin, old.entities, old.bindings);
                self.restore_definition_contents(old.target, contents)?;
            }
            return Err(why);
        }
        Ok(previous)
    }

    /// 差し替える前の中身と束縛へ戻す。Undo で使う。直前まで図面にあったものなので確かめ直さない。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::DefinitionNotFound`]。
    pub(crate) fn restore_definition_contents(
        &mut self,
        id: DefinitionId,
        (origin, entities, bindings): (Point2, Vec<Entity>, Vec<Binding>),
    ) -> Result<()> {
        self.definitions
            .replace_contents(id, origin, entities, bindings)
            .map(drop)
    }

    /// パラメータの宣言を差し替える。差し替え前を返す。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::DefinitionNotFound`]。
    pub fn replace_definition_params(
        &mut self,
        id: DefinitionId,
        params: Vec<ParamDecl>,
    ) -> Result<Vec<ParamDecl>> {
        self.definitions.replace_params(id, params)
    }

    /// 定義名を変更する。古い名前を返す。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::DefinitionNotFound`]。
    pub fn rename_definition(
        &mut self,
        id: DefinitionId,
        new_name: impl Into<String>,
    ) -> Result<String> {
        self.definitions
            .rename(id, new_name)
            .ok_or(CadError::DefinitionNotFound)
    }

    /// レイヤを取り除き、中身を返す。Undo で戻せるよう必ず受け取ること。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::LayerNotFound`]。
    pub fn remove_layer(&mut self, id: LayerId) -> Result<Layer> {
        self.layers.remove(id)
    }

    /// **元の `LayerId` のまま**レイヤを戻す。削除の Undo と、作ったものの Redo で使う。
    ///
    /// # Errors
    ///
    /// スロットが埋まっている場合 [`CadError::SlotOccupied`]。
    pub fn restore_layer(&mut self, id: LayerId, layer: Layer) -> Result<()> {
        self.layers.restore(id, layer)
    }

    /// レイヤ名を変更し、変更前の名前を返す。`by_name` の整合性も保たれる。
    ///
    /// 新しい名前が別のレイヤと衝突していないかのチェックは呼び出し側（コマンド）の責務。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::LayerNotFound`]。
    pub fn rename_layer(&mut self, id: LayerId, new_name: impl Into<String>) -> Result<String> {
        self.layers
            .rename(id, new_name)
            .ok_or(CadError::LayerNotFound)
    }
}

/// グループ所属を外した中身。定義の中身はグループに属さない（[`Definition::entities`]）。
fn without_groups(mut entities: Vec<Entity>) -> Vec<Entity> {
    for entity in &mut entities {
        entity.group = None;
    }
    entities
}

/// 単体テストの下ごしらえ専用。**コマンドからは使えない**（テスト以外のビルドには無い）。
/// 条件（`integrity.rs`）も確かめないので、成り立たない図面を作るのにも使う。
#[cfg(test)]
impl EditCtx<'_> {
    pub(crate) fn add_entity(&mut self, entity: Entity) -> EntityId {
        self.entities.insert(entity)
    }

    pub(crate) fn add_layer(&mut self, layer: Layer) -> LayerId {
        self.layers.insert(layer)
    }

    pub(crate) fn add_group(&mut self, group: Group) -> GroupId {
        self.groups.insert(group)
    }

    pub(crate) fn add_definition(&mut self, def: Definition) -> DefinitionId {
        self.definitions.insert(def)
    }
}
