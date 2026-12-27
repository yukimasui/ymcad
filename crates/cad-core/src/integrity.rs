//! 図面が成り立つための条件（ADR-0067）。
//!
//! 次のどれかが図面に入ると、描かれない・途中で打ち切られる・**保存したファイルが開けない**、のどれかになる。
//!
//! - 存在しないレイヤ・グループ・コンポーネント定義への参照
//! - 自分自身を（直接・間接に）含むコンポーネント定義
//! - 範囲外の値（倍率が 0 の配置、単位ベクトルでない作図線の方向、有限でないふくらみ、深すぎる式）
//!
//! **条件はこのモジュールだけに書く。** 同じ条件を見る口は 2 つある。
//!
//! 1. 図面に入れるとき … 新しく作る物（`command/edit_ctx/created.rs`）、定義の中身の差し替え
//!    （[`EditCtx::replace_definition_contents`]）、その場の変形（`command/transform.rs`）
//! 2. ファイルに書く前 … [`check_document`]。1 が漏らさなければ何も見つからない、最後の砦
//!
//! 長さ 0 の線分や半径 0 の円は止めない。描けて、保存でき、開けるので、外から読んだ図面を
//! 読めなくするほうが困る（図形の形の検査は [`Geometry::validate`]）。

use std::collections::BTreeSet;

use crate::command::component_ops::validate_params;
use crate::command::EditCtx;
use crate::component::{would_create_cycle, Binding, DefinitionId, DefinitionTable};
use crate::document::Document;
use crate::entity::{Entity, Geometry};
use crate::error::{CadError, Result};
use crate::expr::{Expr, MAX_LEVELS};

// ---- 図面に入れるとき ---------------------------------------------------------

/// 図形を図面（または定義の中身）に入れてよいか。
///
/// # Errors
///
/// レイヤ・グループ・定義が無い、値が範囲外の場合。
pub(crate) fn check_entity(entity: &Entity, ctx: &EditCtx<'_>) -> Result<()> {
    if ctx.layers().get(entity.layer).is_none() {
        return Err(CadError::LayerNotFound);
    }
    if entity.group.is_some_and(|g| ctx.groups().get(g).is_none()) {
        return Err(CadError::GroupNotFound);
    }
    check_new_geometry(&entity.geom, ctx.definitions())
}

/// 新しくできる形を、図面に入れてよいか。[`check_geometry`] に加えて、座標が f64 に収まることを見る。
///
/// 収まることは、ファイルに書く前（[`check_document`]）には見ない。前の版で作った図面を保存できなくなる。
///
/// # Errors
///
/// 座標が有限でない場合 [`CadError::TooLarge`]。ほかは [`check_geometry`] と同じ。
pub(crate) fn check_new_geometry(geom: &Geometry, defs: &DefinitionTable) -> Result<()> {
    if !geom.is_in_range(defs) {
        return Err(CadError::TooLarge);
    }
    check_geometry(geom, defs)
}

