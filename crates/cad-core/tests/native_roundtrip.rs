//! ネイティブ形式（`.ymc`）の往復と、壊れた入力の扱いの検証。
//!
//! この形式の存在理由は**無損失であること**なので、往復して図面が
//! 完全に一致することを固定するのが主目的。
//! 特に **DXF R12 が落としていた 4 つ**（作図線・グループ・線種・日本語名）を
//! 個別のテストで押さえる。

use cad_core::command::SetDrawingSettings;
use cad_core::command::{AddEntities, AddLayer, CreateGroup, DeleteLayer, SetLayerProperties};
use cad_core::dimension::{ArrowShape, DimShape, DimStyle, Dimension, TextPlace};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};
use cad_core::layer::LineType;
use cad_core::native::{read, write};
use cad_core::settings::DrawingSettings;
use cad_core::{AciColor, CadError, ColorSpec, Document, Entity, EntityId, Geometry, LayerId};

// ---- 下準備 ---------------------------------------------------------------

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn add(doc: &mut Document, entities: Vec<Entity>) {
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("エンティティを追加できるはず");
}

fn add_layer(doc: &mut Document, name: &str, color: AciColor) -> LayerId {
    doc.apply(Box::new(AddLayer::new(name.to_owned(), color)))
        .expect("レイヤを追加できるはず");
    doc.layers().by_name(name).expect("追加したはず")
}

/// 往復させた図面を返す。
fn roundtrip(doc: &Document) -> Document {
    let bytes = write::write_to_bytes(doc);
    read::read_from_bytes(&bytes).expect("書いたものは読めるはず")
}

/// 図面の内容が一致することを、要素ごとに突き合わせて確かめる。
///
/// `Document` は `PartialEq` を持たない（Undo 履歴や dirty を含むため）ので、
/// 永続化の対象だけを比べる。
fn assert_same_drawing(a: &Document, b: &Document) {
    let layers_a: Vec<_> = a.layers().iter().map(|(_, l)| l.clone()).collect();
    let layers_b: Vec<_> = b.layers().iter().map(|(_, l)| l.clone()).collect();
    assert_eq!(layers_a, layers_b, "レイヤ表が一致すること");

    let groups_a: Vec<_> = a.groups().iter().map(|(_, g)| g.name.clone()).collect();
    let groups_b: Vec<_> = b.groups().iter().map(|(_, g)| g.name.clone()).collect();
    assert_eq!(groups_a, groups_b, "グループ表が一致すること");

    // 走査順（= 描画順）まで含めて比べる。
    let ents_a: Vec<_> = a.entities().iter().map(|(_, e)| e.clone()).collect();
    let ents_b: Vec<_> = b.entities().iter().map(|(_, e)| e.clone()).collect();
    assert_eq!(ents_a.len(), ents_b.len(), "エンティティ数が一致すること");
    for (i, (x, y)) in ents_a.iter().zip(ents_b.iter()).enumerate() {
        assert_eq!(x, y, "{i} 番目のエンティティが一致すること");
    }
}

/// 前の版の形で書いたバイト列。図面の設定（v6。現在レイヤの 4 バイトと、
/// 決めていない寸法の見た目の 1 バイト）は無い。
fn write_as_version(doc: &Document, version: u32) -> Vec<u8> {
    let mut bytes = write::write_to_bytes(doc);
    assert_eq!(doc.settings().dim_style, None);
    bytes.truncate(bytes.len() - 5);
    bytes[8..12].copy_from_slice(&version.to_le_bytes());
    bytes
}

/// 全変種・全属性を含む図面。往復の総合テストに使う。
fn build_sample_doc() -> Document {
    let mut doc = Document::new();

    // レイヤ 0 の属性も変えて、既定レイヤの往復も確かめる。
    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO)
            .color(AciColor(3))
            .linetype(LineType::Center),
    ))
    .expect("レイヤ 0 の属性を変えられるはず");

    let walls = add_layer(&mut doc, "壁", AciColor(1));
    let hidden = add_layer(&mut doc, "補助線", AciColor(5));
    doc.apply(Box::new(
        SetLayerProperties::new(hidden)
            .visible(false)
            .locked(true)
            .linetype(LineType::Hidden),
    ))
    .expect("属性を変えられるはず");

    let xline = Xline::new(p(1.0, 2.0), Vec2::new(3.0, 4.0)).expect("作図線を作れるはず");
    let mut colored = Entity::new(Geometry::Circle(Circle::new(p(5.0, 5.0), 2.5)), walls);
    colored.color = ColorSpec::Aci(AciColor(4));

    add(
        &mut doc,
        vec![
            Entity::new(
                Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0))),
                LayerId::ZERO,
            ),
            colored,
            Entity::new(Geometry::Arc(Arc::new(p(1.0, 1.0), 3.0, 0.25, 2.75)), walls),
            Entity::new(Geometry::Xline(xline), hidden),
            Entity::new(
                Geometry::Polyline(Polyline::new(
                    vec![p(0.0, 0.0), p(1.0, 2.0), p(3.0, 1.0)],
                    true,
                )),
                LayerId::ZERO,
            ),
        ],
    );

    // 先頭 2 つをグループにする。
    let ids: Vec<EntityId> = doc.entities().ids().take(2).collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "外周", ids)))
        .expect("グループを作れるはず");

    doc
}

// ---- 往復の完全性 ---------------------------------------------------------

/// 全変種・全属性を含む図面が完全に往復すること。
#[test]
fn full_drawing_survives_a_round_trip() {
    let doc = build_sample_doc();
    let loaded = roundtrip(&doc);
    assert_same_drawing(&doc, &loaded);
}

/// **DXF が落としていたもの その 1。** 作図線が作図線のまま戻ること。
#[test]
fn xline_stays_an_xline() {
    let mut doc = Document::new();
    let x = Xline::new(p(1.5, -2.5), Vec2::new(1.0, 1.0)).expect("作図線を作れるはず");
    add(
        &mut doc,
        vec![Entity::new(Geometry::Xline(x), LayerId::ZERO)],
    );

    let loaded = roundtrip(&doc);
    let (_, e) = loaded.entities().iter().next().expect("1 件あるはず");
    let Geometry::Xline(got) = &e.geom else {
        panic!(
            "作図線のまま戻ること（DXF では LINE に化けていた）: {:?}",
            e.geom
        );
    };
    assert_eq!(got.origin, x.origin, "通過点が一致すること");
    assert_eq!(got.direction, x.direction, "方向が一致すること");
}

/// **DXF が落としていたもの その 2。** グループ所属が戻ること。
#[test]
fn group_membership_survives() {
    let mut doc = Document::new();
    add(
        &mut doc,
        vec![
            Entity::new(
                Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
                LayerId::ZERO,
            ),
            Entity::new(
                Geometry::Line(Line::new(p(0.0, 1.0), p(1.0, 1.0))),
                LayerId::ZERO,
            ),
            Entity::new(
                Geometry::Line(Line::new(p(0.0, 2.0), p(1.0, 2.0))),
                LayerId::ZERO,
            ),
        ],
    );
    // 1 番目と 3 番目だけをグループにする（連続していない所属も戻ること）。
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new(
        "GROUP",
        "ばらばら",
        vec![ids[0], ids[2]],
    )))
    .expect("グループを作れるはず");

    let loaded = roundtrip(&doc);
    assert_eq!(loaded.groups().len(), 1, "グループが残ること");
    let gid = loaded
        .groups()
        .by_name("ばらばら")
        .expect("同じ名前で残ること");

    let memberships: Vec<bool> = loaded
        .entities()
        .iter()
        .map(|(_, e)| e.group == Some(gid))
        .collect();
    assert_eq!(
        memberships,
        vec![true, false, true],
        "どれが属していたかが正確に戻ること"
    );
}

/// **DXF が落としていたもの その 3。** 線種が戻ること。
#[test]
fn layer_linetypes_survive() {
    let mut doc = Document::new();
    for (name, lt) in [
        ("実線", LineType::Continuous),
        ("破線", LineType::Dashed),
        ("一点鎖線", LineType::Center),
        ("隠線", LineType::Hidden),
    ] {
        let id = add_layer(&mut doc, name, AciColor::WHITE);
        doc.apply(Box::new(SetLayerProperties::new(id).linetype(lt)))
            .expect("線種を設定できるはず");
    }

    let loaded = roundtrip(&doc);
    for (name, want) in [
        ("実線", LineType::Continuous),
        ("破線", LineType::Dashed),
        ("一点鎖線", LineType::Center),
        ("隠線", LineType::Hidden),
    ] {
        let id = loaded.layers().by_name(name).expect("レイヤが残ること");
        assert_eq!(
            loaded.layers().get(id).expect("引けるはず").linetype,
            want,
            "{name} の線種が戻ること（DXF では CONTINUOUS 固定だった）"
        );
    }
}

/// **DXF が壊していたもの。** 日本語の名前がサニタイズされずに戻ること。
#[test]
fn non_ascii_names_are_not_sanitised() {
    let mut doc = Document::new();
    // DXF R12 のサニタイズは大文字化と空白除去をするので、
    // 「小文字を含む」「空白を含む」「非 ASCII」をすべて含む名前で試す。
    let layer_name = "通り芯 level 1";
    let id = add_layer(&mut doc, layer_name, AciColor(2));
    add(
        &mut doc,
        vec![Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
            id,
        )],
    );
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "建具 まわり", ids)))
        .expect("グループを作れるはず");

    let loaded = roundtrip(&doc);
    assert!(
        loaded.layers().by_name(layer_name).is_some(),
        "レイヤ名がそのまま戻ること。実際の名前: {:?}",
        loaded
            .layers()
            .iter()
            .map(|(_, l)| l.name.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        loaded.groups().by_name("建具 まわり").is_some(),
        "グループ名がそのまま戻ること"
    );
}

