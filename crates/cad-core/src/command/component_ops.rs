//! コンポーネントの定義・配置・削除。
//!
//! # 妥当性はこの層で保証する
//!
//! [`crate::component`] のモジュールドキュメントの約束どおり、
//! **入れ子の循環検出はこの層で行う**。`Document` に入っている定義は常に妥当なので、
//! [`component::resolve`] は失敗しない。
//!
//! 検出は、定義の中身を差し替える唯一の口 [`EditCtx::replace_definition_contents`] で行う。
//! コマンドごとに書くと、書き忘れたコマンドが循環を作れてしまう（Issue #131）。
//!
//! # ID の使い回し
//!
//! 定義もインスタンスも、Undo したあとの Redo では**同じ ID** で作り直す
//! （`Created`。ADR-0051）。ID が変わると、Undo スタックに残る他のコマンド
//! （その定義を指す [`InsertInstance`]、そのインスタンスを指す [`SetInstanceOverride`] など）の
//! 参照が壊れる。

use super::{Command, Created, EditCtx, Redefined, Returned, Since};
use std::collections::BTreeMap;

use crate::component::{self, Binding, Definition, DefinitionId, Instance, ParamDecl, Placement};
use crate::dimension::Dimension;
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::Point2;
use crate::integrity;
use crate::layer::LayerId;

/// コンポーネント定義を作る。
///
/// **図面のエンティティには触らない。** 選択を差し替える動きは
/// [`MacroCommand`](super::MacroCommand) で組み立てる。
#[derive(Debug)]
pub struct DefineComponent {
    name: &'static str,
    def_name: String,
    origin: Point2,
    contents: Vec<Entity>,
    /// 作った定義。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Definition>,
}

impl DefineComponent {
    /// 定義名・基点・中身を指定して作る。
    #[must_use]
    pub fn new(
        name: &'static str,
        def_name: impl Into<String>,
        origin: Point2,
        contents: Vec<Entity>,
    ) -> Self {
        Self {
            name,
            def_name: def_name.into(),
            origin,
            contents,
            created: Created::new(),
        }
    }

    /// 作られた定義の ID。適用の前と、取り消した後は `None`。
    #[must_use]
    pub fn created(&self) -> Option<DefinitionId> {
        self.created.first()
    }
}

impl Command for DefineComponent {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if self.def_name.trim().is_empty() {
            return Err(CadError::DegenerateGeometry("コンポーネント名が空です"));
        }

        let def = Definition::new(self.def_name.clone(), self.origin, self.contents.clone());
        self.created.add(ctx, def)?;
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// 定義の中身を差し替える。
///
/// **これが「定義を編集すると全インスタンスが追従する」の入口。**
/// インスタンスは定義を ID で参照しているだけなので、中身を差し替えれば
/// 次の解決で全インスタンスに反映される。
#[derive(Debug)]
pub struct SetDefinitionContents {
    name: &'static str,
    changes: Vec<DefinitionContents>,
    /// Undo 用に控えた、差し替え前の中身。`changes` と同じ順。
    previous: Vec<DefinitionContents>,
}

/// 定義 1 つに入れる中身。
#[derive(Debug, Clone)]
pub struct DefinitionContents {
    /// 中身を差し替える定義。
    pub target: DefinitionId,
    /// 基点。
    pub origin: Point2,
    /// 中身。
    pub entities: Vec<Entity>,
    /// 座標への束縛。**中身と必ず一緒に持ち替える**（添字がずれるため）。
    pub bindings: Vec<Binding>,
}

impl SetDefinitionContents {
    /// 対象と新しい基点・中身を指定して作る。**束縛は空**。
    ///
    /// 中身を丸ごと差し替えると、既存の束縛が指す先は別の図形になる。
    /// 保つ道が無いので捨てる（`component::binding` のモジュールドキュメント）。
    #[must_use]
    pub fn new(
        name: &'static str,
        target: DefinitionId,
        origin: Point2,
        contents: Vec<Entity>,
    ) -> Self {
        Self::with_bindings(name, target, origin, contents, Vec::new())
    }

    /// 束縛も指定して作る。
    #[must_use]
    pub fn with_bindings(
        name: &'static str,
        target: DefinitionId,
        origin: Point2,
        contents: Vec<Entity>,
        bindings: Vec<Binding>,
    ) -> Self {
        let change = DefinitionContents {
            target,
            origin,
            entities: contents,
            bindings,
        };
        Self::all(name, vec![change])
    }

    /// 定義をいくつもまとめて差し替える。
    ///
    /// ファイルを読むときは、1 つずつ差し替えずにこちらを使う。循環の検査は参照先を全部たどるので、
    /// 1 つずつだと、入れ子の段数や並べた数の 2 乗の時間がかかる。こちらは最後に 1 回だけ調べる。
    #[must_use]
    pub fn all(name: &'static str, changes: Vec<DefinitionContents>) -> Self {
        Self {
            name,
            changes,
            previous: Vec::new(),
        }
    }
}

impl Command for SetDefinitionContents {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.previous = ctx.replace_all_definition_contents(self.changes.clone())?;
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 同じ定義が 2 度あっても、最初の中身に戻るように、逆の順に戻す。
        while let Some(previous) = self.previous.pop() {
            ctx.restore_definition_contents(
                previous.target,
                (previous.origin, previous.entities, previous.bindings),
            )?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn redefines(&self) -> Vec<Redefined> {
        let changes = self.changes.iter().map(|change| Redefined {
            definition: change.target,
            keeps_parts: false,
        });
        changes.collect()
    }
}

/// コンポーネントを配置する。
#[derive(Debug)]
pub struct InsertInstance {
    name: &'static str,
    definition: DefinitionId,
    placement: Placement,
    layer: LayerId,
    /// 置いたインスタンス。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl InsertInstance {
    /// 定義・配置・レイヤを指定して作る。
    #[must_use]
    pub fn new(
        name: &'static str,
        definition: DefinitionId,
        placement: Placement,
        layer: LayerId,
    ) -> Self {
        Self {
            name,
            definition,
            placement,
            layer,
            created: Created::new(),
        }
    }

    /// 作られた要素の ID。適用前は `None`。
    #[must_use]
    pub fn created(&self) -> Option<EntityId> {
        self.created.first()
    }
}

impl Command for InsertInstance {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if ctx.definitions().get(self.definition).is_none() {
            return Err(CadError::DefinitionNotFound);
        }
        let geom = Geometry::Instance(Instance::new(self.definition, self.placement));
        let mut entity = Entity::new(geom, self.layer);
        entity.group = None;
        self.created.add(ctx, entity)?;
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// コンポーネント定義を削除する。
///
/// **使われている定義は削除できない。** 参照だけ残った状態を作ると、
/// 解決が空を返して図形が黙って消える。
#[derive(Debug)]
pub struct DeleteDefinition {
    name: &'static str,
    target: DefinitionId,
    /// Undo 用に控えた定義。
    removed: Option<Definition>,
}

impl DeleteDefinition {
    /// 対象を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: DefinitionId) -> Self {
        Self {
            name,
            target,
            removed: None,
        }
    }
}

impl Command for DeleteDefinition {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        // 図面直下から参照されていないか。
        let used_in_drawing = ctx
            .entities()
            .iter()
            .any(|(_, e)| references(&e.geom, self.target));
        // 他の定義の中から参照されていないか。
        let used_in_definitions = ctx
            .definitions()
            .iter()
            .filter(|(id, _)| *id != self.target)
            .any(|(_, d)| d.entities.iter().any(|e| references(&e.geom, self.target)));

        if used_in_drawing || used_in_definitions {
            return Err(CadError::NotEditable(
                "使用中のコンポーネントは削除できません",
            ));
        }

        self.removed = Some(ctx.remove_definition(self.target)?);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let Some(def) = self.removed.take() else {
            return Ok(());
        };
        ctx.restore_definition(self.target, def)?;
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// 図形が特定の定義を参照しているか。
fn references(geom: &Geometry, id: DefinitionId) -> bool {
    matches!(geom, Geometry::Instance(i) if i.definition == id)
}

// ---------------------------------------------------------------------------
// パラメータと束縛
// ---------------------------------------------------------------------------

/// 定義のパラメータ宣言を差し替える。
///
/// **検証はここに集める**（[`crate::component`] の約束）。通ったものだけが
/// `Document` に入るので、解決は妥当性を気にしなくてよい。
#[derive(Debug)]
pub struct SetDefinitionParams {
    name: &'static str,
    target: DefinitionId,
    params: Vec<ParamDecl>,
    /// Undo 用に控えた差し替え前の宣言。
    previous: Option<Vec<ParamDecl>>,
}

impl SetDefinitionParams {
    /// 対象と新しい宣言を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: DefinitionId, params: Vec<ParamDecl>) -> Self {
        Self {
            name,
            target,
            params,
            previous: None,
        }
    }
}

impl Command for SetDefinitionParams {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let def = ctx
            .definitions()
            .get(self.target)
            .ok_or(CadError::DefinitionNotFound)?;

        validate_params(&self.params)?;

