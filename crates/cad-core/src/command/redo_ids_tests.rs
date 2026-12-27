//! 作るコマンドの網羅テスト: やり直しで、初回と同じ ID になること（ADR-0051）。
//!
//! **コマンドを足したら [`CREATING`] に足す。** 作らないコマンドなら、理由つきで [`OTHERS`] に載せる。
//! どちらにも無いと [`every_command_is_listed`] が落ちる。
//!
//! 図面の比べ方は [`state`]（`EditCtx` の `Debug`）。空いたスロットの並び・名前の索引・現在レイヤまで
//! 出るので、ID だけがずれていても、途中まで作った残りがあっても見つかる。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::*;
use crate::component::{Definition, DefinitionId, DefinitionTable, Placement};
use crate::entity::{Entity, EntityId, EntityStore, Geometry};
use crate::error::CadError;
use crate::geom::{Line, OffsetCorner, Point2, Polyline, Side, Vec2};
use crate::group::{Group, GroupId, GroupTable};
use crate::layer::{AciColor, Layer, LayerId, LayerTable};

// ---- 一覧 -------------------------------------------------------------------

/// 作るコマンド 1 つぶんの下ごしらえ。
struct Case {
    /// コマンドの型の名前（`impl Command for` の後ろ）。
    command: &'static str,
    /// 図面を下ごしらえして、まだ適用していないコマンドを返す。
    build: fn(&mut EditCtx<'_>) -> Box<dyn Command>,
}

/// 図形・レイヤ・グループ・コンポーネント定義のどれかを作るコマンド。
const CREATING: &[Case] = &[
    Case {
        command: "AddEntities",
        build: |_| Box::new(AddEntities::many("TEST", vec![line(0.0), line(1.0)])),
    },
    Case {
        command: "CopyEntities",
        build: |ctx| {
            let sources = two_lines(ctx);
            Box::new(CopyEntities::new("TEST", sources, Vec2::new(10.0, 0.0)))
        },
    },
    Case {
        command: "ArrayEntities",
        build: |ctx| {
            let sources = two_lines(ctx);
            let places = vec![
                Motion::shift(Vec2::new(10.0, 0.0)),
                Motion::turn(p(5.0, 5.0), 1.0),
            ];
            Box::new(ArrayEntities::new("TEST", sources, places))
        },
    },
    Case {
        command: "RotateCopyEntities",
        build: |ctx| {
            let sources = two_lines(ctx);
            Box::new(RotateCopyEntities::new("TEST", sources, p(5.0, 5.0), 1.0))
        },
    },
    Case {
        command: "ScaleCopyEntities",
        build: |ctx| {
            let sources = two_lines(ctx);
            Box::new(ScaleCopyEntities::new("TEST", sources, p(5.0, 5.0), 2.0))
        },
    },
    Case {
        command: "MirrorCopyEntities",
        build: |ctx| {
            let sources = two_lines(ctx);
            let axis = Line::new(p(5.0, 0.0), p(5.0, 1.0));
            Box::new(MirrorCopyEntities::new("TEST", sources, axis))
        },
    },
    Case {
        command: "ExplodeEntities",
        build: |ctx| {
            let rect = ctx.add_entity(Entity::new(
                Geometry::Polyline(Polyline::rectangle(p(0.0, 0.0), p(4.0, 3.0))),
                LayerId::ZERO,
            ));
            let (_, instance) = placed_component(ctx);
            Box::new(ExplodeEntities::new("TEST", vec![rect, instance]))
        },
    },
    Case {
        command: "OffsetEntities",
        build: |ctx| {
            let sources = two_lines(ctx).into_iter().map(|id| (id, Side::Left));
            Box::new(OffsetEntities::new(
                "TEST",
                sources.collect(),
                0.25,
                OffsetCorner::Sharp,
            ))
        },
    },
    Case {
        command: "TrimEntities",
        build: |ctx| {
            let target = ctx.add_entity(segment(p(0.0, 0.0), p(10.0, 0.0)));
            ctx.add_entity(segment(p(3.0, -1.0), p(3.0, 1.0)));
            ctx.add_entity(segment(p(7.0, -1.0), p(7.0, 1.0)));
            // 真ん中を抜くので 2 本になる。
            Box::new(TrimEntities::one("TEST", target, p(5.0, 0.0)))
        },
    },
    // 残りを全部新しい図形にして、元の図形は取り除く。
    Case {
        command: "TrimEntities",
        build: |ctx| {
            let target = ctx.add_entity(segment(p(0.0, 0.0), p(10.0, 0.0)));
            ctx.add_entity(segment(p(3.0, -1.0), p(3.0, 1.0)));
            ctx.add_entity(segment(p(7.0, -1.0), p(7.0, 1.0)));
            let cut = TrimEntities::one("TEST", target, p(5.0, 0.0));
            Box::new(cut.with_new_ids(vec![target]))
        },
    },
    Case {
        command: "ReplaceWithParts",
        build: |ctx| Box::new(halved(ctx)),
    },
    Case {
        command: "ReplaceWithParts",
        build: |ctx| Box::new(halved(ctx).with_new_ids()),
    },
    Case {
        command: "CornerEntities",
        build: |ctx| corner(ctx, CornerKind::Fillet { radius: 2.0 }),
    },
    Case {
        command: "CornerEntities",
        build: |ctx| corner(ctx, CornerKind::Chamfer { d1: 2.0, d2: 3.0 }),
    },
    Case {
        command: "CreateGroup",
        build: |ctx| {
            let targets = two_lines(ctx);
            Box::new(CreateGroup::new("TEST", "柱", targets))
        },
    },
    Case {
        command: "DefineComponent",
        build: |_| {
            Box::new(DefineComponent::new(
                "TEST",
                "窓",
                Point2::ORIGIN,
                vec![line(0.0)],
            ))
        },
    },
    Case {
        command: "InsertInstance",
        build: |ctx| {
            let (def, _) = placed_component(ctx);
            Box::new(InsertInstance::new("TEST", def, PLACED, LayerId::ZERO))
        },
    },
    Case {
        command: "EnterDefinitionEdit",
        build: |ctx| {
            let (_, instance) = placed_component(ctx);
            Box::new(EnterDefinitionEdit::new("TEST", instance))
        },
    },
    // 作るのではなく、入るときに外したインスタンスを元の ID に戻す。確かめることは同じ。
    Case {
        command: "ExitDefinitionEdit",
        build: |ctx| {
            let (_, instance) = placed_component(ctx);
            let entrance = (instance, ctx.entities().get(instance).cloned().unwrap());
            let mut enter = EnterDefinitionEdit::new("TEST", instance);
            enter.execute(ctx).unwrap();
            let members = enter.created().to_vec();
            let origins = (0..members.len()).map(Some).collect();
            Box::new(ExitDefinitionEdit::new("TEST", entrance, members, origins))
        },
    },
    Case {
        command: "AddLayer",
        build: |_| Box::new(AddLayer::new("壁", AciColor::RED)),
    },
    // 別の図面から。レイヤ・グループ・定義・図形を 1 つずつ以上作る。
    Case {
        command: "PasteEntities",
        build: |_| {
            let (source, ids) = drawing_with_everything();
            Box::new(PasteEntities::new("TEST", &source, &ids, Vec2::new(10.0, 0.0)).unwrap())
        },
    },
    // 子が作った物の巻き戻しと、子の順番。アプリの COMPONENT と同じ形。
    Case {
        command: "MacroCommand",
        build: |ctx| {
            let targets = two_lines(ctx);
            Box::new(MacroCommand::new(
                "TEST",
                vec![
                    Box::new(DefineComponent::new(
                        "TEST",
                        "窓",
                        Point2::ORIGIN,
                        vec![line(0.0)],
                    )),
                    Box::new(DeleteEntities::new("TEST", targets)),
                    Box::new(AddEntities::one("TEST", line(5.0))),
                ],
            ))
        },
    },
];

/// 上の一覧に載せないコマンドと、その理由。
const OTHERS: &[(&str, &[&str])] = &[
    (
        "既にある物の中身を変えるだけで、作らない",
        &[
            "AlignEntities",
            "ExtendEntities",
            "FollowDimensions",
            "MatchProperties",
            "JoinEntities",
            "MirrorEntities",
            "MoveEntities",
            "MoveEntitiesToLayer",
            "RenameLayer",
            "ReplaceGeometries",
            "RotateEntities",
            "ScaleEntities",
            "SetBinding",
            "SetDefinitionContents",
            "SetDefinitionParams",
            "SetDrawingSettings",
            "SetInstanceOverride",
            "SetLayerProperties",
            "SharpenCorners",
            "StretchEntities",
            "SwitchLayers",
        ],
    ),
    (
        "取り除くだけで、作らない（取り消しは元の ID に戻す）",
        &[
            "DeleteDefinition",
            "DeleteEntities",
            "DeleteLayer",
            "Ungroup",
        ],
    ),
    (
        "cad-app / cad-mcp にある。中に持つ作るコマンドを使い回すことを、それぞれのクレートのテストで確かめる",
        &["AddLayerWithLinetype", "InsertNewlyDefined", "PlaceInstance"],
    ),
];

// ---- 下ごしらえ ---------------------------------------------------------------

/// [`placed_component`] が置く位置。
const PLACED: Placement = Placement {
    origin: Point2 { x: 50.0, y: 20.0 },
    rotation: 0.0,
    scale: 2.0,
    flipped: false,
};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn segment(a: Point2, b: Point2) -> Entity {
    Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO)
}