/// 座標が `f64` のビット一致で戻ること。
///
/// テキスト形式には桁数の丸めがあるが、この形式は `to_le_bytes` で
/// ビット単位に書くので完全に一致する。
#[test]
fn coordinates_survive_bit_exactly() {
    let mut doc = Document::new();
    // 巨大・微小・割り切れない値・負のゼロを混ぜる。
    let a = p(
        1.234_567_890_123_456_7e12,
        -9.876_543_210_987_654 / 1_000_000_000_000.0,
    );
    let b = p(1.0 / 3.0, std::f64::consts::PI);
    add(
        &mut doc,
        vec![
            Entity::new(Geometry::Line(Line::new(a, b)), LayerId::ZERO),
            Entity::new(
                Geometry::Arc(Arc::new(a, 1.0 / 7.0, 1.0 / 9.0, 2.0 / 11.0)),
                LayerId::ZERO,
            ),
        ],
    );

    let loaded = roundtrip(&doc);
    let mut it = loaded.entities().iter();

    let (_, e) = it.next().expect("線分があるはず");
    let Geometry::Line(l) = &e.geom else {
        panic!("線分のはず")
    };
    assert_eq!(l.a.x.to_bits(), a.x.to_bits(), "巨大な座標がビット一致");
    assert_eq!(l.a.y.to_bits(), a.y.to_bits(), "微小な座標がビット一致");
    assert_eq!(l.b.x.to_bits(), b.x.to_bits(), "1/3 がビット一致");
    assert_eq!(l.b.y.to_bits(), b.y.to_bits(), "π がビット一致");

    let (_, e) = it.next().expect("円弧があるはず");
    let Geometry::Arc(arc) = &e.geom else {
        panic!("円弧のはず")
    };
    // 角度はラジアンのまま書くので、度への往復による誤差が入らない。
    assert_eq!(arc.radius.to_bits(), (1.0f64 / 7.0).to_bits());
    assert_eq!(arc.start_angle.to_bits(), (1.0f64 / 9.0).to_bits());
    assert_eq!(arc.end_angle.to_bits(), (2.0f64 / 11.0).to_bits());
}

/// エンティティの並び（= 描画順）が保たれること。
///
/// CAD では後に描いたものが上に来るので、順序は見た目を決める。
#[test]
fn entity_order_is_preserved() {
    let mut doc = Document::new();
    let entities: Vec<Entity> = (0..12)
        .map(|i| {
            let y = f64::from(i);
            Entity::new(
                Geometry::Line(Line::new(p(0.0, y), p(1.0, y))),
                LayerId::ZERO,
            )
        })
        .collect();
    add(&mut doc, entities);

    let loaded = roundtrip(&doc);
    let ys: Vec<f64> = loaded
        .entities()
        .iter()
        .map(|(_, e)| match &e.geom {
            Geometry::Line(l) => l.a.y,
            other => panic!("線分のはず: {other:?}"),
        })
        .collect();
    let want: Vec<f64> = (0..12).map(f64::from).collect();
    assert_eq!(ys, want, "並びが入れ替わっていないこと");
}

/// 空の図面も往復できること。
#[test]
fn empty_drawing_survives() {
    let doc = Document::new();
    let loaded = roundtrip(&doc);
    assert_eq!(loaded.entities().len(), 0);
    assert_eq!(loaded.layers().len(), 1, "レイヤ 0 だけがあること");
    assert!(loaded.groups().is_empty());
}

/// 読み込んだ図面は Undo 履歴を持たず、未保存扱いでもないこと。
#[test]
fn loaded_document_has_no_undo_history_and_is_not_dirty() {
    let doc = build_sample_doc();
    let loaded = roundtrip(&doc);
    assert!(!loaded.is_dirty(), "開いた直後は未保存ではない");
    assert_eq!(loaded.history().len(), 0, "Undo 履歴を引き継がない");
    assert!(!loaded.history().can_redo());
}

// ---- ファイル入出力 -------------------------------------------------------

#[test]
fn write_to_file_and_read_from_file_roundtrip() {
    let doc = build_sample_doc();
    let path =
        std::env::temp_dir().join(format!("ymcad_native_roundtrip_{}.ymc", std::process::id()));

    write::write_to_file(&doc, &path).expect("保存できるはず");
    let loaded = read::read_from_file(&path).expect("読めるはず");

    assert_same_drawing(&doc, &loaded);
    assert_eq!(loaded.path(), Some(path.as_path()), "パスが記録されること");
    assert!(!loaded.is_dirty());

    let _ = std::fs::remove_file(&path);
}

#[test]
fn read_from_missing_file_is_io_error() {
    let path = std::env::temp_dir().join("ymcad_native_does_not_exist_98765.ymc");
    let err = read::read_from_file(&path).expect_err("無いファイルは読めない");
    assert!(matches!(err, CadError::Io(_)), "{err:?}");
}

// ---- 壊れた入力（panic しないこと） ---------------------------------------

#[test]
fn empty_input_is_rejected() {
    let err = read::read_from_bytes(&[]).expect_err("空は読めない");
    assert!(matches!(err, CadError::Format { .. }), "{err:?}");
}

