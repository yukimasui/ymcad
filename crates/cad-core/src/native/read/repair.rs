//! 前の版の不具合で壊れた図面ファイルを、開ける形に直す（ADR-0067）。
//!
//! 前の版では、コンポーネントの編集中にそのコンポーネント自身を置けた。保存まではできるのに、
//! そのファイルは二度と開けなかった（Issue #131）。図面は失うと作り直しになるので、
//! **直し方が 1 つに決まり、ほかの図形がすべて残る**ものは、直して開く。
//!
//! | 壊れ方 | 直し方 |
//! |---|---|
//! | コンポーネントが自分を（直接・間接に）含む | 輪を閉じている配置だけを外す |
//! | 図形のレイヤの番号が範囲外 | レイヤ 0 に付け直す |
//! | 塗りの値が使えない（輪の頂点が足りない、数が有限でない、模様の線の間隔が 0 など） | その塗りだけを外す |
//! | 円・円弧の半径が負 | 同じ形になる、正の半径に直す（円弧の角度が式なら、式に 180 度を足す）。直すと形が変わるものは、残して知らせる |
//!
//! それ以外（途中で切れている、未知のタグ、定義の番号が範囲外、など）は今までどおり断る。
//! 何が書いてあったのか分からないので、違う図面を黙って見せることになる。
//!
//! 組み立てる前の記録（ファイル内の番号のまま）を直すので、図面に入るのは初めから成り立つものだけ。

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use super::{DefinitionRecord, EntityRecord, GeomRecord};
use crate::component::{Binding, Definition, Slot, Value};
use crate::error::quoted_names;
use crate::expr::{eval, BinOp, Expr, MAX_LEVELS};
use crate::geom::tolerance::wrap_2pi;
use crate::geom::Point2;
use crate::integrity::{closing_references, Reference};
use crate::Geometry;

/// 直せるところを直し、利用者に見せる警告を返す。
pub(super) fn repair(
    groups: &[String],
    definitions: &mut [DefinitionRecord],
    entities: &mut Vec<EntityRecord>,
) -> Vec<String> {
    merge_same_named_groups(groups, entities);
    let cycles = break_cycles(definitions);
    let layers = missing_layers(definitions, entities);
    let radii = negative_radii(definitions, entities);
    let hatches = drop_broken_hatches(definitions, entities);
    let found = cycles.into_iter().chain(layers).chain(radii);
    found.chain(hatches).collect()
}

/// 図形がインスタンスなら、参照している定義の番号。
fn referenced(rec: &EntityRecord) -> Option<usize> {
    match rec.geom {
        GeomRecord::Instance {
            definition_index, ..
        } => Some(definition_index),
        GeomRecord::Plain(_) => None,
    }
}

/// 輪を閉じている配置を外す。どれを外すかは [`closing_references`] が決める。
fn break_cycles(definitions: &mut [DefinitionRecord]) -> Option<String> {
    let references: Vec<Vec<Reference>> = definitions
        .iter()
        .map(|def| {
            let contents = def.entities.iter().enumerate();
            contents
                .filter_map(|(at, e)| Some((at, referenced(e)?)))
                .collect()
        })
        .collect();
    let mut closing: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut targets = BTreeSet::new();
    for (def, (at, target)) in closing_references(&references) {
        closing.entry(def).or_default().insert(at);
        targets.insert(target);
    }
    if closing.is_empty() {
        return None;
    }

    for (def, gone) in &closing {
        remove_contents(&mut definitions[*def], gone);
    }
    let count: usize = closing.values().map(BTreeSet::len).sum();
    let name = |def: &usize| definitions[*def].name.as_str();
    let holders: Vec<&str> = closing.keys().map(name).collect();
    let removed: Vec<&str> = targets.iter().map(name).collect();
    Some(format!(
        "コンポーネント{}の中身が自分自身へ戻る入れ子になっていたので、\
         輪を作っていた{}の配置を {count} 件外しました。形を確かめてから保存し直してください",
        quoted_names(&holders),
        quoted_names(&removed)
    ))
}

/// 定義の中身から `gone` 番目を外す。束縛は中身を番号で指すので、詰めた後の番号に直す。
fn remove_contents(def: &mut DefinitionRecord, gone: &BTreeSet<usize>) {
    let mut kept = 0..;
    let new_index: Vec<Option<usize>> = (0..def.entities.len())
        .map(|at| {
            if gone.contains(&at) {
                None
            } else {
                kept.next()
            }
        })
        .collect();

    let mut keep = new_index.iter().map(Option::is_some);
    def.entities.retain(|_| keep.next().unwrap_or(true));
    def.bindings.retain_mut(|b| match new_index.get(b.entity) {
        Some(Some(index)) => {
            b.entity = *index;
            true
        }
        // 外した配置の束縛。
        Some(None) => false,
        // もともと指す先が無い束縛。直さずに残し、組み立てるときに断らせる。
        None => true,
    });
}