fn line(x: f64) -> Entity {
    segment(p(x, 0.0), p(x, 1.0))
}

/// 線を 2 つに分けるコマンド。
fn halved(ctx: &mut EditCtx<'_>) -> ReplaceWithParts {
    let target = ctx.add_entity(segment(p(0.0, 0.0), p(10.0, 0.0)));
    let parts = [(0.0, 4.0), (4.0, 10.0)].map(|(a, b)| segment(p(a, 0.0), p(b, 0.0)).geom);
    ReplaceWithParts::new("TEST", target, parts.to_vec())
}

fn two_lines(ctx: &mut EditCtx<'_>) -> Vec<EntityId> {
    vec![ctx.add_entity(line(0.0)), ctx.add_entity(line(1.0))]
}

/// レイヤ・グループ・コンポーネントのある図面と、その図形。
fn drawing_with_everything() -> (crate::Document, Vec<EntityId>) {
    let mut doc = crate::Document::new();
    let mut run = |command: Box<dyn Command>| doc.apply(command).unwrap();
    run(Box::new(AddLayer::new("壁", AciColor::RED)));
    let lines = vec![line(0.0), line(1.0)];
    run(Box::new(DefineComponent::new(
        "TEST",
        "扉",
        Point2::ORIGIN,
        lines.clone(),
    )));
    run(Box::new(AddEntities::many("TEST", lines)));
    let def = doc.definitions().by_name("扉").unwrap();
    let wall = doc.layers().by_name("壁").unwrap();
    doc.apply(Box::new(InsertInstance::new("TEST", def, PLACED, wall)))
        .unwrap();
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("TEST", "組", ids.clone())))
        .unwrap();
    (doc, ids)
}