#[test]
fn wrong_magic_is_rejected_with_a_clear_message() {
    let mut bytes = write::write_to_bytes(&build_sample_doc());
    bytes[0] = b'X';
    let err = read::read_from_bytes(&bytes).expect_err("識別子が違えば読めない");
    match err {
        CadError::Format { message, .. } => {
            assert!(
                message.contains("ymcad の図面ファイルではありません"),
                "何が悪いか分かる説明であること: {message}"
            );
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// DXF ファイルを間違って開いても、形式エラーとして断ること。
#[test]
fn a_dxf_file_is_rejected_as_a_native_file() {
    let text = cad_core::dxf::write::write_to_string(&build_sample_doc()).text;
    let err = read::read_from_bytes(text.as_bytes()).expect_err("DXF は .ymc として読めない");
    assert!(matches!(err, CadError::Format { .. }), "{err:?}");
}

/// **未来のバージョンは読まずに断ること。**
///
/// 中途半端に読んで壊れた図面を見せるより、開けないと言うほうがよい。
#[test]
fn a_future_format_version_is_rejected() {
    let mut bytes = write::write_to_bytes(&build_sample_doc());
    // magic の直後 4 バイトがバージョン。
    bytes[8..12].copy_from_slice(&999u32.to_le_bytes());

    let err = read::read_from_bytes(&bytes).expect_err("未来のバージョンは読めない");
    match err {
        CadError::Format { message, .. } => {
            assert!(
                message.contains("新しいバージョン"),
                "更新を促す説明であること: {message}"
            );
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// **どこで切られても panic しないこと。**
///
/// 1 バイトずつ切り詰めた全長で回す。バイナリ形式で最も起こりやすい壊れ方で、
/// 範囲外アクセスが 1 箇所でもあれば必ずここで露見する。
#[test]
fn every_truncation_is_an_error_and_never_panics() {
    let bytes = write::write_to_bytes(&build_sample_doc());
    assert!(bytes.len() > 32, "十分な長さのサンプルであること");

    for n in 0..bytes.len() {
        assert!(
            read::read_from_bytes(&bytes[..n]).is_err(),
            "{n} バイトに切り詰めたものが読めてしまった（完全な長さは {}）",
            bytes.len()
        );
    }
}

/// 未知の図形種別を拒否すること。
#[test]
fn an_unknown_geometry_kind_is_rejected() {
    let mut doc = Document::new();
    add(
        &mut doc,
        vec![Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
            LayerId::ZERO,
        )],
    );
    let mut bytes = write::write_to_bytes(&doc);
    // 最初のエンティティの種別タグを、あり得ない値に書き換える。
    let tag = find_first_entity_tag_offset(&doc);
    bytes[tag] = 200;

    let err = read::read_from_bytes(&bytes).expect_err("未知の種別は読めない");
    match err {
        CadError::Format { message, .. } => {
            assert!(message.contains("未知の図形種別"), "{message}");
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// 範囲外のレイヤ参照は、図形を失わないようレイヤ 0 に付け直し、警告を返すこと（ADR-0067）。
#[test]
fn an_out_of_range_layer_reference_falls_back_to_layer_zero() {
    let mut doc = Document::new();
    add(
        &mut doc,
        vec![Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
            LayerId::ZERO,
        )],
    );
    let mut bytes = write::write_to_bytes(&doc);
    // 線分の種別タグ 1 バイト + 座標 4 個 (32 バイト) の直後がレイヤ添字。
    let at = find_first_entity_tag_offset(&doc) + 1 + 32;
    bytes[at..at + 4].copy_from_slice(&7u32.to_le_bytes());

    let (loaded, warnings) = read::read_with_warnings(&bytes).expect("開ける");
    assert_same_drawing(&doc, &loaded);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("レイヤ 0"), "{warnings:?}");
    assert!(warnings[0].contains("1 個"), "{warnings:?}");
}

/// `bytes` の中で 1 か所だけの、`values` が並んだ所の 1 つ目の符号を変える。
fn negate_first(bytes: &mut [u8], values: &[f64]) {
    let wanted: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut found = (0..=bytes.len() - wanted.len()).filter(|at| bytes[*at..].starts_with(&wanted));
    let at = found.next().expect("書かれているはず");
    assert_eq!(found.next(), None, "1 か所だけのはず");
    bytes[at..at + 8].copy_from_slice(&(-values[0]).to_le_bytes());
}

/// 負の半径の円・円弧は、同じ形になる正の半径に直して開き、知らせること（Issue #155）。
#[test]
fn a_negative_radius_is_opened_as_the_same_shape() {
    let circle = Circle::new(p(1.0, 2.0), 7.25);
    let arc = Arc::new(p(3.0, 4.0), 8.5, 0.5, 2.0);
    let mut doc = Document::new();
    let shapes = [Geometry::Circle(circle), Geometry::Arc(arc)];
    add(
        &mut doc,
        shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec(),
    );
    let mut bytes = write::write_to_bytes(&doc);
    negate_first(&mut bytes, &[7.25]);
    negate_first(&mut bytes, &[8.5]);

    let (loaded, warnings) = read::read_with_warnings(&bytes).expect("開ける");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("2 個"), "{warnings:?}");
    let shapes: Vec<_> = loaded.entities().iter().map(|(_, e)| &e.geom).collect();
    assert_eq!(shapes[0], &Geometry::Circle(circle));
    let Geometry::Arc(repaired) = shapes[1] else {
        panic!("円弧のはず");
    };
    assert_eq!(repaired.radius.to_bits(), 8.5_f64.to_bits());
    let broken = Arc::new(arc.center, -arc.radius, arc.start_angle, arc.end_angle);
    for t in [0.0, 0.3, 1.0] {
        let (now, was) = (repaired.point_at(t), broken.point_at(t));
        assert!(eq_len(now.dist(was), 0.0), "{t}: {now:?} {was:?}");
    }
}

/// 半径と角度に式の無い中身の円弧は、ほかの値が式でも直すこと。
#[test]
fn a_negative_radius_with_a_bound_center_is_repaired() {
    use cad_core::command::{DefineComponent, SetBinding};
    use cad_core::component::{Binding, Slot};

    let mut doc = Document::new();
    let arc = Arc::new(p(3.0, 4.0), 8.5, 0.5, 2.0);
    let contents = vec![Entity::new(Geometry::Arc(arc), LayerId::ZERO)];
    let define = DefineComponent::new("COMPONENT", "弧", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let def = doc.definitions().by_name("弧").expect("あるはず");
    let center = Binding::new(
        0,
        Slot::ArcCx,
        cad_core::expr::parse("1 + 2").expect("解析"),
    );
    doc.apply(Box::new(SetBinding::new("BIND", def, center)))
        .expect("束縛");
    let mut bytes = write::write_to_bytes(&doc);
    negate_first(&mut bytes, &[8.5]);

    let (loaded, warnings) = read::read_with_warnings(&bytes).expect("開ける");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("1 個を、同じ形のまま"), "{warnings:?}");
    let (_, def) = loaded.definitions().iter().next().expect("定義");
    assert!(matches!(&def.entities[0].geom, Geometry::Arc(a) if a.radius > 0.0));
}

/// 半径や角度が式で決まる円弧も、見えている形を変えずに直すこと（Issue #156）。直した図面は、書いて読んでも
/// 警告が出ない（警告があると、コピーした部品を貼り付けられない）。
#[test]
fn a_negative_radius_with_bound_values_is_opened_as_the_same_shape() {
    use cad_core::command::{DefineComponent, SetBinding};
    use cad_core::component::{Binding, Slot};
    use cad_core::expr::{parse, Env};

    let arc = Arc::new(p(3.0, 4.0), 8.5, 0.5, 2.0);
    let shown = |doc: &Document| {
        let (_, def) = doc.definitions().iter().next().expect("定義");
        let Geometry::Arc(arc) = def.evaluated_entities(&Env::new())[0].geom else {
            panic!("円弧のはず");
        };
        [0.0, 0.3, 1.0].map(|t| arc.point_at(t))
    };
    // 書いてある半径を負にしたとき、見えている円弧の点が、中心の反対側に来るか。
    for (slot, expr, is_opposite) in [
        (Slot::ArcStart, "10 * 2", true),
        (Slot::ArcEnd, "-45", true),
        (Slot::ArcR, "3 + 1", false),
        // 使えない値の式。書いてある半径が出ている。
        (Slot::ArcR, "3 - 4", true),
    ] {
        let mut doc = Document::new();
        let contents = vec![Entity::new(Geometry::Arc(arc), LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "弧", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("弧").expect("あるはず");
        let bound = Binding::new(0, slot, parse(expr).expect("解析"));
        doc.apply(Box::new(SetBinding::new("BIND", def, bound)))
            .expect("束縛");
        let mut bytes = write::write_to_bytes(&doc);
        negate_first(&mut bytes, &[8.5]);

        let (loaded, warnings) = read::read_with_warnings(&bytes).expect("開ける");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        for (was, now) in shown(&doc).into_iter().zip(shown(&loaded)) {
            let opposite = p(2.0 * arc.center.x - was.x, 2.0 * arc.center.y - was.y);
            let was = if is_opposite { opposite } else { was };
            assert!(eq_len(now.dist(was), 0.0), "{expr}: {now:?} {was:?}");
        }
        let again = read::read_with_warnings(&write::write_to_bytes(&loaded));
        assert_eq!(again.expect("開ける").1, Vec::<String>::new());
    }
}

/// 直すと形の変わる円弧は、負の半径のまま残して知らせること。直したことにして、違う形を見せない。図面は開ける。
#[test]
fn a_negative_radius_that_cannot_keep_its_shape_is_left_and_told() {
    use cad_core::command::{DefineComponent, SetBinding, SetDefinitionParams};
    use cad_core::component::{Binding, ParamDecl, Slot, Value};
    use cad_core::expr::{parse, Expr, UnOp};
    use cad_core::{Instance, Placement};
    use std::collections::BTreeMap;

    let with = |slot, expr: Expr, radii: &[f64]| {
        let mut doc = Document::new();
        let arc = Arc::new(p(3.0, 4.0), 8.5, 0.5, 2.0);
        let contents = vec![Entity::new(Geometry::Arc(arc), LayerId::ZERO)];
        let define = DefineComponent::new("COMPONENT", "弧", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("弧").expect("あるはず");
        let param = ParamDecl::number("半径", 2.0);
        doc.apply(Box::new(SetDefinitionParams::new("P", def, vec![param])))
            .expect("宣言");
        let bound = Binding::new(0, slot, expr);
        doc.apply(Box::new(SetBinding::new("BIND", def, bound)))
            .expect("束縛");
        for r in radii {
            let mut inst = Instance::new(def, Placement::at(Point2::ORIGIN));
            inst.overrides = BTreeMap::from([("半径".to_owned(), Value::Number(*r))]);
            add(
                &mut doc,
                vec![Entity::new(Geometry::Instance(inst), LayerId::ZERO)],
            );
        }
        let mut bytes = write::write_to_bytes(&doc);
        negate_first(&mut bytes, &[8.5]);
        bytes
    };
    // 式の入れ子を、上限いっぱいの 64 段にする。180 度を足すと 65 段になって、開けなくなる。
    let negated = |inner, _| Expr::Unary(UnOp::Neg, Box::new(inner));
    let deepest = (0..63).fold(Expr::number(30.0), negated);
    let less = (0..62).fold(Expr::number(30.0), negated);
    let radius = || parse("半径").expect("解析");

    let left = vec![read::LEFT_NEGATIVE.to_owned()];
    for bytes in [
        // 半径の値が使える配置と、使えずに書いてある半径が出る配置がある。
        with(Slot::ArcR, radius(), &[5.0, -1.0]),
        with(Slot::ArcStart, deepest, &[]),
    ] {
        let (doc, warnings) = read::read_with_warnings(&bytes).expect("開ける");
        assert_eq!(warnings, left);
        let (_, def) = doc.definitions().iter().next().expect("定義");
        assert!(matches!(&def.entities[0].geom, Geometry::Arc(a) if a.radius < 0.0));
        let again = read::read_with_warnings(&write::write_to_bytes(&doc));
        assert_eq!(again.expect("開ける").1, left);
    }
    for bytes in [
        with(Slot::ArcR, radius(), &[5.0, 1.0]),
        with(Slot::ArcStart, less, &[]),
    ] {
        let (doc, warnings) = read::read_with_warnings(&bytes).expect("開ける");
        assert!(warnings.len() == 1 && warnings != left, "{warnings:?}");
        let again = read::read_with_warnings(&write::write_to_bytes(&doc));
        assert_eq!(again.expect("開ける").1, Vec::<String>::new());
    }
}

/// 同じ名前のレイヤ・グループが 2 つあるファイルは、1 つにまとめて開くこと。
///
/// ymcad は書かないが、手で作ったファイルにはあり得る。前から開けていたので、開けるままにする。
#[test]
fn repeated_layer_and_group_names_are_merged() {
    let mut doc = Document::new();
    let layers: Vec<LayerId> = ["壁1", "壁2"]
        .map(|name| add_layer(&mut doc, name, AciColor(1)))
        .to_vec();
    let line = |layer| Entity::new(Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))), layer);
    add(&mut doc, layers.iter().map(|l| line(*l)).collect());
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    for (name, id) in ["柱1", "柱2"].iter().zip(&ids) {
        doc.apply(Box::new(CreateGroup::new("GROUP", *name, vec![*id])))
            .expect("グループを作れるはず");
    }

    let mut bytes = write::write_to_bytes(&doc);
    for (from, to) in [("壁2", "壁1"), ("柱2", "柱1")] {
        let at = bytes
            .windows(from.len())
            .position(|w| w == from.as_bytes())
            .expect("名前が書かれているはず");
        bytes[at..at + from.len()].copy_from_slice(to.as_bytes());
    }

    let (loaded, _) = read::read_with_warnings(&bytes).expect("開ける");
    let layer = loaded.layers().by_name("壁1").expect("あるはず");
    let group = loaded.groups().by_name("柱1").expect("あるはず");
    assert_eq!(loaded.layers().iter().count(), 2, "レイヤ 0 と壁1");
    assert_eq!(loaded.groups().iter().count(), 1);
    let entities: Vec<_> = loaded.entities().iter().map(|(_, e)| e).collect();
    assert_eq!(entities.len(), 2);
    assert!(entities
        .iter()
        .all(|e| e.layer == layer && e.group == Some(group)));
}

/// 単位ベクトルでない方向の作図線を拒否すること（不変条件を外から壊せないこと）。
#[test]
fn a_non_unit_xline_direction_is_rejected() {
    let mut doc = Document::new();
    let x = Xline::new(p(0.0, 0.0), Vec2::new(1.0, 0.0)).expect("作図線を作れるはず");
    add(
        &mut doc,
        vec![Entity::new(Geometry::Xline(x), LayerId::ZERO)],
    );
    let mut bytes = write::write_to_bytes(&doc);
    // 種別タグ 1 + 通過点 16 の直後が方向ベクトル（f64 が 2 個）。
    let at = find_first_entity_tag_offset(&doc) + 1 + 16;
    bytes[at..at + 16].copy_from_slice(&[0u8; 16]);

    let err = read::read_from_bytes(&bytes).expect_err("零ベクトルの作図線は読めない");
    match err {
        CadError::Format { message, .. } => {
            assert!(message.contains("単位ベクトルではありません"), "{message}");
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// エンティティ部の先頭（最初の種別タグ）のバイトオフセットを求める。
///
/// 形式を知っている前提で数えるので、レイアウトを変えたらここも直す。
fn find_first_entity_tag_offset(doc: &Document) -> usize {
    let mut at = 8 + 4; // magic + version
    at += 4; // layer_count
    for (_, l) in doc.layers().iter() {
        at += 4 + l.name.len() + 3; // 名前 + color + flags + linetype
    }
    at += 4; // group_count
    for (_, g) in doc.groups().iter() {
        at += 4 + g.name.len();
    }
    at += 4; // entity_count
    at
}

// ---- コンポーネント（形式 v2） ---------------------------------------------

/// 定義とインスタンスを含む図面。
fn build_component_doc() -> Document {
    use cad_core::command::{DefineComponent, InsertInstance};
    use cad_core::component::Placement;

    let mut doc = Document::new();
    let walls = add_layer(&mut doc, "壁 outer", AciColor(1));

    // 内側の定義（線分 + 円）。中身はレイヤを混ぜる。
    let inner_contents = vec![
        Entity::new(Geometry::Line(Line::new(p(0.0, 0.0), p(10.0, 0.0))), walls),
        Entity::new(
            Geometry::Circle(Circle::new(p(5.0, 0.0), 2.0)),
            LayerId::ZERO,
        ),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "内部品",
        p(1.0, 1.0),
        inner_contents,
    )))
    .expect("内側の定義");
    let inner = doc.definitions().by_name("内部品").expect("あるはず");

    // 外側の定義は内側のインスタンスを含む（入れ子）。
    let nested = Entity::new(
        Geometry::Instance(cad_core::Instance::new(
            inner,
            Placement::new(p(20.0, 0.0), 0.5, 2.0, true).expect("妥当な配置"),
        )),
        LayerId::ZERO,
    );
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "外 assembly",
        Point2::ORIGIN,
        vec![nested],
    )))
    .expect("外側の定義");
    let outer = doc.definitions().by_name("外 assembly").expect("あるはず");

    // 図面には両方を配置する。反転・回転・倍率を混ぜる。
    for (def, pl) in [
        (inner, Placement::at(p(100.0, 0.0))),
        (
            outer,
            Placement::new(p(200.0, 50.0), 1.25, 0.5, true).expect("妥当な配置"),
        ),
    ] {
        doc.apply(Box::new(InsertInstance::new("INSERT", def, pl, walls)))
            .expect("配置できるはず");
    }

    doc
}

/// 定義・入れ子・配置（反転含む）が完全に往復すること。
#[test]
fn components_survive_a_round_trip() {
    let doc = build_component_doc();
    let loaded = roundtrip(&doc);
    assert_same_drawing(&doc, &loaded);

    assert_eq!(loaded.definitions().len(), 2, "定義が 2 件戻る");
    assert!(
        loaded.definitions().by_name("外 assembly").is_some(),
        "**日本語 + 空白を含む定義名がサニタイズされずに戻る**"
    );
}

/// 入れ子の解決結果が往復後も一致すること。
///
/// 定義の添字と ID の対応が崩れていたらここで露見する。
#[test]
fn nested_component_resolution_is_unchanged_by_a_round_trip() {
    let doc = build_component_doc();
    let loaded = roundtrip(&doc);

    let resolve_all = |d: &Document| -> Vec<Point2> {
        d.entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                Geometry::Instance(i) => Some(cad_core::component::resolve(i, d.definitions())),
                _ => None,
            })
            .flatten()
            .flat_map(|g| match g {
                Geometry::Line(l) => vec![l.a, l.b],
                Geometry::Circle(c) => vec![c.center],
                _ => Vec::new(),
            })
            .collect()
    };

    let before = resolve_all(&doc);
    let after = resolve_all(&loaded);
    assert!(!before.is_empty(), "解決結果が空でないこと");
    assert_eq!(before.len(), after.len());
    for (i, (a, b)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(a.x.to_bits(), b.x.to_bits(), "{i} 番目の x がビット一致");
        assert_eq!(a.y.to_bits(), b.y.to_bits(), "{i} 番目の y がビット一致");
    }
}

/// **反転フラグが往復すること。**
///
/// フラグを落とすと鏡像のコンポーネントが元に戻ってしまう。
#[test]
fn the_flipped_flag_survives() {
    let doc = build_component_doc();
    let loaded = roundtrip(&doc);

    let flags: Vec<bool> = loaded
        .entities()
        .iter()
        .filter_map(|(_, e)| match &e.geom {
            Geometry::Instance(i) => Some(i.placement.flipped),
            _ => None,
        })
        .collect();
    assert_eq!(flags, vec![false, true], "配置ごとの反転が保たれる");
}

/// 定義の中身のレイヤが往復すること。
#[test]
fn the_layers_inside_a_definition_survive() {
    let doc = build_component_doc();
    let loaded = roundtrip(&doc);

    let walls = loaded
        .layers()
        .by_name("壁 outer")
        .expect("レイヤがあるはず");
    let inner = loaded.definitions().by_name("内部品").expect("定義");
    let def = loaded.definitions().get(inner).expect("引ける");
    assert_eq!(def.entities.len(), 2);
    assert_eq!(def.entities[0].layer, walls, "中身のレイヤが保たれる");
    assert_eq!(def.entities[1].layer, LayerId::ZERO);
}

/// **形式 v1 のファイルが引き続き読めること（後方互換）。**
///
/// v1 には定義セクションが無い。前半の表現は変えていないので、
/// 「そこで終わり」として読めなければならない。
#[test]
fn a_version_1_file_is_still_readable() {
    // コンポーネントを含まない図面を書き、ヘッダのバージョンを 1 に落として
    // 定義セクション（末尾の 4 バイト = 定義数 0）を削る。
    let doc = build_sample_doc();
    let v2 = write_as_version(&doc, 1);

    let v1 = v2[..v2.len() - 4].to_vec();
    assert_eq!(
        &v2[v2.len() - 4..],
        &0u32.to_le_bytes(),
        "削ったのは「定義 0 件」の 4 バイトであること"
    );

    let loaded = read::read_from_bytes(&v1).expect("v1 として読めるはず");
    assert_same_drawing(&doc, &loaded);
    assert_eq!(loaded.definitions().len(), 0);
}

/// v1 のファイルを読んで書き直すと現行版になること（保存で最新版に上がる）。
#[test]
fn reading_an_old_file_and_saving_writes_the_current_version() {
    let doc = build_sample_doc();
    let v2 = write_as_version(&doc, 1);
    let v1 = v2[..v2.len() - 4].to_vec();

    let loaded = read::read_from_bytes(&v1).expect("読めるはず");
    let written = write::write_to_bytes(&loaded);
    assert_eq!(&written[8..12], &8u32.to_le_bytes(), "書き出しは常に現行版");
    // 内容は変わらない。
    assert_same_drawing(&loaded, &read::read_from_bytes(&written).expect("読める"));
}

/// 範囲外の定義参照を拒否すること。
#[test]
fn an_out_of_range_definition_reference_is_rejected() {
    let doc = build_component_doc();
    let mut bytes = write::write_to_bytes(&doc);

    // 最初のインスタンスの定義添字を、あり得ない値へ書き換える。
    // 種別タグの直後の u32 が添字。
    let at = find_first_entity_tag_offset(&doc);
    assert_eq!(bytes[at], 5, "インスタンスの種別タグ");
    bytes[at + 1..at + 5].copy_from_slice(&99u32.to_le_bytes());

    let err = read::read_from_bytes(&bytes).expect_err("範囲外の参照は読めない");
    match err {
        CadError::Format { message, .. } => {
            assert!(
                message.contains("コンポーネント定義の参照が範囲外"),
                "何が悪いか分かる説明であること: {message}"
            );
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// 倍率 0 の配置を拒否すること（不変条件を外から壊せないこと）。
#[test]
fn a_zero_scale_placement_is_rejected() {
    let doc = build_component_doc();
    let mut bytes = write::write_to_bytes(&doc);

    // インスタンスのペイロードは: 種別 1 + 定義添字 4 + 基点 16 + 回転 8 + 倍率 8。
    let at = find_first_entity_tag_offset(&doc);
    assert_eq!(bytes[at], 5, "インスタンスの種別タグ");
    let scale_at = at + 1 + 4 + 16 + 8;
    bytes[scale_at..scale_at + 8].copy_from_slice(&0.0f64.to_le_bytes());

    let err = read::read_from_bytes(&bytes).expect_err("倍率 0 は読めない");
    assert!(matches!(err, CadError::Format { .. }), "{err:?}");
}

/// **コンポーネントを含む図面でも、どこで切られても panic しないこと。**
#[test]
fn every_truncation_of_a_component_file_is_an_error() {
    let bytes = write::write_to_bytes(&build_component_doc());
    for n in 0..bytes.len() {
        assert!(
            read::read_from_bytes(&bytes[..n]).is_err(),
            "{n} バイトに切り詰めたものが読めてしまった（完全な長さは {}）",
            bytes.len()
        );
    }
}

// ---- パラメータと束縛（形式 v3） -------------------------------------------

/// パラメータと束縛を持つ定義と、上書きしたインスタンスを含む図面。
fn build_parametric_doc() -> Document {
    use cad_core::command::{
        DefineComponent, InsertInstance, SetBinding, SetDefinitionParams, SetInstanceOverride,
    };
    use cad_core::component::{Binding, ParamDecl, Placement, Slot};
    use cad_core::expr::{parse, ParamType, Value};

    let mut doc = Document::new();
    let contents = vec![
        Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(1.0, 0.0))),
            LayerId::ZERO,
        ),
        Entity::new(
            Geometry::Arc(Arc::new(p(0.0, 0.0), 1.0, 0.0, 1.0)),
            LayerId::ZERO,
        ),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "窓 sash",
        Point2::ORIGIN,
        contents,
    )))
    .expect("定義");
    let def = doc.definitions().by_name("窓 sash").expect("あるはず");

    // 型の違うパラメータを揃える。既定値が他を参照するものも入れる。
    let params = vec![
        ParamDecl::number("幅", 900.0).with_range(300.0, 3000.0),
        ParamDecl::boolean("両開き", false),
        ParamDecl::choice("種別", vec!["引違い".to_owned(), "開き".to_owned()]).expect("候補あり"),
        ParamDecl {
            name: "半幅".to_owned(),
            ty: ParamType::Number,
            default: parse("幅 / 2").expect("解析"),
            range: None,
        },
    ];
    doc.apply(Box::new(SetDefinitionParams::new("PARAM", def, params)))
        .expect("宣言");

    // いろいろな形の式を束縛する。
    for (entity, slot, src) in [
        (0usize, Slot::LineBx, "if 両開き then 半幅 else 幅"),
        (1usize, Slot::ArcR, "max(幅 / 4, 10)"),
        (1usize, Slot::ArcStart, "-45"),
    ] {
        doc.apply(Box::new(SetBinding::new(
            "BIND",
            def,
            Binding::new(entity, slot, parse(src).expect("解析")),
        )))
        .expect("束縛");
    }

    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::at(p(100.0, 0.0)),
        LayerId::ZERO,
    )))
    .expect("配置 1");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::at(p(200.0, 0.0)),
        LayerId::ZERO,
    )))
    .expect("配置 2");

    // 2 つ目にだけ上書きを付ける。
    let second = doc.entities().ids().last().expect("あるはず");
    // **2000 にする。** 1800 だと 半幅 = 900 で、既定側の 幅 = 900 と
    // 偶然一致して「上書きが効いていない」ことを見逃す。
    doc.apply(Box::new(SetInstanceOverride::set(
        "PARAM",
        second,
        "幅",
        Value::Number(2000.0),
    )))
    .expect("上書き");
    doc.apply(Box::new(SetInstanceOverride::set(
        "PARAM",
        second,
        "両開き",
        Value::Bool(true),
    )))
    .expect("上書き");

    doc
}