/// 使えない値の塗りを外す。塗りは絵の下地なので、1 つのために図面全体を開けなくするほうが困る。
fn drop_broken_hatches(
    definitions: &mut [DefinitionRecord],
    entities: &mut Vec<EntityRecord>,
) -> Option<String> {
    let reason = |rec: &EntityRecord| match &rec.geom {
        GeomRecord::Plain(Geometry::Hatch(h)) => h.validate_values().err(),
        _ => None,
    };
    let mut reasons = Vec::new();
    for def in definitions {
        let mut gone = BTreeSet::new();
        for (at, rec) in def.entities.iter().enumerate() {
            if let Some(why) = reason(rec) {
                gone.insert(at);
                reasons.push(why);
            }
        }
        if !gone.is_empty() {
            remove_contents(def, &gone);
        }
    }
    entities.retain(|rec| {
        let why = reason(rec);
        let is_ok = why.is_none();
        reasons.extend(why);
        is_ok
    });
    let first = reasons.first()?;
    Some(format!(
        "壊れた塗り {} 個を外しました（{first}）",
        reasons.len()
    ))
}

/// レイヤの番号が範囲外の図形を数える。レイヤ 0 に付け直すのは組み立てるとき。
fn missing_layers(definitions: &[DefinitionRecord], entities: &[EntityRecord]) -> Option<String> {
    let contents = definitions.iter().flat_map(|d| &d.entities);
    let count = entities
        .iter()
        .chain(contents)
        .filter(|e| e.layer_index.is_none())
        .count();
    (count > 0)
        .then(|| format!("無いレイヤに付いていた図形 {count} 個を、レイヤ 0 に付け直しました"))
}

/// 負の半径を、同じ形になる正の半径に直す（Issue #155）。
///
/// 負の半径の点は中心の反対側に来るので、円弧は角度も半周回す。角度が式で決まるなら、式に 180 度を足す。
///
/// 半径が式で決まるときは、式の値が使えない配置（0 以下・計算できない）にだけ、書いてある負の半径が出る。
/// どの配置でも式の値が出るなら符号だけを直し、どの配置でも出ないなら式の無いときと同じに直す。配置によって
/// 違うものは、どう直しても形の変わる配置があるので、直さずに知らせる（[`LEFT_NEGATIVE`]）。
fn negative_radii(
    definitions: &mut [DefinitionRecord],
    entities: &mut [EntityRecord],
) -> Vec<String> {
    let by_expr = radii_by_expr(definitions, entities);
    let mut found = Vec::new();
    for rec in entities {
        found.extend(repair_radius(rec, Vec::new(), RadiusFrom::Shape));
    }
    for (def_at, def) in definitions.iter_mut().enumerate() {
        let mut bound: BTreeMap<usize, Vec<&mut Binding>> = BTreeMap::new();
        for binding in &mut def.bindings {
            bound.entry(binding.entity).or_default().push(binding);
        }
        for (at, rec) in def.entities.iter_mut().enumerate() {
            let bindings = bound.remove(&at).unwrap_or_default();
            let from = by_expr.get(&(def_at, at)).copied();
            found.extend(repair_radius(
                rec,
                bindings,
                from.unwrap_or(RadiusFrom::Shape),
            ));
        }
    }
    let count = found.iter().filter(|r| **r == Repaired::Yes).count();
    let mut notes = Vec::new();
    if count > 0 {
        notes.push(format!(
            "{REPAIRED_NEGATIVE} {count} 個を、同じ形のまま正の半径に直しました"
        ));
    }
    if found.contains(&Repaired::No) {
        notes.push(LEFT_NEGATIVE.to_owned());
    }
    notes
}

/// 直すと形が変わるので、負の半径のまま残した円弧があるときの警告。
///
/// 直していないので、書いて読んでも同じ警告が出る。
pub const LEFT_NEGATIVE: &str =
    "式の付いた円弧に、半径が負の値のものがあります。直すと形が変わるので、\
     そのまま開きました。部品を編集して（EDITCOMP）、その円弧を描き直してください";

/// 負の半径を直したときの警告の、始まりの文。
const REPAIRED_NEGATIVE: &str = "半径が負の値だった円・円弧";

/// `warning` は、負の半径を直した・残したことだけを言うものか。
///
/// ymcad が書いた図面でも出る。残した円弧のある図面から一部だけを写すと、直せるようになることがあるため。
/// 貼り付けは、これでは断らない（コピーした部品が、いつまでも貼れなくなる）。
#[must_use]
pub fn is_about_negative_radius(warning: &str) -> bool {
    warning == LEFT_NEGATIVE || warning.starts_with(REPAIRED_NEGATIVE)
}

/// 円弧の半径に、何の値が出るか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum RadiusFrom {
    /// どの配置でも、書いてある値。
    Shape,
    /// どの配置でも、式の値。
    Expr,
    /// 配置によって違う。
    Either,
}

/// 負の半径を直したか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Repaired {
    Yes,
    /// 直すと形が変わるので、残した。
    No,
}

