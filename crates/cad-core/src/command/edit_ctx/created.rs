//! 作るコマンドが、やり直しでも初回と同じ ID で作るための控え。
//!
//! # なぜ必要か
//!
//! 後のコマンドは、作られた物を **ID の値で**持っている（`MoveEntities` の対象、
//! `SetCurrentLayer` のレイヤ、図形が属するレイヤ）。やり直しのたびに新しい ID を振ると、
//! 後のコマンドの指す先が無くなり、
//!
//! - 後のコマンドのやり直しが失敗する。失敗したコマンドは履歴から消えるので、二度と戻せない
//! - 図形が存在しないレイヤに付いたまま戻る（失敗も返らず、描かれず、選べない）
//!
//! スロットは再利用しない（ADR-0004）ので、初回に配った ID のスロットは取り消した後も空いている。
//! 初回の ID を [`Created`] が覚えておき、やり直しでは `restore_*` でそこへ戻す（ADR-0051）。

use super::{without_groups, EditCtx};
use crate::component::{Definition, DefinitionId};
use crate::entity::{Entity, EntityId};
use crate::error::{CadError, Result};
use crate::group::{Group, GroupId};
use crate::integrity;
use crate::layer::{Layer, LayerId};

/// あるコマンドが作った物の ID の控え。**図形・レイヤ・グループ・定義は、必ずこれを通して作る。**
///
/// - [`add`](Self::add) / [`add_all`](Self::add_all) … `execute` で作る。初回は新しい ID、
///   やり直しでは初回と同じ ID になる
/// - [`remove_all`](Self::remove_all) … `undo`（と、途中で失敗したときの巻き戻し）で取り除く。
///   **ID は忘れない**
///
/// コマンドのフィールドに持ち、作り直さないこと（空の控えに差し替えると初回の ID を忘れる）。
///
/// # 前提
///
/// やり直しでは初回と**同じ順に**作ること。`k` 番目に作る物が初回の `k` 番目の ID を受け取る。
/// やり直しの直前の図面は初回の直前と同じなので、`execute` が図面と自分の引数だけで決まる限り守られる。
#[derive(Debug)]
pub(crate) struct Created<T: Creatable> {
    /// 初回に配られた ID。作った順。取り消しでも捨てない。
    ids: Vec<T::Id>,
    /// `ids` の先頭からいくつが、いま図面にあるか。
    live: usize,
}

impl<T: Creatable> Created<T> {
    /// まだ何も作っていない控え。
    pub(crate) fn new() -> Self {
        Self {
            ids: Vec::new(),
            live: 0,
        }
    }

    /// 作った物の ID（作った順）。**適用の前と、取り消した後は空。**
    pub(crate) fn ids(&self) -> &[T::Id] {
        &self.ids[..self.live]
    }

    /// 1 つ目に作った物の ID。1 つしか作らないコマンドが使う。
    pub(crate) fn first(&self) -> Option<T::Id> {
        self.ids().first().copied()
    }

    /// 1 つ作り、その ID を返す。
    ///
    /// # Errors
    ///
    /// 図面に入れられない物（同じ名前がある、参照先が無い、値が範囲外。[`Creatable::admit`]）の場合。
    /// やり直しで、初回の ID のスロットが埋まっている場合 [`CadError::SlotOccupied`]。
    /// どちらも図面は変わらない（それまでに作った物は残っているので、呼び出し側が巻き戻す）。
    pub(crate) fn add(&mut self, ctx: &mut EditCtx<'_>, item: T) -> Result<T::Id> {
        let item = item.admit(ctx)?;
        let id = match self.ids.get(self.live) {
            Some(&id) => {
                item.restore(ctx, id)?;
                id
            }
            None => {
                let id = item.insert(ctx);
                self.ids.push(id);
                id
            }
        };
        self.live += 1;
        Ok(id)
    }

    /// まとめて作る。途中で失敗したら、**この呼び出しで作った分を取り除いてから**エラーを返す。
    ///
    /// # Errors
    ///
    /// [`add`](Self::add) と同じ。
    pub(crate) fn add_all(
        &mut self,
        ctx: &mut EditCtx<'_>,
        items: impl IntoIterator<Item = T>,
    ) -> Result<()> {
        let before = self.live;
        for item in items {
            if let Err(e) = self.add(ctx, item) {
                let _ = self.remove_down_to(ctx, before);
                return Err(e);
            }
        }
        Ok(())
    }

    /// 作った物を、作ったのと逆の順にすべて取り除く。ID は次のやり直しのために残す。
    ///
    /// # Errors
    ///
    /// 作った物が既に無い場合。通常は起きない。
    pub(crate) fn remove_all(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        self.remove_down_to(ctx, 0)
    }