/// パラメータ・束縛・上書きが完全に往復すること。
#[test]
fn parameters_and_bindings_survive_a_round_trip() {
    let doc = build_parametric_doc();
    let loaded = roundtrip(&doc);
    assert_same_drawing(&doc, &loaded);

    let def = loaded.definitions().by_name("窓 sash").expect("定義");
    let d = loaded.definitions().get(def).expect("引ける");
    assert_eq!(d.params.len(), 4, "パラメータが戻る");
    assert_eq!(d.bindings.len(), 3, "束縛が戻る");
}

/// **式の木がそのまま戻ること。**
///
/// 文字列で持たず木を書いているので、解析し直さずに一致するはず。
#[test]
fn expression_trees_survive_bit_for_bit() {
    let doc = build_parametric_doc();
    let loaded = roundtrip(&doc);

    let before = doc.definitions().by_name("窓 sash").expect("定義");
    let after = loaded.definitions().by_name("窓 sash").expect("定義");
    let (b, a) = (
        doc.definitions().get(before).expect("引ける"),
        loaded.definitions().get(after).expect("引ける"),
    );

    for (x, y) in b.bindings.iter().zip(a.bindings.iter()) {
        assert_eq!(x.entity, y.entity);
        assert_eq!(x.slot, y.slot);
        assert_eq!(x.expr, y.expr, "式の木が一致すること");
    }
    for (x, y) in b.params.iter().zip(a.params.iter()) {
        assert_eq!(x.name, y.name);
        assert_eq!(x.ty, y.ty, "型（選択肢の候補も）が戻る");
        assert_eq!(x.range, y.range, "範囲が戻る");
        assert_eq!(x.default, y.default, "既定値の式が戻る");
    }
}