        // **消すパラメータを参照している束縛が残らないこと。**
        // 残すと、その束縛が黙って効かなくなる。
        let declared: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
        for b in &def.bindings {
            for used in b.expr.referenced_vars() {
                if !declared.contains(&used) {
                    return Err(CadError::NotEditable(
                        "束縛が参照しているパラメータは消せません",
                    ));
                }
            }
        }

        // **既存の束縛が新しい宣言でも数値になること。**
        //
        // 名前を残したまま型だけ変える（数値 → 真偽など）と、上の検査は通るのに
        // 束縛の式が数値でなくなり、その座標が黙って定義のままになる。
        // 消すのを禁じておきながら型変更を許すと、抜け道になる。
        let probe = Definition {
            name: def.name.clone(),
            origin: def.origin,
            params: self.params.clone(),
            entities: Vec::new(),
            bindings: Vec::new(),
        };
        let env = probe.param_env(&BTreeMap::new());
        for b in &def.bindings {
            match crate::expr::eval(&b.expr, &env) {
                Ok(crate::expr::Value::Number(_)) => {}
                _ => {
                    return Err(CadError::NotEditable(
                        "この宣言にすると既存の束縛が数値になりません",
                    ))
                }
            }
        }

        self.previous = Some(ctx.replace_definition_params(self.target, self.params.clone())?);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let Some(params) = self.previous.take() else {
            return Ok(());
        };
        ctx.replace_definition_params(self.target, params)?;
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn redefines(&self) -> Vec<Redefined> {
        vec![Redefined {
            definition: self.target,
            keeps_parts: true,
        }]
    }
}

/// 宣言そのものの妥当性を見る。
///
/// # Errors
///
/// 名前が空・重複、範囲が逆、既定値が未宣言のパラメータを参照、
/// 既定値が宣言した型にならない、既定値どうしが循環する、既定値の式が深すぎる場合。
pub(crate) fn validate_params(params: &[ParamDecl]) -> Result<()> {
    let mut seen: Vec<&str> = Vec::with_capacity(params.len());
    for p in params {
        if p.name.trim().is_empty() {
            return Err(CadError::DegenerateGeometry("パラメータ名が空です"));
        }
        if seen.contains(&p.name.as_str()) {
            return Err(CadError::DegenerateGeometry("パラメータ名が重複しています"));
        }
        seen.push(&p.name);

        if let Some((lo, hi)) = p.range {
            if !lo.is_finite() || !hi.is_finite() || lo > hi {
                return Err(CadError::DegenerateGeometry("パラメータの範囲が不正です"));
            }
        }
    }

    // 既定値が未宣言の名前を参照していないこと。深すぎる式は、名前を集める前に弾く。
    for p in params {
        integrity::check_expr(&p.default)?;
        for used in p.default.referenced_vars() {
            if !seen.contains(&used) {
                return Err(CadError::NotEditable(
                    "既定値が宣言されていないパラメータを参照しています",
                ));
            }
        }
    }

    // 循環していないこと。**深さ上限ではなくここで弾く。**
    if component::param_cycle(params).is_some() {
        return Err(CadError::NotEditable(
            "パラメータの既定値どうしが、たがいを参照し合っています",
        ));
    }

    // 既定値が宣言した型と範囲に収まること。
    // 上書き無しで評価できるので、ここで確かめられる。
    let probe = Definition {
        name: String::new(),
        origin: Point2::ORIGIN,
        params: params.to_vec(),
        entities: Vec::new(),
        bindings: Vec::new(),
    };
    let env = probe.param_env(&BTreeMap::new());
    for p in params {
        match env.get(&p.name) {
            Some(v) if p.accepts(v) => {}
            _ => {
                return Err(CadError::NotEditable(
                    "既定値が宣言した型または範囲に合いません",
                ))
            }
        }
    }

    Ok(())
}

/// 座標への束縛を 1 つ設定する（同じ座標への束縛があれば置き換える）。
#[derive(Debug)]
pub struct SetBinding {
    name: &'static str,
    target: DefinitionId,
    binding: Binding,
    /// Undo 用に控えた差し替え前の基点・中身・束縛。
    previous: Option<(Point2, Vec<Entity>, Vec<Binding>)>,
}

impl SetBinding {
    /// 対象と束縛を指定して作る。
    #[must_use]
    pub fn new(name: &'static str, target: DefinitionId, binding: Binding) -> Self {
        Self {
            name,
            target,
            binding,
            previous: None,
        }
    }
}

impl Command for SetBinding {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let def = ctx
            .definitions()
            .get(self.target)
            .ok_or(CadError::DefinitionNotFound)?;

        // 指す先があり、スロットが図形の種類に合うこと。式を辿る前に、深さも見る。
        integrity::check_binding(&self.binding, &def.entities)?;

        // 宣言されたパラメータだけを参照していること。
        let declared: Vec<&str> = def.params.iter().map(|p| p.name.as_str()).collect();
        for used in self.binding.expr.referenced_vars() {
            if !declared.contains(&used) {
                return Err(CadError::NotEditable(
                    "束縛が宣言されていないパラメータを参照しています",
                ));
            }
        }

        // 既定のパラメータで数値になること。
        // **座標に入るのは数値だけ**なので、ここで型を確かめる。
        let env = def.param_env(&BTreeMap::new());
        match crate::expr::eval(&self.binding.expr, &env) {
            Ok(crate::expr::Value::Number(_)) => {}
            Ok(_) => return Err(CadError::NotEditable("束縛の式は数値でなければなりません")),
            Err(_) => return Err(CadError::NotEditable("束縛の式を評価できません")),
        }

        // 同じ座標への束縛は置き換える。
        let mut bindings = def.bindings.clone();
        bindings.retain(|b| !(b.entity == self.binding.entity && b.slot == self.binding.slot));
        bindings.push(self.binding.clone());

        let (origin, entities) = (def.origin, def.entities.clone());
        let previous = ctx.replace_definition_contents(self.target, origin, entities, bindings)?;
        self.previous = Some(previous);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let Some(previous) = self.previous.take() else {
            return Ok(());
        };
        ctx.restore_definition_contents(self.target, previous)
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn redefines(&self) -> Vec<Redefined> {
        vec![Redefined {
            definition: self.target,
            keeps_parts: true,
        }]
    }
}

/// インスタンスのパラメータ上書きを設定する。
///
/// 値を `None` にすると上書きを消す（**既定値へのリセット**）。
#[derive(Debug)]
pub struct SetInstanceOverride {
    name: &'static str,
    target: EntityId,
    param: String,
    value: Option<crate::expr::Value>,
    /// Undo 用に控えた上書き一式。
    previous: Option<BTreeMap<String, crate::expr::Value>>,
}

impl SetInstanceOverride {
    /// 上書きを設定する。
    #[must_use]
    pub fn set(
        name: &'static str,
        target: EntityId,
        param: impl Into<String>,
        value: crate::expr::Value,
    ) -> Self {
        Self {
            name,
            target,
            param: param.into(),
            value: Some(value),
            previous: None,
        }
    }

    /// 上書きを消して既定値へ戻す。
    #[must_use]
    pub fn reset(name: &'static str, target: EntityId, param: impl Into<String>) -> Self {
        Self {
            name,
            target,
            param: param.into(),
            value: None,
            previous: None,
        }
    }
}

impl Command for SetInstanceOverride {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let entity = ctx
            .entities()
            .get(self.target)
            .ok_or(CadError::EntityNotFound)?;
        let Geometry::Instance(inst) = &entity.geom else {
            return Err(CadError::NotEditable("コンポーネントの配置ではありません"));
        };

        let def = ctx
            .definitions()
            .get(inst.definition)
            .ok_or(CadError::DefinitionNotFound)?;
        let decl = def
            .param(&self.param)
            .ok_or(CadError::NotEditable("そのパラメータはありません"))?;

        // 型と範囲を確かめる。**通すと解決で黙って捨てられる。**
        if let Some(v) = &self.value {
            if !decl.accepts(v) {
                return Err(CadError::NotEditable(
                    "値がパラメータの型または範囲に合いません",
                ));
            }
        }

        let mut overrides = inst.overrides.clone();
        self.previous = Some(overrides.clone());
        match &self.value {
            Some(v) => {
                overrides.insert(self.param.clone(), v.clone());
            }
            None => {
                overrides.remove(&self.param);
            }
        }

        let new_inst = Instance {
            definition: inst.definition,
            placement: inst.placement,
            overrides,
        };
        ctx.entity_mut(self.target)?.geom = Geometry::Instance(new_inst);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let Some(overrides) = self.previous.take() else {
            return Ok(());
        };
        let entity = ctx
            .entities()
            .get(self.target)
            .ok_or(CadError::EntityNotFound)?;
        let Geometry::Instance(inst) = &entity.geom else {
            return Err(CadError::NotEditable("コンポーネントの配置ではありません"));
        };
        let new_inst = Instance {
            definition: inst.definition,
            placement: inst.placement,
            overrides,
        };
        ctx.entity_mut(self.target)?.geom = Geometry::Instance(new_inst);
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn reshapes(&self) -> Vec<EntityId> {
        vec![self.target]
    }
}

// ---------------------------------------------------------------------------
// インプレース編集
// ---------------------------------------------------------------------------

/// 定義の編集を始める。
///
/// インスタンスを図面から外し、**定義の中身を実エンティティとして図面へ置く**。
/// こうすると LINE / TRIM / MOVE といった既存のツールがそのまま使える。
/// 専用の編集モードを作るより、経路が 1 本で済む。
///
/// 置く位置は元のインスタンスの配置なので、**画面上の見た目は変わらない**。
/// 「編集に入った瞬間に図形が飛ぶ」ことがない。
#[derive(Debug)]
pub struct EnterDefinitionEdit {
    name: &'static str,
    /// 編集の入口になったインスタンス。
    instance: EntityId,
    /// Undo 用に控えた元のインスタンス。
    removed: Option<Entity>,
    /// 図面へ置いた要素。**定義の中身と同じ順**。Undo で消し、Redo では同じ ID で作り直す。
    created: Created<Entity>,
}

impl EnterDefinitionEdit {
    /// 編集の入口になるインスタンスを指定して作る。
    #[must_use]
    pub fn new(name: &'static str, instance: EntityId) -> Self {
        Self {
            name,
            instance,
            removed: None,
            created: Created::new(),
        }
    }