/// 中身が線 2 本のコンポーネントを作り、[`PLACED`] に 1 つ置く。
fn placed_component(ctx: &mut EditCtx<'_>) -> (DefinitionId, EntityId) {
    let mut define = DefineComponent::new("TEST", "扉", Point2::ORIGIN, vec![line(0.0), line(1.0)]);
    define.execute(ctx).unwrap();
    let def = define.created().unwrap();
    let mut insert = InsertInstance::new("TEST", def, PLACED, LayerId::ZERO);
    insert.execute(ctx).unwrap();
    (def, insert.created().unwrap())
}

fn corner(ctx: &mut EditCtx<'_>, kind: CornerKind) -> Box<dyn Command> {
    let first = ctx.add_entity(segment(p(0.0, 0.0), p(10.0, 0.0)));
    let second = ctx.add_entity(segment(p(0.0, 0.0), p(0.0, 10.0)));
    Box::new(CornerEntities::new(
        "TEST",
        first,
        second,
        p(8.0, 0.0),
        p(0.0, 8.0),
        kind,
    ))
}

// ---- 図面の見方 ---------------------------------------------------------------

/// `EditCtx` の持ち主。
#[derive(Default)]
struct Parts {
    entities: EntityStore,
    layers: LayerTable,
    groups: GroupTable,
    definitions: DefinitionTable,
}