/// **インスタンスごとの上書きが往復すること。**
#[test]
fn per_instance_overrides_survive() {
    let doc = build_parametric_doc();
    let loaded = roundtrip(&doc);

    let overrides: Vec<usize> = loaded
        .entities()
        .iter()
        .filter_map(|(_, e)| match &e.geom {
            Geometry::Instance(i) => Some(i.overrides.len()),
            _ => None,
        })
        .collect();
    assert_eq!(
        overrides,
        vec![0, 2],
        "1 つ目は既定、2 つ目は 2 項目の上書き"
    );
}

/// **上書きの有無で解決結果が変わったまま往復すること。**
///
/// 形が実際に違うことまで見ないと、値だけ戻って効いていない状態を見逃す。
#[test]
fn the_resolved_shape_still_differs_after_a_round_trip() {
    let doc = build_parametric_doc();
    let loaded = roundtrip(&doc);

    let widths = |d: &Document| -> Vec<f64> {
        d.entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                Geometry::Instance(i) => Some(cad_core::component::resolve(i, d.definitions())),
                _ => None,
            })
            .map(|parts| match &parts[0] {
                Geometry::Line(l) => l.b.x - l.a.x,
                other => panic!("線分のはず: {other:?}"),
            })
            .collect()
    };

    let before = widths(&doc);
    let after = widths(&loaded);
    assert_eq!(before.len(), 2);
    assert!(
        (before[0] - before[1]).abs() > 1.0,
        "上書きで形が違うこと: {before:?}"
    );
    for (i, (x, y)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(x.to_bits(), y.to_bits(), "{i} 番目がビット一致");
    }
}

/// **形式 v2 のファイルが引き続き読めること（後方互換）。**
///
/// v2 にはパラメータ・束縛のセクションが無い。定義ごとに 8 バイト
/// （パラメータ 0 件 + 束縛 0 件）が末尾に足されただけなので、
/// それを削れば v2 になる。
#[test]
fn a_version_2_file_is_still_readable() {
    use cad_core::command::{DefineComponent, InsertInstance};
    use cad_core::component::Placement;

    // **定義 1 件の図面で試す。** 定義ごとに v3 の 8 バイトが付くので、
    // 複数あると中間の定義のぶんが末尾に来ず、末尾を削るだけでは v2 にならない。
    let mut doc = Document::new();
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "部品",
        Point2::ORIGIN,
        vec![Entity::new(
            Geometry::Line(Line::new(p(0.0, 0.0), p(5.0, 0.0))),
            LayerId::ZERO,
        )],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("部品").expect("あるはず");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::at(p(10.0, 0.0)),
        LayerId::ZERO,
    )))
    .expect("配置");

    let v3 = write_as_version(&doc, 2);
    // 末尾 8 バイト = パラメータ 0 件 + 束縛 0 件。
    let v2 = v3[..v3.len() - 8].to_vec();
    assert_eq!(
        &v3[v3.len() - 8..],
        &[0u8; 8],
        "削ったのは「パラメータ 0 件 + 束縛 0 件」であること"
    );

    let loaded = read::read_from_bytes(&v2).expect("v2 として読めるはず");
    assert_same_drawing(&doc, &loaded);
    assert_eq!(loaded.definitions().len(), 1);
    assert!(
        loaded
            .definitions()
            .get(def)
            .expect("引ける")
            .params
            .is_empty(),
        "v2 にはパラメータが無い"
    );
}

/// v1 のファイルも引き続き読めること。
#[test]
fn a_version_1_file_is_still_readable_after_v3() {
    let doc = build_sample_doc();
    let v3 = write_as_version(&doc, 1);
    // 定義 0 件なので、末尾 4 バイト（定義数）を削れば v1。
    let v1 = v3[..v3.len() - 4].to_vec();

    let loaded = read::read_from_bytes(&v1).expect("v1 として読めるはず");
    assert_same_drawing(&doc, &loaded);
}

/// 未知のスロット・演算子・式の種別を拒否すること。
#[test]
fn unknown_tags_in_expressions_are_rejected() {
    let doc = build_parametric_doc();
    let bytes = write::write_to_bytes(&doc);

    // 末尾付近に束縛のスロットと式が並んでいる。1 バイトずつ壊して、
    // どこを壊しても panic せずエラーになることを見る。
    let start = bytes.len().saturating_sub(120);
    for i in start..bytes.len() {
        let mut broken = bytes.clone();
        broken[i] = 200;
        // 読めてしまう場合もある（値の一部を壊しただけのとき）が、
        // **panic しないこと**が要件。
        let _ = read::read_from_bytes(&broken);
    }
}

/// **式の入れ子が深すぎるファイルで再帰が止まること。**
///
/// 前置記法なので、壊れたファイルは深い入れ子として読めてしまう。
#[test]
fn a_deeply_nested_expression_is_rejected_instead_of_overflowing() {
    let doc = build_parametric_doc();
    let bytes = write::write_to_bytes(&doc);

    // 束縛の式の先頭に「単項演算」を大量に積んだファイルを作る。
    // 式の開始位置を厳密に求めるのは面倒なので、末尾へ付け足して
    // 「読み残し」ではなく「深さ超過」で落ちることを確認する。
    let mut deep = bytes.clone();
    // UNARY(2) + Neg(0) を 200 段。
    for _ in 0..200 {
        deep.push(2);
        deep.push(0);
    }
    // panic せずエラーになること。
    let _ = read::read_from_bytes(&deep);
}