    /// 図面へ置いた要素の ID。**定義の中身と同じ順**なので、
    /// 呼び出し側は添字で元の要素と対応づけられる（束縛の付け替えに使う）。
    #[must_use]
    pub fn created(&self) -> &[EntityId] {
        self.created.ids()
    }
}

impl Command for EnterDefinitionEdit {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        let entity = ctx
            .entities()
            .get(self.instance)
            .cloned()
            .ok_or(CadError::EntityNotFound)?;
        let Geometry::Instance(inst) = &entity.geom else {
            return Err(CadError::NotEditable("コンポーネントの配置ではありません"));
        };
        let def = ctx
            .definitions()
            .get(inst.definition)
            .ok_or(CadError::DefinitionNotFound)?;

        // **束縛を評価した形ではなく、定義そのままの形を置く。**
        // 評価後の形を置いて書き戻すと、束縛が「いまの値」で固定されてしまう。
        let placed: Vec<Entity> = def
            .entities
            .iter()
            .map(|e| {
                let mut moved = e.clone();
                moved.geom = component::place(&e.geom, def.origin, inst.placement);
                moved
            })
            .collect();

        // 先に置く。置けなければ、まだ何も変えていないうちに失敗する。
        self.created.add_all(ctx, placed)?;
        self.removed = Some(ctx.remove_entity(self.instance)?);
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.created.remove_all(ctx)?;
        if let Some(entity) = self.removed.take() {
            ctx.restore_entity(self.instance, entity)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// 定義の編集を終える。
///
/// 図面に置かれていた要素を**定義座標へ戻して**定義の中身にし、図面からは外して、
/// 編集の入口だったインスタンスを戻す。
///
/// # 入口のインスタンス
///
/// 編集の間は図面に無い（[`EnterDefinitionEdit`] が外す）。編集は定義を変えるものなので、
/// インスタンスは**元の ID で、パラメータの上書き・レイヤ・色・グループもそのまま**戻す。
/// 宣言から消えたパラメータの上書きも外さない（ほかのインスタンスと同じ。解決では使われず、
/// 宣言を戻せばまた効く）。
///
/// 図面に無い間は、そのレイヤを消すのも、グループを解くのも止まらない。無くなっていたら、
/// レイヤは現在レイヤ、グループは所属なしにして戻す。
///
/// # 束縛の付け替え
///
/// 束縛は「中身への添字」で座標を指すので、編集で順序が変わると指す先がずれる。
/// `origins` に「図面の要素 → 元の定義での添字」を渡すことで、
/// **編集を通しても束縛が保たれる**。
///
/// - 消された要素の束縛は捨てる（指す先が無いので残せない）
/// - 新しく描いた要素には束縛が無い
///
/// # 断る場合
///
/// 編集中も図面はふつうに触れるので、**編集中のコンポーネント自身の複写**を中身に持ち込める
/// （外にある配置を COPY した、など）。そのまま書き戻すと自分を含む定義になるので、
/// [`CadError::DefinitionCycle`] で断る。断ったときは何も変えていないので、編集を続けて取り除ける。
#[derive(Debug)]
pub struct ExitDefinitionEdit {
    name: &'static str,
    /// 編集の入口だったインスタンスの ID と、入る前の中身。
    entrance: (EntityId, Entity),
    /// 定義の中身にする要素。**図面での並び順**。
    members: Vec<EntityId>,
    /// `members` と同じ長さ。元の定義での添字（新しい要素は `None`）。
    origins: Vec<Option<usize>>,
    /// Undo 用に控えた、取り除いた要素。
    removed: Vec<(EntityId, Entity)>,
    /// Undo 用に控えた、定義の差し替え前の中身。
    previous: Option<(Point2, Vec<Entity>, Vec<Binding>)>,
    /// 初めて終えたときの現在レイヤ（[`Self::returning`]）。
    current_layer: Option<LayerId>,
    /// 編集に入る前の寸法（[`Self::with_dimensions`]）。
    dimensions: Vec<(EntityId, Dimension)>,
}

impl ExitDefinitionEdit {
    /// 編集の結果を書き戻すコマンドを作る。
    ///
    /// `entrance` は編集に入ったインスタンスの ID と、入る前の中身。`members` は図面に置かれている
    /// 要素、`origins` はそれぞれの「元の定義での添字」（新しく描いたものは `None`）。
    /// `members` と `origins` の長さは同じであること。
    #[must_use]
    pub fn new(
        name: &'static str,
        entrance: (EntityId, Entity),
        members: Vec<EntityId>,
        origins: Vec<Option<usize>>,
    ) -> Self {
        Self {
            name,
            entrance,
            members,
            origins,
            removed: Vec::new(),
            previous: None,
            current_layer: None,
            dimensions: Vec::new(),
        }
    }

    /// 編集に入る前の寸法を渡す。値を上書きした配置を入口にしたときに要る。
    ///
    /// 編集中に図面にあるのは既定の形なので、上書きした形を測っている寸法は、編集中には付いていけない。
    /// 終えたときに、前の形と比べて合わせる。
    #[must_use]
    pub fn with_dimensions(mut self, dimensions: Vec<(EntityId, Dimension)>) -> Self {
        self.dimensions = dimensions;
        self
    }

    /// 編集していた定義と、入口のインスタンスの配置。
    fn edited(&self) -> Result<(DefinitionId, Placement)> {
        match &self.entrance.1.geom {
            Geometry::Instance(i) => Ok((i.definition, i.placement)),
            _ => Err(CadError::NotEditable("コンポーネントの配置ではありません")),
        }
    }

    /// 図面に戻すインスタンス。編集の間に無くなったレイヤ・グループだけを付け替える。
    ///
    /// 付け替える先は、初めて終えたときの現在レイヤ。取り消した後に現在レイヤを切り替えていても、
    /// やり直しでは同じ図面に戻る。
    fn returning(&mut self, ctx: &EditCtx<'_>) -> Entity {
        let current = *self.current_layer.get_or_insert(ctx.layers().current());
        let mut instance = self.entrance.1.clone();
        if ctx.layers().get(instance.layer).is_none() {
            instance.layer = current;
        }
        instance.group = instance.group.filter(|g| ctx.groups().get(*g).is_some());
        instance
    }

    /// 定義の中身を差し替え、図面に置かれていた要素を外す。
    ///
    /// 途中で失敗すると、そこまでの分が残る（呼び出し側が巻き戻す）。
    fn write_back(
        &mut self,
        ctx: &mut EditCtx<'_>,
        definition: DefinitionId,
        origin: Point2,
        contents: Vec<Entity>,
        bindings: Vec<Binding>,
    ) -> Result<()> {
        // 自分を含むことになるなどで断られるのはここ。
        let before = ctx.replace_definition_contents(definition, origin, contents, bindings)?;
        self.previous = Some(before);
        for id in &self.members {
            let removed = ctx.remove_entity(*id)?;
            self.removed.push((*id, removed));
        }
        Ok(())
    }
}

impl Command for ExitDefinitionEdit {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.removed.clear();

        if self.members.len() != self.origins.len() {
            return Err(CadError::NotEditable(
                "内部エラー: 編集中の要素と対応表の数が合いません",
            ));
        }
        let (definition, placement) = self.edited()?;
        let instance = self.returning(ctx);
        integrity::check_entity(&instance, ctx)?;

        let def = ctx
            .definitions()
            .get(definition)
            .ok_or(CadError::DefinitionNotFound)?;
        let def_origin = def.origin;
        let old_bindings = def.bindings.clone();

        // ---- 定義座標へ戻す ----
        let mut contents = Vec::with_capacity(self.members.len());
        for id in &self.members {
            let entity = ctx
                .entities()
                .get(*id)
                .cloned()
                .ok_or(CadError::EntityNotFound)?;
            let mut back = entity;
            back.geom = component::unplace(&back.geom, def_origin, placement);
            contents.push(back);
        }

        // ---- 束縛を付け替える ----
        //
        // 元の添字 → 新しい添字の対応を作る。編集で消えた要素は入らない。
        let mut remap: BTreeMap<usize, usize> = BTreeMap::new();
        for (new_index, origin) in self.origins.iter().enumerate() {
            if let Some(old) = origin {
                remap.insert(*old, new_index);
            }
        }
        let bindings: Vec<Binding> = old_bindings
            .iter()
            .filter_map(|b| {
                let new_index = remap.get(&b.entity)?;
                let moved = Binding::new(*new_index, b.slot, b.expr.clone());
                // 編集で図形の種類が変わっていたら、その束縛は捨てる。
                moved.fits(&contents).then_some(moved)
            })
            .collect();

        // ---- 書き戻す ----
        // 編集に入っていなければ、入口のインスタンスはまだ図面にあり、ここで断られる。
        ctx.restore_entity(self.entrance.0, instance)?;
        if let Err(e) = self.write_back(ctx, definition, def_origin, contents, bindings) {
            let _ = self.undo(ctx);
            return Err(e);
        }
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        ctx.remove_entity(self.entrance.0)?;
        for (id, entity) in self.removed.drain(..).rev() {
            ctx.restore_entity(id, entity)?;
        }
        if let Some(before) = self.previous.take() {
            ctx.restore_definition_contents(self.edited()?.0, before)?;
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }

    /// 入口の配置は、まだ図面に無いので数えない。測っている寸法は、編集中に中身の図形へ付いていっている。
    fn redefines(&self) -> Vec<Redefined> {
        let same = |(i, origin): (usize, &Option<usize>)| *origin == Some(i);
        let keeps_parts = self.origins.iter().enumerate().all(same);
        let change = |(definition, _)| Redefined {
            definition,
            keeps_parts,
        };
        self.edited().map(change).into_iter().collect()
    }

    /// 値を上書きしていない配置なら、置いてある中身の形と比べる。式の付いた所を動かしていると、式の値へ戻る。
    fn returns(&self) -> Option<Returned<'_>> {
        let (id, entity) = &self.entrance;
        let Geometry::Instance(inst) = &entity.geom else {
            return None;
        };
        let since = if inst.overrides.is_empty() {
            Since::Members(&self.members)
        } else {
            Since::Removed(&self.dimensions)
        };
        Some(Returned {
            id: *id,
            before: &entity.geom,
            since,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::DefinitionTable;
    use crate::document::Document;
    use crate::entity::EntityStore;
    use crate::geom::tolerance::eq_len;
    use crate::geom::{Circle, Line};
    use crate::group::{Group, GroupId, GroupTable};
    use crate::layer::{AciColor, ColorSpec, Layer, LayerId, LayerTable};

    fn new_parts() -> (EntityStore, LayerTable, GroupTable, DefinitionTable) {
        (
            EntityStore::new(),
            LayerTable::new(),
            GroupTable::new(),
            DefinitionTable::new(),
        )
    }

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn line_entity(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(p(x, 0.0), p(x + 1.0, 0.0))),
            LayerId::ZERO,
        )
    }

    fn circle_entity() -> Entity {
        Entity::new(
            Geometry::Circle(Circle::new(p(0.0, 0.0), 1.0)),
            LayerId::ZERO,
        )
    }

    // ---- DefineComponent --------------------------------------------------

    #[test]
    fn define_execute_creates_a_definition_and_leaves_entities_alone() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let existing = e.insert(line_entity(0.0));

        let mut cmd =
            DefineComponent::new("COMPONENT", "部品", p(1.0, 2.0), vec![line_entity(5.0)]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("定義を作れるはず");
        }

        let id = cmd.created().expect("ID が返るはず");
        let def = d.get(id).expect("引けるはず");
        assert_eq!(def.name, "部品");
        assert!(eq_len(def.origin.x, 1.0), "基点が保たれる");
        assert_eq!(def.entities.len(), 1);
        assert_eq!(e.len(), 1, "図面のエンティティには触らない");
        assert!(e.contains(existing));
    }

    #[test]
    fn define_undo_removes_the_definition() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut cmd =
            DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![line_entity(0.0)]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("作れる");
            cmd.undo(&mut ctx).expect("戻せる");
        }
        assert_eq!(d.len(), 0);
        assert!(d.by_name("部品").is_none());
        assert!(cmd.created().is_none(), "Undo 後は created が None");
    }