/// 半径に式の付いた、負の半径の円弧（定義の番号と、その中の番号）の半径に、何の値が出るか。
///
/// 部品のふつうの形（値を変えずに置いたもの）と、ファイルにある全部の配置で確かめる。
fn radii_by_expr(
    definitions: &[DefinitionRecord],
    entities: &[EntityRecord],
) -> BTreeMap<(usize, usize), RadiusFrom> {
    let mut exprs: BTreeMap<(usize, usize), Vec<&Expr>> = BTreeMap::new();
    for (at, def) in definitions.iter().enumerate() {
        for b in def.bindings.iter().filter(|b| b.slot == Slot::ArcR) {
            let geom = def.entities.get(b.entity).map(|rec| &rec.geom);
            if matches!(geom, Some(GeomRecord::Plain(Geometry::Arc(a))) if a.radius < 0.0) {
                exprs.entry((at, b.entity)).or_default().push(&b.expr);
            }
        }
    }
    if exprs.is_empty() {
        return BTreeMap::new();
    }
    let mut placed: BTreeMap<usize, Vec<&BTreeMap<String, Value>>> = BTreeMap::new();
    let inside = definitions.iter().flat_map(|def| &def.entities);
    for rec in entities.iter().chain(inside) {
        if let GeomRecord::Instance {
            definition_index,
            overrides,
            ..
        } = &rec.geom
        {
            if !overrides.is_empty() {
                placed.entry(*definition_index).or_default().push(overrides);
            }
        }
    }

    let unchanged = BTreeMap::new();
    let radius_from = |def: usize, exprs: &[&Expr]| {
        let mut definition = Definition::new(String::new(), Point2::ORIGIN, Vec::new());
        definition.params.clone_from(&definitions[def].params);
        let changed = placed.get(&def).into_iter().flatten().copied();
        let (mut by_expr, mut by_shape) = (false, false);
        for overrides in std::iter::once(&unchanged).chain(changed) {
            let env = definition.param_env(overrides);
            // [`Slot::apply`] と同じ決まり。
            let is_used = |e: &&Expr| matches!(eval(e, &env), Ok(Value::Number(r)) if r.is_finite() && r > 0.0);
            if exprs.iter().any(is_used) {
                by_expr = true;
            } else {
                by_shape = true;
            }
        }
        match (by_expr, by_shape) {
            (true, false) => RadiusFrom::Expr,
            (true, true) => RadiusFrom::Either,
            (false, _) => RadiusFrom::Shape,
        }
    };
    let found = exprs.into_iter();
    found
        .map(|((def, at), exprs)| ((def, at), radius_from(def, &exprs)))
        .collect()
}

/// 負の半径を直す。`bindings` は `rec` の値を決める式、`from` は半径に何の値が出るか。半径が負でなければ
/// `None`。
fn repair_radius(
    rec: &mut EntityRecord,
    bindings: Vec<&mut Binding>,
    from: RadiusFrom,
) -> Option<Repaired> {
    match &mut rec.geom {
        GeomRecord::Plain(Geometry::Circle(c)) if c.radius < 0.0 => c.radius = -c.radius,
        GeomRecord::Plain(Geometry::Arc(a)) if a.radius < 0.0 => {
            if from == RadiusFrom::Expr {
                a.radius = -a.radius;
                return Some(Repaired::Yes);
            }
            let is_angle = |b: &&mut Binding| matches!(b.slot, Slot::ArcStart | Slot::ArcEnd);
            let mut angles: Vec<_> = bindings.into_iter().filter(is_angle).collect();
            // 足すと 1 段深くなる。上限の段数の式に足すと、図面ごと開けなくなる。
            let is_deepest = |b: &&mut Binding| b.expr.nests_deeper_than(MAX_LEVELS - 1);
            if from == RadiusFrom::Either || angles.iter().any(is_deepest) {
                return Some(Repaired::No);
            }
            a.radius = -a.radius;
            a.start_angle = wrap_2pi(a.start_angle + PI);
            a.end_angle = wrap_2pi(a.end_angle + PI);
            for binding in &mut angles {
                let angle = std::mem::replace(&mut binding.expr, Expr::number(180.0));
                let half_turn = Expr::number(180.0);
                binding.expr = Expr::Binary(BinOp::Add, Box::new(angle), Box::new(half_turn));
            }
        }
        _ => return None,
    }
    Some(Repaired::Yes)
}

/// 同じ名前のグループが 2 つあれば、図形の所属を最初のほうへ寄せる。
///
/// 書き手は同じ名前を 2 つ書かない。手で作ったファイルでも開けるようにするためで、図形は失われない。
fn merge_same_named_groups(groups: &[String], entities: &mut [EntityRecord]) {
    let mut first: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, name) in groups.iter().enumerate() {
        first.entry(name).or_insert(index);
    }
    for rec in entities {
        if let Some(name) = rec.group_index.and_then(|index| groups.get(index)) {
            rec.group_index = first.get(name.as_str()).copied();
        }
    }
}