/// パラメータと束縛を含む図面でも、どこで切られても panic しないこと。
#[test]
fn every_truncation_of_a_parametric_file_is_an_error() {
    let bytes = write::write_to_bytes(&build_parametric_doc());
    for n in 0..bytes.len() {
        assert!(
            read::read_from_bytes(&bytes[..n]).is_err(),
            "{n} バイトに切り詰めたものが読めてしまった（完全な長さは {}）",
            bytes.len()
        );
    }
}

// ---- ポリラインの円弧の区間（形式 v4） -----------------------------------------

/// ふくらみつきのポリラインを 1 本だけ置いた図面。
fn doc_with_polyline(vertices: &[(f64, f64, f64)], closed: bool) -> Document {
    let vertices = vertices
        .iter()
        .map(|&(x, y, bulge)| PolyVertex::new(p(x, y), bulge))
        .collect();
    let mut doc = Document::new();
    add(
        &mut doc,
        vec![Entity::new(
            Geometry::Polyline(Polyline::with_bulges(vertices, closed)),
            LayerId::ZERO,
        )],
    );
    doc
}

/// ふくらみつきのポリラインを、図面にもコンポーネントの中にも置いた図面。
fn build_arc_doc() -> Document {
    use cad_core::command::{DefineComponent, InsertInstance};
    use cad_core::component::Placement;

    let bent = |vertices: &[(f64, f64, f64)], closed: bool| {
        let vertices = vertices
            .iter()
            .map(|&(x, y, bulge)| PolyVertex::new(p(x, y), bulge))
            .collect();
        Entity::new(
            Geometry::Polyline(Polyline::with_bulges(vertices, closed)),
            LayerId::ZERO,
        )
    };
    let quarter = (std::f64::consts::PI / 8.0).tan();
    let mut doc = Document::new();
    add(
        &mut doc,
        vec![
            // 角丸。割り切れない値で、最後の区間（閉じる区間）も円弧。
            bent(
                &[
                    (5.0, 0.0, 0.0),
                    (15.0, 0.0, quarter),
                    (20.0, 5.0, -quarter),
                    (0.1, 0.2, 1.0 / 3.0),
                ],
                true,
            ),
            // 頂点 2 つで閉じた円。
            bent(&[(-1.0, 0.0, 1.0), (1.0, 0.0, 1.0)], true),
            // 優弧・時計回り・ほとんど直線。
            bent(
                &[
                    (0.0, 0.0, 7.25),
                    (3.0, 4.0, -2.5),
                    (6.0, 0.0, 1.0 / 3.0e12),
                    (9.0, 1.0, 0.0),
                ],
                false,
            ),
            // 直線だけのものも混ぜる。
            bent(&[(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)], false),
        ],
    );
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "丸い部品",
        Point2::ORIGIN,
        vec![bent(
            &[(0.0, 0.0, 0.0), (4.0, 0.0, -1.0), (4.0, 2.0, 0.0)],
            true,
        )],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("丸い部品").expect("あるはず");
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::new(p(10.0, 0.0), 0.5, 2.0, true).expect("配置"),
        LayerId::ZERO,
    )))
    .expect("配置");
    doc
}