impl Parts {
    fn ctx(&mut self) -> EditCtx<'_> {
        EditCtx::new(
            &mut self.entities,
            &mut self.layers,
            &mut self.groups,
            &mut self.definitions,
        )
    }
}

/// 図面の中身のすべて（モジュールドキュメント）。
fn state(ctx: &EditCtx<'_>) -> String {
    format!("{ctx:?}")
}

/// 図面にある物の ID。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Id {
    Entity(EntityId),
    Layer(LayerId),
    Group(GroupId),
    Definition(DefinitionId),
}

fn ids(ctx: &EditCtx<'_>) -> Vec<Id> {
    let entities = ctx.entities().ids().map(Id::Entity);
    let layers = ctx.layers().iter().map(|(id, _)| Id::Layer(id));
    let groups = ctx.groups().iter().map(|(id, _)| Id::Group(id));
    let definitions = ctx.definitions().iter().map(|(id, _)| Id::Definition(id));
    entities
        .chain(layers)
        .chain(groups)
        .chain(definitions)
        .collect()
}

/// いまの図面にあって `before` に無い ID。
fn made_since(ctx: &EditCtx<'_>, before: &[Id]) -> Vec<Id> {
    ids(ctx)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect()
}

/// 作られた物を ID で指す、後のコマンド。
fn later_command(id: Id) -> Box<dyn Command> {
    match id {
        Id::Entity(id) => Box::new(MoveEntities::new("LATER", vec![id], Vec2::new(1.0, 2.0))),
        Id::Layer(id) => {
            let mut on_the_layer = line(3.0);
            on_the_layer.layer = id;
            Box::new(AddEntities::one("LATER", on_the_layer))
        }
        Id::Group(id) => Box::new(Ungroup::new("LATER", id)),
        Id::Definition(id) => Box::new(InsertInstance::new("LATER", id, PLACED, LayerId::ZERO)),
    }
}

/// `id` のスロットを、関係の無い物で埋める。
fn occupy(ctx: &mut EditCtx<'_>, id: Id) {
    let far = segment(p(900.0, 900.0), p(901.0, 900.0));
    match id {
        Id::Entity(id) => ctx.restore_entity(id, far),
        Id::Layer(id) => ctx.restore_layer(id, Layer::new("無関係", AciColor::WHITE)),
        Id::Group(id) => ctx.restore_group(id, Group::new("無関係")),
        Id::Definition(id) => {
            ctx.restore_definition(id, Definition::new("無関係", Point2::ORIGIN, vec![far]))
        }
    }
    .expect("取り消した後のスロットは空いているはず");
}

/// [`occupy`] で埋めた物を取り除く。
fn vacate(ctx: &mut EditCtx<'_>, id: Id) {
    match id {
        Id::Entity(id) => ctx.remove_entity(id).map(drop),
        Id::Layer(id) => ctx.remove_layer(id).map(drop),
        Id::Group(id) => ctx.remove_group(id).map(drop),
        Id::Definition(id) => ctx.remove_definition(id).map(drop),
    }
    .expect("埋めた物があるはず");
}