    /// **Redo で同じ `DefinitionId` を使い回すこと。**
    ///
    /// ID が変わると、Undo スタックに残る `InsertInstance` の参照が壊れる
    /// （ADR-0004 / ADR-0022 と同じ理由）。
    #[test]
    fn define_redo_reuses_the_same_definition_id() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut cmd =
            DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![line_entity(0.0)]);

        let first = {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("作れる");
            cmd.created().expect("ID")
        };
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻せる");
            cmd.execute(&mut ctx).expect("やり直せる");
        }
        assert_eq!(cmd.created(), Some(first), "Redo で同じ ID になること");
    }

    #[test]
    fn define_rejects_a_duplicate_name() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut first = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, Vec::new());
        let mut second = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, Vec::new());

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        first.execute(&mut ctx).expect("1 つ目は作れる");
        assert!(second.execute(&mut ctx).is_err(), "同名は拒否される");
    }

    #[test]
    fn define_rejects_an_empty_name() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut cmd = DefineComponent::new("COMPONENT", "   ", Point2::ORIGIN, Vec::new());
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(cmd.execute(&mut ctx).is_err());
        assert_eq!(d.len(), 0, "図面は変わらない");
    }

    #[test]
    fn define_large_coordinates() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let far = p(1.0e12, -1.0e12);
        let mut cmd = DefineComponent::new("COMPONENT", "遠方", far, vec![line_entity(1.0e12)]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("作れる");
        }
        let def = d.get(cmd.created().expect("ID")).expect("引ける");
        assert!(eq_len(def.origin.x, 1.0e12));
    }

    // ---- InsertInstance ---------------------------------------------------

    /// 定義を作って配置する下準備。
    fn define_and_insert(
        e: &mut EntityStore,
        l: &mut LayerTable,
        g: &mut GroupTable,
        d: &mut DefinitionTable,
    ) -> (DefinitionId, EntityId) {
        let mut def =
            DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![circle_entity()]);
        let mut ins;
        let def_id;
        {
            let mut ctx = EditCtx::new(e, l, g, d);
            def.execute(&mut ctx).expect("定義を作れる");
            def_id = def.created().expect("ID");
            ins = InsertInstance::new("INSERT", def_id, Placement::at(p(10.0, 0.0)), LayerId::ZERO);
            ins.execute(&mut ctx).expect("配置できる");
        }
        (def_id, ins.created().expect("ID"))
    }

    #[test]
    fn insert_execute_adds_an_instance_entity() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, id) = define_and_insert(&mut e, &mut l, &mut g, &mut d);

        let entity = e.get(id).expect("あるはず");
        let Geometry::Instance(i) = &entity.geom else {
            panic!("インスタンスのはず: {:?}", entity.geom);
        };
        assert_eq!(i.definition, def_id);
        assert!(eq_len(i.placement.origin.x, 10.0));
        assert!(i.overrides.is_empty(), "上書きは無い");
    }

    #[test]
    fn insert_undo_removes_the_instance() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut def =
            DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![circle_entity()]);
        let mut ctx_scope = |e: &mut EntityStore,
                             l: &mut LayerTable,
                             g: &mut GroupTable,
                             d: &mut DefinitionTable| {
            let mut ctx = EditCtx::new(e, l, g, d);
            def.execute(&mut ctx).expect("定義");
            let def_id = def.created().expect("ID");
            let mut ins =
                InsertInstance::new("INSERT", def_id, Placement::at(p(1.0, 1.0)), LayerId::ZERO);
            ins.execute(&mut ctx).expect("配置");
            assert_eq!(ctx.entities().len(), 1);
            ins.undo(&mut ctx).expect("戻せる");
        };
        ctx_scope(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(e.len(), 0, "インスタンスが消える");
        assert_eq!(d.len(), 1, "定義は残る");
    }

    #[test]
    fn insert_missing_definition_fails_and_leaves_document_unchanged() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        // 別の表で作った ID を使う（この表には存在しない）。
        let mut other = DefinitionTable::new();
        let dangling = other.insert(Definition::new("よそ", Point2::ORIGIN, Vec::new()));

        let mut cmd = InsertInstance::new(
            "INSERT",
            dangling,
            Placement::at(Point2::ORIGIN),
            LayerId::ZERO,
        );
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::DefinitionNotFound));
        assert_eq!(ctx.entities().len(), 0, "図面は変わらない");
    }

    #[test]
    fn insert_redo_after_undo_works() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, _) = define_and_insert(&mut e, &mut l, &mut g, &mut d);
        let def_id = d.by_name("部品").expect("あるはず");

        let mut cmd =
            InsertInstance::new("INSERT", def_id, Placement::at(p(5.0, 5.0)), LayerId::ZERO);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("配置");
            cmd.undo(&mut ctx).expect("戻す");
            cmd.execute(&mut ctx).expect("やり直す");
        }
        assert_eq!(e.len(), 2, "元の 1 つ + やり直した 1 つ");
    }

    // ---- SetDefinitionContents --------------------------------------------

    /// まとめて差し替えるとき、1 つでも入れられなければ、どれも変えない。輪は、どこで閉じても見つける。
    #[test]
    fn contents_of_many_definitions_are_replaced_all_or_nothing() {
        let mut d = Document::new();
        let [a, b] = ["甲", "乙"].map(|name| {
            let define = DefineComponent::new("TEST", name, Point2::ORIGIN, Vec::new());
            d.apply(Box::new(define)).unwrap();
            d.definitions().by_name(name).unwrap()
        });
        let holds = |target, inner| DefinitionContents {
            target,
            origin: Point2::ORIGIN,
            entities: vec![Entity::new(
                Geometry::Instance(Instance::new(inner, Placement::at(Point2::ORIGIN))),
                LayerId::ZERO,
            )],
            bindings: Vec::new(),
        };
        let sizes = |d: &Document| [a, b].map(|id| d.definitions().get(id).unwrap().entities.len());

        let looped = SetDefinitionContents::all("TEST", vec![holds(a, b), holds(b, a)]);
        let refused = d.apply(Box::new(looped));
        assert!(matches!(refused, Err(CadError::DefinitionCycle { .. })));
        assert_eq!(sizes(&d), [0, 0]);

        // まだ中身の無い定義を先に参照していても、輪でなければ入る。
        let empty = DefinitionContents {
            entities: Vec::new(),
            ..holds(b, a)
        };
        let fine = SetDefinitionContents::all("TEST", vec![holds(a, b), empty]);
        d.apply(Box::new(fine)).unwrap();
        assert_eq!(sizes(&d), [1, 0]);
        d.undo().unwrap();
        assert_eq!(sizes(&d), [0, 0]);
        d.redo().unwrap();
        assert_eq!(sizes(&d), [1, 0]);
    }

    #[test]
    fn set_contents_replaces_and_undo_restores() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut def =
            DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, vec![circle_entity()]);
        let def_id;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            def.execute(&mut ctx).expect("定義");
            def_id = def.created().expect("ID");
        }

        let mut cmd = SetDefinitionContents::new(
            "EDITCOMP",
            def_id,
            p(1.0, 1.0),
            vec![line_entity(0.0), line_entity(2.0)],
        );
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("差し替えられる");
        }
        assert_eq!(d.get(def_id).expect("引ける").entities.len(), 2);
        assert!(eq_len(d.get(def_id).expect("引ける").origin.x, 1.0));

        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻せる");
        }
        let def = d.get(def_id).expect("引ける");
        assert_eq!(def.entities.len(), 1, "元の中身に戻る");
        assert!(eq_len(def.origin.x, 0.0), "元の基点に戻る");
    }

    fn cycle(outer: &str, inner: &str) -> CadError {
        CadError::DefinitionCycle {
            outer: outer.to_owned(),
            inner: inner.to_owned(),
        }
    }

    /// **循環を拒否すること。** 深さ上限は最後の砦であって、これの代わりにはならない。
    #[test]
    fn set_contents_rejects_a_self_reference() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut def = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, Vec::new());
        let def_id;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            def.execute(&mut ctx).expect("定義");
            def_id = def.created().expect("ID");
        }

        // 自分自身を含めようとする。
        let itself = Entity::new(
            Geometry::Instance(Instance::new(def_id, Placement::at(Point2::ORIGIN))),
            LayerId::ZERO,
        );
        let mut cmd = SetDefinitionContents::new("EDITCOMP", def_id, Point2::ORIGIN, vec![itself]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            assert_eq!(cmd.execute(&mut ctx), Err(cycle("部品", "部品")));
        }
        assert_eq!(
            d.get(def_id).expect("引ける").entities.len(),
            0,
            "拒否されたら中身は変わらない"
        );
    }

    #[test]
    fn set_contents_rejects_an_indirect_cycle() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let mut da = DefineComponent::new("COMPONENT", "A", Point2::ORIGIN, Vec::new());
            da.execute(&mut ctx).expect("A");
            a = da.created().expect("ID");
            let mut db = DefineComponent::new("COMPONENT", "B", Point2::ORIGIN, Vec::new());
            db.execute(&mut ctx).expect("B");
            b = db.created().expect("ID");
        }

        let inst_of = |id: DefinitionId| {
            Entity::new(
                Geometry::Instance(Instance::new(id, Placement::at(Point2::ORIGIN))),
                LayerId::ZERO,
            )
        };

        // A の中に B を入れるのは安全。
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetDefinitionContents::new("EDITCOMP", a, Point2::ORIGIN, vec![inst_of(b)])
                .execute(&mut ctx)
                .expect("A ← B は循環しない");
        }
        // B の中に A を入れると A → B → A で循環する。
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let mut cmd =
                SetDefinitionContents::new("EDITCOMP", b, Point2::ORIGIN, vec![inst_of(a)]);
            assert_eq!(cmd.execute(&mut ctx), Err(cycle("B", "A")));
        }
    }

    #[test]
    fn set_contents_missing_definition_fails() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut other = DefinitionTable::new();
        let dangling = other.insert(Definition::new("よそ", Point2::ORIGIN, Vec::new()));

        let mut cmd = SetDefinitionContents::new("EDITCOMP", dangling, Point2::ORIGIN, Vec::new());
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::DefinitionNotFound));
    }

    // ---- DeleteDefinition -------------------------------------------------

    #[test]
    fn delete_removes_an_unused_definition_and_undo_restores_it() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut def = DefineComponent::new("COMPONENT", "部品", p(1.0, 2.0), vec![circle_entity()]);
        let def_id;
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            def.execute(&mut ctx).expect("定義");
            def_id = def.created().expect("ID");
        }

        let mut cmd = DeleteDefinition::new("PURGE", def_id);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("消せる");
        }
        assert_eq!(d.len(), 0);

        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻せる");
        }
        let restored = d.get(def_id).expect("同じ ID で戻る");
        assert_eq!(restored.name, "部品");
        assert!(eq_len(restored.origin.x, 1.0), "基点も戻る");
        assert_eq!(restored.entities.len(), 1);
    }

    /// **使用中の定義は削除できないこと。**
    ///
    /// 参照だけ残った状態を作ると、解決が空を返して図形が黙って消える。
    #[test]
    fn delete_refuses_a_definition_used_in_the_drawing() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, _) = define_and_insert(&mut e, &mut l, &mut g, &mut d);

        let mut cmd = DeleteDefinition::new("PURGE", def_id);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(
            matches!(cmd.execute(&mut ctx), Err(CadError::NotEditable(_))),
            "図面で使われている定義は消せない"
        );
        assert_eq!(ctx.definitions().len(), 1, "定義は残る");
    }

    #[test]
    fn delete_refuses_a_definition_used_inside_another_definition() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (a, b);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            let mut da =
                DefineComponent::new("COMPONENT", "内", Point2::ORIGIN, vec![circle_entity()]);
            da.execute(&mut ctx).expect("内");
            a = da.created().expect("ID");
            let inner = Entity::new(
                Geometry::Instance(Instance::new(a, Placement::at(Point2::ORIGIN))),
                LayerId::ZERO,
            );
            let mut db = DefineComponent::new("COMPONENT", "外", Point2::ORIGIN, vec![inner]);
            db.execute(&mut ctx).expect("外");
            b = db.created().expect("ID");
        }
        let _ = b;

        let mut cmd = DeleteDefinition::new("PURGE", a);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert!(
            matches!(cmd.execute(&mut ctx), Err(CadError::NotEditable(_))),
            "他の定義から使われている定義は消せない"
        );
    }

    #[test]
    fn delete_missing_definition_fails_and_leaves_document_unchanged() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut other = DefinitionTable::new();
        let dangling = other.insert(Definition::new("よそ", Point2::ORIGIN, Vec::new()));

        let mut cmd = DeleteDefinition::new("PURGE", dangling);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(cmd.execute(&mut ctx), Err(CadError::DefinitionNotFound));
        assert_eq!(ctx.definitions().len(), 0);
    }

    // ---- パラメータと束縛のコマンド ---------------------------------------
    //
    // **検証がこの層に集まっていること**を固定する。
    // 通ったものだけが Document に入るので、解決は妥当性を気にしなくてよい。

    use crate::component::Slot;
    use crate::expr::{parse, ParamType, Value};

    /// 線分 1 本を持つ定義を作り、その ID を返す。
    fn define_line(
        e: &mut EntityStore,
        l: &mut LayerTable,
        g: &mut GroupTable,
        d: &mut DefinitionTable,
    ) -> DefinitionId {
        let mut cmd =
            DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, vec![line_entity(0.0)]);
        let mut ctx = EditCtx::new(e, l, g, d);
        cmd.execute(&mut ctx).expect("定義を作れる");
        cmd.created().expect("ID")
    }

    fn set_params(
        e: &mut EntityStore,
        l: &mut LayerTable,
        g: &mut GroupTable,
        d: &mut DefinitionTable,
        id: DefinitionId,
        params: Vec<ParamDecl>,
    ) -> Result<()> {
        let mut ctx = EditCtx::new(e, l, g, d);
        SetDefinitionParams::new("PARAM", id, params).execute(&mut ctx)
    }

    // ---- SetDefinitionParams ----------------------------------------------

    #[test]
    fn set_params_stores_the_declarations() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 900.0).with_range(300.0, 3000.0)],
        )
        .expect("宣言できる");

        let def = d.get(id).expect("引ける");
        assert_eq!(def.params.len(), 1);
        assert_eq!(def.params[0].name, "幅");
        assert_eq!(def.params[0].range, Some((300.0, 3000.0)));
    }

    #[test]
    fn set_params_undo_restores_the_previous_declarations() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 1.0)],
        )
        .expect("1 回目");

        let mut cmd = SetDefinitionParams::new("PARAM", id, vec![ParamDecl::number("高さ", 2.0)]);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("2 回目");
        }
        assert_eq!(d.get(id).expect("引ける").params[0].name, "高さ");

        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻せる");
        }
        assert_eq!(d.get(id).expect("引ける").params[0].name, "幅");
    }

    #[test]
    fn duplicate_parameter_names_are_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let r = set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 1.0), ParamDecl::number("幅", 2.0)],
        );
        assert!(r.is_err(), "同名のパラメータは拒否");
        assert!(
            d.get(id).expect("引ける").params.is_empty(),
            "図面は変わらない"
        );
    }

    #[test]
    fn an_empty_parameter_name_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        assert!(set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("  ", 1.0)]
        )
        .is_err());
    }

    #[test]
    fn a_reversed_range_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        assert!(set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 1.0).with_range(100.0, 10.0)]
        )
        .is_err());
    }

    /// **既定値が範囲の外なら拒否すること。**
    #[test]
    fn a_default_outside_its_range_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        assert!(set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5000.0).with_range(300.0, 3000.0)]
        )
        .is_err());
    }

    /// **既定値の型が宣言と合わなければ拒否すること。**
    #[test]
    fn a_default_of_the_wrong_type_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let bad = ParamDecl {
            name: "幅".to_owned(),
            ty: ParamType::Number,
            default: parse("真").expect("解析"),
            range: None,
        };
        assert!(set_params(&mut e, &mut l, &mut g, &mut d, id, vec![bad]).is_err());
    }

    #[test]
    fn a_default_referencing_an_undeclared_parameter_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let bad = ParamDecl {
            name: "幅".to_owned(),
            ty: ParamType::Number,
            default: parse("ない名前 * 2").expect("解析"),
            range: None,
        };
        assert!(set_params(&mut e, &mut l, &mut g, &mut d, id, vec![bad]).is_err());
    }

    /// **パラメータ間の循環を拒否すること。**
    #[test]
    fn cyclic_parameter_defaults_are_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let a = ParamDecl {
            name: "a".to_owned(),
            ty: ParamType::Number,
            default: parse("b + 1").expect("解析"),
            range: None,
        };
        let b = ParamDecl {
            name: "b".to_owned(),
            ty: ParamType::Number,
            default: parse("a + 1").expect("解析"),
            range: None,
        };
        let r = set_params(&mut e, &mut l, &mut g, &mut d, id, vec![a, b]);
        assert!(matches!(r, Err(CadError::NotEditable(_))), "{r:?}");
    }

    /// 自分自身を参照するのも循環。
    #[test]
    fn a_self_referencing_default_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let a = ParamDecl {
            name: "a".to_owned(),
            ty: ParamType::Number,
            default: parse("a + 1").expect("解析"),
            range: None,
        };
        let r = set_params(&mut e, &mut l, &mut g, &mut d, id, vec![a]);
        assert!(matches!(r, Err(CadError::NotEditable(_))), "{r:?}");
    }

    /// 循環していない連鎖は通ること。
    #[test]
    fn a_chain_of_defaults_is_allowed() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        let params = vec![
            ParamDecl::number("a", 3.0),
            ParamDecl {
                name: "b".to_owned(),
                ty: ParamType::Number,
                default: parse("a * 2").expect("解析"),
                range: None,
            },
            ParamDecl {
                name: "c".to_owned(),
                ty: ParamType::Number,
                default: parse("b + 1").expect("解析"),
                range: None,
            },
        ];
        set_params(&mut e, &mut l, &mut g, &mut d, id, params).expect("連鎖は通る");
        let env = d.get(id).expect("引ける").param_env(&BTreeMap::new());
        assert_eq!(env.get("c"), Some(&Value::Number(7.0)), "3*2+1");
    }

    /// **束縛が参照しているパラメータは消せないこと。**
    ///
    /// 消せると、その束縛が黙って効かなくなる。
    #[test]
    fn a_parameter_used_by_a_binding_cannot_be_removed() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetBinding::new(
                "BIND",
                id,
                Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
            )
            .execute(&mut ctx)
            .expect("束縛できる");
        }

        // 「幅」を消そうとする。
        let r = set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("高さ", 1.0)],
        );
        assert!(r.is_err(), "束縛が参照しているので消せない");
        assert_eq!(
            d.get(id).expect("引ける").params[0].name,
            "幅",
            "変わらない"
        );
    }

    // ---- SetBinding -------------------------------------------------------

    #[test]
    fn set_binding_stores_and_replaces() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");

        for expr in ["幅", "幅 * 2"] {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetBinding::new(
                "BIND",
                id,
                Binding::new(0, Slot::LineBx, parse(expr).expect("解析")),
            )
            .execute(&mut ctx)
            .expect("束縛できる");
        }

        let def = d.get(id).expect("引ける");
        assert_eq!(def.bindings.len(), 1, "同じ座標への束縛は置き換わる");
        assert_eq!(def.bindings[0].expr, parse("幅 * 2").expect("解析"));
    }

    #[test]
    fn set_binding_undo_restores_the_previous_bindings() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");

        let mut cmd = SetBinding::new(
            "BIND",
            id,
            Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
        );
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("束縛");
        }
        assert_eq!(d.get(id).expect("引ける").bindings.len(), 1);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻す");
        }
        assert!(d.get(id).expect("引ける").bindings.is_empty());
    }

    #[test]
    fn a_binding_to_a_missing_entity_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetBinding::new(
            "BIND",
            id,
            Binding::new(9, Slot::LineBx, parse("幅").expect("解析")),
        )
        .execute(&mut ctx);
        assert!(r.is_err(), "添字が範囲外");
    }

    /// **図形の種類に合わないスロットを拒否すること。**
    #[test]
    fn a_binding_with_a_mismatched_slot_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        // 線分に半径は無い。
        let r = SetBinding::new(
            "BIND",
            id,
            Binding::new(0, Slot::CircleR, parse("幅").expect("解析")),
        )
        .execute(&mut ctx);
        assert!(r.is_err());
    }

    #[test]
    fn a_binding_referencing_an_undeclared_parameter_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetBinding::new(
            "BIND",
            id,
            Binding::new(0, Slot::LineBx, parse("ない名前").expect("解析")),
        )
        .execute(&mut ctx);
        assert!(r.is_err());
    }

    /// **座標に入るのは数値だけ。** 真偽を返す式は拒否すること。
    #[test]
    fn a_binding_that_is_not_a_number_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let id = define_line(&mut e, &mut l, &mut g, &mut d);
        set_params(
            &mut e,
            &mut l,
            &mut g,
            &mut d,
            id,
            vec![ParamDecl::number("幅", 5.0)],
        )
        .expect("宣言");

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetBinding::new(
            "BIND",
            id,
            Binding::new(0, Slot::LineBx, parse("幅 > 1").expect("解析")),
        )
        .execute(&mut ctx);
        assert!(r.is_err(), "真偽の式は座標に入れられない");
    }

    // ---- SetInstanceOverride ----------------------------------------------

    /// 定義とインスタンスを 1 つずつ作る。
    fn define_and_place(
        e: &mut EntityStore,
        l: &mut LayerTable,
        g: &mut GroupTable,
        d: &mut DefinitionTable,
    ) -> (DefinitionId, EntityId) {
        let id = define_line(e, l, g, d);
        {
            let mut ctx = EditCtx::new(e, l, g, d);
            SetDefinitionParams::new(
                "PARAM",
                id,
                vec![ParamDecl::number("幅", 900.0).with_range(300.0, 3000.0)],
            )
            .execute(&mut ctx)
            .expect("宣言");
            SetBinding::new(
                "BIND",
                id,
                Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
            )
            .execute(&mut ctx)
            .expect("束縛");
        }
        let mut ins =
            InsertInstance::new("INSERT", id, Placement::at(Point2::ORIGIN), LayerId::ZERO);
        {
            let mut ctx = EditCtx::new(e, l, g, d);
            ins.execute(&mut ctx).expect("配置");
        }
        (id, ins.created().expect("ID"))
    }

    fn overrides_of(e: &EntityStore, id: EntityId) -> BTreeMap<String, Value> {
        match &e.get(id).expect("あるはず").geom {
            Geometry::Instance(i) => i.overrides.clone(),
            other => panic!("インスタンスのはず: {other:?}"),
        }
    }

    #[test]
    fn set_override_stores_the_value() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetInstanceOverride::set("PARAM", inst, "幅", Value::Number(1800.0))
                .execute(&mut ctx)
                .expect("上書きできる");
        }

        assert_eq!(
            overrides_of(&e, inst).get("幅"),
            Some(&Value::Number(1800.0))
        );
    }

    /// **リセットで上書きが消えること。**
    #[test]
    fn reset_removes_the_override() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetInstanceOverride::set("PARAM", inst, "幅", Value::Number(1800.0))
                .execute(&mut ctx)
                .expect("上書き");
            SetInstanceOverride::reset("PARAM", inst, "幅")
                .execute(&mut ctx)
                .expect("リセット");
        }
        assert!(overrides_of(&e, inst).is_empty(), "既定値へ戻る");
    }

    #[test]
    fn set_override_undo_restores_the_previous_overrides() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        let mut cmd = SetInstanceOverride::set("PARAM", inst, "幅", Value::Number(1800.0));
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("上書き");
        }
        assert!(!overrides_of(&e, inst).is_empty());
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.undo(&mut ctx).expect("戻す");
        }
        assert!(overrides_of(&e, inst).is_empty());
    }

    /// **範囲外の値を拒否すること。** 通すと解決で黙って捨てられる。
    #[test]
    fn an_override_outside_the_range_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetInstanceOverride::set("PARAM", inst, "幅", Value::Number(99_999.0))
            .execute(&mut ctx);
        assert!(r.is_err(), "範囲外は拒否");
    }

    #[test]
    fn an_override_of_the_wrong_type_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetInstanceOverride::set("PARAM", inst, "幅", Value::Bool(true)).execute(&mut ctx);
        assert!(r.is_err());
    }

    #[test]
    fn an_override_of_an_unknown_parameter_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = SetInstanceOverride::set("PARAM", inst, "ない名前", Value::Number(1.0))
            .execute(&mut ctx);
        assert!(r.is_err());
    }

    #[test]
    fn overriding_a_plain_entity_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let plain = e.insert(line_entity(0.0));

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r =
            SetInstanceOverride::set("PARAM", plain, "幅", Value::Number(1.0)).execute(&mut ctx);
        assert!(r.is_err(), "インスタンスでなければ拒否");
    }

    /// **上書きが図形へ反映されること**（コマンド経由での通し確認）。
    #[test]
    fn an_override_changes_the_resolved_geometry() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = define_and_place(&mut e, &mut l, &mut g, &mut d);

        let width = |e: &EntityStore, d: &DefinitionTable| -> f64 {
            let Geometry::Instance(i) = &e.get(inst).expect("あるはず").geom else {
                panic!()
            };
            match &component::resolve(i, d)[0] {
                Geometry::Line(l) => l.b.x,
                other => panic!("線分のはず: {other:?}"),
            }
        };

        assert!(crate::geom::tolerance::eq_len(width(&e, &d), 900.0), "既定");
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            SetInstanceOverride::set("PARAM", inst, "幅", Value::Number(1800.0))
                .execute(&mut ctx)
                .expect("上書き");
        }
        assert!(
            crate::geom::tolerance::eq_len(width(&e, &d), 1800.0),
            "反映される"
        );
    }

    // ---- インプレース編集 -------------------------------------------------

    /// 線分 2 本の定義に「幅」を宣言し、1 本目の終点 X に束縛して配置する。
    fn setup_editable(
        e: &mut EntityStore,
        l: &mut LayerTable,
        g: &mut GroupTable,
        d: &mut DefinitionTable,
    ) -> (DefinitionId, EntityId) {
        let contents = vec![line_entity(0.0), line_entity(5.0)];
        let mut def = DefineComponent::new("COMPONENT", "窓", Point2::ORIGIN, contents);
        let def_id;
        {
            let mut ctx = EditCtx::new(e, l, g, d);
            def.execute(&mut ctx).expect("定義");
            def_id = def.created().expect("ID");
            SetDefinitionParams::new("PARAM", def_id, vec![ParamDecl::number("幅", 3.0)])
                .execute(&mut ctx)
                .expect("宣言");
            SetBinding::new(
                "BIND",
                def_id,
                Binding::new(0, Slot::LineBx, parse("幅").expect("解析")),
            )
            .execute(&mut ctx)
            .expect("束縛");
        }
        let mut ins = InsertInstance::new(
            "INSERT",
            def_id,
            Placement::new(p(100.0, 50.0), 0.5, 2.0, false).expect("妥当"),
            LayerId::ZERO,
        );
        {
            let mut ctx = EditCtx::new(e, l, g, d);
            ins.execute(&mut ctx).expect("配置");
        }
        (def_id, ins.created().expect("ID"))
    }

    /// **編集に入ると中身が実エンティティになること。**
    #[test]
    fn entering_replaces_the_instance_with_its_contents() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        assert_eq!(e.len(), 1, "はじめはインスタンス 1 つ");

        let mut cmd = EnterDefinitionEdit::new("EDITCOMP", inst);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("編集に入れる");
        }

        assert_eq!(e.len(), 2, "線分 2 本になる");
        assert!(!e.contains(inst), "インスタンスは外れる");
        assert_eq!(cmd.created().len(), 2, "定義の中身と同じ数");
    }

    /// **画面上の見た目が変わらないこと。**
    ///
    /// 元のインスタンスを解決した図形と、編集に入って置かれた図形が一致すること。
    /// ここがずれると「編集に入った瞬間に図形が飛ぶ」。
    #[test]
    fn entering_keeps_the_shapes_where_they_were() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);

        // 入る前の見え方（束縛は「幅 = 3」で評価される）。
        let Geometry::Instance(i) = &e.get(inst).expect("あるはず").geom else {
            panic!()
        };
        let before = component::resolve(i, &d);

        let mut cmd = EnterDefinitionEdit::new("EDITCOMP", inst);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("編集に入れる");
        }
        let after: Vec<Geometry> = cmd
            .created()
            .iter()
            .map(|id| e.get(*id).expect("あるはず").geom.clone())
            .collect();

        assert_eq!(before.len(), after.len());
        // 束縛が効いている 1 本目だけは、定義そのままの形が置かれる
        // （評価後の形を置くと、書き戻したときに束縛が固定されてしまう）。
        let Geometry::Line(b1) = &before[1] else {
            panic!()
        };
        let Geometry::Line(a1) = &after[1] else {
            panic!()
        };
        assert!(
            eq_len(b1.a.x, a1.a.x) && eq_len(b1.b.x, a1.b.x),
            "束縛の無い要素は同じ位置"
        );
    }

    /// 編集に入る。入口のインスタンス（ID と、入る前の中身）と、置かれた要素を返す。
    fn enter(ctx: &mut EditCtx<'_>, inst: EntityId) -> ((EntityId, Entity), Vec<EntityId>) {
        let entrance = (inst, ctx.entities().get(inst).cloned().expect("あるはず"));
        let mut cmd = EnterDefinitionEdit::new("EDITCOMP", inst);
        cmd.execute(ctx).expect("入る");
        (entrance, cmd.created().to_vec())
    }

    /// **編集を通しても束縛が保たれること。**
    ///
    /// 束縛は添字で座標を指すので、順序が変わると指す先がずれる。
    #[test]
    fn bindings_survive_a_round_trip_through_editing() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (entrance, members) = enter(&mut ctx, inst);

        // そのまま出る（何も編集しない）。
        ExitDefinitionEdit::new("ENDCOMP", entrance, members, vec![Some(0), Some(1)])
            .execute(&mut ctx)
            .expect("出る");

        let def = d.get(def_id).expect("引ける");
        assert_eq!(def.entities.len(), 2, "中身は 2 本のまま");
        assert_eq!(def.bindings.len(), 1, "**束縛が残る**");
        assert_eq!(def.bindings[0].entity, 0);
        assert_eq!(def.bindings[0].slot, Slot::LineBx);
        assert_eq!(e.len(), 1, "インスタンスが戻る");
    }

    /// **順序が入れ替わっても束縛が付いて回ること。**
    #[test]
    fn bindings_follow_their_entity_when_the_order_changes() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        // 並びを逆にして出る（元の 0 番が新しい 1 番になる）。
        let (entrance, mut members) = enter(&mut ctx, inst);
        members.reverse();
        ExitDefinitionEdit::new("ENDCOMP", entrance, members, vec![Some(1), Some(0)])
            .execute(&mut ctx)
            .expect("出る");

        let def = d.get(def_id).expect("引ける");
        assert_eq!(def.bindings.len(), 1);
        assert_eq!(def.bindings[0].entity, 1, "**添字が付け替わる**");
    }

    /// 消された要素の束縛は捨てられること（指す先が無いので残せない）。
    #[test]
    fn bindings_of_deleted_entities_are_dropped() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        // 束縛が付いている 0 番を残さずに出る。
        let (entrance, members) = enter(&mut ctx, inst);
        ExitDefinitionEdit::new("ENDCOMP", entrance, vec![members[1]], vec![Some(1)])
            .execute(&mut ctx)
            .expect("出る");

        let def = d.get(def_id).expect("引ける");
        assert_eq!(def.entities.len(), 1);
        assert!(def.bindings.is_empty(), "指す先が無い束縛は残さない");
    }

    /// 新しく描いた要素も定義に入ること。
    #[test]
    fn newly_drawn_entities_join_the_definition() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        // 編集中に 1 本描く。
        let (entrance, mut members) = enter(&mut ctx, inst);
        members.push(ctx.add_entity(line_entity(99.0)));
        ExitDefinitionEdit::new("ENDCOMP", entrance, members, vec![Some(0), Some(1), None])
            .execute(&mut ctx)
            .expect("出る");

        let def = d.get(def_id).expect("引ける");
        assert_eq!(def.entities.len(), 3, "描いた 1 本が加わる");
        assert_eq!(def.bindings.len(), 1, "既存の束縛は残る");
    }

    /// **編集して書き戻しても図形がずれないこと。**
    ///
    /// `place` と `unplace` が対になっていることの結合確認。
    #[test]
    fn editing_and_writing_back_does_not_move_the_shapes() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let before = d.get(def_id).expect("引ける").entities.clone();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (entrance, members) = enter(&mut ctx, inst);
        ExitDefinitionEdit::new("ENDCOMP", entrance, members, vec![Some(0), Some(1)])
            .execute(&mut ctx)
            .expect("出る");

        let after = &d.get(def_id).expect("引ける").entities;
        assert_eq!(after.len(), before.len());
        for (i, (a, b)) in before.iter().zip(after.iter()).enumerate() {
            let (Geometry::Line(x), Geometry::Line(y)) = (&a.geom, &b.geom) else {
                panic!("線分のはず")
            };
            assert!(
                eq_len(x.a.x, y.a.x),
                "{i} 番目の始点 X: {} → {}",
                x.a.x,
                y.a.x
            );
            assert!(
                eq_len(x.b.x, y.b.x),
                "{i} 番目の終点 X: {} → {}",
                x.b.x,
                y.b.x
            );
            assert!(eq_len(x.a.y, y.a.y), "{i} 番目の始点 Y");
            assert!(eq_len(x.b.y, y.b.y), "{i} 番目の終点 Y");
        }
    }

    /// 入口のインスタンスに、上書き・レイヤ・色・グループを付ける。そのレイヤとグループも返す。
    fn dress(ctx: &mut EditCtx<'_>, inst: EntityId) -> (LayerId, GroupId) {
        let layer = ctx.add_layer(Layer::new("建具", AciColor::RED));
        let group = ctx.add_group(Group::new("組"));
        SetInstanceOverride::set("PSET", inst, "幅", Value::Number(7.0))
            .execute(ctx)
            .expect("上書き");
        let entity = ctx.entity_mut(inst).expect("あるはず");
        entity.layer = layer;
        entity.color = ColorSpec::Aci(AciColor(3));
        entity.group = Some(group);
        (layer, group)
    }

    /// **編集を終えたら、入口のインスタンスが元の ID・持ち物のまま戻ること**（Issue #131）。
    ///
    /// 直す前は、上書きも色もグループも無いインスタンスを、現在レイヤに新しい ID で置いていた。
    #[test]
    fn exiting_brings_the_instance_back_as_it_was() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        dress(&mut ctx, inst);
        let before = ctx.entities().get(inst).cloned();

        // 1 本消して出る。変わるのは定義だけ。
        let (entrance, members) = enter(&mut ctx, inst);
        let mut exit = ExitDefinitionEdit::new("ENDCOMP", entrance, vec![members[1]], vec![None]);
        for round in 0..2 {
            exit.execute(&mut ctx).expect("出る");
            assert_eq!(ctx.entities().get(inst).cloned(), before, "{round}");
            assert_eq!(ctx.entities().len(), 2, "消していない 0 番は図面に残る");
            exit.undo(&mut ctx).expect("戻す");
            assert!(!ctx.entities().contains(inst), "編集の続きに戻る");
            assert!(members.iter().all(|id| ctx.entities().contains(*id)));
        }
    }

    /// 編集の間に無くなったレイヤとグループだけを付け替え、ほかの持ち物は残すこと。
    ///
    /// 図面に無い間は、`DeleteLayer` も `Ungroup` も入口のインスタンスに気づかない。
    #[test]
    fn an_instance_comes_back_without_the_layer_and_group_it_lost() {
        use crate::command::{DeleteLayer, Ungroup};

        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (layer, group) = dress(&mut ctx, inst);
        let before = ctx.entities().get(inst).cloned().expect("あるはず");

        let (entrance, members) = enter(&mut ctx, inst);
        let current = ctx.add_layer(Layer::new("現在", AciColor::RED));
        l.set_current(current);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let lose: [Box<dyn Command>; 2] = [
            Box::new(DeleteLayer::new(layer)),
            Box::new(Ungroup::new("UNGROUP", group)),
        ];
        for mut cmd in lose {
            cmd.execute(&mut ctx).expect("止まらない");
        }
        let origins = vec![Some(0), Some(1)];
        let mut exit = ExitDefinitionEdit::new("ENDCOMP", entrance, members, origins);
        exit.execute(&mut ctx).expect("出る");
        let expected = Entity {
            layer: current,
            group: None,
            ..before
        };
        assert_eq!(ctx.entities().get(inst), Some(&expected));

        // 取り消した後に現在レイヤを切り替えても、やり直しでは同じ所に戻る。
        exit.undo(&mut ctx).expect("戻す");
        l.set_current(LayerId::ZERO);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        exit.execute(&mut ctx).expect("やり直す");
        assert_eq!(ctx.entities().get(inst), Some(&expected));
    }

    #[test]
    fn entering_undo_restores_the_instance() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let before = e.get(inst).cloned().expect("あるはず");

        let mut cmd = EnterDefinitionEdit::new("EDITCOMP", inst);
        {
            let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
            cmd.execute(&mut ctx).expect("入る");
            cmd.undo(&mut ctx).expect("戻す");
        }
        assert_eq!(e.len(), 1);
        assert_eq!(e.get(inst), Some(&before), "同じ ID・内容で戻る");
    }

    #[test]
    fn exiting_undo_restores_the_edited_entities_and_the_definition() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (def_id, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (entrance, members) = enter(&mut ctx, inst);
        let parts = |ctx: &EditCtx<'_>| {
            let def = ctx.definitions().get(def_id).expect("引ける");
            def.entities.len()
        };

        // 1 本だけ入れて出る。
        let mut exit =
            ExitDefinitionEdit::new("ENDCOMP", entrance, vec![members[0]], vec![Some(0)]);
        exit.execute(&mut ctx).expect("出る");
        assert_eq!(parts(&ctx), 1);

        exit.undo(&mut ctx).expect("戻す");
        assert_eq!(parts(&ctx), 2, "定義が戻る");
        assert_eq!(ctx.entities().len(), 2, "編集中の要素が戻る");
        assert!(
            members.iter().all(|id| ctx.entities().contains(*id)),
            "同じ ID で戻る"
        );
    }

    /// 途中で失敗したら、図面も定義も元のままであること。
    ///
    /// 同じ要素が `members` に 2 回あると、2 回目に取り除けずに失敗する。そのときには
    /// 入口のインスタンス・定義の中身の差し替え・1 回目の取り除きが済んでいる。
    #[test]
    fn exiting_with_a_duplicated_member_changes_nothing() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (entrance, members) = enter(&mut ctx, inst);
        let before = format!("{ctx:?}");

        let twice = vec![members[0], members[0]];
        let mut exit = ExitDefinitionEdit::new("ENDCOMP", entrance, twice, vec![Some(0), Some(1)]);
        assert_eq!(exit.execute(&mut ctx), Err(CadError::EntityNotFound));
        assert_eq!(format!("{ctx:?}"), before, "図面も定義も元のまま");
    }

    /// 入口のインスタンスがまだ図面にあるなら、何も変えずに断ること。
    #[test]
    fn exiting_an_edit_that_was_not_entered_changes_nothing() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let entrance = (inst, ctx.entities().get(inst).cloned().expect("あるはず"));
        let drawn = ctx.add_entity(line_entity(99.0));
        let before = format!("{ctx:?}");

        let mut exit = ExitDefinitionEdit::new("ENDCOMP", entrance, vec![drawn], vec![None]);
        assert_eq!(exit.execute(&mut ctx), Err(CadError::SlotOccupied));
        assert_eq!(format!("{ctx:?}"), before);
    }

    /// 図面に入れられない配置（倍率 0）を渡されたら、何も変えずに断ること。
    #[test]
    fn exiting_to_an_invalid_placement_changes_nothing() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (mut entrance, members) = enter(&mut ctx, inst);
        let Geometry::Instance(i) = &mut entrance.1.geom else {
            panic!("前提: インスタンス");
        };
        i.placement.scale = 0.0;
        let before = format!("{ctx:?}");

        let origins = vec![Some(0), Some(1)];
        let mut exit = ExitDefinitionEdit::new("ENDCOMP", entrance, members, origins);
        assert!(exit.execute(&mut ctx).is_err());
        assert_eq!(format!("{ctx:?}"), before);
    }

    #[test]
    fn entering_a_plain_entity_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let plain = e.insert(line_entity(0.0));

        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let r = EnterDefinitionEdit::new("EDITCOMP", plain).execute(&mut ctx);
        assert!(matches!(r, Err(CadError::NotEditable(_))), "{r:?}");
    }

    /// 対応表の長さが合わなければ拒否すること（内部の取り違えを早く出す）。
    #[test]
    fn a_mismatched_origins_table_is_rejected() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let (_, inst) = setup_editable(&mut e, &mut l, &mut g, &mut d);
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let (entrance, members) = enter(&mut ctx, inst);
        let r = ExitDefinitionEdit::new("ENDCOMP", entrance, members, Vec::new()).execute(&mut ctx);
        assert!(matches!(r, Err(CadError::NotEditable(_))), "{r:?}");
    }
}