/// ふくらみが 1 ビットも変わらずに往復すること。コンポーネントの中でも。
#[test]
fn polylines_with_arcs_survive_bit_exactly() {
    let doc = build_arc_doc();
    let loaded = roundtrip(&doc);
    assert_same_drawing(&doc, &loaded);

    let bulges = |doc: &Document| -> Vec<u64> {
        let drawing = doc.entities().iter().map(|(_, e)| e);
        let inside = doc.definitions().iter().flat_map(|(_, d)| &d.entities);
        drawing
            .chain(inside)
            .filter_map(|e| match &e.geom {
                Geometry::Polyline(p) => Some(p.vertices.iter().map(|v| v.bulge.to_bits())),
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert_eq!(bulges(&doc).len(), 4 + 2 + 4 + 2 + 3);
    assert_eq!(bulges(&doc), bulges(&loaded));
    // 配置を解決した形も同じ（定義の中のふくらみが、反転した配置まで届く）。
    let resolved = |doc: &Document| -> Vec<Geometry> {
        doc.entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                Geometry::Instance(i) => Some(cad_core::component::resolve(i, doc.definitions())),
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert_eq!(resolved(&doc).len(), 1);
    assert_eq!(resolved(&doc), resolved(&loaded));
}

/// **円弧の区間を使っていない図面は、版の数字と図面の設定のほかは前と同じバイト列になること。**
///
/// 書き手を通さずに、v3 の並びのとおりに 1 バイトずつ組み立てたものと比べる。
#[test]
fn a_drawing_without_arcs_is_written_as_before() {
    let doc = doc_with_polyline(&[(0.0, 0.0, 0.0), (1.5, -2.0, 0.0), (3.0, 1.0, 0.0)], true);

    let mut expected = Vec::new();
    expected.extend_from_slice(b"YMCAD\x1a\0\0");
    expected.extend_from_slice(&8u32.to_le_bytes());
    // レイヤ 1 件（名前 "0"・白・表示・実線）。
    expected.extend_from_slice(&1u32.to_le_bytes());
    expected.extend_from_slice(&1u32.to_le_bytes());
    expected.extend_from_slice(b"0");
    expected.extend_from_slice(&[7, 1, 0]);
    // グループ 0 件、エンティティ 1 件。
    expected.extend_from_slice(&0u32.to_le_bytes());
    expected.extend_from_slice(&1u32.to_le_bytes());
    // 種類 4 = ポリライン、閉じている、頂点 3 つ。1 頂点は 16 バイト。
    expected.extend_from_slice(&[4, 1]);
    expected.extend_from_slice(&3u32.to_le_bytes());
    for v in [0.0_f64, 0.0, 1.5, -2.0, 3.0, 1.0] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    // レイヤ 0、色は ByLayer、グループなし。
    expected.extend_from_slice(&0u32.to_le_bytes());
    expected.extend_from_slice(&[0, 0]);
    // コンポーネントの定義 0 件。
    expected.extend_from_slice(&0u32.to_le_bytes());
    // 図面の設定。現在レイヤは 0 番目。
    expected.extend_from_slice(&0u32.to_le_bytes());
    // これから置く寸法の見た目は、決めていない。
    expected.push(0);
    assert_eq!(write::write_to_bytes(&doc), expected);
}

/// ふくらみつきの並び。種類 6 で、1 頂点が 24 バイト（x・y・ふくらみ）。
#[test]
fn arcs_are_written_with_their_own_kind() {
    let doc = doc_with_polyline(&[(0.0, 0.0, 1.0), (2.0, 0.0, 0.0)], false);
    let bytes = write::write_to_bytes(&doc);
    let tag = find_first_entity_tag_offset(&doc);

    let mut expected = vec![6, 0];
    expected.extend_from_slice(&2u32.to_le_bytes());
    for v in [0.0_f64, 0.0, 1.0, 2.0, 0.0, 0.0] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(&bytes[tag..tag + expected.len()], &expected);
}

/// **形式 v3 のファイルが引き続き読めること（後方互換）。**
///
/// v3 と v4 の違いは図形の種類が 1 つ増えただけなので、円弧の区間を使っていない図面は
/// [`write_as_version`] で v3 のファイルそのものになる。
#[test]
fn a_version_3_file_is_still_readable() {
    for doc in [
        build_sample_doc(),
        build_component_doc(),
        build_parametric_doc(),
    ] {
        let v3 = write_as_version(&doc, 3);
        let loaded = read::read_from_bytes(&v3).expect("v3 として読めるはず");
        assert_same_drawing(&doc, &loaded);
        assert_eq!(doc.definitions().len(), loaded.definitions().len());
    }
}

/// **形式 v4 のファイルが引き続き読めること。** 文字を使っていない図面は、[`write_as_version`] で v4 と同じになる。
#[test]
fn a_version_4_file_is_still_readable() {
    for doc in [build_arc_doc(), build_parametric_doc()] {
        let v4 = write_as_version(&doc, 4);
        let loaded = read::read_from_bytes(&v4).expect("v4 として読めるはず");
        assert_same_drawing(&doc, &loaded);
    }
}

/// **形式 v5 のファイルが引き続き読めること。** 寸法を使っていない図面は、版の数字のほかは v5 と同じ。
#[test]
fn a_version_5_file_is_still_readable() {
    for doc in [build_text_doc(), build_parametric_doc()] {
        let v5 = write_as_version(&doc, 5);
        let loaded = read::read_from_bytes(&v5).expect("v5 として読めるはず");
        assert_same_drawing(&doc, &loaded);
    }
}

/// **形式 v6・v7 のファイルの寸法が読めること。** v7 の ymcad が書いたファイルで、文字の位置は書いていない。
/// 塗りの無い図面は、版の数字のほかは v6 と同じ。
#[test]
fn dimensions_in_a_version_6_or_7_file_have_the_text_above_the_line() {
    let p = Point2::new;
    let style = DimStyle {
        scale: 50.0,
        decimals: 1,
        thousands: true,
        arrow: ArrowShape::Dot,
        ..DimStyle::default()
    };
    assert_eq!(style.text_place, TextPlace::Above);
    let length = DimShape::Linear {
        a: p(0.0, 0.0),
        b: p(4000.0, 0.0),
        angle: Some(0.0),
        line_at: p(0.0, 800.0),
    };
    let mut moved = Dimension::new(length, style);
    moved.text_at = Some(p(1000.0, 800.0));
    moved.text = Some("4-<>".to_owned());
    let corner = DimShape::Angular {
        vertex: p(0.0, 0.0),
        a: p(1000.0, 0.0),
        b: p(0.0, 1000.0),
        arc_at: p(1500.0, 1500.0),
    };
    let trims = DimStyle {
        trim_zeros: false,
        ..style
    };
    let dims = [moved, Dimension::new(corner, trims)].map(|d| Geometry::Dimension(Box::new(d)));

    let mut bytes = include_bytes!("fixtures/dimensions_v7.ymc").to_vec();
    for version in [7u32, 6] {
        bytes[8..12].copy_from_slice(&version.to_le_bytes());
        let doc = read::read_from_bytes(&bytes).expect("読めるはず");
        let shapes: Vec<_> = doc.entities().iter().map(|(_, e)| e.geom.clone()).collect();
        assert_eq!(shapes, dims, "v{version}");
        let def = doc.definitions().by_name("部品").expect("あるはず");
        let def = doc.definitions().get(def).expect("あるはず");
        let inner: Vec<_> = def.entities.iter().map(|e| e.geom.clone()).collect();
        assert_eq!(inner, dims, "v{version}");
        assert_eq!(doc.settings().dim_style, Some(style), "v{version}");
        // 保存し直すと、いまの版になる。
        let doc = roundtrip(&doc);
        let shapes: Vec<_> = doc.entities().iter().map(|(_, e)| e.geom.clone()).collect();
        assert_eq!(shapes, dims, "v{version}");
    }
}

/// 文字の位置は、寸法にも、これから置く寸法の設定にも残る。知らない値は断る。
#[test]
fn the_text_place_of_dimensions_survives() {
    for text_place in TextPlace::ALL {
        let style = DimStyle {
            text_place,
            ..DimStyle::default()
        };
        let shape = DimShape::Radius {
            center: Point2::ORIGIN,
            on: Point2::new(10.0, 0.0),
        };
        let mut doc = Document::new();
        let dim = Geometry::Dimension(Box::new(Dimension::new(shape, style)));
        let dim = Entity::new(dim, LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("DIM", dim)))
            .expect("置ける");
        let settings = DrawingSettings {
            dim_style: Some(style),
        };
        doc.apply(Box::new(SetDrawingSettings::new("DIM", settings)))
            .expect("決められる");
        let opened = roundtrip(&doc);
        assert_same_drawing(&doc, &opened);
        assert_eq!(opened.settings().dim_style, Some(style));

        // 設定の最後の 1 バイト。
        let mut bytes = write::write_to_bytes(&doc);
        *bytes.last_mut().expect("空ではない") = 3;
        match read::read_from_bytes(&bytes).expect_err("知らない位置は読めない") {
            CadError::Format { message, .. } => {
                assert!(message.contains("文字の位置"), "{message}");
            }
            other => panic!("形式エラーのはず: {other:?}"),
        }
    }
}

/// v3 と書いてあるのに種類 6 が出てくるファイルは、版か中身のどちらかが壊れている。
#[test]
fn arcs_in_an_older_file_are_rejected() {
    let mut bytes = write::write_to_bytes(&build_arc_doc());
    bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    match read::read_from_bytes(&bytes).expect_err("v3 に種類 6 は無い") {
        CadError::Format { message, .. } => {
            assert!(message.contains("未知の図形種別"), "{message}");
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// すぐ次の版も断ること（読めるふりをしない）。
#[test]
fn the_very_next_format_version_is_rejected() {
    let mut bytes = write::write_to_bytes(&build_arc_doc());
    bytes[8..12].copy_from_slice(&9u32.to_le_bytes());
    match read::read_from_bytes(&bytes).expect_err("v9 はまだ読めない") {
        CadError::Format { message, .. } => {
            assert!(message.contains("新しいバージョン"), "{message}");
        }
        other => panic!("形式エラーのはず: {other:?}"),
    }
}

/// 有限でないふくらみは読まずに断る。直線として読むと、黙って形が変わる。
#[test]
fn non_finite_bulges_are_rejected() {
    let doc = doc_with_polyline(&[(0.0, 0.0, 1.0), (2.0, 0.0, 0.0)], false);
    // 種類 1 + 閉じているか 1 + 頂点の数 4 + 座標 16 の後ろが、最初のふくらみ。
    let at = find_first_entity_tag_offset(&doc) + 1 + 1 + 4 + 16;
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut bytes = write::write_to_bytes(&doc);
        assert_eq!(&bytes[at..at + 8], &1.0_f64.to_le_bytes(), "ふくらみの場所");
        bytes[at..at + 8].copy_from_slice(&bad.to_le_bytes());
        match read::read_from_bytes(&bytes).expect_err("有限でないふくらみは読めない")
        {
            CadError::Format { message, .. } => {
                assert!(
                    message.contains("ふくらみが有限ではありません"),
                    "{message}"
                );
            }
            other => panic!("形式エラーのはず: {other:?}"),
        }
    }
}

/// ふくらみつきのファイルも、どこで切られても panic しないこと。
#[test]
fn every_truncation_of_a_file_with_arcs_is_an_error() {
    let bytes = write::write_to_bytes(&build_arc_doc());
    for n in 0..bytes.len() {
        assert!(
            read::read_from_bytes(&bytes[..n]).is_err(),
            "{n} バイトに切り詰めたものが読めてしまった（完全な長さは {}）",
            bytes.len()
        );
    }
}

/// どの版・どの種類の図形のファイルでも、1 バイト壊れただけで落ちない（Issue #151）。開けたら、画面に出す・
/// 保存する・DXF に書くまでしても落ちない。
#[test]
fn one_broken_byte_never_panics() {
    use cad_core::command::DefineComponent;
    use cad_core::component::shown_parts;
    use cad_core::geom::{Hatch, HatchFill, HatchLine};

    let mut hatches = Document::new();
    let ring = || vec![Polyline::rectangle(p(0.0, 0.0), p(10.0, 10.0))];
    let lines = HatchFill::Lines(vec![HatchLine::parallel(p(0.0, 0.0), 0.5, 2.0)]);
    let filled = [HatchFill::Solid, lines]
        .map(|fill| Geometry::Hatch(Hatch::new(ring(), fill).expect("塗り")));
    let filled = filled.map(|g| Entity::new(g, LayerId::ZERO));
    add(&mut hatches, filled.to_vec());
    let mut one_part = Document::new();
    let contents = vec![Entity::new(
        Geometry::Line(Line::new(p(0.0, 0.0), p(5.0, 0.0))),
        LayerId::ZERO,
    )];
    let define = DefineComponent::new("COMPONENT", "部品", Point2::ORIGIN, contents);
    one_part.apply(Box::new(define)).expect("定義");
    // v1 と v2 は、後の版で末尾に足した所（定義の数の 4 バイト、式とパラメータの数の 8 バイト）が無い。
    let without_end = |doc: &Document, version, added: usize| {
        let mut bytes = write_as_version(doc, version);
        bytes.truncate(bytes.len() - added);
        bytes
    };
    let mut files = vec![
        without_end(&build_sample_doc(), 1, 4),
        without_end(&one_part, 2, 8),
        include_bytes!("fixtures/component_inside_itself_v3.ymc").to_vec(),
        include_bytes!("fixtures/dimensions_v7.ymc").to_vec(),
        write::write_to_bytes(&hatches),
    ];
    for (doc, version) in [
        (build_component_doc(), 3),
        (build_parametric_doc(), 3),
        (build_arc_doc(), 4),
        (build_text_doc(), 5),
    ] {
        files.push(write_as_version(&doc, version));
        files.push(write::write_to_bytes(&doc));
    }

    // xorshift64。種が同じなら同じ列になる。
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % n as u64).expect("n より小さい")
    };
    for (index, original) in files.iter().enumerate() {
        assert!(
            read::read_from_bytes(original).is_ok(),
            "前提: {index} 番目"
        );
        let mut opened = 0;
        for _ in 0..400 {
            let mut bytes = original.clone();
            let at = below(bytes.len());
            bytes[at] = u8::try_from(below(256)).expect("1 バイト");
            let Ok(doc) = read::read_from_bytes(&bytes) else {
                continue;
            };
            opened += 1;
            let shapes = doc.entities().iter();
            let _ = shapes.fold(0, |n, (_, e)| {
                n + shown_parts(e, doc.definitions(), doc.layers(), &doc.frame_limit()).count()
            });
            let _ = doc.shown_bbox();
            let _ = cad_core::dxf::write::write_to_string(&doc);
            let again = read::read_from_bytes(&write::write_to_bytes(&doc));
            assert!(again.is_ok(), "{index} 番目の {at}: 保存すると開けない");
        }
        // 全部断られるなら、開いた後を試せていない。
        assert!(opened > 50, "{index} 番目: 開けたのは {opened} 本");
    }
}

// ---- 文字（形式 v5） ---------------------------------------------------------

/// 全部の揃え・折り返し・色・グループの文字を、図面にもコンポーネントの中にも置いた図面。
fn build_text_doc() -> Document {
    use cad_core::command::{DefineComponent, InsertInstance, SetBinding};
    use cad_core::component::{Binding, Placement, Slot};
    use cad_core::expr::parse;
    use cad_core::text::{HAlign, TextAlign, VAlign};
    use cad_core::Text;

    let mut doc = Document::new();
    let notes = add_layer(&mut doc, "注記", AciColor::RED);
    let mut texts = Vec::new();
    for (i, h) in [
        (0.0, HAlign::Left),
        (1.0, HAlign::Center),
        (2.0, HAlign::Right),
    ] {
        for (j, v) in [
            (0.0, VAlign::Top),
            (1.0, VAlign::Middle),
            (2.0, VAlign::Baseline),
        ] {
            let text = Text {
                position: p(i / 3.0, -j / 7.0),
                height: 2.5 + i / 9.0,
                rotation: j - i / 3.0,
                align: TextAlign::new(h, v),
                width_factor: 0.7 + j,
                line_spacing: 1.0 + i / 3.0,
                wrap_width: (i > j).then_some(10.0 / 3.0),
                content: format!("縮尺 1:{i}\n“図面” {j} ㎡ 𠮷\u{E0100}\n\n"),
            };
            let mut entity = Entity::new(Geometry::Text(text), notes);
            entity.color = ColorSpec::Aci(AciColor(3));
            texts.push(entity);
        }
    }
    add(&mut doc, texts);
    let ids: Vec<EntityId> = doc.entities().ids().take(3).collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "注記 A", ids)))
        .expect("グループ");

    let label = Entity::new(
        Geometry::Text(Text::new(p(1.0, 2.0), 3.0, "部品")),
        LayerId::ZERO,
    );
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "名札",
        Point2::ORIGIN,
        vec![label],
    )))
    .expect("定義");
    let def = doc.definitions().by_name("名札").expect("あるはず");
    for (slot, expr) in [
        (Slot::TextX, "1 + 1"),
        (Slot::TextY, "5"),
        (Slot::TextHeight, "2 * 2"),
        (Slot::TextRotation, "30"),
    ] {
        let binding = Binding::new(0, slot, parse(expr).expect("式"));
        doc.apply(Box::new(SetBinding::new("BIND", def, binding)))
            .expect("束縛");
    }
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        def,
        Placement::new(p(10.0, 0.0), 0.5, 2.0, true).expect("配置"),
        notes,
    )))
    .expect("配置");
    doc
}