/// 図形の参照先と値。**ここで通るものは、`.ymc` の読み手も断らない。**
///
/// # Errors
///
/// インスタンスの定義が無い、配置・作図線の方向・ポリラインのふくらみが範囲外の場合と、文字の値が範囲外か、
/// 見える文字が無い場合。寸法の数か、出す文字が使えない場合。塗りの輪か模様が使えない場合。
pub(crate) fn check_geometry(geom: &Geometry, defs: &DefinitionTable) -> Result<()> {
    match geom {
        Geometry::Instance(i) => {
            if defs.get(i.definition).is_none() {
                return Err(CadError::DefinitionNotFound);
            }
            geom.validate()
        }
        Geometry::Xline(_) | Geometry::Text(_) => geom.validate(),
        // 図形を伸ばして測る点が重なったものは、長さ 0 の線分と同じく残せる。
        Geometry::Dimension(d) => d.validate_values(),
        Geometry::Hatch(h) => h.validate_values(),
        Geometry::Polyline(p) if p.vertices.iter().any(|v| !v.bulge.is_finite()) => Err(
            CadError::DegenerateGeometry("ポリラインのふくらみが有限ではありません"),
        ),
        // 読み手は、このほかはどんな値でも受け取る（モジュールドキュメント）。
        Geometry::Line(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Polyline(_) => {
            Ok(())
        }
    }
}

/// 定義の中身と束縛にしてよいか。`target` は差し替える定義（これから作るなら `None`）。
///
/// # Errors
///
/// 中身のどれかが [`check_entity`] に通らない、束縛が [`check_binding`] に通らない、
/// 中身から `target` へ戻れる場合。
pub(crate) fn check_contents(
    target: Option<DefinitionId>,
    entities: &[Entity],
    bindings: &[Binding],
    ctx: &EditCtx<'_>,
) -> Result<()> {
    for entity in entities {
        check_entity(entity, ctx)?;
    }
    for binding in bindings {
        check_binding(binding, entities)?;
    }
    // これから作る定義は、まだ誰も参照していないので循環しない。
    let Some(target) = target else {
        return Ok(());
    };
    let defs = ctx.definitions();
    let inner: BTreeSet<DefinitionId> = entities.iter().filter_map(referenced).collect();
    match inner
        .into_iter()
        .find(|i| would_create_cycle(target, *i, defs))
    {
        Some(inner) => Err(cycle(target, inner, defs)),
        None => Ok(()),
    }
}

/// 束縛の指す先があり、スロットが図形に合い、式が深すぎないか。
///
/// # Errors
///
/// どれかに当たる場合。通すと、解決のたびに黙って無視される束縛や、開けないファイルになる式が残る。
pub(crate) fn check_binding(binding: &Binding, entities: &[Entity]) -> Result<()> {
    if !binding.fits(entities) {
        return Err(CadError::DegenerateGeometry(
            "束縛が指す図形が無いか、スロットが図形の種類に合いません",
        ));
    }
    check_expr(&binding.expr)
}

/// 式の入れ子が、`.ymc` の読み手が受け取る深さに収まるか。
///
/// # Errors
///
/// [`MAX_LEVELS`] 段より深い場合。
pub(crate) fn check_expr(expr: &Expr) -> Result<()> {
    if expr.nests_deeper_than(MAX_LEVELS) {
        return Err(CadError::NotEditable(
            "式が長すぎるか、入れ子が深すぎます（式を分けてください）",
        ));
    }
    Ok(())
}

/// 図形がインスタンスなら、参照している定義。
fn referenced(entity: &Entity) -> Option<DefinitionId> {
    match &entity.geom {
        Geometry::Instance(i) => Some(i.definition),
        _ => None,
    }
}

fn cycle(outer: DefinitionId, inner: DefinitionId, defs: &DefinitionTable) -> CadError {
    let name = |id| defs.get(id).map(|d| d.name.clone()).unwrap_or_default();
    CadError::DefinitionCycle {
        outer: name(outer),
        inner: name(inner),
    }
}

// ---- ファイルに書く前 ---------------------------------------------------------

/// 書いたファイルを開けるか。**ファイルへ書く前に必ず通す**（`.ymc` も DXF も）。
///
/// バイト列を読み直して比べるのではなく、読み手が断る条件を図面の側で調べる。
/// 図形の数に比例した時間で終わる。
///
/// 存在しないレイヤ・グループへの参照は止めない。開けるし図形も失われない（書き手がレイヤ 0・
/// 所属なしとして書く）うえに、そういう図形は描かれず選べないので、止めると利用者には直しようがなく、
/// 何も保存できなくなる。
///
/// # Errors
///
/// 開けない場合、原因を添えて [`CadError::Unsavable`]。
pub(crate) fn check_document(doc: &Document) -> Result<()> {
    let defs = doc.definitions();
    let because = |place: String| move |e: CadError| CadError::Unsavable(format!("{place}{e}"));

    for (_, entity) in doc.entities().iter() {
        check_geometry(&entity.geom, defs).map_err(because("図面にある図形: ".to_owned()))?;
    }
    for (id, def) in defs.iter() {
        if def.name.trim().is_empty() || defs.by_name(&def.name) != Some(id) {
            return Err(CadError::Unsavable(format!(
                "コンポーネントの名前「{}」が空か、ほかと重なっています",
                def.name
            )));
        }
        let within = || because(format!("コンポーネント「{}」: ", def.name));
        validate_params(&def.params).map_err(within())?;
        for entity in &def.entities {
            check_geometry(&entity.geom, defs).map_err(within())?;
        }
        for binding in &def.bindings {
            check_binding(binding, &def.entities).map_err(within())?;
        }
    }

    check_no_cycles(defs).map_err(because(String::new()))
}

// ---- 循環を見つける -------------------------------------------------------------

/// どの定義も、自分自身を（直接・間接に）含まないか。定義の中身を 1 回ずつ見るだけで調べる。
///
/// # Errors
///
/// 含む定義がある場合 [`CadError::DefinitionCycle`]。
pub(crate) fn check_no_cycles(defs: &DefinitionTable) -> Result<()> {
    // `DefinitionTable::iter` は ID の昇順なので、番号は二分探索で引ける。
    let ids: Vec<DefinitionId> = defs.iter().map(|(id, _)| id).collect();
    #[cfg(test)]
    crate::component::looked_at::add(ids.len());
    let references = defs.iter().map(|(_, def)| {
        let inner = def.entities.iter().enumerate();
        inner
            .filter_map(|(at, e)| Some((at, ids.binary_search(&referenced(e)?).ok()?)))
            .collect()
    });
    let references: Vec<Vec<Reference>> = references.collect();
    match closing_references(&references).first() {
        Some(&(outer, (_, inner))) => Err(cycle(ids[outer], ids[inner], defs)),
        None => Ok(()),
    }
}

/// 定義の中身にあるインスタンス 1 つ。`(中身の中の番号, 参照先の定義の番号)`。
pub(crate) type Reference = (usize, usize);

/// 自分へ戻る輪を閉じている参照を、`(定義の番号, 参照)` の形で集める。
///
/// 返った参照をすべて外せば、どの定義も自分へ戻れなくなる。
///
/// **後から作った定義（番号の大きいほう）から**深さ優先で辿り、辿っている途中の定義へ戻る参照を、
/// 輪を閉じるものとみなす。ふつうは後から作ったほうが先に作ったほうを含むので、この順なら、
/// 見つかるのは編集で逆向きに置いた配置のほうになる。
///
/// 再帰ではなく手元の列で辿る。入れ子の深いファイルでもスタックを溢れさせない。
/// 範囲外の番号は無視する。
pub(crate) fn closing_references(references: &[Vec<Reference>]) -> Vec<(usize, Reference)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Unseen,
        /// 辿っている途中。
        Open,
        Done,
    }

    let mut marks = vec![Mark::Unseen; references.len()];
    let mut closing = Vec::new();
    for root in (0..references.len()).rev() {
        if marks[root] != Mark::Unseen {
            continue;
        }
        marks[root] = Mark::Open;
        // (定義, まだ見ていない参照)
        let mut path = vec![(root, references[root].iter())];
        while let Some((def, rest)) = path.last_mut() {
            let def = *def;
            let Some(&reference) = rest.next() else {
                marks[def] = Mark::Done;
                path.pop();
                continue;
            };
            let to = reference.1;
            match marks.get(to) {
                Some(Mark::Unseen) => {
                    marks[to] = Mark::Open;
                    path.push((to, references[to].iter()));
                }
                Some(Mark::Open) => closing.push((def, reference)),
                Some(Mark::Done) | None => {}
            }
        }
    }
    closing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddEntities, DefineComponent};
    use crate::component::{looked_at, Instance, Placement};
    use crate::geom::{Line, Point2};
    use crate::layer::LayerId;
    use std::time::Duration;

    /// 中身の番号を並び順で振った参照。
    fn references(to: &[&[usize]]) -> Vec<Vec<Reference>> {
        to.iter()
            .map(|r| r.iter().copied().enumerate().collect())
            .collect()
    }

    #[test]
    fn references_that_do_not_loop_are_kept() {
        // 0 → 1 → 3、0 → 2 → 3（合流は輪ではない）、同じ物を 2 回、範囲外。
        let refs = references(&[&[1, 2, 1], &[3], &[3, 9], &[]]);
        assert_eq!(closing_references(&refs), []);
    }

    #[test]
    fn every_reference_back_to_itself_is_reported() {
        let refs = references(&[&[1, 0, 0], &[]]);
        assert_eq!(closing_references(&refs), [(0, (1, 0)), (0, (2, 0))]);
    }

    /// 後から作ったほうが先に作ったほうを含む参照は残し、逆向きの参照を挙げること。
    #[test]
    fn a_loop_is_blamed_on_the_reference_to_the_newer_definition() {
        let refs = references(&[&[1], &[0]]);
        assert_eq!(closing_references(&refs), [(0, (0, 1))]);
        let refs = references(&[&[2], &[0], &[1]]);
        assert_eq!(closing_references(&refs), [(0, (0, 2))]);
    }

    /// 見つけた参照を外せば、輪が残らないこと（全 3 定義・全参照の組み合わせ）。
    #[test]
    fn removing_the_reported_references_leaves_no_loop() {
        for bits in 0u32..1 << 9 {
            let mut refs: Vec<Vec<Reference>> = (0..3)
                .map(|from| {
                    let to = (0..3).filter(|to| bits & (1 << (from * 3 + to)) != 0);
                    to.enumerate().collect()
                })
                .collect();
            for (from, reference) in closing_references(&refs) {
                refs[from].retain(|r| *r != reference);
            }
            // 何も参照していない定義を外していけば、輪が無いなら全部なくなる。
            let mut left: BTreeSet<usize> = (0..3).collect();
            while let Some(leaf) = left
                .iter()
                .copied()
                .find(|d| refs[*d].iter().all(|(_, to)| !left.contains(to)))
            {
                left.remove(&leaf);
            }
            assert!(left.is_empty(), "{bits:#b}: {refs:?}");
        }
    }

    /// 入れ子がどれだけ深くても、スタックを溢れさせないこと。
    #[test]
    fn a_very_deep_chain_does_not_overflow_the_stack() {
        let n = 200_000;
        let mut refs: Vec<Vec<Reference>> = (1..n).map(|to| vec![(0, to)]).collect();
        refs.push(vec![(0, 0)]);
        assert_eq!(closing_references(&refs), [(n - 2, (0, n - 1))]);
    }

    /// 一列に入れ子にした定義の図面を開くとき、循環を調べる手間が、段数の 2 乗にならないこと。
    #[test]
    fn opening_a_deep_nest_looks_at_each_definition_a_few_times() {
        const LEVELS: usize = 500;
        let mut doc = Document::new();
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        let mut inner = Entity::new(Geometry::Line(line), LayerId::ZERO);
        for n in 0..LEVELS {
            let name = format!("段{n}");
            let define = DefineComponent::new("TEST", name.clone(), Point2::ORIGIN, vec![inner]);
            doc.apply(Box::new(define)).unwrap();
            let id = doc.definitions().by_name(&name).unwrap();
            let placed = Instance::new(id, Placement::at(Point2::ORIGIN));
            inner = Entity::new(Geometry::Instance(placed), LayerId::ZERO);
        }
        doc.apply(Box::new(AddEntities::one("TEST", inner)))
            .unwrap();

        let ymc = crate::native::write::write_to_bytes(&doc);
        let dxf = crate::dxf::write::write_to_string(&doc).text;
        let open_ymc = || {
            crate::native::read::read_from_bytes(&ymc).unwrap();
        };
        let open_dxf = || {
            crate::dxf::read::read_from_str(&dxf).unwrap();
        };
        for looked in [looked_at::during(open_ymc), looked_at::during(open_dxf)] {
            assert!((LEVELS..=4 * LEVELS).contains(&looked), "{looked}");
        }
    }

    /// 1 万図形の図面を書く前の検査が、待たされるほどかからないこと。
    #[test]
    fn checking_a_large_drawing_is_quick() {
        let line = |x: u32| {
            let x = f64::from(x);
            let l = Line::new(Point2::new(x, 0.0), Point2::new(x, 1.0));
            Entity::new(Geometry::Line(l), LayerId::ZERO)
        };
        let mut doc = Document::new();
        for n in 0..100 {
            let mut inner: Vec<Entity> = (0..50).map(line).collect();
            inner.extend(doc.definitions().iter().map(|(id, _)| {
                let geom = Geometry::Instance(Instance::new(id, Placement::at(Point2::ORIGIN)));
                Entity::new(geom, LayerId::ZERO)
            }));
            let define = DefineComponent::new("TEST", format!("部品{n}"), Point2::ORIGIN, inner);
            doc.apply(Box::new(define)).unwrap();
        }
        let last = doc.definitions().iter().last().unwrap().0;
        let placed = (0..5_000).map(|x| {
            let at = Placement::at(Point2::new(f64::from(x), 0.0));
            Entity::new(Geometry::Instance(Instance::new(last, at)), LayerId::ZERO)
        });
        let entities: Vec<Entity> = (0..5_000).map(line).chain(placed).collect();
        doc.apply(Box::new(AddEntities::many("TEST", entities)))
            .unwrap();

        let start = cpu_time();
        for _ in 0..20 {
            check_document(&doc).unwrap();
        }
        let each = (cpu_time() - start) / 20;
        println!("1 万図形 + 定義 100 個の検査: {each:?}");
        assert!(each < Duration::from_millis(50), "{each:?}");
    }

    /// このスレッドが CPU を使った時間。経過時間で測ると、並行するビルドに待たされたぶんまで数える。
    fn cpu_time() -> Duration {
        let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
        Duration::from_nanos(stat.split_whitespace().next().unwrap().parse().unwrap())
    }
}