    fn remove_down_to(&mut self, ctx: &mut EditCtx<'_>, keep: usize) -> Result<()> {
        while self.live > keep {
            T::remove(ctx, self.ids[self.live - 1])?;
            self.live -= 1;
        }
        Ok(())
    }
}

/// コマンドが図面に作る物。
///
/// **新しい ID を配るのは、この下の `insert` だけ。** [`EditCtx`] の中（子モジュール）に置いてあるので
/// 表に直接触れるが、外へは出さない。変更の経路が [`EditCtx`] だけなのは変わらない（設計原則 4）。
pub(crate) trait Creatable: Sized {
    /// 後のコマンドが指すのに使う ID。
    type Id: Copy + std::fmt::Debug;

    /// いまの図面に入れてよいか確かめ、入れる形にして返す。**初回もやり直しも、必ずこれを通る。**
    ///
    /// 名前の付く物は、同じ名前があれば断る。表の `insert` は同じ名前があると足さずにその ID を返すので、
    /// 自分が作った物と取り違え、取り消しで**先にあったほうを消してしまう**（Issue #131）。表の `restore` は
    /// 名前の索引を無条件に書き換えるので、同じ名前が 2 つでき、名前で引けるのが片方だけになる。
    fn admit(self, ctx: &EditCtx<'_>) -> Result<Self>;

    /// 新しい ID で足す（初回）。
    fn insert(self, ctx: &mut EditCtx<'_>) -> Self::Id;

    /// 初回に配った ID のまま戻す（やり直し）。
    fn restore(self, ctx: &mut EditCtx<'_>, id: Self::Id) -> Result<()>;

    /// 取り除く（取り消し）。
    fn remove(ctx: &mut EditCtx<'_>, id: Self::Id) -> Result<()>;
}

impl Creatable for Entity {
    type Id = EntityId;

    fn admit(self, ctx: &EditCtx<'_>) -> Result<Self> {
        integrity::check_entity(&self, ctx)?;
        Ok(self)
    }

    fn insert(self, ctx: &mut EditCtx<'_>) -> EntityId {
        ctx.entities.insert(self)
    }

    fn restore(self, ctx: &mut EditCtx<'_>, id: EntityId) -> Result<()> {
        ctx.restore_entity(id, self)
    }

    fn remove(ctx: &mut EditCtx<'_>, id: EntityId) -> Result<()> {
        ctx.remove_entity(id).map(drop)
    }
}

impl Creatable for Layer {
    type Id = LayerId;

    fn admit(self, ctx: &EditCtx<'_>) -> Result<Self> {
        if ctx.layers().by_name(&self.name).is_some() {
            return Err(CadError::NotEditable("同名のレイヤが既に存在します"));
        }
        Ok(self)
    }

    fn insert(self, ctx: &mut EditCtx<'_>) -> LayerId {
        ctx.layers.insert(self)
    }

    fn restore(self, ctx: &mut EditCtx<'_>, id: LayerId) -> Result<()> {
        ctx.restore_layer(id, self)
    }

    fn remove(ctx: &mut EditCtx<'_>, id: LayerId) -> Result<()> {
        ctx.remove_layer(id).map(drop)
    }
}

impl Creatable for Group {
    type Id = GroupId;

    fn admit(self, ctx: &EditCtx<'_>) -> Result<Self> {
        if ctx.groups().by_name(&self.name).is_some() {
            return Err(CadError::NotEditable("同じ名前のグループが既にあります"));
        }
        Ok(self)
    }

    fn insert(self, ctx: &mut EditCtx<'_>) -> GroupId {
        ctx.groups.insert(self)
    }

    fn restore(self, ctx: &mut EditCtx<'_>, id: GroupId) -> Result<()> {
        ctx.restore_group(id, self)
    }

    fn remove(ctx: &mut EditCtx<'_>, id: GroupId) -> Result<()> {
        ctx.remove_group(id).map(drop)
    }
}

impl Creatable for Definition {
    type Id = DefinitionId;

    fn admit(mut self, ctx: &EditCtx<'_>) -> Result<Self> {
        if ctx.definitions().by_name(&self.name).is_some() {
            return Err(CadError::NotEditable(
                "同じ名前のコンポーネントが既にあります",
            ));
        }
        self.entities = without_groups(self.entities);
        integrity::check_contents(None, &self.entities, &self.bindings, ctx)?;
        Ok(self)
    }

    fn insert(self, ctx: &mut EditCtx<'_>) -> DefinitionId {
        ctx.definitions.insert(self)
    }

    fn restore(self, ctx: &mut EditCtx<'_>, id: DefinitionId) -> Result<()> {
        ctx.restore_definition(id, self)
    }

    fn remove(ctx: &mut EditCtx<'_>, id: DefinitionId) -> Result<()> {
        ctx.remove_definition(id).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::DefinitionTable;
    use crate::entity::{EntityStore, Geometry};
    use crate::geom::{Line, Point2};
    use crate::group::GroupTable;
    use crate::layer::{AciColor, LayerTable};

    fn new_parts() -> (EntityStore, LayerTable, GroupTable, DefinitionTable) {
        (
            EntityStore::new(),
            LayerTable::new(),
            GroupTable::new(),
            DefinitionTable::new(),
        )
    }

    fn line(x: f64) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x, 1.0))),
            LayerId::ZERO,
        )
    }