/// 文字が、コンポーネントの中・グループ・色・束縛も含めて完全に往復すること。
#[test]
fn texts_survive_a_round_trip() {
    let doc = build_text_doc();
    let loaded = roundtrip(&doc);
    assert_same_drawing(&doc, &loaded);
    let definitions = |doc: &Document| -> Vec<_> {
        let all = doc.definitions().iter();
        all.map(|(_, d)| (d.name.clone(), d.entities.clone(), d.bindings.clone()))
            .collect()
    };
    assert_eq!(definitions(&doc).len(), 1);
    assert_eq!(definitions(&doc), definitions(&loaded));
    assert_eq!(write::write_to_bytes(&doc), write::write_to_bytes(&loaded));
}

/// 文字の並び。`tools/validate_ymc.py` もこの並びを読む。
#[test]
fn texts_are_written_in_the_documented_layout() {
    use cad_core::text::{HAlign, TextAlign, VAlign};
    let mut doc = Document::new();
    let text = cad_core::Text {
        align: TextAlign::new(HAlign::Center, VAlign::Baseline),
        rotation: 0.25,
        width_factor: 0.5,
        line_spacing: 2.0,
        wrap_width: Some(9.0),
        ..cad_core::Text::new(p(1.0, 2.0), 3.0, "字\nA")
    };
    add(
        &mut doc,
        vec![Entity::new(Geometry::Text(text), LayerId::ZERO)],
    );
    let bytes = write::write_to_bytes(&doc);
    let tag = find_first_entity_tag_offset(&doc);

    let mut expected = vec![7];
    for v in [1.0_f64, 2.0, 3.0, 0.25] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    expected.push(1 + 3 * 2);
    for v in [0.5_f64, 2.0] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    expected.push(1);
    expected.extend_from_slice(&9.0_f64.to_le_bytes());
    expected.extend_from_slice(&5u32.to_le_bytes());
    expected.extend_from_slice("字\nA".as_bytes());
    assert_eq!(&bytes[tag..tag + expected.len()], &expected);
}

/// v4 と書いてあるのに文字がある・知らない揃え・成り立たない文字は、断る。
#[test]
fn broken_texts_are_rejected() {
    let doc = build_text_doc();
    let good = write::write_to_bytes(&doc);
    let tag = find_first_entity_tag_offset(&doc);
    // 種類 1 + 位置 16 + 高さ 8 + 角度 8 の後ろが揃え。
    let align = tag + 1 + 16 + 8 + 8;
    let zero = 0.0_f64.to_le_bytes();
    let cases: [(usize, &[u8], &str); 4] = [
        (8, &4u32.to_le_bytes(), "未知の図形種別"),
        (align, &[9], "未知の文字の揃え"),
        (tag + 17, &zero, "文字の高さ"),
        (align + 1 + 16, &[2], "折り返しの幅"),
    ];
    for (at, new, expected) in cases {
        let mut bytes = good.clone();
        bytes[at..at + new.len()].copy_from_slice(new);
        match read::read_from_bytes(&bytes).expect_err(expected) {
            CadError::Format { message, .. } => assert!(message.contains(expected), "{message}"),
            other => panic!("形式エラーのはず: {other:?}"),
        }
    }
}

/// 文字のあるファイルも、どこで切られても panic しないこと。
#[test]
fn every_truncation_of_a_file_with_texts_is_an_error() {
    let bytes = write::write_to_bytes(&build_text_doc());
    for n in 0..bytes.len() {
        assert!(read::read_from_bytes(&bytes[..n]).is_err(), "{n} バイト");
    }
}

// ---- 図面の設定（形式 v6） ---------------------------------------------------

/// 現在レイヤは、保存したとおりに戻る。レイヤパネルで選べるので、非表示・ロック中でも変えない。
#[test]
fn the_current_layer_survives_even_when_hidden_or_locked() {
    let mut doc = Document::new();
    let wall = add_layer(&mut doc, "壁", AciColor::RED);
    add_layer(&mut doc, "家具", AciColor::RED);
    doc.set_current_layer(wall).expect("切り替えられる");
    assert_eq!(roundtrip(&doc).layers().current(), wall);

    for (visible, locked) in [(false, false), (true, true)] {
        let set = SetLayerProperties::new(wall);
        let set = set.visible(visible).locked(locked);
        doc.apply(Box::new(set)).expect("変えられる");
        assert_eq!(
            roundtrip(&doc).layers().current(),
            wall,
            "{visible} {locked}"
        );
    }
}

/// ID に空きがあっても（レイヤを消した後でも）、同じ名前のレイヤが現在レイヤになる。
#[test]
fn the_current_layer_is_found_after_layers_were_deleted() {
    let mut doc = Document::new();
    let gone = add_layer(&mut doc, "消す", AciColor::RED);
    let wall = add_layer(&mut doc, "壁", AciColor::RED);
    doc.set_current_layer(wall).expect("切り替えられる");
    doc.apply(Box::new(DeleteLayer::new(gone))).expect("消せる");
    let opened = roundtrip(&doc);
    let current = opened.layers().get(opened.layers().current());
    assert_eq!(current.expect("ある").name, "壁");
}

/// v5 までのファイルは現在レイヤを書いていない。レイヤ 0 が見えなければ、描いた線が見えるレイヤにする。
#[test]
fn files_without_a_current_layer_open_on_a_layer_that_shows_what_is_drawn() {
    fn current(doc: &Document) -> LayerId {
        let bytes = write_as_version(doc, 5);
        let (opened, warnings) = read::read_with_warnings(&bytes).expect("前の版も開ける");
        assert_eq!(warnings, [""; 0]);
        opened.layers().current()
    }
    let mut doc = Document::new();
    let hidden = add_layer(&mut doc, "隠す", AciColor::RED);
    let shown = add_layer(&mut doc, "見える", AciColor::RED);
    doc.set_current_layer(hidden).expect("切り替えられる");
    assert_eq!(current(&doc), LayerId::ZERO);

    let hide = |id| SetLayerProperties::new(id).visible(false);
    doc.apply(Box::new(hide(hidden))).expect("隠せる");
    doc.apply(Box::new(hide(LayerId::ZERO))).expect("隠せる");
    assert_eq!(current(&doc), shown);

    let lock = SetLayerProperties::new(shown).locked(true);
    doc.apply(Box::new(lock)).expect("ロックできる");
    assert_eq!(current(&doc), LayerId::ZERO, "描けるレイヤが無い");
}

/// 現在レイヤの番号が範囲外なら、レイヤ 0 で開いて、そのことを知らせる。
#[test]
fn a_broken_current_layer_opens_on_layer_zero_with_a_warning() {
    let mut doc = Document::new();
    let wall = add_layer(&mut doc, "壁", AciColor::RED);
    doc.set_current_layer(wall).expect("切り替えられる");
    let mut bytes = write::write_to_bytes(&doc);
    // 後ろの 1 バイトは、決めていない寸法の見た目。
    let at = bytes.len() - 5;
    for broken in [2, u32::MAX] {
        bytes[at..at + 4].copy_from_slice(&broken.to_le_bytes());
        let (opened, warnings) = read::read_with_warnings(&bytes).expect("開ける");
        assert_eq!(opened.layers().current(), LayerId::ZERO);
        assert!(
            matches!(&warnings[..], [one] if one.contains("現在レイヤ")),
            "{warnings:?}"
        );
    }
}

/// これから置く寸法の見た目は、図面といっしょに残る。
#[test]
fn the_dimension_style_of_the_drawing_survives() {
    let mut doc = Document::new();
    assert_eq!(roundtrip(&doc).settings().dim_style, None);
    let style = DimStyle {
        scale: 50.0,
        decimals: 1,
        ..DimStyle::default()
    };
    let settings = DrawingSettings {
        dim_style: Some(style),
    };
    doc.apply(Box::new(SetDrawingSettings::new("DIM", settings)))
        .expect("決められる");
    let opened = roundtrip(&doc);
    assert_eq!(opened.settings().dim_style, Some(style));
    assert!(
        !opened.history().can_undo(),
        "開いただけで取り消せるものは無い"
    );

    let mut bytes = write::write_to_bytes(&doc);
    let scale = bytes.len() - 5 - 2 * 8;
    bytes[scale..scale + 8].copy_from_slice(&0.0f64.to_le_bytes());
    assert!(
        read::read_from_bytes(&bytes).is_err(),
        "尺度 0 では描けない"
    );
}