/// 全部のケースを確かめてから、落ちたものをまとめて出す（1 つ目で止めない）。
fn check_all(check: impl Fn(&Case) -> Result<(), String>) {
    let failed: Vec<String> = CREATING
        .iter()
        .filter_map(|case| {
            check(case)
                .err()
                .map(|why| format!("- {}: {why}", case.command))
        })
        .collect();
    assert!(failed.is_empty(), "\n{}", failed.join("\n"));
}

// ---- テスト -------------------------------------------------------------------

/// 適用 → 作った物を指す後のコマンド → 全部取り消し → 全部やり直し。何周しても ID まで同じになること。
#[test]
fn redo_recreates_everything_with_the_same_ids() {
    check_all(|case| {
        let mut parts = Parts::default();
        let mut ctx = parts.ctx();
        let mut cmd = (case.build)(&mut ctx);
        let before = ids(&ctx);

        cmd.execute(&mut ctx).map_err(|e| format!("初回: {e}"))?;
        let made = made_since(&ctx, &before);
        if made.is_empty() {
            return Err("何も作っていない（一覧か下ごしらえの間違い）".to_owned());
        }
        let mut later: Vec<_> = made.iter().map(|id| later_command(*id)).collect();
        for c in &mut later {
            c.execute(&mut ctx).map_err(|e| format!("後の初回: {e}"))?;
        }
        let end = state(&ctx);

        for round in 1..=3 {
            for c in later.iter_mut().rev() {
                c.undo(&mut ctx)
                    .map_err(|e| format!("{round} 周目、後のコマンドの取り消し: {e}"))?;
            }
            // 後のコマンドが使って空いたスロットも入った状態。やり直しでここへ戻るはず。
            let applied = state(&ctx);
            cmd.undo(&mut ctx)
                .map_err(|e| format!("{round} 周目の取り消し: {e}"))?;
            let left = made_since(&ctx, &before);
            if !left.is_empty() {
                return Err(format!("{round} 周目の取り消しで残った: {left:?}"));
            }

            cmd.execute(&mut ctx)
                .map_err(|e| format!("{round} 周目のやり直し: {e}"))?;
            let again = made_since(&ctx, &before);
            if again != made {
                return Err(format!(
                    "{round} 周目で ID が変わった: 初回 {made:?} / やり直し {again:?}"
                ));
            }
            if state(&ctx) != applied {
                return Err(format!(
                    "{round} 周目のやり直しで、取り消す前の図面に戻らない"
                ));
            }
            for c in &mut later {
                c.execute(&mut ctx)
                    .map_err(|e| format!("{round} 周目、作った物を指すコマンドのやり直し: {e}"))?;
            }
            if state(&ctx) != end {
                return Err(format!(
                    "{round} 周目、後のコマンドまでやり直した図面が違う"
                ));
            }
        }
        Ok(())
    });
}