    /// 取り消しの後に別の物が作られていても、初回と同じ順に同じ ID で戻ること。
    #[test]
    fn redo_hands_out_the_same_ids_in_the_same_order() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let mut created = Created::new();

        created
            .add_all(&mut ctx, [line(0.0), line(1.0), line(2.0)])
            .unwrap();
        let first = created.ids().to_vec();
        assert_eq!(first.len(), 3);

        created.remove_all(&mut ctx).unwrap();
        assert!(ctx.entities().is_empty());
        assert!(created.ids().is_empty(), "取り消した後は空");

        let other = ctx.add_entity(line(9.0));
        created
            .add_all(&mut ctx, [line(0.0), line(1.0), line(2.0)])
            .unwrap();
        assert_eq!(created.ids(), first);
        assert!(ctx.entities().contains(other), "間に作られた物は残る");
    }

    /// 埋まっているスロットに当たったら、その呼び出しで作った分だけを取り除いて失敗すること。
    #[test]
    fn an_occupied_slot_fails_and_rolls_back_only_that_call() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);
        let mut created = Created::new();

        created.add(&mut ctx, line(0.0)).unwrap();
        created.add_all(&mut ctx, [line(1.0), line(2.0)]).unwrap();
        let first = created.ids().to_vec();
        created.remove_all(&mut ctx).unwrap();

        // 3 つ目のスロットを別の図形で埋める。
        ctx.restore_entity(first[2], line(9.0)).unwrap();
        created.add(&mut ctx, line(0.0)).unwrap();
        assert_eq!(
            created.add_all(&mut ctx, [line(1.0), line(2.0)]),
            Err(CadError::SlotOccupied)
        );
        assert_eq!(created.ids(), &first[..1], "前の呼び出しで作った分は残る");
        assert_eq!(
            ctx.entities().ids().collect::<Vec<_>>(),
            vec![first[0], first[2]],
            "2 つ目は取り除かれ、埋めた図形はそのまま"
        );

        // 空けば、控えた ID のままやり直せる。
        ctx.remove_entity(first[2]).unwrap();
        created.add_all(&mut ctx, [line(1.0), line(2.0)]).unwrap();
        assert_eq!(created.ids(), first);
    }

    /// 名前の付く物は、同じ名前があればやり直しを断り、名前の索引を書き換えないこと。
    #[test]
    fn redo_is_refused_when_the_name_is_taken() {
        let (mut e, mut l, mut g, mut d) = new_parts();
        let mut ctx = EditCtx::new(&mut e, &mut l, &mut g, &mut d);

        let layer = || Layer::new("W", AciColor::RED);
        let mut created = Created::new();
        let id = created.add(&mut ctx, layer()).unwrap();
        created.remove_all(&mut ctx).unwrap();
        let other = ctx.add_layer(layer());
        assert!(matches!(
            created.add(&mut ctx, layer()),
            Err(CadError::NotEditable(_))
        ));
        assert_eq!(ctx.layers().by_name("W"), Some(other));
        assert!(ctx.layers().get(id).is_none());

        let group = || Group::new("W");
        let mut created = Created::new();
        let id = created.add(&mut ctx, group()).unwrap();
        created.remove_all(&mut ctx).unwrap();
        let other = ctx.add_group(group());
        assert!(matches!(
            created.add(&mut ctx, group()),
            Err(CadError::NotEditable(_))
        ));
        assert_eq!(ctx.groups().by_name("W"), Some(other));
        assert!(ctx.groups().get(id).is_none());

        let def = || Definition::new("W", Point2::ORIGIN, vec![line(0.0)]);
        let mut created = Created::new();
        let id = created.add(&mut ctx, def()).unwrap();
        created.remove_all(&mut ctx).unwrap();
        let other = ctx.add_definition(def());
        assert!(matches!(
            created.add(&mut ctx, def()),
            Err(CadError::NotEditable(_))
        ));
        assert_eq!(ctx.definitions().by_name("W"), Some(other));
        assert!(ctx.definitions().get(id).is_none());
    }
}
