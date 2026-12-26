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
//! | 円・円弧の半径が負 | 同じ形になる、正の半径に直す |
//!
//! それ以外（途中で切れている、未知のタグ、定義の番号が範囲外、など）は今までどおり断る。
//! 何が書いてあったのか分からないので、違う図面を黙って見せることになる。
//!
//! 組み立てる前の記録（ファイル内の番号のまま）を直すので、図面に入るのは初めから成り立つものだけ。

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use super::{DefinitionRecord, EntityRecord, GeomRecord};
use crate::component::Slot;
use crate::error::quoted_names;
use crate::geom::tolerance::wrap_2pi;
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
/// 負の半径の点は中心の反対側に来るので、円弧は角度も半周回す。半径か角度が式で決まる中身の円弧は、
/// 片方だけを直すと形が変わるので触らず、残したことを知らせる。
fn negative_radii(
    definitions: &mut [DefinitionRecord],
    entities: &mut [EntityRecord],
) -> Vec<String> {
    let (mut count, mut left) = (0, 0);
    let mut repair = |rec: &mut EntityRecord, is_bound: bool| match &mut rec.geom {
        GeomRecord::Plain(Geometry::Circle(c)) if c.radius < 0.0 => {
            c.radius = -c.radius;
            count += 1;
        }
        GeomRecord::Plain(Geometry::Arc(a)) if a.radius < 0.0 && is_bound => left += 1,
        GeomRecord::Plain(Geometry::Arc(a)) if a.radius < 0.0 => {
            a.radius = -a.radius;
            a.start_angle = wrap_2pi(a.start_angle + PI);
            a.end_angle = wrap_2pi(a.end_angle + PI);
            count += 1;
        }
        _ => {}
    };
    for rec in entities {
        repair(rec, false);
    }
    for def in definitions {
        let shapes = |slot| matches!(slot, Slot::ArcR | Slot::ArcStart | Slot::ArcEnd);
        let bindings = def.bindings.iter().filter(|b| shapes(b.slot));
        let bound: BTreeSet<usize> = bindings.map(|b| b.entity).collect();
        for (at, rec) in def.entities.iter_mut().enumerate() {
            repair(rec, bound.contains(&at));
        }
    }
    let mut warnings = Vec::new();
    if count > 0 {
        warnings.push(format!(
            "半径が負の値だった円・円弧 {count} 個を、同じ形のまま正の半径に直しました"
        ));
    }
    if left > 0 {
        warnings.push(format!(
            "コンポーネントの中の、半径が負の値の円弧 {left} 個は、半径か角度が式で決まるので直していません。\
             コンポーネントを編集して、形を確かめてください"
        ));
    }
    warnings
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