/// やり直しの戻し先が埋まっていたら、**何も変えずに**失敗すること。空けば、また同じ ID でやり直せること。
///
/// スロットは再利用しないので実際には起きない。それでも `Command` の約束（全部成功するか、何も変えずに
/// 失敗するか）を守る。作る物の 1 つずつについて、そこだけを埋めて確かめる（途中まで作った分の巻き戻し）。
#[test]
fn redo_into_an_occupied_slot_fails_without_changing_anything() {
    check_all(|case| {
        // 作られる物の数を先に知る。
        let made = {
            let mut parts = Parts::default();
            let mut ctx = parts.ctx();
            let mut cmd = (case.build)(&mut ctx);
            let before = ids(&ctx);
            cmd.execute(&mut ctx).map_err(|e| format!("初回: {e}"))?;
            made_since(&ctx, &before)
        };

        for (k, blocked) in made.iter().enumerate() {
            let mut parts = Parts::default();
            let mut ctx = parts.ctx();
            let mut cmd = (case.build)(&mut ctx);
            cmd.execute(&mut ctx).unwrap();
            let applied = state(&ctx);
            cmd.undo(&mut ctx).unwrap();

            occupy(&mut ctx, *blocked);
            let before = state(&ctx);
            let redone = cmd.execute(&mut ctx);
            if redone != Err(CadError::SlotOccupied) {
                return Err(format!("{k} 番目が埋まっているのに {redone:?}"));
            }
            if state(&ctx) != before {
                return Err(format!(
                    "{k} 番目が埋まっていて失敗したのに、図面が変わった"
                ));
            }

            vacate(&mut ctx, *blocked);
            cmd.execute(&mut ctx)
                .map_err(|e| format!("{k} 番目を空けた後のやり直し: {e}"))?;
            if state(&ctx) != applied {
                return Err(format!("{k} 番目を空けた後のやり直しが、初回と違う"));
            }
        }
        Ok(())
    });
}

/// すべてのコマンドが [`CREATING`] か [`OTHERS`] に載っていること。
///
/// 契約（[`Command`]）は cad-core のものなので、cad-app と cad-mcp のコマンドもここで見る。
#[test]
fn every_command_is_listed() {
    let in_source = commands_in_source();
    let creating: BTreeSet<&str> = CREATING.iter().map(|c| c.command).collect();
    let others: BTreeSet<&str> = OTHERS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();

    let unlisted: Vec<&String> = in_source
        .keys()
        .filter(|name| !creating.contains(name.as_str()) && !others.contains(name.as_str()))
        .collect();
    assert!(
        unlisted.is_empty(),
        "一覧に無いコマンド: {unlisted:?}\n\
         図形・レイヤ・グループ・定義を作るなら CREATING に、作らないなら理由つきで OTHERS に足すこと。\n\
         やり直しで新しい ID を振ると、後のコマンドのやり直しが失敗して作業が消える（ADR-0051）"
    );

    let gone: Vec<&&str> = creating
        .iter()
        .chain(&others)
        .filter(|name| !in_source.contains_key(**name))
        .collect();
    assert!(gone.is_empty(), "一覧にあるが、もう無いコマンド: {gone:?}");

    let wrong: Vec<&&str> = others.iter().filter(|name| in_source[**name]).collect();
    assert!(
        wrong.is_empty(),
        "`Created` を持つ（= 作る）のに OTHERS にある: {wrong:?}"
    );
}

/// `crates/` の本番のソースで `Command` を実装している型。値は、その型が `Created` を持っているか。
///
/// 本番の `impl` は行頭から始まる（テストの中のものは字下げされている。rustfmt が揃える）。
fn commands_in_source() -> BTreeMap<String, bool> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ の下にあるはず");
    let mut files = Vec::new();
    for krate in std::fs::read_dir(crates).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }

    let mut found = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for line in text.lines().filter(|l| l.starts_with("impl")) {
            let Some((_, rest)) = line.split_once("Command for ") else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let creates = struct_body(&text, &name).contains("Created<");
            found.insert(name, creates);
        }
    }
    assert!(
        found.len() > 30,
        "走査が働いていない（{} 個しか見つからない）",
        found.len()
    );
    found
}

/// `dir` の下の `.rs`。テストだけのファイル（`tests.rs`・`*_tests.rs` とその下）は除く。
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        if stem == "tests" || stem.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `struct 名前 {` から行頭の `}` までの本文。
fn struct_body<'a>(text: &'a str, name: &str) -> &'a str {
    let head = format!("struct {name} {{\n");
    let Some(start) = text.find(&head) else {
        return "";
    };
    let body = &text[start + head.len()..];
    body.split("\n}").next().unwrap_or(body)
}
